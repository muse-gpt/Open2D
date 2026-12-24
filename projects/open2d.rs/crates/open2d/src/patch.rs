//! Single-exposure patches (49A §2/§4): a bounded local contribution bound to a
//! shared base reference, plus the frame/sample time mapping an exposure split must
//! preserve. A patch reads its base by reference; it does not copy the base image
//! or definition, and it does not move adjacent exposures.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::session::WardrobePreviewIssue;

/// Scope a patch applies at, mirroring the author's "this instance / this exposure
/// / shared base / all references" choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PatchScope {
    /// Only this instance over this exposure interval.
    ThisInstance,
    /// This exposure / keep segment only.
    ThisExposure,
    /// The shared base definition both instances reference.
    SharedBase,
    /// Every reference to the base.
    AllReferences,
}

impl PatchScope {
    /// Parses an optional scope label; defaults to `ThisInstance`.
    pub fn from_option(label: Option<&str>) -> Result<Self, crate::Open2dError> {
        match label {
            None | Some("thisInstance") => Ok(Self::ThisInstance),
            Some("thisExposure") => Ok(Self::ThisExposure),
            Some("sharedBase") => Ok(Self::SharedBase),
            Some("allReferences") => Ok(Self::AllReferences),
            Some(other) => Err(crate::Open2dError::invalid_input(format!("unknown patch scope `{other}`"))),
        }
    }
}

/// A marker contributed by a patch: one solid rectangle in stage integer pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchMarker {
    /// Rectangle `[x, y, width, height]` in stage pixels.
    pub rect: [f32; 4],
    /// Solid fill `[r, g, b, a]`.
    pub color: [u8; 4],
}

/// One slot value contributed by a patch over a half-open frame span.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchChange {
    /// Target instance the contribution applies to.
    pub instance: String,
    /// Shared base reference the contribution reads.
    pub base_ref: String,
    /// Marker the patch adds.
    pub marker: PatchMarker,
    /// Half-open root frame span where the contribution applies.
    pub frames: [u32; 2],
}

/// A single-exposure local contribution bound to a shared base reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExposurePatch {
    /// Stable patch id.
    pub id: String,
    /// Target instance path.
    pub instance: String,
    /// Shared base reference (element / item / definition id); read by reference,
    /// never copied into the patch.
    pub base_ref: String,
    /// Half-open root frame interval the contribution is active on.
    pub interval: [u32; 2],
    /// Scope the patch applies at.
    pub scope: PatchScope,
    /// Marker contributed over the interval.
    pub marker: PatchMarker,
    /// Base revision / dependency version the patch was validated against.
    pub dependency_rev: String,
}

impl ExposurePatch {
    /// Whether the patch contributes on this instance at this root frame.
    pub fn active_on(&self, instance: &str, frame: u32) -> bool {
        self.instance == instance && frame >= self.interval[0] && frame < self.interval[1]
    }

    /// Active root frames within the half-open interval.
    pub fn active_frames(&self) -> Vec<u32> {
        (self.interval[0]..self.interval[1]).collect()
    }
}

/// Pure frame-to-sample mapping. Samples per frame are `sample_rate / fps`; the
/// division is exact for the contract rates (24 fps, 48 kHz).
pub fn frame_sample_position(frame: u32, fps: u32, sample_rate: u32) -> u64 {
    let frames_per_second = fps.max(1) as u64;
    let samples_per_frame = (sample_rate as u64) / frames_per_second;
    frame as u64 * samples_per_frame
}

/// Total samples for a frame count at the given fps and sample rate.
pub fn duration_samples(frames: u32, fps: u32, sample_rate: u32) -> u64 {
    let frames_per_second = fps.max(1) as u64;
    frames as u64 * (sample_rate as u64) / frames_per_second
}

/// One timeline event anchored at an absolute sample position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackEvent {
    /// Absolute sample index.
    pub sample: u64,
    /// Event label.
    pub label: String,
}

/// Audio track carrying absolute sample endpoints and events. Splitting an
/// exposure into a patch must not move these endpoints or event times.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrack {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Root frame rate.
    pub fps: u32,
    /// First valid sample (inclusive).
    pub start_sample: u64,
    /// One past the last valid sample (exclusive).
    pub end_sample: u64,
    /// Events anchored at absolute samples, sorted by sample.
    pub events: Vec<TrackEvent>,
}

impl AudioTrack {
    /// Builds the track for a project of `frames` at the project fps and `sample_rate`.
    pub fn for_project(frames: u32, fps: u32, sample_rate: u32, events: Vec<TrackEvent>) -> Self {
        let end_sample = duration_samples(frames, fps, sample_rate);
        Self {
            sample_rate,
            fps,
            start_sample: 0,
            end_sample,
            events,
        }
    }

    /// Total samples the track spans.
    pub fn total_samples(&self) -> u64 {
        self.end_sample.saturating_sub(self.start_sample)
    }
}

/// Structured impact report for a pending patch batch. References, recompute
/// frames, actual value changes and visible changes are separate readings; a
/// reference count is never presented as a changed-image count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchPlan {
    /// Target instance.
    pub instance: String,
    /// Shared base reference the patch reads.
    pub base_ref: String,
    /// Instances / layers / elements the plan reads (reference set only).
    pub references: Vec<String>,
    /// Frames that must be recomputed before any visible change can be shown.
    pub recompute_frames: Vec<[u32; 2]>,
    /// Actual value changes the patch contributes.
    pub changed_values: Vec<PatchChange>,
    /// Frames whose final visible contribution differs from committed.
    pub visible_changes: Vec<[u32; 2]>,
    /// Occupancy table: instance -> active root frames.
    pub occupancy: BTreeMap<String, Vec<u32>>,
    /// Conflicts or missing pieces that block the batch.
    pub blocked: Vec<WardrobePreviewIssue>,
}

/// Read-back explanation of a patch: source, shared base, time mapping and marker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchExplain {
    /// Target instance path.
    pub instance: String,
    /// Shared base reference the patch reads.
    pub base_ref: String,
    /// Root frame the view was parsed at.
    pub root_frame: u32,
    /// Local frame after fps and offset mapping.
    pub local_frame: u32,
    /// Half-open root interval the patch applies to.
    pub interval: [u32; 2],
    /// Scope the patch applies at.
    pub scope: PatchScope,
    /// Marker the patch contributes.
    pub marker: PatchMarker,
    /// Absolute sample position of the root frame.
    pub frame_sample: u64,
}

/// Merges a sorted list of frames into half-open ranges.
pub fn merge_frame_ranges(frames: &[u32]) -> Vec<[u32; 2]> {
    let mut sorted: Vec<u32> = frames.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut ranges: Vec<[u32; 2]> = Vec::new();
    let mut iter = sorted.iter().copied();
    let Some(mut start) = iter.next() else { return ranges };
    let mut end = start + 1;
    for frame in iter {
        if frame == end {
            end = frame + 1;
        } else {
            ranges.push([start, end]);
            start = frame;
            end = frame + 1;
        }
    }
    ranges.push([start, end]);
    ranges
}
