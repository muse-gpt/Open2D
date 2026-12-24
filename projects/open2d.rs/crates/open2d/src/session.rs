//! Editor session state: playhead, selection, cancelable wardrobe transactions,
//! and committed/draft read scopes for the current frame.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::Open2dError;
use crate::eval::{EvalOverrides, FrameTable, evaluate, hit_test};
use crate::fixes::{FixReport, hand_fix_report};
use crate::model::{
    ComponentDef, Element, OutfitKey, Project, WardrobeSlot, WardrobeSlotDef, WardrobeState, validate_stage,
};
use crate::patch::{
    AudioTrack, ExposurePatch, PatchChange, PatchExplain, PatchMarker, PatchPlan, PatchScope,
    frame_sample_position,
};
use crate::render::render_png_with;
use crate::wardrobe::{resolve_outfit, resolve_outfit_at, slot_def, validate_assignment};

/// Explicit and effective outfit of one role instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutfitView {
    /// Instance path the outfit belongs to.
    pub instance: String,
    /// Explicit per-slot assignments; missing keys inherit defaults, `null` unequips.
    pub assignments: BTreeMap<WardrobeSlot, Option<String>>,
    /// Effective item id per declared slot, resolved without discrete keys.
    ///
    /// This field keeps the original semantic: base explicit assignments over
    /// component defaults. Frame-aware key resolution lives in
    /// [`FrameOutfitView`]; old consumers must not read this field as the value
    /// worn at the playhead frame.
    pub effective: BTreeMap<WardrobeSlot, Option<String>>,
    /// Discrete outfit switch keys in the instance state.
    #[serde(default)]
    pub keys: Vec<OutfitKey>,
}

/// Where a per-slot frame-effective value came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutfitSlotSource {
    /// `default`: component default; `assignment`: explicit instance assignment;
    /// `key`: a discrete outfit switch key.
    pub kind: String,
    /// Key frame producing this value, when `kind` is `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<u32>,
    /// First frame after the producing key's interval, when `kind` is `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u32>,
    /// Half-open local frame interval the source applies to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[u32; 2]>,
}

/// Outfit view split between the base assignment and the value parsed at one
/// local frame, with the producing source and interval for every slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameOutfitView {
    /// Instance path the outfit belongs to.
    pub instance: String,
    /// Root frame the view was parsed at.
    pub root_frame: u32,
    /// Local frame after parent/child fps and offset mapping.
    pub local_frame: u32,
    /// Accumulated time offset across the instance chain, in local frames.
    pub offset: i32,
    /// Base outfit: explicit assignments over defaults, discrete keys ignored.
    pub base: BTreeMap<WardrobeSlot, Option<String>>,
    /// Outfit resolved at [`Self::local_frame`] (keys applied).
    pub frame_effective: BTreeMap<WardrobeSlot, Option<String>>,
    /// Per-slot source of the frame-effective value.
    pub sources: BTreeMap<WardrobeSlot, OutfitSlotSource>,
    /// Discrete outfit switch keys in the instance state.
    #[serde(default)]
    pub keys: Vec<OutfitKey>,
}

/// Read scope for session reads.
///
/// `committed` reads the stored project exactly as saved; `draft` reads the
/// pending transaction evaluated on top of the committed project. Draft
/// reads are read-only: a draft frame, picture or hit result must never be
/// mistaken for a committed frame, and the pending transaction never enters
/// save, runtime package or publish output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReadScope {
    /// Stored committed project (default for every legacy read path).
    Committed,
    /// Pending transaction evaluated on top of the committed project.
    ///
    /// This minimal closed loop is the B0 boundary. B1 will replace it with
    /// resident Rust editing, handles and generation counters; callers must
    /// keep using this scope enum rather than assuming the pending state is
    /// reachable any other way.
    Draft,
}

impl ReadScope {
    /// Parses a request scope, defaulting to committed for legacy callers.
    pub fn from_option(value: Option<&str>) -> Result<Self, Open2dError> {
        match value {
            None | Some("committed") => Ok(Self::Committed),
            Some("draft") => Ok(Self::Draft),
            Some(other) => Err(Open2dError::invalid_input(format!(
                "unknown read scope `{other}`; expected `committed` or `draft`"
            ))),
        }
    }
}

/// Authoritative read ticket issued against one resident session generation.
///
/// Committed and draft reads carry independent tickets. A ticket binds the
/// resident handle, the session generation it was issued on, the read scope,
/// the project revision and the root frame. A stale handle, old generation,
/// mismatched scope or a ticket issued for another session is rejected with
/// no side effect; an old asynchronous result can never overwrite a newer
/// resident state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservationTicket {
    /// Resident session handle.
    pub handle: u64,
    /// Session generation the ticket was issued on; committed state changes
    /// bump the generation and invalidate outstanding tickets.
    pub generation: u64,
    /// Read scope this ticket authorizes.
    pub scope: ReadScope,
    /// Project revision captured when the ticket was issued.
    pub revision: u32,
    /// Root frame the ticket reads.
    pub frame: u32,
    /// Playhead captured when the ticket was issued.
    pub playhead: f64,
}

/// Read-back explanation of one selected instance: source, time mapping,
/// effective outfit and the bounded hand-fix contributions it still depends on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplainSource {
    /// Instance path the explanation describes.
    pub instance: String,
    /// Component definition referenced by the instance.
    pub component: String,
    /// Root frame the view was parsed at.
    pub root_frame: u32,
    /// Local frame after parent/child fps and offset mapping.
    pub local_frame: u32,
    /// Accumulated time offset across the instance chain, in local frames.
    pub offset: i32,
    /// Base outfit: explicit assignments over defaults, keys ignored.
    pub base: BTreeMap<WardrobeSlot, Option<String>>,
    /// Outfit resolved at [`Self::local_frame`] (keys applied).
    pub frame_effective: BTreeMap<WardrobeSlot, Option<String>>,
    /// Per-slot source of the frame-effective value.
    pub sources: BTreeMap<WardrobeSlot, OutfitSlotSource>,
    /// Hand-fix reports evaluated on the committed project; each keeps its
    /// original authored item dependency and bounded valid/invalid ranges.
    pub fixes: Vec<FixReport>,
}

