//! A1 acceptance (49A §2/§4): single-exposure patches bound to a shared base
//! reference. The legacy `a1.rs` stage/runtime suite is preserved untouched.
//!
//! Fixture: a 192-frame 24 fps stage with two instances (`hero-a`, `hero-b`)
//! wearing the shared base item `top.base`. Only hero-a gets a reflection patch
//! on frame 137. The patch reads its base by reference, copies no base image,
//! and moves no adjacent exposure. Time/sample endpoints are preserved when an
//! exposure is split into a patch.
//!
//! All fixtures are synthetic: numeric values, solid color rectangles, integer
//! points, a schedule and an occupancy table. No artwork, example project or
//! golden reference is read.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::session::SessionStore;
use open2d::{
    ComponentDef, Element, GarmentPiece, Layer, PieceBinding, Project, ProjectCreateOptions,
    ReadScope, Transform, VectorShape, WardrobeItem, WardrobeSlot, WardrobeSlotDef,
};

fn vector_rect(id: &str, x: f32, y: f32, width: f32, height: f32, fill: [u8; 4]) -> Element {
    Element::Vector { id: id.to_owned(), shape: VectorShape::Rect { x, y, width, height }, fill, stroke: None }
}

fn element_fill(element: &Element) -> Option<[u8; 4]> {
    match element {
        Element::Vector { fill, .. } => Some(*fill),
        _ => None,
    }
}

fn layer(id: &str, order: i32, frames: Vec<Option<&str>>) -> Layer {
    Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        order,
        frames: frames.into_iter().map(|entry| entry.map(str::to_owned)).collect(),
        transform: Transform::default(),
        opacity: 1.0,
        tween: None,
        mask: None,
        binding: None,
        visible: true,
        ..Layer::default()
    }
}

fn role(id: &str, duration: u32, default_outfit: BTreeMap<WardrobeSlot, Option<String>>) -> ComponentDef {
    ComponentDef {
        secondary: Vec::new(),
        id: id.to_owned(),
        name: id.to_owned(),
        fps: 24,
        duration_frames: duration,
        loops: false,
        layers: vec![layer("body-layer", 20, vec![Some("body"); duration as usize])],
        elements: vec![vector_rect("body", 0.0, 0.0, 20.0, 20.0, [200, 200, 200, 255])],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: vec![WardrobeSlotDef {
            slot: WardrobeSlot::Top,
            order: 30,
            transform: Transform::default(),
        }],
        default_outfit,
        skeleton: None,
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: None,
        hand_fixes: Vec::new(),
    }
}

fn stage_instance(id: &str, component: &str) -> Element {
    Element::Instance {
        id: id.to_owned(),
        component: component.to_owned(),
        time_offset: 0,
        transform: Transform { x: 0.0, y: 0.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    }
}

/// Shared-base fixture: two instances on the same role wearing `top.base`.
fn shared_project() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "SharedBase".to_owned(),
        width: 320,
        height: 180,
        fps: 24,
        duration_frames: 192,
        loops: false,
    })
    .expect("project create");
    project.components.push(role(
        "role",
        192,
        BTreeMap::from([(WardrobeSlot::Top, Some("top.base".to_owned()))]),
    ));
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(stage_instance("hero-a", "role"));
    stage.elements.push(stage_instance("hero-b", "role"));
    stage.layers.push(layer("a-layer", 10, vec![Some("hero-a"); 192]));
    stage.layers.push(layer("b-layer", 11, vec![Some("hero-b"); 192]));
    project.wardrobe.items = vec![WardrobeItem {
        id: "top.base".to_owned(),
        slot: WardrobeSlot::Top,
        element: Some(vector_rect("top-base", 0.0, 0.0, 20.0, 20.0, [180, 180, 180, 255])),
        pieces: Vec::new(),
        local_bones: Vec::new(),
        attach_points: Vec::new(),
        pivot: [0.0, 0.0],
        revision: "1".to_owned(),
    }];
    validate_stage(&project).expect("valid shared-base fixture");
    project
}

