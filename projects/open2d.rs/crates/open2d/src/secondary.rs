//! Deterministic secondary motion: delayed, damped and angle-limited follower
//! tracks driven by parent bone motion, simulated purely from frame zero or a
//! trusted checkpoint.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::Open2dError;
use crate::model::{ComponentDef, SecondaryCheckpoint, SecondaryDriver, SecondaryTrack};
use crate::skeleton::{EvaluatedSkeleton, SkeletonDef, SkeletonPose, evaluate_skeleton_at};

/// Resolved secondary track state at one component-local frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedSecondary {
    /// Track id.
    pub id: String,
    /// Instance path that owns the track.
    pub instance: String,
    /// Controlled bone id.
    pub bone: String,
    /// Driver signal kind.
    pub driver: SecondaryDriver,
    /// Delayed driver delta at this frame.
    pub driver_value: f32,
    /// Follower target before damping and limits.
    pub target: f32,
    /// Effective extra rotation applied to the bone in degrees.
    pub angle: f32,
    /// Whether the track is enabled.
    pub enabled: bool,
}

fn finite(value: f32, label: &str) -> Result<(), Open2dError> {
    if value.is_finite() {
        Ok(())
    }
    else {
        Err(Open2dError::invalid_scene(format!("{label} must be finite, got {value}")))
    }
}

/// Validates secondary tracks against the component skeleton.
pub fn validate_secondary(component: &ComponentDef) -> Result<(), Open2dError> {
    if component.secondary.is_empty() {
        return Ok(());
    }
    let Some(skeleton) = &component.skeleton else {
        return Err(Open2dError::invalid_scene("secondary tracks require the component to declare a skeleton"));
    };
    let bones: BTreeMap<&str, &crate::skeleton::BoneDef> =
        skeleton.bones.iter().map(|bone| (bone.id.as_str(), bone)).collect();
    let mut track_ids = BTreeSet::new();
    let mut target_bones = BTreeSet::new();
    for track in &component.secondary {
        if track.id.is_empty() {
            return Err(Open2dError::invalid_scene("secondary track id must not be empty"));
        }
        if !track_ids.insert(track.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!("duplicate secondary track `{}`", track.id)));
        }
        let Some(target) = bones.get(track.bone.as_str()) else {
            return Err(Open2dError::invalid_scene(format!(
                "secondary track `{}` references unknown bone `{}`",
                track.id, track.bone
            )));
        };
        if !target_bones.insert(track.bone.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "secondary track `{}` targets bone `{}` which already has a track",
                track.id, track.bone
            )));
        }
        let driver_bone = match &track.driver_bone {
            Some(driver) => {
                if !bones.contains_key(driver.as_str()) {
                    return Err(Open2dError::invalid_scene(format!(
                        "secondary track `{}` references unknown driver bone `{driver}`",
                        track.id
                    )));
                }
                if driver == &track.bone {
                    return Err(Open2dError::invalid_scene(format!(
                        "secondary track `{}` cannot drive itself with bone `{}`",
                        track.id, track.bone
                    )));
                }
                driver.as_str()
            }
            None => match &target.parent {
                Some(parent) => parent.as_str(),
                None => {
                    return Err(Open2dError::invalid_scene(format!(
                        "secondary track `{}` targets root bone `{}` with no parent; set driverBone",
                        track.id, track.bone
                    )));
                }
            },
        };
        let _ = driver_bone;
        finite(track.delay, &format!("secondary track `{}` delay", track.id))?;
        if track.delay < 0.0 {
            return Err(Open2dError::invalid_scene(format!(
                "secondary track `{}` delay {} must not be negative",
                track.id, track.delay
            )));
        }
        finite(track.damping, &format!("secondary track `{}` damping", track.id))?;
        if !(0.0..=1.0).contains(&track.damping) {
            return Err(Open2dError::invalid_scene(format!(
                "secondary track `{}` damping {} must be within 0..=1",
                track.id, track.damping
            )));
        }
        finite(track.gain, &format!("secondary track `{}` gain", track.id))?;
        finite(track.offset, &format!("secondary track `{}` offset", track.id))?;
        if let Some(limits) = track.limits {
            finite(limits[0], &format!("secondary track `{}` limit min", track.id))?;
            finite(limits[1], &format!("secondary track `{}` limit max", track.id))?;
            if limits[0] > limits[1] {
                return Err(Open2dError::invalid_scene(format!(
                    "secondary track `{}` limit min {} exceeds max {}",
                    track.id, limits[0], limits[1]
                )));
            }
        }
    }
    Ok(())
}

fn driver_bone_id<'a>(track: &'a SecondaryTrack, skeleton: &'a SkeletonDef) -> &'a str {
    match &track.driver_bone {
        Some(driver) => driver.as_str(),
        None => skeleton
            .bones
            .iter()
            .find(|bone| bone.id == track.bone)
            .and_then(|bone| bone.parent.as_deref())
            .unwrap_or(""),
    }
}

fn signal(evaluated: &EvaluatedSkeleton, driver_bone: &str, driver: SecondaryDriver) -> Result<f32, Open2dError> {
    let bone = evaluated
        .bone(driver_bone)
        .ok_or_else(|| Open2dError::invalid_scene(format!("secondary driver bone `{driver_bone}` is missing")))?;
    let affine = bone.world_affine();
    Ok(match driver {
        SecondaryDriver::ParentRotation => affine.b.atan2(affine.a).to_degrees(),
        SecondaryDriver::ParentX => affine.tx,
        SecondaryDriver::ParentY => affine.ty,
    })
}