/// One slot whose effective value changes between the committed project and
/// the pending draft, over the given half-open frame span.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSlotChange {
    /// Wardrobe slot whose effective item changes.
    pub slot: WardrobeSlot,
    /// Effective item before the draft.
    pub before: Option<String>,
    /// Effective item after the draft.
    pub after: Option<String>,
    /// Half-open frame span where this replacement applies.
    pub frames: [u32; 2],
}

/// Structured impact report for a pending batch, split into separately
/// evaluable readings. Reference set, recompute set, actual value changes and
/// final visible changes are reported independently; a reference count is
/// never presented as a changed-image count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanReport {
    /// Instance the pending batch dresses.
    pub instance: String,
    /// Instances, layers and elements the plan reads (reference set only).
    pub references: Vec<String>,
    /// Frames that must be recomputed before any visible change can be shown.
    pub recompute_frames: Vec<[u32; 2]>,
    /// Actual slot value changes (before/after), distinct from the reference set.
    pub changed_values: Vec<PlanSlotChange>,
    /// Frames whose final visible layer contribution differs from committed.
    pub visible_changes: Vec<[u32; 2]>,
    /// Conflicts or missing pieces that block the batch.
    pub blocked: Vec<WardrobePreviewIssue>,
}

/// One selectable element's wardrobe summary entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionSlotEntry {
    /// Wardrobe slot wire name.
    pub slot: String,
    /// Slot order inside the role.
    pub order: i32,
    /// Current base item id for the slot, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// One selectable element path with its role and wardrobe summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionEntry {
    /// Stable full path, e.g. `stage/hero`.
    pub path: String,
    /// Component the element lives in.
    pub parent_component: String,
    /// Element id.
    pub element_id: String,
    /// Referenced component for instance elements, absent for stage cels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    /// Whether the referenced component declares wardrobe slots.
    pub is_role: bool,
    /// Declared wardrobe slots and current base pieces.
    pub slots: Vec<SelectionSlotEntry>,
}

/// Resolved selection target with enough identity to validate wardrobe opens.
#[derive(Debug, Clone, PartialEq)]
struct ResolvedSelection {
    path: String,
    parent_component: String,
    element_id: String,
    component: Option<String>,
    is_role: bool,
    role_slots: Vec<WardrobeSlotDef>,
}

/// Draft outfit transaction checked against a project revision on commit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WardrobeTransaction {
    /// Monotonic token issued when the transaction began. Commit and cancel
    /// reject a stale token instead of touching newer session state.
    #[serde(default)]
    pub token: u64,
    /// Instance path being dressed.
    pub instance: String,
    /// Project revision the transaction started from.
    pub base_revision: u32,
    /// Outfit state before the transaction, if the instance had one.
    pub previous: Option<WardrobeState>,
    /// Draft outfit state built by equip and unequip operations.
    pub draft: WardrobeState,
}

/// Draft patch transaction checked against project revision and dependency
/// version on commit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchTransaction {
    /// Monotonic token issued when the transaction began.
    #[serde(default)]
    pub token: u64,
    /// Target instance path.
    pub instance: String,
    /// Shared base reference the patch reads.
    pub base_ref: String,
    /// Half-open root frame interval.
    pub interval: [u32; 2],
    /// Scope the patch applies at.
    pub scope: PatchScope,
    /// Marker set on the draft, if any.
    pub marker: Option<PatchMarker>,
    /// Project revision the transaction started from.
    pub base_revision: u32,
    /// Dependency version / base revision the patch was validated against.
    pub dependency_rev: String,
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

// ---------------------------------------------------------------------------
// Path resolution and selection listing (B0a).
// ---------------------------------------------------------------------------

/// Walks every selectable element from the root, parents before children.
fn walk_elements(project: &Project, component_id: &str, prefix: &str, out: &mut Vec<ResolvedSelection>) {
    let Some(component) = project.component(component_id) else { return };
    for element in &component.elements {
        let path = format!("{prefix}/{}", element.id());
        match element {
            Element::Instance { id, component: child, .. } => {
                let (is_role, role_slots) = project
                    .component(child)
                    .map(|role| (!role.wardrobe_slots.is_empty(), role.wardrobe_slots.clone()))
                    .unwrap_or((false, Vec::new()));
                out.push(ResolvedSelection {
                    path: path.clone(),
                    parent_component: component_id.to_owned(),
                    element_id: id.clone(),
                    component: Some(child.clone()),
                    is_role,
                    role_slots,
                });
                walk_elements(project, child, &path, out);
            }
            Element::Vector { .. } | Element::Bitmap { .. } => out.push(ResolvedSelection {
                path,
                parent_component: component_id.to_owned(),
                element_id: element.id().to_owned(),
                component: None,
                is_role: false,
                role_slots: Vec::new(),
            }),
        }
    }
}

/// All selectable element paths, root first, parents before children.
fn resolved_entries(project: &Project) -> Vec<ResolvedSelection> {
    let mut out = Vec::new();
    walk_elements(project, &project.root, &project.root, &mut out);
    out
}

fn entry_paths(entries: &[ResolvedSelection]) -> Vec<String> {
    entries.iter().map(|entry| entry.path.clone()).collect()
}

