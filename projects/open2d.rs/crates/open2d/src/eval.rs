//! Frame table evaluation, nested time mapping and hit testing.

use std::collections::BTreeMap;

use geometry::Affine2;
use serde::{Deserialize, Serialize};

use crate::Open2dError;
use crate::model::{
    ComponentDef, Element, HitAction, InstanceOverride, Mask, Rect2, Stage, Transform, WardrobeSlot, WardrobeState,
    validate_stage,
};
use crate::wardrobe::{item_affine, resolve_outfit, slot_transform};

/// One resolved drawable layer in stage coordinates, ordered back to front.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawLayer {
    /// Stable path through instances, e.g. `stage/inst-a/pose`.
    pub path: String,
    /// Component that owns the layer or wardrobe slot.
    pub component: String,
    /// Layer id or wardrobe slot descriptor.
    pub layer: String,
    /// Display name.
    pub layer_name: String,
    /// Element id that supplies the drawing.
    pub element: String,
    /// `vector` or `bitmap`.
    pub kind: String,
    /// Component-local frame sampled for this drawable.
    pub source_frame: u32,
    /// Affine matrix `[a, b, c, d, tx, ty]` mapping element-local points to stage pixels.
    pub matrix: [f32; 6],
    /// Translation x derived from the matrix.
    pub x: f32,
    /// Translation y derived from the matrix.
    pub y: f32,
    /// Rotation in degrees derived from the matrix.
    pub rotation: f32,
    /// Uniform scale derived from the matrix.
    pub scale: f32,
    /// Layer opacity in `0..=1`.
    pub opacity: f32,
    /// Effective layer mask, if any.
    pub mask: Option<Mask>,
    /// Wardrobe slot when the drawable comes from an outfit item.
    pub slot: Option<WardrobeSlot>,
    /// Wardrobe item id when the drawable comes from an outfit item.
    pub item: Option<String>,
    /// Instance path that owns this drawable, if nested.
    pub instance_path: Option<String>,
    /// Effective vector fill; `None` for bitmap drawables.
    pub fill: Option<[u8; 4]>,
}

/// Fully resolved frame table at one root frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameTable {
    /// Root-local frame.
    pub frame: u32,
    /// Root-local frame start time in seconds.
    pub seconds: f64,
    /// Loop cycle index.
    pub cycle: i64,
    /// Stage width.
    pub width: u32,
    /// Stage height.
    pub height: u32,
    /// Drawables ordered back to front.
    pub layers: Vec<DrawLayer>,
    /// Root labels matching this frame.
    pub labels: Vec<String>,
}

/// Resolved hit region returned by hit tests and clicks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HitResult {
    /// Region id.
    pub id: String,
    /// Region display name.
    pub name: String,
    /// Region rectangle in component-local coordinates.
    pub rect: Rect2,
    /// Component owning the region.
    pub component: String,
    /// Path of the component instance that owns the region.
    pub path: String,
    /// Action configured on the region.
    pub action: HitAction,
    /// Resolved root frame target, when the action is a jump.
    pub target_frame: Option<u32>,
    /// Resolved label name, when the action jumps by label.
    pub label: Option<String>,
}

pub(crate) struct ResolvedDraw {
    pub info: DrawLayer,
    pub element: Element,
}

struct HitEntry {
    info: HitResult,
    affine: Affine2,
}

struct EvalContext<'a, S: Stage + ?Sized> {
    stage: &'a S,
    hits: Vec<HitEntry>,
}

struct PendingDraw {
    order: i32,
    seq: (usize, usize),
    draw: ResolvedDraw,
}

/// Converts an affine matrix to its six stored components.
pub fn matrix_parts(affine: &Affine2) -> [f32; 6] {
    [affine.a, affine.b, affine.c, affine.d, affine.tx, affine.ty]
}

/// Decomposes a conformal affine matrix into translation, rotation and uniform scale.
pub fn decompose(affine: &Affine2) -> (f32, f32, f32, f32) {
    let scale = (affine.a * affine.a + affine.b * affine.b).sqrt();
    let rotation = if scale <= 1e-9 { 0.0 } else { affine.b.atan2(affine.a).to_degrees() };
    (affine.tx, affine.ty, rotation, scale)
}

