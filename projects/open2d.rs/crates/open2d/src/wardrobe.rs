//! Wardrobe outfit resolution, garment pieces, local chains and rigid item helpers.

use std::collections::{BTreeMap, BTreeSet};

use geometry::Affine2;
use serde::{Deserialize, Serialize};

use crate::Open2dError;
use crate::model::{ComponentDef, Element, Mask, Transform, WardrobeSlot, WardrobeItem, WardrobeSlotDef, WardrobeState};
use crate::skeleton::{AttachPointDef, EvaluatedSkeleton, WeightedVertex, validate_weight_vertices};

/// How one garment piece is placed on a skeleton.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum PieceBinding {
    /// Rigidly follows one main skeleton bone in bone-art coordinates.
    Rigid {
        /// Main skeleton bone id.
        bone: String,
    },
    /// Rigidly follows one attach point declared on the role skeleton.
    Attach {
        /// Attach point id.
        point: String,
    },
    /// Rigidly follows one extra local bone owned by the garment.
    LocalBone {
        /// Local bone id.
        bone: String,
    },
    /// Weighted vertices skinned by the main skeleton.
    Weighted {
        /// Weighted mesh vertices in rest figure coordinates.
        vertices: Vec<WeightedVertex>,
    },
}

/// Extra local bone owned by a garment item.
///
/// A local bone attaches to another local bone or to one main skeleton bone
/// and never writes back into the main skeleton.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalBoneDef {
    /// Local bone id, unique within the item.
    pub id: String,
    /// Parent local bone id or main skeleton bone id.
    pub parent: String,
    /// Rest local transform relative to the parent art space.
    #[serde(default)]
    pub rest: Transform,
    /// Pivot in bone-art coordinates.
    #[serde(default)]
    pub pivot: [f32; 2],
}

/// One drawable piece of a garment item mapped to a draw slot and a binding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GarmentPiece {
    /// Draw slot key supplied by this piece.
    pub slot: String,
    /// Vector or bitmap drawing of the piece.
    pub element: Element,
    /// Placement binding.
    pub binding: PieceBinding,
    /// Local placement applied after the binding transform.
    #[serde(default)]
    pub transform: Transform,
    /// Fallback order when the component does not declare the draw slot.
    #[serde(default)]
    pub order: Option<i32>,
    /// Optional piece-local clipping mask.
    #[serde(default)]
    pub mask: Option<Mask>,
}

/// Effective outfit of a role instance: explicit assignments merged over defaults.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResolvedOutfit {
    /// Effective item id per slot; `None` means the slot is empty.
    pub slots: BTreeMap<WardrobeSlot, Option<String>>,
}

impl ResolvedOutfit {
    /// Item occupying a slot, if any.
    pub fn item(&self, slot: WardrobeSlot) -> Option<&str> {
        self.slots.get(&slot).and_then(|value| value.as_deref())
    }
}

fn resolve_with_keys(component: &ComponentDef, state: Option<&WardrobeState>, frame: Option<u32>) -> ResolvedOutfit {
    let mut slots = BTreeMap::new();
    for def in &component.wardrobe_slots {
        let slot = def.slot;
        let effective = match state.and_then(|state| state.assignments.get(&slot)) {
            Some(assigned) => assigned.clone(),
            None => component.default_outfit.get(&slot).cloned().flatten(),
        };
        slots.insert(slot, effective);
    }
    if let (Some(state), Some(frame)) = (state, frame) {
        let mut keys: Vec<&crate::model::OutfitKey> =
            state.keys.iter().filter(|key| frame >= key.frame && frame < key.end.unwrap_or(u32::MAX)).collect();
        keys.sort_by_key(|key| key.frame);
        for key in keys {
            for (slot, assigned) in &key.assignments {
                if slots.contains_key(slot) {
                    slots.insert(*slot, assigned.clone());
                }
            }
        }
    }
    ResolvedOutfit { slots }
}

/// Resolves the effective outfit for one role component and instance state.
pub fn resolve_outfit(component: &ComponentDef, state: Option<&WardrobeState>) -> ResolvedOutfit {
    resolve_with_keys(component, state, None)
}

/// Resolves the effective outfit at one component-local frame, applying
/// discrete outfit keys as half-open steps over base assignments and defaults.
pub fn resolve_outfit_at(component: &ComponentDef, state: Option<&WardrobeState>, frame: u32) -> ResolvedOutfit {
    resolve_with_keys(component, state, Some(frame))
}