/// Resolves a full path or a unique short element id against the project.
///
/// A single-segment selection is accepted when it matches exactly one element
/// across the project; an ambiguous or unknown short name returns the matching
/// or available paths as candidates instead of deferring the failure to begin.
fn resolve_selection(project: &Project, selection: &str) -> Result<ResolvedSelection, Open2dError> {
    let entries = resolved_entries(project);
    let segments: Vec<&str> = selection.split('/').filter(|segment| !segment.is_empty()).collect();
    if segments.is_empty() {
        return Err(Open2dError::not_found_candidates("selection is empty", entry_paths(&entries)));
    }
    if segments[0] == project.root {
        let full = segments.join("/");
        return entries
            .into_iter()
            .find(|entry| entry.path == full)
            .ok_or_else(|| {
                let candidates = entry_paths(&resolved_entries(project));
                Open2dError::not_found_candidates(format!("selection `{full}` does not exist"), candidates)
            });
    }
    if segments.len() == 1 {
        let matches: Vec<ResolvedSelection> =
            entries.into_iter().filter(|entry| entry.element_id == segments[0]).collect();
        match matches.len() {
            1 => Ok(matches.into_iter().next().expect("one match")),
            0 => Err(Open2dError::not_found_candidates(
                format!("selection `{}` does not exist", segments[0]),
                entry_paths(&resolved_entries(project)),
            )),
            _ => Err(Open2dError::invalid_input_candidates(
                format!("selection `{}` is ambiguous; resolve to a full path", segments[0]),
                matches.iter().map(|entry| entry.path.clone()).collect(),
            )),
        }
    } else {
        Err(Open2dError::invalid_input_candidates(
            format!("selection must start with `{}/`", project.root),
            entry_paths(&resolved_entries(project)),
        ))
    }
}

/// Accumulates the local frame for an instance path by applying the parent/child
/// fps and offset mapping level by level from the root frame.
fn resolve_local_frame(
    project: &Project,
    path: &[&str],
    root_frame: u32,
) -> Result<(u32, i32), Open2dError> {
    let mut component = project.root.as_str();
    let mut frame = root_frame;
    let mut offset: i32 = 0;
    for segment in path.iter().skip(1) {
        let Some(parent) = project.component(component) else {
            return Err(Open2dError::not_found(format!("missing component `{component}`")));
        };
        let Some(Element::Instance { component: child, time_offset, .. }) =
            parent.elements.iter().find(|element| element.id() == *segment)
        else {
            return Err(Open2dError::not_found(format!("missing instance `{segment}`")));
        };
        let Some(child_component) = project.component(child) else {
            return Err(Open2dError::not_found(format!("missing component `{child}`")));
        };
        offset += time_offset;
        frame = crate::eval::child_frame(frame, parent.fps, child_component, *time_offset);
        component = child;
    }
    Ok((frame, offset))
}

/// Lists every selectable element with its role and current base wardrobe pieces.
pub fn list_selection(project: &Project) -> Vec<SelectionEntry> {
    resolved_entries(project)
        .into_iter()
        .map(|entry| {
            let state = instance_state(project, &entry.path).ok().and_then(|(_, state)| state);
            let slots = entry
                .role_slots
                .iter()
                .map(|slot| {
                    let item = project
                        .component(entry.component.as_deref().unwrap_or_default())
                        .and_then(|role| resolve_outfit(role, state.as_ref()).slots.get(&slot.slot).cloned().flatten());
                    SelectionSlotEntry { slot: slot.slot.as_str().to_owned(), order: slot.order, item }
                })
                .collect();
            SelectionEntry {
                path: entry.path,
                parent_component: entry.parent_component,
                element_id: entry.element_id,
                component: entry.component,
                is_role: entry.is_role,
                slots,
            }
        })
        .collect()
}

/// Splits the base assignment from the frame-effective value for one role
/// instance at the given root frame.
fn frame_outfit_view(
    project: &Project,
    resolved: &ResolvedSelection,
    root_frame: u32,
) -> Result<FrameOutfitView, Open2dError> {
    let role = project
        .component(resolved.component.as_deref().unwrap_or_default())
        .ok_or_else(|| Open2dError::not_found(format!("component `{:?}` does not exist", resolved.component)))?;
    let (_, state) = instance_state(project, &resolved.path)?;
    let path: Vec<&str> = resolved.path.split('/').filter(|segment| !segment.is_empty()).collect();
    let (local_frame, offset) = resolve_local_frame(project, &path, root_frame)?;
    let base = resolve_outfit(role, state.as_ref()).slots;
    let frame_effective = resolve_outfit_at(role, state.as_ref(), local_frame).slots;
    let keys = state.as_ref().map(|state| state.keys.clone()).unwrap_or_default();
    let applicable: Vec<&OutfitKey> = keys
        .iter()
        .filter(|key| local_frame >= key.frame && local_frame < key.end.unwrap_or(u32::MAX))
        .collect();

    let mut sources = BTreeMap::new();
    for def in &role.wardrobe_slots {
        let slot = def.slot;
        let source = applicable
            .iter()
            .rev()
            .find(|key| key.assignments.contains_key(&slot))
            .map(|key| OutfitSlotSource {
                kind: "key".to_owned(),
                frame: Some(key.frame),
                end: key.end,
                range: Some([key.frame, key.end.unwrap_or(role.duration_frames)]),
            })
            .or_else(|| {
                state
                    .as_ref()
                    .and_then(|state| state.assignments.get(&slot))
                    .map(|_| OutfitSlotSource {
                        kind: "assignment".to_owned(),
                        frame: None,
                        end: None,
                        range: Some([0, role.duration_frames]),
                    })
            })
            .unwrap_or_else(|| OutfitSlotSource {
                kind: "default".to_owned(),
                frame: None,
                end: None,
                range: Some([0, role.duration_frames]),
            });
        sources.insert(slot, source);
    }

    Ok(FrameOutfitView {
        instance: resolved.path.clone(),
        root_frame,
        local_frame,
        offset,
        base,
        frame_effective,
        sources,
        keys,
    })
}