/// Maps a parent component-local frame into a child component-local frame.
///
/// Time advances at the child frame rate without sliding: the parent frame is
/// scaled by `child_fps / parent_fps`, floored to an integer child frame, and
/// shifted by the instance's local offset. Looping children wrap the result,
/// otherwise the child holds its last frame.
pub fn child_frame(parent_frame: u32, parent_fps: u32, child: &ComponentDef, offset: i32) -> u32 {
    let raw = (parent_frame as i64 * child.fps as i64).div_euclid(parent_fps.max(1) as i64) + offset as i64;
    if child.loops {
        raw.rem_euclid(child.duration_frames.max(1) as i64) as u32
    }
    else {
        raw.clamp(0, child.duration_frames.saturating_sub(1) as i64) as u32
    }
}

fn normalized_root_frame<S: Stage + ?Sized>(stage: &S, frame: u32) -> u32 {
    let duration = stage.stage_duration_frames().max(1);
    if stage.stage_loops() { frame % duration } else { frame.min(duration - 1) }
}

fn sampled_layer_transform(layer: &crate::model::Layer, local_frame: u32) -> Transform {
    match &layer.tween {
        Some(tween) if !tween.keys.is_empty() => tween.sample(local_frame as f32),
        _ => layer.transform,
    }
}

fn find_label(region_component: &ComponentDef, root: &ComponentDef, name: &str) -> Option<u32> {
    region_component
        .labels
        .iter()
        .find(|label| label.name == name)
        .map(|label| label.frame)
        .or_else(|| root.labels.iter().find(|label| label.name == name).map(|label| label.frame))
}