fn clamp_limits(value: f32, limits: Option<[f32; 2]>) -> f32 {
    match limits {
        Some([min, max]) => value.clamp(min, max),
        None => value,
    }
}

/// Simulates secondary tracks and returns the modified pose with resolved track state.
///
/// Simulation always starts at component-local frame 0 unless a trusted
/// `checkpoint` at or before `local_frame` supplies the follower state. The
/// checkpoint must contain a finite angle for every enabled track. A checkpoint
/// after the target frame is ignored so evaluation can never depend on future state.
pub(crate) fn apply_secondary(
    component: &ComponentDef,
    skeleton: &SkeletonDef,
    base_pose: &SkeletonPose,
    local_frame: u32,
    checkpoint: Option<&SecondaryCheckpoint>,
    instance: &str,
) -> Result<(SkeletonPose, Vec<ResolvedSecondary>), Open2dError> {
    if component.secondary.is_empty() {
        return Ok((base_pose.clone(), Vec::new()));
    }
    if let Some(checkpoint) = checkpoint
        && checkpoint.frame >= component.duration_frames
    {
        return Err(Open2dError::invalid_input(format!(
            "secondary checkpoint frame {} is outside `{}` duration {}",
            checkpoint.frame, component.id, component.duration_frames
        )));
    }
    let active_checkpoint = checkpoint.filter(|checkpoint| checkpoint.frame <= local_frame);
    let any_enabled = component.secondary.iter().any(|track| track.enabled);
    let mut evaluated_frames: Vec<EvaluatedSkeleton> = Vec::new();
    if any_enabled {
        let total = local_frame as usize + 1;
        for frame in 0..=local_frame {
            let (_pose, evaluated, _key) = evaluate_skeleton_at(skeleton, frame)?;
            evaluated_frames.push(evaluated);
        }
        debug_assert_eq!(evaluated_frames.len(), total);
    }
    let mut resolved = Vec::with_capacity(component.secondary.len());
    let mut modified_pose = base_pose.clone();
    for track in &component.secondary {
        if !track.enabled {
            resolved.push(ResolvedSecondary {
                id: track.id.clone(),
                instance: instance.to_owned(),
                bone: track.bone.clone(),
                driver: track.driver,
                driver_value: 0.0,
                target: 0.0,
                angle: 0.0,
                enabled: false,
            });
            continue;
        }
        let driver_bone = driver_bone_id(track, skeleton);
        let base_signal = signal(&evaluated_frames[0], driver_bone, track.driver)?;
        let signals: Vec<f32> = evaluated_frames
            .iter()
            .map(|evaluated| signal(evaluated, driver_bone, track.driver).map(|value| value - base_signal))
            .collect::<Result<Vec<_>, _>>()?;
        let delayed = |frame: u32| -> f32 {
            let u = frame as f32 - track.delay;
            if u <= 0.0 {
                return 0.0;
            }
            let low = u.floor();
            let low_index = low as usize;
            if low_index >= signals.len() - 1 {
                return signals[signals.len() - 1];
            }
            let fraction = u - low;
            if fraction <= 1e-6 {
                signals[low_index]
            }
            else {
                signals[low_index] * (1.0 - fraction) + signals[low_index + 1] * fraction
            }
        };
        let target_at = |frame: u32| -> f32 { track.gain * delayed(frame) + track.offset };
        let angle = match active_checkpoint {
            Some(checkpoint) => {
                let stored = checkpoint.angles.get(&track.id).copied().ok_or_else(|| {
                    Open2dError::invalid_input(format!(
                        "secondary checkpoint at frame {} is missing track `{}`",
                        checkpoint.frame, track.id
                    ))
                })?;
                if !stored.is_finite() {
                    return Err(Open2dError::invalid_input(format!(
                        "secondary checkpoint angle for track `{}` must be finite",
                        track.id
                    )));
                }
                let mut value = stored;
                for frame in (checkpoint.frame + 1)..=local_frame {
                    let target = target_at(frame);
                    value = track.damping * value + (1.0 - track.damping) * target;
                    value = clamp_limits(value, track.limits);
                }
                value
            }
            None => {
                let mut value = clamp_limits(target_at(0), track.limits);
                for frame in 1..=local_frame {
                    let target = target_at(frame);
                    value = track.damping * value + (1.0 - track.damping) * target;
                    value = clamp_limits(value, track.limits);
                }
                value
            }
        };
        let driver_value = delayed(local_frame);
        let target = target_at(local_frame);
        let angle = clamp_limits(angle, track.limits);
        resolved.push(ResolvedSecondary {
            id: track.id.clone(),
            instance: instance.to_owned(),
            bone: track.bone.clone(),
            driver: track.driver,
            driver_value,
            target,
            angle,
            enabled: true,
        });
        let base_local = modified_pose
            .locals
            .get(&track.bone)
            .copied()
            .or_else(|| skeleton.bones.iter().find(|bone| bone.id == track.bone).map(|bone| bone.rest))
            .ok_or_else(|| Open2dError::invalid_scene(format!("secondary bone `{}` is missing", track.bone)))?;
        let mut local = base_local;
        local.rotation += angle;
        modified_pose.locals.insert(track.bone.clone(), local);
    }
    Ok((modified_pose, resolved))
}