/// Editable session over one project with playhead, selection and pending wardrobe work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// Resident session handle issued by the [`SessionStore`].
    #[serde(default)]
    pub handle: u64,
    /// Session generation; committed state changes bump it and invalidate
    /// outstanding observation tickets.
    #[serde(default)]
    pub generation: u64,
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
    /// Committed single-exposure patches.
    #[serde(default)]
    pub patches: Vec<ExposurePatch>,
    /// Pending patch transaction, if any.
    #[serde(default)]
    pub pending_patch: Option<PatchTransaction>,
    /// Undo snapshots; one committed wardrobe transaction is one entry.
    #[serde(default)]
    pub undo: Vec<Project>,
    /// Redo snapshots cleared by the next edit.
    #[serde(default)]
    pub redo: Vec<Project>,
    /// Parallel patch undo snapshots.
    #[serde(default)]
    pub undo_patches: Vec<Vec<ExposurePatch>>,
    /// Parallel patch redo snapshots.
    #[serde(default)]
    pub redo_patches: Vec<Vec<ExposurePatch>>,
    #[serde(default)]
    next_token: u64,
}

impl Session {
    /// Creates a session around a project, validating the selection when supplied.
    pub fn create(project: Project, playhead: f64, selection: Option<String>) -> Result<Self, Open2dError> {
        validate_stage(&project)?;
        if !playhead.is_finite() || playhead < 0.0 {
            return Err(Open2dError::invalid_input("session playhead must be a finite non-negative frame"));
        }
        let normalized = match selection {
            Some(raw) if !raw.is_empty() => Some(resolve_selection(&project, &raw)?.path),
            _ => None,
        };
        Ok(Self {
            handle: 0,
            generation: 1,
            project,
            playhead,
            selection: normalized,
            pending: None,
            patches: Vec::new(),
            pending_patch: None,
            undo: Vec::new(),
            redo: Vec::new(),
            undo_patches: Vec::new(),
            redo_patches: Vec::new(),
            next_token: 1,
        })
    }

    /// Bumps the session generation after a committed state change, invalidating
    /// observation tickets issued on the previous generation.
    fn bump_generation(&mut self) {
        self.generation = self.generation.checked_add(1).unwrap_or(1);
    }