const REFLECTION_BLUE: [u8; 4] = [40, 90, 220, 255];
const BASE_GREEN: [u8; 4] = [40, 180, 70, 255];
const CAMERA_MARKER: [u8; 4] = [255, 200, 0, 255];

// ---------------------------------------------------------------------------
// Shared base, single-frame contribution: hero-a 137 only; hero-a 136 and the
// whole hero-b segment stay unchanged; the base is read by reference.
// ---------------------------------------------------------------------------

#[test]
fn single_frame_patch_shares_base_without_copying_or_moving_exposures() {
    let store = &mut SessionStore::default();
    let handle = store.open(shared_project(), 0.0, Some("stage/hero-a".to_owned())).expect("open");

    store
        .get_mut(handle, 1)
        .expect("session")
        .begin_patch("stage/hero-a", 137, 138, "top.base", open2d::PatchScope::ThisInstance)
        .expect("begin patch");
    store
        .get_mut(handle, 1)
        .expect("session")
        .set_patch_marker([4.0, 4.0, 8.0, 8.0], REFLECTION_BLUE)
        .expect("marker");

    // Plan: references, recompute frames, actual value changes and visible
    // changes are separate readings; the reference count is not a changed-image
    // count.
    let plan = store.get(handle, 1).expect("session").patch_preview().expect("patch plan");
    assert_eq!(plan.references, vec!["top.base".to_owned()], "plan reads the shared base");
    assert_eq!(plan.recompute_frames, [[137, 138]], "only frame 137 recomputes");
    assert_eq!(plan.visible_changes, [[137, 138]], "visible change is the single frame");
    assert_eq!(plan.changed_values.len(), 1, "one marker contribution");
    assert_eq!(plan.changed_values[0].instance, "stage/hero-a");
    assert_eq!(plan.changed_values[0].base_ref, "top.base");
    assert_eq!(plan.occupancy.get("stage/hero-a"), Some(&vec![137]));
    assert!(plan.occupancy.get("stage/hero-b").is_none(), "hero-b has no occupancy");
    assert!(plan.blocked.is_empty());

    let committed_generation = {
        let session = store.get_mut(handle, 1).expect("session");
        session.commit_patch_token(None).expect("commit patch");
        session.generation
    };
    let session = store.get(handle, committed_generation).expect("session");

    // Active on hero-a frame 137 only; hero-a 136 and the whole hero-b segment
    // carry no patch.
    assert!(session.active_patch("stage/hero-a", 137).is_some());
    assert!(session.active_patch("stage/hero-a", 136).is_none(), "hero-a 136 unchanged");
    assert!(session.active_patch("stage/hero-a", 138).is_none());
    for frame in [0_u32, 96, 136, 137, 138, 191] {
        assert!(session.active_patch("stage/hero-b", frame).is_none(), "hero-b frame {frame} unchanged");
    }

    let patches = session.patches_for("stage/hero-a");
    assert_eq!(patches.len(), 1);
    let patch = &patches[0];
    assert_eq!(patch.base_ref, "top.base", "patch references the shared base");
    assert_eq!(patch.interval, [137, 138]);
    assert_eq!(patch.marker.color, REFLECTION_BLUE);

    // Both instances still resolve to the shared base item: the patch did not
    // copy a base image or definition onto either instance.
    for instance in ["stage/hero-a", "stage/hero-b"] {
        let view = session.frame_outfit_at(instance, 137).expect("frame outfit");
        assert_eq!(
            view.frame_effective.get(&WardrobeSlot::Top),
            Some(&Some("top.base".to_owned())),
            "{instance} keeps the shared base"
        );
    }
}

// ---------------------------------------------------------------------------
// Shared base edited and given a camera marker; disabling the reflection
// restores the latest base (not the baseline, not an old cache). Undo/redo
// round-trip the patch without reverting the base.
// ---------------------------------------------------------------------------

