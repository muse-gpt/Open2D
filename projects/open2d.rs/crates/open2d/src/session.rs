//! Editor session state: playhead, selection and cancelable wardrobe transactions.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Open2dError;
use crate::eval::{FrameTable, evaluate};
use crate::fixes::{FixReport, hand_fix_report};
use crate::model::{ComponentDef, Element, OutfitKey, Project, WardrobeSlot, WardrobeState, validate_stage};
use crate::wardrobe::{resolve_outfit, resolve_outfit_at, slot_def, validate_assignment};

/// Explicit and effective outfit of one role instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutfitView {
    /// Instance path the outfit belongs to.
    pub instance: String,
    /// Explicit per-slot assignments; missing keys inherit defaults, `null` unequips.
    pub assignments: BTreeMap<WardrobeSlot, Option<String>>,
    /// Effective item id per declared slot.
    pub effective: BTreeMap<WardrobeSlot, Option<String>>,
    /// Discrete outfit switch keys in the instance state.
    #[serde(default)]
    pub keys: Vec<OutfitKey>,
}

/// Draft outfit transaction checked against a project revision on commit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WardrobeTransaction {
    /// Instance path being dressed.
    pub instance: String,
    /// Project revision the transaction started from.
    pub base_revision: u32,
    /// Outfit state before the transaction, if the instance had one.
    pub previous: Option<WardrobeState>,
    /// Draft outfit state built by equip and unequip operations.
    pub draft: WardrobeState,
}

/// One effective slot replacement introduced by a wardrobe preview over a frame span.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WardrobePreviewChange {
    /// Wardrobe slot whose effective item changes.
    pub slot: WardrobeSlot,
    /// Effective item before the draft.
    pub before: Option<String>,
    /// Effective item after the draft.
    pub after: Option<String>,
    /// Half-open frame span where this replacement applies.
    pub frames: [u32; 2],
}

/// One evaluation problem found while previewing a wardrobe draft.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WardrobePreviewIssue {
    /// Stable error code such as `missing_piece`.
    pub code: String,
    /// Human-readable error message.
    pub message: String,
    /// Contiguous affected frame ranges.
    pub ranges: Vec<[u32; 2]>,
}

/// Structured preview of a pending wardrobe transaction before it is committed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WardrobePreview {
    /// Instance being dressed.
    pub instance: String,
    /// Effective slot replacements with their frame spans.
    pub replacements: Vec<WardrobePreviewChange>,
    /// Half-open frame ranges whose effective outfit differs from the previous state.
    pub affected_frames: Vec<[u32; 2]>,
    /// Hand-fix reports evaluated against the draft outfit.
    pub fix_reports: Vec<FixReport>,
    /// Evaluation issues discovered while checking the draft over the component duration.
    pub issues: Vec<WardrobePreviewIssue>,
}

fn merge_frame_ranges(frames: &[u32]) -> Vec<[u32; 2]> {
    let mut ranges: Vec<[u32; 2]> = Vec::new();
    for &frame in frames {
        match ranges.last_mut() {
            Some([_, end]) if *end == frame => *end = frame + 1,
            _ => ranges.push([frame, frame + 1]),
        }
    }
    ranges
}

struct InstanceLocation {
    parent_component: String,
    element_id: String,
    component: String,
}

fn resolve_instance(project: &Project, path: &str) -> Result<InstanceLocation, Open2dError> {
    let segments: Vec<&str> = path.split('/').filter(|segment| !segment.is_empty()).collect();
    if segments.len() < 2 || segments[0] != project.root {
        return Err(Open2dError::not_found(format!(
            "instance path `{path}` must start with `{}/` and name an instance",
            project.root
        )));
    }
    let mut current = project.root.clone();
    for (index, segment) in segments.iter().enumerate().skip(1) {
        let component = project
            .component(&current)
            .ok_or_else(|| Open2dError::not_found(format!("component `{current}` does not exist")))?;
        let element = component
            .elements
            .iter()
            .find(|element| element.id() == *segment)
            .ok_or_else(|| Open2dError::not_found(format!("instance `{segment}` does not exist in `{current}`")))?;
        let Element::Instance { component: next, .. } = element else {
            return Err(Open2dError::invalid_input(format!(
                "element `{segment}` in `{current}` is not an instance"
            )));
        };
        if index + 1 == segments.len() {
            return Ok(InstanceLocation {
                parent_component: current,
                element_id: (*segment).to_owned(),
                component: next.clone(),
            });
        }
        current = next.clone();
    }
    Err(Open2dError::not_found(format!("instance path `{path}` does not name an instance")))
}