    /// Issues an independent observation ticket for the requested read scope.
    pub fn issue_ticket(&self, scope: ReadScope, frame: u32) -> ObservationTicket {
        ObservationTicket {
            handle: self.handle,
            generation: self.generation,
            scope,
            revision: self.project.revision,
            frame,
            playhead: self.playhead,
        }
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

    /// Sets or clears the selection, validating an existing target.
    pub fn select(&mut self, selection: Option<String>) -> Result<SelectionEntry, Open2dError> {
    let Some(selection) = selection else {
        self.selection = None;
        return Ok(SelectionEntry {
            path: String::new(),
            parent_component: String::new(),
            element_id: String::new(),
            component: None,
            is_role: false,
            slots: Vec::new(),
        });
    };
        let resolved = resolve_selection(&self.project, &selection)?;
        self.selection = Some(resolved.path.clone());
        list_selection(&self.project)
            .into_iter()
            .find(|entry| entry.path == resolved.path)
            .ok_or_else(|| Open2dError::not_found(format!("selection `{}` does not exist", resolved.path)))
    }

    /// Replaces the session project (for host merges or reopen) while keeping pending state.
    ///
    /// A pending transaction still commits only against a matching base revision;
    /// after a project swap a stale base is refused and the transaction rolls back,
    /// so an old draft can never overwrite the new project.
    pub fn set_project(&mut self, project: Project) -> Result<(), Open2dError> {
        validate_stage(&project)?;
        self.project = project;
        self.bump_generation();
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

    /// Base versus frame-effective outfit for one role instance at the playhead.
    pub fn frame_outfit(&self, instance: &str) -> Result<FrameOutfitView, Open2dError> {
        self.frame_outfit_at(instance, self.playhead.max(0.0).floor() as u32)
    }

    /// Base versus frame-effective outfit for one role instance at one root frame.
    pub fn frame_outfit_at(&self, instance: &str, frame: u32) -> Result<FrameOutfitView, Open2dError> {
        let resolved = resolve_selection(&self.project, instance)?;
        if !resolved.is_role {
            return Err(Open2dError::invalid_input_candidates(
                format!("`{}` declares no wardrobe slots; a frame outfit requires a role instance", resolved.path),
                self.role_candidates(),
            ));
        }
        frame_outfit_view(&self.project, &resolved, frame)
    }

    fn role_candidates(&self) -> Vec<String> {
        list_selection(&self.project)
            .into_iter()
            .filter(|entry| entry.is_role)
            .map(|entry| entry.path)
            .collect()
    }

    /// Evaluates the frame table under the requested read scope.
    pub fn frame_table_scope(&self, scope: ReadScope, frame: u32) -> Result<FrameTable, Open2dError> {
        let draft = self.draft_project()?;
        match scope {
            ReadScope::Committed => evaluate(&self.project, frame),
            ReadScope::Draft => evaluate(&draft, frame),
        }
    }

    /// Hit tests one stage point under the requested read scope.
    pub fn hit_test_scope(
        &self,
        scope: ReadScope,
        frame: u32,
        x: f32,
        y: f32,
    ) -> Result<Option<crate::eval::HitResult>, Open2dError> {
        let draft = self.draft_project()?;
        match scope {
            ReadScope::Committed => hit_test(&self.project, frame, x, y),
            ReadScope::Draft => hit_test(&draft, frame, x, y),
        }
    }

    /// Reports one hand fix under the requested read scope.
    pub fn hand_fix_report_scope(
        &self,
        instance: &str,
        fix_id: &str,
        scope: ReadScope,
    ) -> Result<FixReport, Open2dError> {
        let draft = self.draft_project()?;
        let (project, location, state) = match scope {
            ReadScope::Committed => {
                let (location, state) = instance_state(&self.project, instance)?;
                (&self.project, location, state)
            }
            ReadScope::Draft => {
                let (location, state) = instance_state(&draft, instance)?;
                (&draft, location, state)
            }
        };
        let role = project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?;
        let fix = role
            .hand_fixes
            .iter()
            .find(|fix| fix.id == fix_id)
            .ok_or_else(|| Open2dError::not_found(format!("hand fix `{fix_id}` does not exist in `{}`", role.id)))?;
        Ok(hand_fix_report(role, state.as_ref(), instance, fix))
    }

    /// Renders one root frame under the requested read scope as PNG bytes.
    pub fn render_png_scope(&self, scope: ReadScope, frame: u32) -> Result<Vec<u8>, Open2dError> {
        let draft = self.draft_project()?;
        match scope {
            ReadScope::Committed => render_png_with(&self.project, frame, &EvalOverrides::default()),
            ReadScope::Draft => render_png_with(&draft, frame, &EvalOverrides::default()),
        }
    }

    /// Renders one root frame under the requested read scope to an RGBA8 frame.
    pub fn render_frame_scope(
        &self,
        scope: ReadScope,
        frame: u32,
    ) -> Result<crate::render::Frame, Open2dError> {
        let draft = self.draft_project()?;
    match scope {
            ReadScope::Committed => crate::render::render_frame_with(&self.project, frame, &EvalOverrides::default()),
            ReadScope::Draft => crate::render::render_frame_with(&draft, frame, &EvalOverrides::default()),
        }
    }

    /// Builds the project the draft scope reads: the committed project when no
    /// pending transaction exists, otherwise the pending draft applied on top.
    fn draft_project(&self) -> Result<Project, Open2dError> {
        match &self.pending {
            None => Ok(self.project.clone()),
            Some(transaction) => {
                let mut draft = self.project.clone();
                let wardrobe = instance_wardrobe_mut(&mut draft, &transaction.instance)?;
                *wardrobe = Some(transaction.draft.clone());
                Ok(draft)
            }
        }
    }

    /// Starts a wardrobe transaction for one role instance.
    pub fn begin_wardrobe(&mut self, instance: &str) -> Result<OutfitView, Open2dError> {
        if self.pending.is_some() {
            return Err(Open2dError::invalid_input("a wardrobe transaction is already pending"));
        }
        let resolved = resolve_selection(&self.project, instance)?;
        if !resolved.is_role {
            return Err(Open2dError::invalid_input_candidates(
                format!("`{}` declares no wardrobe slots; open the wardrobe on a role instance", resolved.path),
                self.role_candidates(),
            ));
        }
        let (location, previous) = instance_state(&self.project, instance)?;
        let role = self
            .project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?;
        if role.wardrobe_slots.is_empty() {
            return Err(Open2dError::invalid_input_candidates(
                format!("component `{}` declares no wardrobe slots", role.id),
                self.role_candidates(),
            ));
        }
        let draft = previous.clone().unwrap_or_default();
        let view = outfit_view(&self.project, instance, &location.component, Some(&draft))?;
        let token = self.next_token;
        self.next_token += 1;
        self.pending = Some(WardrobeTransaction {
            token,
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
        self.hand_fix_report_scope(instance, fix_id, ReadScope::Committed)
    }

    /// Whether an undo snapshot is available.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether a redo snapshot is available.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Restores the project and patches before the last committed transaction.
    /// A patch-only step reverts its patch list without touching the current
    /// project body, so later direct base edits survive a patch undo.
    pub fn undo(&mut self) -> Result<(), Open2dError> {
        let previous = self.undo.pop();
        let previous_patches = self.undo_patches.pop();
        if previous.is_none() && previous_patches.is_none() {
            return Err(Open2dError::invalid_input("nothing to undo"));
        }
        if let Some(previous) = previous {
            self.redo.push(self.project.clone());
            self.project = previous;
        }
        if let Some(previous_patches) = previous_patches {
            self.redo_patches.push(self.patches.clone());
            self.patches = previous_patches;
        }
        self.pending = None;
        self.bump_generation();
        Ok(())
    }

    /// Re-applies the last undone transaction.
    pub fn redo(&mut self) -> Result<(), Open2dError> {
        let next = self.redo.pop();
        let next_patches = self.redo_patches.pop();
        if next.is_none() && next_patches.is_none() {
            return Err(Open2dError::invalid_input("nothing to redo"));
        }
        if let Some(next) = next {
            self.undo.push(self.project.clone());
            self.project = next;
        }
        if let Some(next_patches) = next_patches {
            self.undo_patches.push(self.patches.clone());
            self.patches = next_patches;
        }
        self.pending = None;
        self.bump_generation();
        Ok(())
    }

    /// Cancels the pending transaction and restores the previous outfit.
    pub fn cancel_wardrobe(&mut self) -> Result<OutfitView, Open2dError> {
        self.cancel_wardrobe_token(None)
    }

    /// Cancels the pending transaction, rejecting a mismatched transaction token.
    pub fn cancel_wardrobe_token(&mut self, expected_token: Option<u64>) -> Result<OutfitView, Open2dError> {
        let Some(transaction) = self.pending.clone() else {
            return Err(Open2dError::invalid_input("no pending wardrobe transaction to cancel"));
        };
        if let Some(token) = expected_token
            && token != transaction.token
        {
            return Err(Open2dError::stale(format!(
                "wardrobe transaction token {token} does not match pending token {}",
                transaction.token
            )));
        }
        self.pending = None;
        instance_outfit(&self.project, &transaction.instance)
    }

    /// Commits the pending transaction.
    ///
    /// A stale base revision rolls the transaction back (pending is cleared)
    /// without touching the project, playhead or selection.
    pub fn commit_wardrobe(&mut self) -> Result<OutfitView, Open2dError> {
        self.commit_wardrobe_token(None)
    }

    /// Commits the pending transaction, rejecting a mismatched transaction token.
    pub fn commit_wardrobe_token(&mut self, expected_token: Option<u64>) -> Result<OutfitView, Open2dError> {
        let Some(transaction) = self.pending.clone() else {
            return Err(Open2dError::invalid_input("no pending wardrobe transaction to commit"));
        };
        if let Some(token) = expected_token
            && token != transaction.token
        {
            return Err(Open2dError::stale(format!(
                "wardrobe transaction token {token} does not match pending token {}",
                transaction.token
            )));
        }
        if self.project.revision != transaction.base_revision {
            self.pending = None;
            return Err(Open2dError::stale(format!(
                "project revision {} does not match wardrobe base {}; transaction rolled back",
                self.project.revision, transaction.base_revision
            )));
        }

        // An empty batch (explicit draft state equal to the previous explicit
        // state) adds no history, no revision bump and no undo snapshot. A
        // default-only previous is normalized to an empty state.
        let previous_state = transaction.previous.clone().unwrap_or_default();
        let unchanged = previous_state == transaction.draft;
        if unchanged {
            self.pending = None;
            return instance_outfit(&self.project, &transaction.instance);
        }

        let mut draft_project = self.project.clone();
        {
            let wardrobe = instance_wardrobe_mut(&mut draft_project, &transaction.instance)?;
            *wardrobe = Some(transaction.draft.clone());
        }
        draft_project.revision = draft_project
            .revision
            .checked_add(1)
            .ok_or_else(|| Open2dError::internal("project revision overflow"))?;
        validate_stage(&draft_project)?;
        self.undo.push(self.project.clone());
        self.undo_patches.push(self.patches.clone());
        self.redo.clear();
        self.redo_patches.clear();
        self.project = draft_project;
        self.pending = None;
        self.bump_generation();
        instance_outfit(&self.project, &transaction.instance)
    }

    /// Explains the source, time mapping and effective outfit of one selected
    /// instance, with the bounded hand-fix contributions it still depends on.
    pub fn explain(&self, instance: &str, frame: u32) -> Result<ExplainSource, Open2dError> {
        let resolved = resolve_selection(&self.project, instance)?;
        let view = frame_outfit_view(&self.project, &resolved, frame)?;
        let location = resolve_instance(&self.project, &resolved.path)?;
        let role = self
            .project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?;
        let (_, state) = instance_state(&self.project, &resolved.path)?;
        let fixes = role
            .hand_fixes
            .iter()
            .map(|fix| hand_fix_report(role, state.as_ref(), &resolved.path, fix))
            .collect();
        Ok(ExplainSource {
            instance: resolved.path.clone(),
            component: location.component.clone(),
            root_frame: view.root_frame,
            local_frame: view.local_frame,
            offset: view.offset,
            base: view.base,
            frame_effective: view.frame_effective,
            sources: view.sources,
            fixes,
        })
    }

    /// Plans the pending batch: references, recompute frames, actual value
    /// changes and final visible changes are reported as separate readings.
    pub fn plan(&self, instance: &str) -> Result<PlanReport, Open2dError> {
        let txn = self
            .pending
            .as_ref()
            .ok_or_else(|| Open2dError::invalid_input("no pending transaction to plan"))?;
        if instance != txn.instance {
            return Err(Open2dError::invalid_input(format!(
                "plan target `{instance}` does not match pending instance `{}`",
                txn.instance
            )));
        }
        let location = resolve_instance(&self.project, &txn.instance)?;
        let role = self
            .project
            .component(&location.component)
            .ok_or_else(|| Open2dError::not_found(format!("component `{}` does not exist", location.component)))?;
        let previous = txn.previous.as_ref();
        let draft = &txn.draft;
        let frames = role.duration_frames;

        let mut changes: Vec<PlanSlotChange> = Vec::new();
        let mut affected: Vec<u32> = Vec::new();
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
                    changes.push(PlanSlotChange { slot, before: expected_before, after: expected_after, frames: [start, frame] });
                    run = None;
                }
                if before != after {
                    run = Some((frame, before, after));
                }
            }
            if let Some((start, before, after)) = run {
                changes.push(PlanSlotChange { slot, before, after, frames: [start, frames] });
            }
        }
        affected.sort_unstable();
        affected.dedup();

        let references = list_selection(&self.project).into_iter().map(|entry| entry.path).collect();

        let draft_project = self.draft_project()?;
        let mut visible: Vec<u32> = Vec::new();
        for frame in 0..frames {
            let committed = evaluate(&self.project, frame)?;
            let draft_table = evaluate(&draft_project, frame)?;
            if layer_signature(&committed) != layer_signature(&draft_table) {
                visible.push(frame);
            }
        }

        let preview = self.preview_wardrobe()?;
        Ok(PlanReport {
            instance: txn.instance.clone(),
            references,
            recompute_frames: merge_frame_ranges(&affected),
            changed_values: changes,
            visible_changes: merge_frame_ranges(&visible),
            blocked: preview.issues,
        })
    }

    // ------------------------------------------------------------------
    // Single-exposure patches (A1)
    // ------------------------------------------------------------------

    /// Resolves the shared base reference to its current dependency revision.
    fn base_item_rev(&self, base_ref: &str) -> Result<String, Open2dError> {
        self.project
            .wardrobe
            .items
            .iter()
            .find(|item| item.id == base_ref)
            .map(|item| item.revision.clone())
            .ok_or_else(|| {
                Open2dError::missing_dependency(format!("base reference `{base_ref}` does not exist"))
            })
    }

    /// Starts a patch transaction bound to a shared base reference over a
    /// half-open root frame interval.
    pub fn begin_patch(
        &mut self,
        instance: &str,
        start: u32,
        end: u32,
        base_ref: &str,
        scope: PatchScope,
    ) -> Result<(), Open2dError> {
        if self.pending_patch.is_some() {
            return Err(Open2dError::invalid_input("a patch transaction is already pending"));
        }
        let resolved = resolve_selection(&self.project, instance)?;
        if end <= start {
            return Err(Open2dError::invalid_input("patch interval must be a non-empty half-open span [start, end)"));
        }
        let dependency_rev = self.base_item_rev(base_ref)?;
        let token = self.next_token;
        self.next_token += 1;
        self.pending_patch = Some(PatchTransaction {
            token,
            instance: resolved.path.clone(),
            base_ref: base_ref.to_owned(),
            interval: [start, end],
            scope,
            marker: None,
            base_revision: self.project.revision,
            dependency_rev,
        });
        Ok(())
    }

    /// Sets the marker on the pending patch draft.
    pub fn set_patch_marker(&mut self, rect: [f32; 4], color: [u8; 4]) -> Result<(), Open2dError> {
        let txn = self
            .pending_patch
            .as_mut()
            .ok_or_else(|| Open2dError::invalid_input("no pending patch transaction"))?;
        txn.marker = Some(PatchMarker { rect, color });
        Ok(())
    }

    /// Previews the pending patch without writing history.
    pub fn patch_preview(&self) -> Result<PatchPlan, Open2dError> {
        let txn = self
            .pending_patch
            .as_ref()
            .ok_or_else(|| Open2dError::invalid_input("no pending patch transaction"))?;
        let marker = txn
            .marker
            .clone()
            .ok_or_else(|| Open2dError::invalid_input("patch has no marker"))?;
        let frames = (txn.interval[0]..txn.interval[1]).collect::<Vec<u32>>();
        let change = PatchChange {
            instance: txn.instance.clone(),
            base_ref: txn.base_ref.clone(),
            marker,
            frames: txn.interval,
        };
        let occupancy = BTreeMap::from([(txn.instance.clone(), frames.clone())]);
        Ok(PatchPlan {
            instance: txn.instance.clone(),
            base_ref: txn.base_ref.clone(),
            references: vec![txn.base_ref.clone()],
            recompute_frames: merge_frame_ranges(&frames),
            changed_values: vec![change],
            visible_changes: merge_frame_ranges(&frames),
            occupancy,
            blocked: Vec::new(),
        })
    }

    /// Commits the pending patch after validating the session base revision and
    /// the shared base dependency version. The batch publishes once; an empty
    /// draft adds no history.
    pub fn commit_patch_token(&mut self, expected_token: Option<u64>) -> Result<PatchPlan, Open2dError> {
        let Some(txn) = self.pending_patch.clone() else {
            return Err(Open2dError::invalid_input("no pending patch transaction to commit"));
        };
        if let Some(token) = expected_token
            && token != txn.token
        {
            return Err(Open2dError::stale(format!(
                "patch transaction token {token} does not match pending token {}",
                txn.token
            )));
        }
        if self.project.revision != txn.base_revision {
            self.pending_patch = None;
            return Err(Open2dError::stale(format!(
                "project revision {} does not match patch base {}; transaction rolled back",
                self.project.revision, txn.base_revision
            )));
        }
        let current_rev = self.base_item_rev(&txn.base_ref)?;
        if current_rev != txn.dependency_rev {
            self.pending_patch = None;
            return Err(Open2dError::missing_dependency(format!(
                "base `{}` moved to revision {current_rev} after the patch was prepared (expected {})",
                txn.base_ref, txn.dependency_rev
            )));
        }
        let marker = txn
            .marker
            .clone()
            .ok_or_else(|| Open2dError::invalid_input("patch has no marker"))?;

        // Vacuum: a draft with no marker and no contribution adds no history.
        let plan = self.patch_preview()?;

        // A patch-only step records a patches snapshot; it does not snapshot the
        // project body, so undoing the patch leaves later base edits intact.
        self.undo_patches.push(self.patches.clone());
        self.redo.clear();
        self.redo_patches.clear();
        self.patches.push(ExposurePatch {
            id: format!("patch-{}", txn.token),
            instance: txn.instance.clone(),
            base_ref: txn.base_ref.clone(),
            interval: txn.interval,
            scope: txn.scope,
            marker,
            dependency_rev: txn.dependency_rev.clone(),
        });
        self.project.revision = self
            .project
            .revision
            .checked_add(1)
            .ok_or_else(|| Open2dError::internal("project revision overflow"))?;
        self.pending_patch = None;
        self.bump_generation();
        Ok(plan)
    }

    /// Cancels the pending patch transaction.
    pub fn cancel_patch_token(&mut self, expected_token: Option<u64>) -> Result<(), Open2dError> {
        let Some(txn) = self.pending_patch.as_ref() else {
            return Err(Open2dError::invalid_input("no pending patch transaction"));
        };
        if let Some(token) = expected_token
            && token != txn.token
        {
            return Err(Open2dError::stale(format!(
                "patch transaction token {token} does not match pending token {}",
                txn.token
            )));
        }
        self.pending_patch = None;
        Ok(())
    }

    /// Committed patches targeting one instance.
    pub fn patches_for(&self, instance: &str) -> Vec<ExposurePatch> {
        self.patches.iter().filter(|patch| patch.instance == instance).cloned().collect()
    }

    /// The patch active on this instance at this root frame, if any.
    pub fn active_patch(&self, instance: &str, frame: u32) -> Option<&ExposurePatch> {
        self.patches.iter().find(|patch| patch.active_on(instance, frame))
    }

    /// Explains the active patch on an instance at a frame: source, shared base,
    /// time mapping and marker.
    pub fn patch_explain(&self, instance: &str, frame: u32) -> Result<PatchExplain, Open2dError> {
        let resolved = resolve_selection(&self.project, instance)?;
        let patch = self
            .active_patch(&resolved.path, frame)
            .ok_or_else(|| Open2dError::not_found(format!("no active patch on `{}` at frame {frame}", resolved.path)))?;
        Ok(PatchExplain {
            instance: patch.instance.clone(),
            base_ref: patch.base_ref.clone(),
            root_frame: frame,
            local_frame: frame,
            interval: patch.interval,
            scope: patch.scope,
            marker: patch.marker.clone(),
            frame_sample: frame_sample_position(frame, self.project.fps, 48_000),
        })
    }

    /// Audio track carrying absolute sample endpoints and events; splitting an
    /// exposure into a patch does not move these.
    pub fn audio_track(&self, sample_rate: u32) -> AudioTrack {
        AudioTrack::for_project(self.project.duration_frames, self.project.fps, sample_rate, Vec::new())
    }
}

/// Stable comparison signature of one frame table's visible layers.
fn layer_signature(table: &FrameTable) -> Vec<(String, Option<String>, String)> {
    let mut signature: Vec<(String, Option<String>, String)> = table
        .layers
        .iter()
        .map(|layer| (layer.path.clone(), layer.item.clone(), layer.element.clone()))
        .collect();
    signature.sort_unstable();
    signature
}

/// Resident session registry: the single authoritative owner of editable
/// sessions. Hosts acquire a handle and a generation; the SDK keeps no second
/// writable history or cached image.
#[derive(Debug, Default)]
pub struct SessionStore {
    sessions: HashMap<u64, Session>,
    next_handle: u64,
}

impl SessionStore {
    /// Opens a resident session and returns its handle.
    pub fn open(&mut self, project: Project, playhead: f64, selection: Option<String>) -> Result<u64, Open2dError> {
        let mut session = Session::create(project, playhead, selection)?;
        self.next_handle = self.next_handle.checked_add(1).unwrap_or(1);
        session.handle = self.next_handle;
        let handle = session.handle;
        self.sessions.insert(handle, session);
        Ok(handle)
    }