fn collect_hit_regions(
    region_component: &ComponentDef,
    root: &ComponentDef,
    stage_affine: &Affine2,
    path_prefix: &str,
    hits: &mut Vec<HitEntry>,
) {
    for region in &region_component.hit_regions {
        let (target_frame, label) = match &region.action {
            HitAction::Jump { frame, label } => match (frame, label) {
                (Some(frame), label) => (Some(*frame), label.clone()),
                (None, Some(name)) => (find_label(region_component, root, name), Some(name.clone())),
                (None, None) => (None, None),
            },
        };
        hits.push(HitEntry {
            info: HitResult {
                id: region.id.clone(),
                name: region.name.clone(),
                rect: region.rect.clone(),
                component: region_component.id.clone(),
                path: format!("{path_prefix}/hit/{}", region.id),
                action: region.action.clone(),
                target_frame,
                label,
            },
            affine: *stage_affine,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_component<S: Stage + ?Sized>(
    ctx: &mut EvalContext<'_, S>,
    component_id: &str,
    local_frame: u32,
    stage_affine: Affine2,
    path_prefix: &str,
    instance_path: Option<&str>,
    overrides: &[InstanceOverride],
    outfit_state: Option<&WardrobeState>,
    slot_overrides: Option<&BTreeMap<WardrobeSlot, Transform>>,
    depth: usize,
) -> Result<Vec<ResolvedDraw>, Open2dError> {
    if depth > 32 {
        return Err(Open2dError::invalid_scene("component nesting exceeds 32 levels"));
    }
    let stage = ctx.stage;
    let component = stage
        .component(component_id)
        .ok_or_else(|| Open2dError::invalid_scene(format!("component `{component_id}` does not exist")))?;
    let root = stage
        .component(stage.stage_root())
        .ok_or_else(|| Open2dError::invalid_scene("root component missing"))?;
    let mut pending: Vec<PendingDraw> = Vec::new();
    let mut layer_indices: Vec<usize> = (0..component.layers.len()).collect();
    layer_indices.sort_by_key(|&index| (component.layers[index].order, index));
    for &index in &layer_indices {
        let layer = &component.layers[index];
        if !layer.visible {
            continue;
        }
        let Some(element_id) = layer.frames.get(local_frame as usize).and_then(|slot| slot.as_ref()) else {
            continue;
        };
        let override_entry = overrides.iter().find(|entry| entry.layer == layer.id);
        if override_entry.and_then(|entry| entry.visible) == Some(false) {
            continue;
        }
        let Some(element) = component.element(element_id) else {
            continue;
        };
        let transform = sampled_layer_transform(layer, local_frame);
        let entry_affine = stage_affine.then(&transform.to_affine());
        let opacity = override_entry.and_then(|entry| entry.opacity).unwrap_or(layer.opacity);
        match element {
            Element::Vector { id, fill, .. } => {
                let effective_fill = override_entry.and_then(|entry| entry.fill).unwrap_or(*fill);
                let (x, y, rotation, scale) = decompose(&entry_affine);
                pending.push(PendingDraw {
                    order: layer.order,
                    seq: (index, 0),
                    draw: ResolvedDraw {
                        info: DrawLayer {
                            path: format!("{path_prefix}/{}", layer.id),
                            component: component.id.clone(),
                            layer: layer.id.clone(),
                            layer_name: layer.name.clone(),
                            element: id.clone(),
                            kind: "vector".to_owned(),
                            source_frame: local_frame,
                            matrix: matrix_parts(&entry_affine),
                            x,
                            y,
                            rotation,
                            scale,
                            opacity,
                            mask: layer.mask.clone(),
                            slot: None,
                            item: None,
                            instance_path: instance_path.map(str::to_owned),
                            fill: Some(effective_fill),
                        },
                        element: element.clone(),
                    },
                });
            }
            Element::Bitmap { id, .. } => {
                let (x, y, rotation, scale) = decompose(&entry_affine);
                pending.push(PendingDraw {
                    order: layer.order,
                    seq: (index, 0),
                    draw: ResolvedDraw {
                        info: DrawLayer {
                            path: format!("{path_prefix}/{}", layer.id),
                            component: component.id.clone(),
                            layer: layer.id.clone(),
                            layer_name: layer.name.clone(),
                            element: id.clone(),
                            kind: "bitmap".to_owned(),
                            source_frame: local_frame,
                            matrix: matrix_parts(&entry_affine),
                            x,
                            y,
                            rotation,
                            scale,
                            opacity,
                            mask: layer.mask.clone(),
                            slot: None,
                            item: None,
                            instance_path: instance_path.map(str::to_owned),
                            fill: None,
                        },
                        element: element.clone(),
                    },
                });
            }
            Element::Instance {
                id,
                component: child_id,
                time_offset,
                transform: instance_transform,
                overrides: child_overrides,
                wardrobe,
                slot_transforms,
            } => {
                let child = stage
                    .component(child_id)
                    .ok_or_else(|| Open2dError::invalid_scene(format!("missing component `{child_id}`")))?;
                let mapped = child_frame(local_frame, component.fps, child, *time_offset);
                let child_affine = entry_affine.then(&instance_transform.to_affine());
                let child_path = format!("{path_prefix}/{id}");
                let child_draws = collect_component(
                    ctx,
                    child_id,
                    mapped,
                    child_affine,
                    &child_path,
                    Some(&child_path),
                    child_overrides,
                    wardrobe.as_ref(),
                    Some(slot_transforms),
                    depth + 1,
                )?;
                for (sub_index, draw) in child_draws.into_iter().enumerate() {
                    pending.push(PendingDraw { order: layer.order, seq: (index, sub_index), draw });
                }
            }
        }
    }
    if !component.wardrobe_slots.is_empty() {
        let resolved = resolve_outfit(component, outfit_state);
        for (slot_index, def) in component.wardrobe_slots.iter().enumerate() {
            let Some(Some(item_id)) = resolved.slots.get(&def.slot) else {
                continue;
            };
            let item = stage.wardrobe_item(item_id).ok_or_else(|| {
                Open2dError::invalid_scene(format!(
                    "outfit in component `{}` references missing wardrobe item `{item_id}`",
                    component.id
                ))
            })?;
            if item.slot != def.slot {
                return Err(Open2dError::invalid_scene(format!(
                    "wardrobe item `{item_id}` occupies `{}` but slot `{}` selected it",
                    item.slot.as_str(),
                    def.slot.as_str()
                )));
            }
            let slot_tf = slot_transform(def, slot_overrides);
            let entry_affine = stage_affine.then(&item_affine(slot_tf, item.pivot));
            let (x, y, rotation, scale) = decompose(&entry_affine);
            let (kind, fill) = match &item.element {
                Element::Vector { fill, .. } => ("vector", Some(*fill)),
                Element::Bitmap { .. } => ("bitmap", None),
                Element::Instance { .. } => {
                    return Err(Open2dError::invalid_scene(format!(
                        "wardrobe item `{item_id}` cannot be an instance"
                    )));
                }
            };
            let info = DrawLayer {
                path: format!("{path_prefix}/slot/{}", def.slot.as_str()),
                component: component.id.clone(),
                layer: format!("slot:{}", def.slot.as_str()),
                layer_name: format!("{item_id} ({})", def.slot.as_str()),
                element: item.element.id().to_owned(),
                kind: kind.to_owned(),
                source_frame: local_frame,
                matrix: matrix_parts(&entry_affine),
                x,
                y,
                rotation,
                scale,
                opacity: 1.0,
                mask: None,
                slot: Some(def.slot),
                item: Some(item_id.clone()),
                instance_path: instance_path.map(str::to_owned),
                fill,
            };
            pending.push(PendingDraw {
                order: def.order,
                seq: (1000 + slot_index, 0),
                draw: ResolvedDraw { info, element: item.element.clone() },
            });
        }
    }
    pending.sort_by_key(|entry| (entry.order, entry.seq));
    collect_hit_regions(component, root, &stage_affine, path_prefix, &mut ctx.hits);
    Ok(pending.into_iter().map(|entry| entry.draw).collect())
}

fn collect_frame<S: Stage + ?Sized>(stage: &S, frame: u32) -> Result<(FrameTable, Vec<ResolvedDraw>), Open2dError> {
    validate_stage(stage)?;
    let root_id = stage.stage_root();
    let root_frame = normalized_root_frame(stage, frame);
    let duration = stage.stage_duration_frames();
    let cycle = if stage.stage_loops() { (frame / duration) as i64 } else { 0 };
    let root = stage
        .component(root_id)
        .ok_or_else(|| Open2dError::invalid_scene(format!("root component `{root_id}` does not exist")))?;
    let mut ctx = EvalContext { stage, hits: Vec::new() };
    let draws = collect_component(&mut ctx, root_id, root_frame, Affine2::IDENTITY, root_id, None, &[], None, None, 0)?;
    let labels = root
        .labels
        .iter()
        .filter(|label| label.frame == root_frame)
        .map(|label| label.name.clone())
        .collect();
    let table = FrameTable {
        frame: root_frame,
        seconds: root_frame as f64 / stage.stage_fps() as f64,
        cycle,
        width: stage.stage_width(),
        height: stage.stage_height(),
        layers: draws.iter().map(|draw| draw.info.clone()).collect(),
        labels,
    };
    Ok((table, draws))
}

/// Evaluates the frame table at one root frame without mutating any state.
pub fn evaluate<S: Stage + ?Sized>(stage: &S, frame: u32) -> Result<FrameTable, Open2dError> {
    collect_frame(stage, frame).map(|(table, _)| table)
}

/// Resolved draw entries for rendering, with their source elements attached.
pub(crate) fn draws_for_render<S: Stage + ?Sized>(stage: &S, frame: u32) -> Result<Vec<ResolvedDraw>, Open2dError> {
    collect_frame(stage, frame).map(|(_, draws)| draws)
}

/// Hit tests one stage point at one root frame. Topmost region wins.
pub fn hit_test<S: Stage + ?Sized>(stage: &S, frame: u32, x: f32, y: f32) -> Result<Option<HitResult>, Open2dError> {
    validate_stage(stage)?;
    let root_id = stage.stage_root();
    let root_frame = normalized_root_frame(stage, frame);
    let mut ctx = EvalContext { stage, hits: Vec::new() };
    let _ = collect_component(&mut ctx, root_id, root_frame, Affine2::IDENTITY, root_id, None, &[], None, None, 0)?;
    for entry in ctx.hits.iter().rev() {
        let Some(inverse) = entry.affine.inverse() else {
            continue;
        };
        let local = inverse.apply([x, y]);
        let rect = &entry.info.rect;
        if local[0] >= rect.x && local[0] < rect.x + rect.width && local[1] >= rect.y && local[1] < rect.y + rect.height {
            return Ok(Some(entry.info.clone()));
        }
    }
    Ok(None)
}
