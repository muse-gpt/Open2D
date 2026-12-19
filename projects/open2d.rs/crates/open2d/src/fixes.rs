//! Hand-fix stroke bindings, disposition strategies and invalidation ranges
//! after outfit changes.

use serde::{Deserialize, Serialize};

use crate::model::{ComponentDef, FixDisposition, HandFix, WardrobeState};
use crate::wardrobe::resolve_outfit_at;

/// Effective binding of one fix stroke after applying its disposition strategy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixTarget {
    /// Wardrobe item the stroke is currently attached to.
    pub item: String,
    /// Garment piece slot within that item, when bound to one piece.
    pub piece: Option<String>,
    /// Strategy label (`pending`, `original-only`, `redraw`, `cancel`, `rebind`).
    pub disposition: &'static str,
    /// Whether the stroke may be drawn when its target item is equipped.
    pub drawable: bool,
    /// Whether an unequipped stroke remains pending author work.
    pub pending_when_missing: bool,
}

/// Resolves the effective target item and drawability of one hand fix.
#[must_use]
pub fn effective_fix_target(fix: &HandFix) -> FixTarget {
    match &fix.disposition {
        FixDisposition::Pending => FixTarget {
            item: fix.item.clone(),
            piece: fix.piece.clone(),
            disposition: "pending",
            drawable: true,
            pending_when_missing: true,
        },
        FixDisposition::OriginalOnly => FixTarget {
            item: fix.item.clone(),
            piece: fix.piece.clone(),
            disposition: "original-only",
            drawable: true,
            pending_when_missing: false,
        },
        FixDisposition::Redraw => FixTarget {
            item: fix.item.clone(),
            piece: fix.piece.clone(),
            disposition: "redraw",
            drawable: false,
            pending_when_missing: true,
        },
        FixDisposition::Cancel => FixTarget {
            item: fix.item.clone(),
            piece: fix.piece.clone(),
            disposition: "cancel",
            drawable: false,
            pending_when_missing: false,
        },
        FixDisposition::Rebind { item, piece } => FixTarget {
            item: item.clone(),
            piece: piece.clone(),
            disposition: "rebind",
            drawable: true,
            pending_when_missing: true,
        },
    }
}

/// Valid and invalid frame ranges of one hand-fix stroke on one instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixReport {
    /// Fix stroke id.
    pub fix: String,
    /// Instance path the report was computed for.
    pub instance: String,
    /// Wardrobe item the stroke was authored on.
    pub item: String,
    /// Effective wardrobe item after disposition resolution.
    pub target_item: String,
    /// Effective garment piece slot after disposition resolution.
    #[serde(default)]
    pub target_piece: Option<String>,
    /// Disposition label: `pending`, `original-only`, `redraw`, `cancel` or `rebind`.
    pub disposition: String,
    /// Whether this strategy still requires author action while unequipped.
    pub pending: bool,
    /// Declared half-open frame range `[start, end)`.
    pub frame_range: [u32; 2],
    /// Contiguous ranges where the stroke is drawn (subject to drawable strategies).
    #[serde(default)]
    pub valid_ranges: Vec<[u32; 2]>,
    /// Contiguous ranges where the target item is missing or drawability is suppressed.
    #[serde(default)]
    pub invalid_ranges: Vec<[u32; 2]>,
    /// Subset of invalid ranges that still need author handling under the strategy.
    #[serde(default)]
    pub pending_ranges: Vec<[u32; 2]>,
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
    let target = effective_fix_target(fix);
    let end = fix.end.min(component.duration_frames);
    let mut valid_ranges = Vec::new();
    let mut invalid_ranges = Vec::new();
    let mut pending_ranges = Vec::new();
    let mut current: Option<(bool, bool, u32)> = None;
    for frame in fix.start..end {
        let resolved = resolve_outfit_at(component, state, frame);
        let equipped = resolved.slots.values().any(|value| value.as_deref() == Some(target.item.as_str()));
        let drawn = equipped && target.drawable;
        let pending = !drawn && (if equipped { matches!(fix.disposition, FixDisposition::Redraw) } else { target.pending_when_missing });
        match current {
            None => current = Some((drawn, pending, frame)),
            Some((previous_drawn, previous_pending, start)) if (previous_drawn, previous_pending) != (drawn, pending) => {
                let range = [start, frame];
                if previous_drawn {
                    valid_ranges.push(range);
                }
                else {
                    invalid_ranges.push(range);
                    if previous_pending {
                        pending_ranges.push(range);
                    }
                }
                current = Some((drawn, pending, frame));
            }
            _ => {}
        }
    }
    if let Some((drawn, pending, start)) = current
        && start < end
    {
        let range = [start, end];
        if drawn {
            valid_ranges.push(range);
        }
        else {
            invalid_ranges.push(range);
            if pending {
                pending_ranges.push(range);
            }
        }
    }
    FixReport {
        fix: fix.id.clone(),
        instance: instance.to_owned(),
        item: fix.item.clone(),
        target_item: target.item,
        target_piece: target.piece,
        disposition: target.disposition.to_owned(),
        pending: !pending_ranges.is_empty(),
        frame_range: [fix.start, fix.end],
        valid_ranges,
        invalid_ranges,
        pending_ranges,
    }
}