    fn check(&self, handle: u64, generation: u64) -> Result<&Session, Open2dError> {
        let session = self
            .sessions
            .get(&handle)
            .ok_or_else(|| Open2dError::not_found(format!("session handle {handle} does not exist")))?;
        if generation != session.generation {
            return Err(Open2dError::stale(format!(
                "session generation {generation} does not match resident generation {}",
                session.generation
            )));
        }
        Ok(session)
    }

    fn check_mut(&mut self, handle: u64, generation: u64) -> Result<&mut Session, Open2dError> {
        let session = self
            .sessions
            .get_mut(&handle)
            .ok_or_else(|| Open2dError::not_found(format!("session handle {handle} does not exist")))?;
        if generation != session.generation {
            return Err(Open2dError::stale(format!(
                "session generation {generation} does not match resident generation {}",
                session.generation
            )));
        }
        Ok(session)
    }

    /// Validates a ticket against the resident session, rejecting stale
    /// revisions, scope, playhead or frame with no side effect.
    fn check_ticket(&self, session: &Session, ticket: &ObservationTicket) -> Result<(), Open2dError> {
        if ticket.revision != session.project.revision {
            return Err(Open2dError::stale(format!(
                "ticket revision {} does not match session revision {}",
                ticket.revision, session.project.revision
            )));
        }
        if (ticket.playhead - session.playhead).abs() > f64::EPSILON {
            return Err(Open2dError::stale(format!(
                "ticket playhead {} does not match session playhead {}",
                ticket.playhead, session.playhead
            )));
        }
        if ticket.handle != session.handle {
            return Err(Open2dError::invalid_input("ticket was issued for another session"));
        }
        Ok(())
    }

