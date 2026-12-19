//! Hand-fix stroke bindings and invalidation ranges after outfit changes.

use serde::{Deserialize, Serialize};

use crate::model::{ComponentDef, HandFix, WardrobeState};
use crate::wardrobe::resolve_outfit_at;

/// Valid and invalid frame ranges of one hand-fix stroke on one instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixReport {
    /// Fix stroke id.
    pub fix: String,
    /// Instance path the report was computed for.
    pub instance: String,
    /// Wardrobe item the stroke is bound to.
    pub item: String,
    /// Declared half-open frame range `[start, end)`.
    pub frame_range: [u32; 2],
    /// Contiguous ranges where the bound item is equipped.
    #[serde(default)]
    pub valid_ranges: Vec<[u32; 2]>,
    /// Contiguous ranges where the bound item is missing and the stroke is invalidated.
    #[serde(default)]
    pub invalid_ranges: Vec<[u32; 2]>,
}

/// Computes where one hand-fix stroke is still valid and where an outfit change
/// invalidates it. Ranges are half-open `[start, end)` and contiguous frames are
/// merged so the invalidation boundary after a discrete outfit switch is exact.
pub fn hand_fix_report(
    component: &ComponentDef,
    state: Option<&WardrobeState>,
    instance: &str,
    fix: &HandFix,
) -> FixReport {
    let end = fix.end.min(component.duration_frames);
    let mut valid_ranges = Vec::new();
    let mut invalid_ranges = Vec::new();
    let mut current: Option<(bool, u32)> = None;
    for frame in fix.start..end {
        let resolved = resolve_outfit_at(component, state, frame);
        let equipped = resolved.slots.values().any(|value| value.as_deref() == Some(fix.item.as_str()));
        match current {
            None => current = Some((equipped, frame)),
            Some((previous, start)) if previous != equipped => {
                let range = [start, frame];
                if previous {
                    valid_ranges.push(range);
                }
                else {
                    invalid_ranges.push(range);
                }
                current = Some((equipped, frame));
            }
            _ => {}
        }
    }
    if let Some((equipped, start)) = current
        && start < end
    {
        let range = [start, end];
        if equipped {
            valid_ranges.push(range);
        }
        else {
            invalid_ranges.push(range);
        }
    }
    FixReport {
        fix: fix.id.clone(),
        instance: instance.to_owned(),
        item: fix.item.clone(),
        frame_range: [fix.start, fix.end],
        valid_ranges,
        invalid_ranges,
    }
}