/// Finds the slot declaration for a role component.
pub fn slot_def<'a>(component: &'a ComponentDef, slot: WardrobeSlot) -> Result<&'a WardrobeSlotDef, Open2dError> {
    component
        .wardrobe_slots
        .iter()
        .find(|def| def.slot == slot)
        .ok_or_else(|| {
            Open2dError::invalid_input(format!(
                "component `{}` does not declare wardrobe slot `{}`",
                component.id,
                slot.as_str()
            ))
        })
}

/// Effective rigid slot transform for an instance, honoring per-instance overrides.
pub fn slot_transform(
    def: &WardrobeSlotDef,
    overrides: Option<&BTreeMap<WardrobeSlot, Transform>>,
) -> Transform {
    overrides
        .and_then(|map| map.get(&def.slot).copied())
        .unwrap_or(def.transform)
}

/// Rigid item placement in role-local coordinates: slot transform then pivot removal.
pub fn item_affine(slot: Transform, pivot: [f32; 2]) -> Affine2 {
    slot.to_affine().then(&Affine2::translate(-pivot[0], -pivot[1]))
}

/// Validates that an instance outfit assignment names existing items of the right slot.
pub fn validate_assignment(
    slot: WardrobeSlot,
    item: Option<&str>,
    items: &[WardrobeItem],
) -> Result<(), Open2dError> {
    let Some(item_id) = item else {
        return Ok(());
    };
    let found = items
        .iter()
        .find(|entry| entry.id == item_id)
        .ok_or_else(|| Open2dError::not_found(format!("wardrobe item `{item_id}` does not exist")))?;
    if found.slot != slot {
        return Err(Open2dError::invalid_input(format!(
            "wardrobe item `{item_id}` occupies slot `{}`, not `{}`",
            found.slot.as_str(),
            slot.as_str()
        )));
    }
    Ok(())
}