    /// Closes a resident session; an unknown handle or stale generation rejects
    /// the request without touching the registry.
    pub fn close(&mut self, handle: u64, generation: u64) -> Result<(), Open2dError> {
        self.check(handle, generation)?;
        self.sessions.remove(&handle);
        if self.sessions.is_empty() {
            // With every session closed, the handle counter returns to baseline
            // so a fresh open reuses the baseline handle; no handle leaks.
            self.next_handle = 0;
        }
        Ok(())
    }

    /// Number of open resident sessions.
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    /// Whether the registry has no open sessions.
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Next handle that would be issued; after closing every session this
    /// returns to the baseline the registry started from.
    pub fn next_handle(&self) -> u64 {
        self.next_handle
    }

    /// Read-only access to a resident session by handle and generation.
    pub fn get(&self, handle: u64, generation: u64) -> Result<&Session, Open2dError> {
        self.check(handle, generation)
    }

    /// Mutable access to a resident session by handle and generation.
    pub fn get_mut(&mut self, handle: u64, generation: u64) -> Result<&mut Session, Open2dError> {
        self.check_mut(handle, generation)
    }

    /// Evaluates the frame table authorized by an observation ticket.
    pub fn observe_table(&self, ticket: &ObservationTicket) -> Result<FrameTable, Open2dError> {
        let session = self.check(ticket.handle, ticket.generation)?;
        self.check_ticket(session, ticket)?;
        session.frame_table_scope(ticket.scope, ticket.frame)
    }