fn instance_wardrobe_mut<'a>(project: &'a mut Project, path: &str) -> Result<&'a mut Option<WardrobeState>, Open2dError> {
    let location = resolve_instance(project, path)?;
    let component = project
        .components
        .iter_mut()
        .find(|component| component.id == location.parent_component)
        .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.parent_component)))?;
    let element = component
        .elements
        .iter_mut()
        .find(|element| element.id() == location.element_id)
        .ok_or_else(|| Open2dError::not_found(format!("instance `{}` does not exist", location.element_id)))?;
    match element {
        Element::Instance { wardrobe, .. } => Ok(wardrobe),
        _ => Err(Open2dError::invalid_input(format!("element `{}` is not an instance", location.element_id))),
    }
}

fn instance_state(project: &Project, path: &str) -> Result<(InstanceLocation, Option<WardrobeState>), Open2dError> {
    let location = resolve_instance(project, path)?;
    let parent = project
        .component(&location.parent_component)
        .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.parent_component)))?;
    let element = parent
        .elements
        .iter()
        .find(|element| element.id() == location.element_id)
        .ok_or_else(|| Open2dError::not_found(format!("instance `{}` does not exist", location.element_id)))?;
    let Element::Instance { wardrobe, .. } = element else {
        return Err(Open2dError::invalid_input(format!("element `{}` is not an instance", location.element_id)));
    };
    Ok((location, wardrobe.clone()))
}

fn outfit_view(
    project: &Project,
    instance: &str,
    component_id: &str,
    state: Option<&WardrobeState>,
) -> Result<OutfitView, Open2dError> {
    let component = project
        .component(component_id)
        .ok_or_else(|| Open2dError::not_found(format!("component `{component_id}` does not exist")))?;
    let effective = resolve_outfit(component, state).slots;
    let assignments = state.map(|state| state.assignments.clone()).unwrap_or_default();
    let keys = state.map(|state| state.keys.clone()).unwrap_or_default();
    Ok(OutfitView { instance: instance.to_owned(), assignments, effective, keys })
}

/// Reads the current outfit of one role instance.
pub fn instance_outfit(project: &Project, instance: &str) -> Result<OutfitView, Open2dError> {
    let (location, state) = instance_state(project, instance)?;
    outfit_view(project, instance, &location.component, state.as_ref())
}

/// Editable session over one project with playhead, selection and pending wardrobe work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// Project being edited.
    pub project: Project,
    /// Playhead position in root frames.
    #[serde(default)]
    pub playhead: f64,
    /// Selected instance or object path.
    #[serde(default)]
    pub selection: Option<String>,
    /// Pending wardrobe transaction, if any.
    #[serde(default)]
    pub pending: Option<WardrobeTransaction>,
    /// Undo snapshots; one committed wardrobe transaction is one entry.
    #[serde(default)]
    pub undo: Vec<Project>,
    /// Redo snapshots cleared by the next edit.
    #[serde(default)]
    pub redo: Vec<Project>,
}

impl Session {
    /// Creates a session around a project.
    pub fn create(project: Project, playhead: f64, selection: Option<String>) -> Result<Self, Open2dError> {
        validate_stage(&project)?;
        if !playhead.is_finite() || playhead < 0.0 {
            return Err(Open2dError::invalid_input("session playhead must be a finite non-negative frame"));
        }
        Ok(Self { project, playhead, selection, pending: None, undo: Vec::new(), redo: Vec::new() })
    }

