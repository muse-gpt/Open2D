//! Runtime publish validation: action-range evaluation, required slot coverage
//! and explicit baked-loss reporting.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::Open2dError;
use crate::eval::{EvalOverrides, evaluate_with};
use crate::model::{Element, Project, RuntimePackage, Stage, validate_stage};

/// Capabilities this engine can play from a published runtime package.
pub const SUPPORTED_CAPABILITIES: &[&str] = &[
    "wardrobe",
    "skeleton",
    "parametric",
    "draw-order",
    "hand-fix",
    "masks",
    "events",
    "assets",
    "mesh",
    "secondary",
];

/// Declared half-open action range used for publish validation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishOptions {
    /// Inclusive start frame.
    pub start_frame: u32,
    /// Exclusive end frame.
    pub end_frame: u32,
}

/// One explicit loss or invalidation found while validating a publish range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishLoss {
    /// Stable loss kind, e.g. `hand-fix-invalid`.
    pub kind: String,
    /// Human-readable detail naming the instance and item.
    pub message: String,
    /// First affected contiguous frame range, if any.
    #[serde(default)]
    pub frames: Option<[u32; 2]>,
    /// All affected contiguous half-open ranges.
    #[serde(default)]
    pub ranges: Vec<[u32; 2]>,
    /// Instance path when the loss belongs to one instance.
    #[serde(default)]
    pub instance: Option<String>,
    /// Wardrobe item involved in the loss.
    #[serde(default)]
    pub item: Option<String>,
    /// Hand-fix id involved in the loss.
    #[serde(default)]
    pub fix: Option<String>,
}

/// Result of validating and packing a project for one action range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishReport {
    /// Self-contained runtime package carrying every outfit, mask, deformer and local chain.
    pub package: RuntimePackage,
    /// Half-open action range that was validated.
    pub action_range: [u32; 2],
    /// Number of frames evaluated in the action range.
    pub frames_checked: u32,
    /// Explicit losses that do not block playback but must be reported.
    #[serde(default)]
    pub losses: Vec<PublishLoss>,
    /// Capabilities required by the packed package.
    #[serde(default)]
    pub required_capabilities: Vec<String>,
}

/// Derives the capability list required to play one package.
pub fn derive_capabilities(package: &RuntimePackage) -> Vec<String> {
    let mut capabilities = BTreeSet::new();
    if !package.wardrobe.items.is_empty() {
        capabilities.insert("wardrobe");
    }
    if !package.assets.is_empty() {
        capabilities.insert("assets");
    }
    for component in &package.components {
        if !component.wardrobe_slots.is_empty() {
            capabilities.insert("wardrobe");
        }
        if component.skeleton.is_some() {
            capabilities.insert("skeleton");
        }
        if component.parametric.is_some() {
            capabilities.insert("parametric");
        }
        if !component.draw_order.is_empty() {
            capabilities.insert("draw-order");
        }
        if !component.hand_fixes.is_empty() {
            capabilities.insert("hand-fix");
        }
        if !component.events.is_empty() {
            capabilities.insert("events");
        }
        if component.layers.iter().any(|layer| layer.mask.is_some()) {
            capabilities.insert("masks");
        }
        if component.layers.iter().any(|layer| !layer.deformers.is_empty()) {
            capabilities.insert("mesh");
        }
        if !component.secondary.is_empty() {
            capabilities.insert("secondary");
        }
    }
    if package
        .wardrobe
        .items
        .iter()
        .any(|item| item.pieces.iter().any(|piece| piece.mask.is_some()))
    {
        capabilities.insert("masks");
    }
    capabilities.into_iter().map(str::to_owned).collect()
}

fn collect_instances(
    package: &RuntimePackage,
    component_id: &str,
    path: Option<String>,
    out: &mut Vec<(Option<String>, String)>,
    depth: usize,
) {
    if depth > 32 {
        return;
    }
    out.push((path.clone(), component_id.to_owned()));
    let Some(component) = package.component(component_id) else {
        return;
    };
    for element in &component.elements {
        let Element::Instance { id, component: child, .. } = element else {
            continue;
        };
        let child_path = match &path {
            None => format!("{}/{}", package.stage_root(), id),
            Some(prefix) => format!("{prefix}/{id}"),
        };
        collect_instances(package, child, Some(child_path), out, depth + 1);
    }
}