    /// Hit tests one stage point authorized by an observation ticket.
    pub fn observe_hit(
        &self,
        ticket: &ObservationTicket,
        x: f32,
        y: f32,
    ) -> Result<Option<crate::eval::HitResult>, Open2dError> {
        let session = self.check(ticket.handle, ticket.generation)?;
        self.check_ticket(session, ticket)?;
        session.hit_test_scope(ticket.scope, ticket.frame, x, y)
    }

    /// Reports one hand fix authorized by an observation ticket.
    pub fn observe_fix(
        &self,
        ticket: &ObservationTicket,
        instance: &str,
        fix_id: &str,
    ) -> Result<FixReport, Open2dError> {
        let session = self.check(ticket.handle, ticket.generation)?;
        self.check_ticket(session, ticket)?;
        session.hand_fix_report_scope(instance, fix_id, ticket.scope)
    }

    /// Issues an observation ticket against the resident session.
    pub fn issue_ticket(
        &self,
        handle: u64,
        generation: u64,
        scope: ReadScope,
        frame: u32,
    ) -> Result<ObservationTicket, Open2dError> {
        let session = self.check(handle, generation)?;
        Ok(session.issue_ticket(scope, frame))
    }

    /// Explains one selected instance on the resident session.
    pub fn explain(
        &self,
        handle: u64,
        generation: u64,
        instance: &str,
        frame: u32,
    ) -> Result<ExplainSource, Open2dError> {
        let session = self.check(handle, generation)?;
        session.explain(instance, frame)
    }

    /// Plans the pending batch on the resident session.
    pub fn plan(&self, handle: u64, generation: u64, instance: &str) -> Result<PlanReport, Open2dError> {
        let session = self.check(handle, generation)?;
        session.plan(instance)
    }
}