    fn pending_role(&self) -> Result<(InstanceLocation, ComponentDef), Open2dError> {
        let txn = self
            .pending
            .as_ref()
            .ok_or_else(|| Open2dError::invalid_input("no wardrobe transaction is pending"))?;
        let location = resolve_instance(&self.project, &txn.instance)?;
        let role = self
            .project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?
            .clone();
        Ok((location, role))
    }

    fn validate_key_frame(role: &ComponentDef, frame: u32, end: Option<u32>) -> Result<(), Open2dError> {
        if frame >= role.duration_frames {
            return Err(Open2dError::invalid_input(format!(
                "outfit key frame {frame} is outside component `{}` duration {}",
                role.id, role.duration_frames
            )));
        }
        if let Some(end) = end
            && (end <= frame || end > role.duration_frames)
        {
            return Err(Open2dError::invalid_input(format!(
                "outfit key range [{frame}, {end}) must stay inside component `{}` duration {}",
                role.id, role.duration_frames
            )));
        }
        Ok(())
    }

    /// Moves the playhead without emitting external events.
    pub fn seek(&mut self, frame: f64) -> Result<(), Open2dError> {
        if !frame.is_finite() || frame < 0.0 {
            return Err(Open2dError::invalid_input("session playhead must be a finite non-negative frame"));
        }
        self.playhead = frame;
        Ok(())
    }

    /// Sets or clears the selection.
    pub fn select(&mut self, selection: Option<String>) {
        self.selection = selection;
    }

    /// Replaces the session project (for host merges or reopen) while keeping pending state.
    pub fn set_project(&mut self, project: Project) -> Result<(), Open2dError> {
        validate_stage(&project)?;
        self.project = project;
        Ok(())
    }

    /// Evaluates the frame table at the current playhead.
    pub fn frame_table(&self) -> Result<FrameTable, Open2dError> {
        evaluate(&self.project, self.playhead.max(0.0).floor() as u32)
    }

    /// Current outfit of one role instance.
    pub fn outfit(&self, instance: &str) -> Result<OutfitView, Open2dError> {
        instance_outfit(&self.project, instance)
    }

    /// Starts a wardrobe transaction for one role instance.
    pub fn begin_wardrobe(&mut self, instance: &str) -> Result<OutfitView, Open2dError> {
        if self.pending.is_some() {
            return Err(Open2dError::invalid_input("a wardrobe transaction is already pending"));
        }
        let (location, previous) = instance_state(&self.project, instance)?;
        let role = self
            .project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?;
        if role.wardrobe_slots.is_empty() {
            return Err(Open2dError::invalid_input(format!(
                "component `{}` declares no wardrobe slots",
                role.id
            )));
        }
        let draft = previous.clone().unwrap_or_default();
        let view = outfit_view(&self.project, instance, &location.component, Some(&draft))?;
        self.pending = Some(WardrobeTransaction {
            instance: instance.to_owned(),
            base_revision: self.project.revision,
            previous,
            draft,
        });
        Ok(view)
    }

    /// Equips one item on the pending transaction draft.
    pub fn equip(&mut self, slot: WardrobeSlot, item: &str) -> Result<OutfitView, Open2dError> {
        let txn = self
            .pending
            .as_ref()
            .ok_or_else(|| Open2dError::invalid_input("no wardrobe transaction is pending"))?;
        let location = resolve_instance(&self.project, &txn.instance)?;
        let role = self
            .project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?;
        slot_def(role, slot)?;
        validate_assignment(slot, Some(item), &self.project.wardrobe.items)?;
        let txn = self.pending.as_mut().expect("pending transaction exists");
        txn.draft.equip(slot, item);
        outfit_view(&self.project, &txn.instance, &location.component, Some(&txn.draft))
    }