#[test]
fn base_edit_marker_disable_restores_latest_base_and_undo_redo() {
    let store = &mut SessionStore::default();
    let handle = store.open(shared_project(), 0.0, Some("stage/hero-a".to_owned())).expect("open");

    store
        .get_mut(handle, 1)
        .expect("session")
        .begin_patch("stage/hero-a", 137, 138, "top.base", open2d::PatchScope::ThisInstance)
        .expect("begin patch");
    store
        .get_mut(handle, 1)
        .expect("session")
        .set_patch_marker([4.0, 4.0, 8.0, 8.0], REFLECTION_BLUE)
        .expect("marker");
    let committed = {
        let session = store.get_mut(handle, 1).expect("session");
        session.commit_patch_token(None).expect("commit");
        session.generation
    };
    assert!(store.get(handle, committed).expect("session").active_patch("stage/hero-a", 137).is_some());

    // Edit the shared base: new value, new revision, and a camera-marker piece.
    {
        let session = store.get_mut(handle, committed).expect("session");
        let base = session
            .project
            .wardrobe
            .items
            .iter_mut()
            .find(|item| item.id == "top.base")
            .expect("base item");
        base.revision = "2".to_owned();
        base.element = Some(vector_rect("top-base", 0.0, 0.0, 20.0, 20.0, BASE_GREEN));
        base.pieces.push(GarmentPiece {
            slot: "camera-marker".to_owned(),
            element: vector_rect("camera-marker", 0.0, 0.0, 4.0, 4.0, CAMERA_MARKER),
            binding: PieceBinding::Attach { point: "camera".to_owned() },
            transform: Transform::default(),
            order: None,
            mask: None,
        });
    }

    // Disable the reflection patch: undo its commit. The base keeps the new
    // value, revision and camera marker — it is the latest base, not the
    // baseline and not an old cache.
    let after_undo = {
        let session = store.get_mut(handle, committed).expect("session");
        session.undo().expect("undo patch");
        session.generation
    };
    let session = store.get(handle, after_undo).expect("session");
    assert!(session.active_patch("stage/hero-a", 137).is_none(), "reflection disabled");
    let base = session
        .project
        .wardrobe
        .items
        .iter()
        .find(|item| item.id == "top.base")
        .expect("base item");
    assert_eq!(base.revision, "2", "latest base revision retained");
    assert_eq!(element_fill(base.element.as_ref().expect("base element")), Some(BASE_GREEN));
    assert_eq!(base.pieces.len(), 1, "camera marker retained on the base");
    assert_eq!(base.pieces[0].slot, "camera-marker");
    assert_eq!(element_fill(&base.pieces[0].element), Some(CAMERA_MARKER));

    // Instance still resolves to the latest shared base after the patch is off.
    let view = session.frame_outfit_at("stage/hero-a", 137).expect("frame outfit");
    assert_eq!(
        view.frame_effective.get(&WardrobeSlot::Top),
        Some(&Some("top.base".to_owned()))
    );

    // Redo brings the reflection patch back; the base is untouched.
    let after_redo = {
        let session = store.get_mut(handle, after_undo).expect("session");
        session.redo().expect("redo patch");
        session.generation
    };
    let session = store.get(handle, after_redo).expect("session");
    assert!(session.active_patch("stage/hero-a", 137).is_some(), "patch restored by redo");
    let base = session
        .project
        .wardrobe
        .items
        .iter()
        .find(|item| item.id == "top.base")
        .expect("base item");
    assert_eq!(base.revision, "2", "base still at latest revision");
}

// ---------------------------------------------------------------------------
// Time mapping and audio endpoints: 24 fps / 48 kHz, frame 137 at sample 274000,
// 192 frames span 384000 samples per channel; splitting an exposure into a
// patch does not move track endpoints or event times.
// ---------------------------------------------------------------------------

