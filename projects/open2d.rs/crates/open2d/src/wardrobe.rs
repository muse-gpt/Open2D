//! Wardrobe outfit resolution and rigid item placement helpers.

use std::collections::BTreeMap;

use geometry::Affine2;

use crate::Open2dError;
use crate::model::{ComponentDef, Transform, WardrobeSlot, WardrobeSlotDef, WardrobeState};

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

/// Resolves the effective outfit for one role component and instance state.
pub fn resolve_outfit(component: &ComponentDef, state: Option<&WardrobeState>) -> ResolvedOutfit {
    let mut slots = BTreeMap::new();
    for def in &component.wardrobe_slots {
        let slot = def.slot;
        let effective = match state.and_then(|state| state.assignments.get(&slot)) {
            Some(assigned) => assigned.clone(),
            None => component.default_outfit.get(&slot).cloned().flatten(),
        };
        slots.insert(slot, effective);
    }
    ResolvedOutfit { slots }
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
    items: &[crate::model::WardrobeItem],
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