    /// Explicitly unequips one slot on the pending transaction draft.
    pub fn unequip(&mut self, slot: WardrobeSlot) -> Result<OutfitView, Open2dError> {
        let txn = self
            .pending
            .as_ref()
            .ok_or_else(|| Open2dError::invalid_input("no wardrobe transaction is pending"))?;
        let location = resolve_instance(&self.project, &txn.instance)?;
        let role = self
            .project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?;
        slot_def(role, slot)?;
        let txn = self.pending.as_mut().expect("pending transaction exists");
        txn.draft.unequip(slot);
        outfit_view(&self.project, &txn.instance, &location.component, Some(&txn.draft))
    }

    /// Sets one slot at a discrete start frame on the pending draft.
    pub fn equip_at(
        &mut self,
        frame: u32,
        end: Option<u32>,
        slot: WardrobeSlot,
        item: &str,
    ) -> Result<OutfitView, Open2dError> {
        let (location, role) = self.pending_role()?;
        slot_def(&role, slot)?;
        validate_assignment(slot, Some(item), &self.project.wardrobe.items)?;
        Self::validate_key_frame(&role, frame, end)?;
        let txn = self.pending.as_mut().expect("pending transaction exists");
        txn.draft.equip_at(frame, end, slot, Some(item.to_owned()));
        outfit_view(&self.project, &txn.instance, &location.component, Some(&txn.draft))
    }

    /// Explicitly unequips one slot from a discrete start frame on the pending draft.
    pub fn unequip_at(
        &mut self,
        frame: u32,
        end: Option<u32>,
        slot: WardrobeSlot,
    ) -> Result<OutfitView, Open2dError> {
        let (location, role) = self.pending_role()?;
        slot_def(&role, slot)?;
        Self::validate_key_frame(&role, frame, end)?;
        let txn = self.pending.as_mut().expect("pending transaction exists");
        txn.draft.equip_at(frame, end, slot, None);
        outfit_view(&self.project, &txn.instance, &location.component, Some(&txn.draft))
    }

    /// Builds a structured preview of the pending wardrobe transaction.
    ///
    /// Returns effective slot replacements with frame spans, all affected
    /// frame ranges, per-fix validity reports against the draft outfit, and
    /// evaluation issues such as missing pieces. It never mutates the project,
    /// playhead, selection or history.
    pub fn preview_wardrobe(&self) -> Result<WardrobePreview, Open2dError> {
        let txn = self
            .pending
            .as_ref()
            .ok_or_else(|| Open2dError::invalid_input("no wardrobe transaction is pending"))?;
        let location = resolve_instance(&self.project, &txn.instance)?;
        let role = self
            .project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?;
        let previous = txn.previous.as_ref();
        let draft = &txn.draft;
        let frames = role.duration_frames;
        let mut replacements = Vec::new();
        let mut affected = Vec::new();
        for slot_def in &role.wardrobe_slots {
            let slot = slot_def.slot;
            let mut run: Option<(u32, Option<String>, Option<String>)> = None;
            for frame in 0..frames {
                let before = resolve_outfit_at(role, previous, frame).slots.get(&slot).cloned().flatten();
                let after = resolve_outfit_at(role, Some(draft), frame).slots.get(&slot).cloned().flatten();
                if before != after {
                    affected.push(frame);
                }
                if let Some((start, expected_before, expected_after)) = run.clone() {
                    if before == expected_before && after == expected_after {
                        continue;
                    }
                    replacements.push(WardrobePreviewChange {
                        slot,
                        before: expected_before,
                        after: expected_after,
                        frames: [start, frame],
                    });
                    run = None;
                }
                if before != after {
                    run = Some((frame, before, after));
                }
            }
            if let Some((start, before, after)) = run {
                replacements.push(WardrobePreviewChange { slot, before, after, frames: [start, frames] });
            }
        }
        affected.sort_unstable();
        affected.dedup();
        let fix_reports = role
            .hand_fixes
            .iter()
            .map(|fix| hand_fix_report(role, Some(draft), &txn.instance, fix))
            .filter(|report| report.pending || !report.invalid_ranges.is_empty())
            .collect();
        let mut draft_project = self.project.clone();
        {
            let wardrobe = instance_wardrobe_mut(&mut draft_project, &txn.instance)?;
            *wardrobe = Some(txn.draft.clone());
        }
        validate_stage(&draft_project)?;
        let mut issue_frames: BTreeMap<(String, String), Vec<u32>> = BTreeMap::new();
        for frame in 0..frames {
            if let Err(error) = evaluate(&draft_project, frame) {
                issue_frames
                    .entry((error.code().to_owned(), error.message().to_owned()))
                    .or_default()
                    .push(frame);
            }
        }
        let issues = issue_frames
            .into_iter()
            .map(|((code, message), frames)| WardrobePreviewIssue {
                code,
                message,
                ranges: merge_frame_ranges(&frames),
            })
            .collect();
        Ok(WardrobePreview {
            instance: txn.instance.clone(),
            replacements,
            affected_frames: merge_frame_ranges(&affected),
            fix_reports,
            issues,
        })
    }