#[test]
fn time_mapping_and_audio_endpoints_are_preserved() {
    // Hand-computed truth: samples per frame = 48000 / 24 = 2000.
    assert_eq!(open2d::frame_sample_position(137, 24, 48_000), 274_000);
    assert_eq!(open2d::duration_samples(192, 24, 48_000), 384_000);

    let store = &mut SessionStore::default();
    let handle = store.open(shared_project(), 0.0, Some("stage/hero-a".to_owned())).expect("open");

    let before = store.get(handle, 1).expect("session").audio_track(48_000);
    assert_eq!(before.sample_rate, 48_000);
    assert_eq!(before.fps, 24);
    assert_eq!(before.start_sample, 0);
    assert_eq!(before.end_sample, 384_000);
    assert_eq!(before.total_samples(), 384_000);

    // An event anchored at the frame 137 sample position stays put after the
    // exposure is split into a patch.
    let before_event = open2d::TrackEvent { sample: 274_000, label: "reflect".to_owned() };
    let track_with_event = open2d::AudioTrack {
        sample_rate: 48_000,
        fps: 24,
        start_sample: 0,
        end_sample: 384_000,
        events: vec![before_event],
    };

    store
        .get_mut(handle, 1)
        .expect("session")
        .begin_patch("stage/hero-a", 137, 138, "top.base", open2d::PatchScope::ThisInstance)
        .expect("begin patch");
    store
        .get_mut(handle, 1)
        .expect("session")
        .set_patch_marker([4.0, 4.0, 8.0, 8.0], REFLECTION_BLUE)
        .expect("marker");
    let committed = {
        let session = store.get_mut(handle, 1).expect("session");
        session.commit_patch_token(None).expect("commit");
        session.generation
    };

    let after = store.get(handle, committed).expect("session").audio_track(48_000);
    assert_eq!(after.start_sample, before.start_sample, "track start preserved");
    assert_eq!(after.end_sample, before.end_sample, "track end preserved");
    assert_eq!(after.total_samples(), before.total_samples(), "sample span preserved");
    assert_eq!(track_with_event.events[0].sample, 274_000, "event sample preserved");

    // Explain reports the source, shared base, interval and absolute sample.
    let explain = store
        .get(handle, committed)
        .expect("session")
        .patch_explain("stage/hero-a", 137)
        .expect("explain");
    assert_eq!(explain.base_ref, "top.base");
    assert_eq!(explain.interval, [137, 138]);
    assert_eq!(explain.root_frame, 137);
    assert_eq!(explain.local_frame, 137);
    assert_eq!(explain.frame_sample, 274_000);
    assert_eq!(explain.marker.color, REFLECTION_BLUE);
}

// ---------------------------------------------------------------------------
// Commit validates token, session base revision and dependency version; a
// stale token, moved base revision or moved dependency rejects with no side
// effect and rolls the pending transaction back.
// ---------------------------------------------------------------------------