/// Validates structural invariants of a multi-piece garment item.
pub fn validate_item_pieces(item: &WardrobeItem) -> Result<(), Open2dError> {
    let has_element = item.element.is_some();
    let has_pieces = !item.pieces.is_empty();
    if !has_element && !has_pieces {
        return Err(Open2dError::invalid_scene(format!(
            "wardrobe item `{}` needs an element or at least one piece",
            item.id
        )));
    }
    if has_element && has_pieces {
        return Err(Open2dError::invalid_scene(format!(
            "wardrobe item `{}` must declare either a single element or pieces, not both",
            item.id
        )));
    }
    if let Some(element) = &item.element
        && matches!(element, Element::Instance { .. })
    {
        return Err(Open2dError::invalid_scene(format!(
            "wardrobe item `{}` must be a vector or bitmap element",
            item.id
        )));
    }
    if !item.pivot[0].is_finite() || !item.pivot[1].is_finite() {
        return Err(Open2dError::invalid_scene(format!(
            "wardrobe item `{}` pivot must be finite",
            item.id
        )));
    }
    let mut local_ids = BTreeSet::new();
    for bone in &item.local_bones {
        if bone.id.is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` has a local bone with an empty id",
                item.id
            )));
        }
        if !local_ids.insert(bone.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` has duplicate local bone id `{}`",
                item.id, bone.id
            )));
        }
        let rest = bone.rest;
        if !rest.x.is_finite() || !rest.y.is_finite() || !rest.rotation.is_finite() || !rest.scale.is_finite() {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` local bone `{}` rest transform must be finite",
                item.id, bone.id
            )));
        }
        if rest.scale.abs() < 1e-6 {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` local bone `{}` rest matrix is not invertible",
                item.id, bone.id
            )));
        }
        if !bone.pivot[0].is_finite() || !bone.pivot[1].is_finite() {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` local bone `{}` pivot must be finite",
                item.id, bone.id
            )));
        }
    }
    for bone in &item.local_bones {
        let mut trail: Vec<&str> = vec![bone.id.as_str()];
        let mut cursor = bone.parent.as_str();
        while local_ids.contains(cursor) {
            if let Some(position) = trail.iter().position(|entry| *entry == cursor) {
                trail.push(cursor);
                return Err(Open2dError::invalid_scene(format!(
                    "wardrobe item `{}` local bone cycle: {}",
                    item.id,
                    trail[position..].join(" -> ")
                )));
            }
            trail.push(cursor);
            let Some(parent_def) = item.local_bones.iter().find(|entry| entry.id == cursor) else {
                break;
            };
            cursor = parent_def.parent.as_str();
        }
    }
    let mut point_ids = BTreeSet::new();
    for point in &item.attach_points {
        if point.id.is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` has an attach point with an empty id",
                item.id
            )));
        }
        if !point_ids.insert(point.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` has duplicate attach point id `{}`",
                item.id, point.id
            )));
        }
        if !point.local[0].is_finite() || !point.local[1].is_finite() {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` attach point `{}` local must be finite",
                item.id, point.id
            )));
        }
    }
    let mut slots = BTreeSet::new();
    for piece in &item.pieces {
        if piece.slot.is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` has a piece with an empty slot",
                item.id
            )));
        }
        if !slots.insert(piece.slot.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` maps slot `{}` more than once",
                item.id, piece.slot
            )));
        }
        if matches!(piece.element, Element::Instance { .. }) {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` piece `{}` must be a vector or bitmap element",
                item.id, piece.slot
            )));
        }
        if piece.element.id().is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` piece `{}` has an empty element id",
                item.id, piece.slot
            )));
        }
        let transform = piece.transform;
        if !transform.x.is_finite() || !transform.y.is_finite() || !transform.rotation.is_finite() || !transform.scale.is_finite() {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` piece `{}` transform must be finite",
                item.id, piece.slot
            )));
        }
        match &piece.binding {
            PieceBinding::Rigid { bone } | PieceBinding::LocalBone { bone } => {
                if bone.is_empty() {
                    return Err(Open2dError::invalid_scene(format!(
                        "wardrobe item `{}` piece `{}` needs a bone id",
                        item.id, piece.slot
                    )));
                }
                if matches!(piece.binding, PieceBinding::LocalBone { .. }) && !local_ids.contains(bone.as_str()) {
                    return Err(Open2dError::invalid_scene(format!(
                        "wardrobe item `{}` piece `{}` references unknown local bone `{bone}`",
                        item.id, piece.slot
                    )));
                }
            }
            PieceBinding::Attach { point } => {
                if point.is_empty() {
                    return Err(Open2dError::invalid_scene(format!(
                        "wardrobe item `{}` piece `{}` needs an attach point id",
                        item.id, piece.slot
                    )));
                }
            }
            PieceBinding::Weighted { vertices } => {
                if vertices.is_empty() {
                    return Err(Open2dError::invalid_scene(format!(
                        "wardrobe item `{}` piece `{}` needs weighted vertices",
                        item.id, piece.slot
                    )));
                }
                validate_weight_vertices(vertices, &format!("wardrobe item `{}` piece `{}`", item.id, piece.slot))?;
            }
        }
    }
    Ok(())
}

/// World transforms of extra local bones owned by one equipped item.
pub struct LocalBoneWorld {
    /// Local bone origin affine in component-local coordinates.
    pub world: Affine2,
    /// Local bone art affine (pivot removed).
    pub art: Affine2,
}

/// Evaluates an item's local bone chain against a main skeleton evaluation.
///
/// The chain follows main bones read-only and is returned as a separate map so
/// equipping an item can never write into the main skeleton.
pub fn evaluate_local_bones(
    item: &WardrobeItem,
    skeleton: &EvaluatedSkeleton,
    component_id: &str,
) -> Result<BTreeMap<String, LocalBoneWorld>, Open2dError> {
    let mut result: BTreeMap<String, LocalBoneWorld> = BTreeMap::new();
    if item.local_bones.is_empty() {
        return Ok(result);
    }
    let local_ids: BTreeSet<&str> = item.local_bones.iter().map(|bone| bone.id.as_str()).collect();
    let main_ids: BTreeSet<&str> = skeleton.bones.iter().map(|bone| bone.id.as_str()).collect();
    let defs: BTreeMap<&str, &LocalBoneDef> = item.local_bones.iter().map(|bone| (bone.id.as_str(), bone)).collect();
    fn visit(
        id: &str,
        item: &WardrobeItem,
        component_id: &str,
        skeleton: &EvaluatedSkeleton,
        local_ids: &BTreeSet<&str>,
        main_ids: &BTreeSet<&str>,
        defs: &BTreeMap<&str, &LocalBoneDef>,
        result: &mut BTreeMap<String, LocalBoneWorld>,
        trail: &mut Vec<String>,
    ) -> Result<(), Open2dError> {
        if result.contains_key(id) {
            return Ok(());
        }
        if trail.iter().any(|entry| entry == id) {
            trail.push(id.to_owned());
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` local bone cycle: {}",
                item.id,
                trail.join(" -> ")
            )));
        }
        let def = defs[id];
        trail.push(id.to_owned());
        let parent_art = if local_ids.contains(def.parent.as_str()) {
            visit(&def.parent, item, component_id, skeleton, local_ids, main_ids, defs, result, trail)?;
            result[&def.parent].art
        }
        else if main_ids.contains(def.parent.as_str()) {
            skeleton
                .bone_art(&def.parent)
                .ok_or_else(|| Open2dError::invalid_scene(format!("main bone `{}` missing", def.parent)))?
        }
        else {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` local bone `{}` references unknown parent `{}` in component `{component_id}`",
                item.id, def.id, def.parent
            )));
        };
        trail.pop();
        let world = parent_art.then(&def.rest.to_affine());
        let art = world.then(&Affine2::translate(-def.pivot[0], -def.pivot[1]));
        result.insert(id.to_owned(), LocalBoneWorld { world, art });
        Ok(())
    }
    for bone in &item.local_bones {
        let mut trail = Vec::new();
        visit(bone.id.as_str(), item, component_id, skeleton, &local_ids, &main_ids, &defs, &mut result, &mut trail)?;
    }
    Ok(result)
}

/// Finds an attach point declared by a garment item.
pub fn item_attach_point<'a>(item: &'a WardrobeItem, point: &str) -> Option<&'a AttachPointDef> {
    item.attach_points.iter().find(|entry| entry.id == point)
}

/// Validates a wardrobe item's local bone parents against a role skeleton.
pub fn validate_item_against_skeleton(item: &WardrobeItem, skeleton: &crate::skeleton::SkeletonDef) -> Result<(), Open2dError> {
    let local_ids: BTreeSet<&str> = item.local_bones.iter().map(|bone| bone.id.as_str()).collect();
    let main_ids: BTreeSet<&str> = skeleton.bones.iter().map(|bone| bone.id.as_str()).collect();
    let point_ids: BTreeSet<&str> = skeleton.attach_points.iter().map(|point| point.id.as_str()).collect();
    for bone in &item.local_bones {
        if !local_ids.contains(bone.parent.as_str()) && !main_ids.contains(bone.parent.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` local bone `{}` references unknown parent `{}`",
                item.id, bone.id, bone.parent
            )));
        }
    }
    for point in &item.attach_points {
        if !local_ids.contains(point.bone.as_str()) && !main_ids.contains(point.bone.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` attach point `{}` references unknown bone `{}`",
                item.id, point.id, point.bone
            )));
        }
    }
    for piece in &item.pieces {
        match &piece.binding {
            PieceBinding::Rigid { bone } => {
                if !main_ids.contains(bone.as_str()) {
                    return Err(Open2dError::invalid_scene(format!(
                        "wardrobe item `{}` piece `{}` references unknown main bone `{bone}`",
                        item.id, piece.slot
                    )));
                }
            }
            PieceBinding::Attach { point } => {
                if !point_ids.contains(point.as_str())
                    && !item.attach_points.iter().any(|entry| &entry.id == point)
                {
                    return Err(Open2dError::invalid_scene(format!(
                        "wardrobe item `{}` piece `{}` references unknown attach point `{point}`",
                        item.id, piece.slot
                    )));
                }
            }
            PieceBinding::LocalBone { .. } => {}
            PieceBinding::Weighted { vertices } => {
                validate_weight_vertices(vertices, &format!("wardrobe item `{}` piece `{}`", item.id, piece.slot))?;
                for vertex in vertices {
                    for weight in &vertex.weights {
                        if !main_ids.contains(weight.bone.as_str()) {
                            return Err(Open2dError::invalid_scene(format!(
                                "wardrobe item `{}` piece `{}` vertex `{}` references unknown main bone `{}`",
                                item.id, piece.slot, vertex.id, weight.bone
                            )));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