    /// Reports valid and invalid frame ranges of one hand-fix stroke on an instance.
    pub fn hand_fix_report(&self, instance: &str, fix_id: &str) -> Result<FixReport, Open2dError> {
        let (location, state) = instance_state(&self.project, instance)?;
        let role = self
            .project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?;
        let fix = role
            .hand_fixes
            .iter()
            .find(|fix| fix.id == fix_id)
            .ok_or_else(|| Open2dError::not_found(format!("hand fix `{fix_id}` does not exist in `{}`", role.id)))?;
        Ok(hand_fix_report(role, state.as_ref(), instance, fix))
    }

    /// Whether an undo snapshot is available.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether a redo snapshot is available.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Restores the project before the last committed transaction.
    pub fn undo(&mut self) -> Result<(), Open2dError> {
        let previous = self
            .undo
            .pop()
            .ok_or_else(|| Open2dError::invalid_input("nothing to undo"))?;
        self.redo.push(self.project.clone());
        self.project = previous;
        self.pending = None;
        Ok(())
    }

    /// Re-applies the last undone transaction.
    pub fn redo(&mut self) -> Result<(), Open2dError> {
        let next = self
            .redo
            .pop()
            .ok_or_else(|| Open2dError::invalid_input("nothing to redo"))?;
        self.undo.push(self.project.clone());
        self.project = next;
        self.pending = None;
        Ok(())
    }

    /// Cancels the pending transaction: the previous outfit is restored and
    /// playhead and selection stay untouched.
    pub fn cancel_wardrobe(&mut self) -> Result<OutfitView, Open2dError> {
        let txn = self
            .pending
            .take()
            .ok_or_else(|| Open2dError::invalid_input("no wardrobe transaction is pending"))?;
        instance_outfit(&self.project, &txn.instance)
    }

    /// Commits the pending transaction.
    ///
    /// A stale base revision rolls the transaction back (pending is cleared)
    /// without touching the project, playhead or selection.
    pub fn commit_wardrobe(&mut self) -> Result<OutfitView, Open2dError> {
        let txn = self
            .pending
            .clone()
            .ok_or_else(|| Open2dError::invalid_input("no wardrobe transaction is pending"))?;
        if self.project.revision != txn.base_revision {
            self.pending = None;
            return Err(Open2dError::stale(format!(
                "project revision {} does not match wardrobe base {}; transaction rolled back",
                self.project.revision, txn.base_revision
            )));
        }
        let mut draft_project = self.project.clone();
        {
            let wardrobe = instance_wardrobe_mut(&mut draft_project, &txn.instance)?;
            *wardrobe = Some(txn.draft.clone());
        }
        draft_project.revision = draft_project
            .revision
            .checked_add(1)
            .ok_or_else(|| Open2dError::internal("project revision overflow"))?;
        validate_stage(&draft_project)?;
        self.undo.push(self.project.clone());
        self.redo.clear();
        self.project = draft_project;
        self.pending = None;
        instance_outfit(&self.project, &txn.instance)
    }
}