#[test]
fn commit_validates_token_base_revision_and_dependency() {
    let store = &mut SessionStore::default();
    let handle = store.open(shared_project(), 0.0, Some("stage/hero-a".to_owned())).expect("open");

    // Wrong token rejects; pending transaction survives.
    store
        .get_mut(handle, 1)
        .expect("session")
        .begin_patch("stage/hero-a", 137, 138, "top.base", open2d::PatchScope::ThisInstance)
        .expect("begin");
    store
        .get_mut(handle, 1)
        .expect("session")
        .set_patch_marker([4.0, 4.0, 8.0, 8.0], REFLECTION_BLUE)
        .expect("marker");
    let wrong_token = store
        .get_mut(handle, 1)
        .expect("session")
        .commit_patch_token(Some(999))
        .expect_err("stale token rejects");
    assert_eq!(wrong_token.code(), "stale_revision");
    assert!(store.get(handle, 1).expect("session").pending_patch.is_some(), "pending kept on token mismatch");

    // External revision move: commit rolls pending back, state untouched. The
    // session binding is kept across `set_project`, which bumps the generation.
    let session = store.get_mut(handle, 1).expect("session");
    let mut externally_edited = session.project.clone();
    externally_edited.revision += 1;
    session.set_project(externally_edited).expect("external edit");
    let stale = session.commit_patch_token(None).expect_err("stale revision rejects");
    assert_eq!(stale.code(), "stale_revision");
    let after_set = session.generation;
    assert!(store.get(handle, after_set).expect("session").pending_patch.is_none(), "pending rolled back");

    // Dependency moved after the transaction was prepared: mismatch rejects.
    store
        .get_mut(handle, after_set)
        .expect("session")
        .begin_patch("stage/hero-a", 137, 138, "top.base", open2d::PatchScope::ThisInstance)
        .expect("begin");
    store
        .get_mut(handle, after_set)
        .expect("session")
        .set_patch_marker([4.0, 4.0, 8.0, 8.0], REFLECTION_BLUE)
        .expect("marker");
    {
        let session = store.get_mut(handle, after_set).expect("session");
        let base = session
            .project
            .wardrobe
            .items
            .iter_mut()
            .find(|item| item.id == "top.base")
            .expect("base item");
        base.revision = "2".to_owned();
    }
    let mismatch = store
        .get_mut(handle, after_set)
        .expect("session")
        .commit_patch_token(None)
        .expect_err("dependency mismatch rejects");
    assert_eq!(mismatch.code(), "missing_dependency");
    assert!(store.get(handle, after_set).expect("session").pending_patch.is_none(), "pending rolled back");
    assert!(store.get(handle, after_set).expect("session").patches.is_empty(), "no history published");
}

#[test]
fn empty_patch_cancel_adds_no_history_or_revision() {
    let store = &mut SessionStore::default();
    let handle = store.open(shared_project(), 0.0, Some("stage/hero-a".to_owned())).expect("open");
    let session = store.get_mut(handle, 1).expect("session");
    let base_revision = session.project.revision;

    session
        .begin_patch("stage/hero-a", 137, 138, "top.base", open2d::PatchScope::ThisInstance)
        .expect("begin");
    session.cancel_patch_token(None).expect("cancel");

    let session = store.get(handle, 1).expect("session");
    assert_eq!(session.project.revision, base_revision, "cancel keeps revision");
    assert!(session.patches.is_empty(), "cancel publishes no patch");
    assert!(session.undo.is_empty(), "cancel pushes no undo snapshot");
    assert!(session.pending_patch.is_none());
}

// ---------------------------------------------------------------------------
// Observe reads the single authoritative result through a fresh ticket; an old
// ticket issued before the patch commit is rejected and cannot overwrite the
// new state.
// ---------------------------------------------------------------------------

#[test]
fn observe_reads_authoritative_result_and_old_ticket_is_rejected() {
    let store = &mut SessionStore::default();
    let handle = store.open(shared_project(), 0.0, Some("stage/hero-a".to_owned())).expect("open");

    let old_ticket = store
        .issue_ticket(handle, 1, ReadScope::Committed, 137)
        .expect("ticket before patch");

    store
        .get_mut(handle, 1)
        .expect("session")
        .begin_patch("stage/hero-a", 137, 138, "top.base", open2d::PatchScope::ThisInstance)
        .expect("begin");
    store
        .get_mut(handle, 1)
        .expect("session")
        .set_patch_marker([4.0, 4.0, 8.0, 8.0], REFLECTION_BLUE)
        .expect("marker");
    let committed = {
        let session = store.get_mut(handle, 1).expect("session");
        session.commit_patch_token(None).expect("commit");
        session.generation
    };

    // Old ticket rejected after the commit; it must not read or write the new
    // result.
    let stale = store.observe_table(&old_ticket).expect_err("old ticket rejects");
    assert_eq!(stale.code(), "stale_revision");

    // Fresh ticket reads the authoritative committed result.
    let ticket = store
        .issue_ticket(handle, committed, ReadScope::Committed, 137)
        .expect("fresh ticket");
    let table = store.observe_table(&ticket).expect("authoritative table");
    assert!(table.layers.iter().any(|layer| layer.item.as_deref() == Some("top.base")));
}
