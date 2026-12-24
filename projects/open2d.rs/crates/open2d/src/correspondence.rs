//! A2 (49A §3 / 45-B2): extracted contribution correspondence and the
//! stage-fixed / clip-following inverse probes.
//!
//! An extracted local contribution (for example a window reflection) keeps a
//! binding to either a stage-coordinate fixed window or the piece's final
//! mesh. The inverse probe reports the source coordinate, the final triangle
//! and the visibility/ambiguity, or a distinct status when the point falls
//! outside the mapping, the mapping is missing, the old sleeve is still
//! pending, or only a degenerate triangle covers the point. The source
//! definition is never mutated by a probe.

use serde::{Deserialize, Serialize};

use crate::eval::ResolvedUvMesh;
use crate::render::{MeshLocation, MeshMapping};

const EPSILON: f32 = 1e-6;

/// Source space a bound contribution lives in after its rebind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BindingMode {
    /// Stage-coordinate fixed window; no piece affine applies.
    StageFixed,
    /// Follows the piece through the final mesh vertices and triangles.
    ClipFollowing,
}

/// Why one inverse probe did not (or did) locate a source point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CorrespondenceStatus {
    /// Located inside the bound mapping and authored source box.
    Hit,
    /// Outside the mapping or the authored source box.
    Miss,
    /// Clip-following contribution has no resolved mapping bound.
    MissingMapping,
    /// Old sleeve / hand-fix still pending over this frame range.
    Pending,
    /// Covered only by a degenerate triangle; located separately.
    Degenerate,
}

/// One inverse probe result: source coordinate, final triangle and weights.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    /// Probe classification.
    pub status: CorrespondenceStatus,
    /// Element-local source point when the probe hit; otherwise `None`.
    pub source: Option<[f32; 2]>,
    /// Final mesh triangle index when the probe hit.
    pub triangle: Option<usize>,
    /// Barycentric weights when the probe hit.
    pub weights: Option<[f32; 3]>,
}

impl ProbeResult {
    fn miss(status: CorrespondenceStatus) -> Self {
        Self { status, source: None, triangle: None, weights: None }
    }
}

/// Half-open point-in-box test `[x, y, width, height]`.
fn inside_box(point: [f32; 2], box_: [f32; 4]) -> bool {
    let [bx, by, bw, bh] = box_;
    point[0] >= bx - EPSILON && point[0] < bx + bw + EPSILON
        && point[1] >= by - EPSILON && point[1] < by + bh + EPSILON
}

/// Bound correspondence for one extracted local contribution.
#[derive(Debug, Clone)]
pub struct CorrespondenceProbe {
    /// Source space the contribution lives in after rebind.
    pub mode: BindingMode,
    /// Element-local box `[x, y, width, height]` the UVs sample; used to undo
    /// the mesh mapping for the clip-following branch.
    pub element_box: [f32; 4],
    /// Authored window `[x, y, width, height]` in the source frame. A hit must
    /// also fall inside this window; `None` accepts the whole element box.
    pub clip_box: Option<[f32; 4]>,
    /// Final stage mapping for the clip-following branch; `None` when missing.
    pub mapping: Option<MeshMapping>,
    /// Half-open range `[start, end)` the old sleeve still occupies; a probe
    /// inside it reports [`CorrespondenceStatus::Pending`] without consulting
    /// the source mapping.
    pub pending_range: Option<[u32; 2]>,
}

impl CorrespondenceProbe {
    /// Stage-fixed probe: the authored window lives directly in stage
    /// coordinates and receives no piece affine.
    pub fn fixed(clip_box: [f32; 4]) -> Self {
        Self {
            mode: BindingMode::StageFixed,
            element_box: clip_box,
            clip_box: Some(clip_box),
            mapping: None,
            pending_range: None,
        }
    }

    /// Clip-following probe mapped through the resolved final mesh. The element
    /// box undoes the UV mapping; the authored window clips the recovered
    /// source point.
    pub fn clip_following(mesh: &ResolvedUvMesh, element_box: [f32; 4], clip_box: Option<[f32; 4]>) -> Self {
        Self {
            mode: BindingMode::ClipFollowing,
            element_box,
            clip_box,
            mapping: Some(MeshMapping::from_uv_mesh(mesh, element_box)),
            pending_range: None,
        }
    }

    /// Clip-following probe whose mapping is absent; the probe reports
    /// [`CorrespondenceStatus::MissingMapping`] instead of falling back to a
    /// screen-coordinate guess.
    pub fn missing_mapping(element_box: [f32; 4]) -> Self {
        Self { mode: BindingMode::ClipFollowing, element_box, clip_box: None, mapping: None, pending_range: None }
    }

    /// Marks the old sleeve still pending over a half-open frame range.
    pub fn with_pending_range(mut self, range: [u32; 2]) -> Self {
        self.pending_range = Some(range);
        self
    }

    /// Runs one inverse probe at the given root frame.
    #[must_use]
    pub fn probe(&self, point: [f32; 2], frame: u32) -> ProbeResult {
        // Pending old sleeve is reported first: it neither reads the current
        // source mapping nor overwrites the authored source.
        if let Some([start, end]) = self.pending_range
            && frame >= start && frame < end
        {
            return ProbeResult::miss(CorrespondenceStatus::Pending);
        }

        match self.mode {
            BindingMode::StageFixed => {
                let inside = match self.clip_box {
                    Some(box_) => inside_box(point, box_),
                    None => true,
                };
                if inside {
                    ProbeResult {
                        status: CorrespondenceStatus::Hit,
                        source: Some(point),
                        triangle: None,
                        weights: None,
                    }
                } else {
                    ProbeResult::miss(CorrespondenceStatus::Miss)
                }
            }
            BindingMode::ClipFollowing => {
                let Some(mapping) = &self.mapping else {
                    return ProbeResult::miss(CorrespondenceStatus::MissingMapping);
                };
                match mapping.locate_classified(point) {
                    MeshLocation::Hit(triangle, weights) => {
                        let source = mapping.source_point(triangle, weights);
                        let inside = match self.clip_box {
                            Some(box_) => inside_box(source, box_),
                            None => true,
                        };
                        if inside {
                            ProbeResult {
                                status: CorrespondenceStatus::Hit,
                                source: Some(source),
                                triangle: Some(triangle),
                                weights: Some(weights),
                            }
                        } else {
                            ProbeResult::miss(CorrespondenceStatus::Miss)
                        }
                    }
                    MeshLocation::Degenerate => ProbeResult::miss(CorrespondenceStatus::Degenerate),
                    MeshLocation::Miss => ProbeResult::miss(CorrespondenceStatus::Miss),
                }
            }
        }
    }
}