fn merge_frames(frames: &[u32]) -> Vec<[u32; 2]> {
    let mut ranges = Vec::new();
    let mut current: Option<[u32; 2]> = None;
    for &frame in frames {
        match current {
            None => current = Some([frame, frame + 1]),
            Some([start, end]) if frame == end => current = Some([start, end + 1]),
            Some([start, end]) => {
                ranges.push([start, end]);
                current = Some([frame, frame + 1]);
            }
        }
    }
    if let Some(range) = current {
        ranges.push(range);
    }
    ranges
}

impl Project {
    /// Validates the actual target combinations over `[start, end)`, packs the
    /// runtime package and reports missing coverage or baked losses explicitly.
    pub fn validate_publish(&self, options: &PublishOptions) -> Result<PublishReport, Open2dError> {
        validate_stage(self)?;
        if options.start_frame >= options.end_frame {
            return Err(Open2dError::invalid_input(format!(
                "publish action range [{}, {}) must be non-empty",
                options.start_frame, options.end_frame
            )));
        }
        if options.end_frame > self.duration_frames {
            return Err(Open2dError::invalid_input(format!(
                "publish action range ends at {} beyond duration {}",
                options.end_frame, self.duration_frames
            )));
        }
        let action_range = [options.start_frame, options.end_frame];
        let package = self.build_package(Some(action_range));
        let mut instances = Vec::new();
        collect_instances(&package, &package.root, None, &mut instances, 0);
        let mut invalid_fix_frames: BTreeMap<(String, String, String), Vec<u32>> = BTreeMap::new();
        for frame in options.start_frame..options.end_frame {
            let table = evaluate_with(self, frame, &EvalOverrides::default())?;
            for (path, component_id) in &instances {
                let Some(component) = package.component(component_id) else {
                    continue;
                };
                let instance_label = path.as_deref().unwrap_or(package.stage_root());
                for slot in component.draw_slots.iter().filter(|slot| slot.required) {
                    let direct = table.layers.iter().any(|layer| {
                        layer.component == *component_id
                            && layer.instance_path.as_deref() == path.as_deref()
                            && layer.key == slot.id
                    });
                    let via_instance = !direct
                        && component.layers.iter().find(|layer| layer.id == slot.id).is_some_and(|layer| {
                            let parent_prefix = path.clone().unwrap_or_else(|| package.stage_root().to_owned());
                            layer.frames.iter().flatten().any(|element_id| {
                                let Some(Element::Instance { id: instance_id, .. }) =
                                    component.elements.iter().find(|element| element.id() == element_id)
                                else {
                                    return false;
                                };
                                let child_prefix = format!("{parent_prefix}/{instance_id}");
                                table.layers.iter().any(|entry| {
                                    entry.instance_path.as_deref().is_some_and(|entry_path| {
                                        entry_path == child_prefix || entry_path.starts_with(&format!("{child_prefix}/"))
                                    })
                                })
                            })
                        });
                    if !direct && !via_instance {
                        return Err(Open2dError::missing_piece(format!(
                            "required draw slot `{}` in component `{}` at instance `{instance_label}` is missing at frame {frame} over action range [{}, {})",
                            slot.id, component_id, options.start_frame, options.end_frame
                        )));
                    }
                }
            }
            for fix in &table.fixes {
                if !fix.valid {
                    invalid_fix_frames
                        .entry((fix.instance.clone(), fix.id.clone(), fix.item.clone()))
                        .or_default()
                        .push(frame);
                }
            }
        }
        let mut losses = Vec::new();
        for ((instance, fix_id, item), frames) in invalid_fix_frames {
            let ranges = merge_frames(&frames);
            let first = ranges[0];
            losses.push(PublishLoss {
                kind: "hand-fix-invalid".to_owned(),
                message: format!(
                    "baked loss: hand fix `{fix_id}` on instance `{instance}` is invalid over [{}, {}) because item `{item}` is not equipped",
                    first[0], first[1]
                ),
                frames: Some(first),
                ranges,
                instance: Some(instance),
                item: Some(item),
                fix: Some(fix_id),
            });
        }
        let required_capabilities = package.required_capabilities.clone();
        Ok(PublishReport {
            package,
            action_range,
            frames_checked: options.end_frame - options.start_frame,
            losses,
            required_capabilities,
        })
    }
}
