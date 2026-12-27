//! A0 acceptance: resident Rust session handles with generations, independent
//! committed/draft observation tickets, the Explain/Plan/Preview/Commit/Observe
//! closed loop, and the 49A §5 A0 frame-sequence and red-blue counterexamples.
//!
//! All fixtures are synthetic: numeric values, solid color rectangles and a
//! minimal topology. No artwork, example project or golden reference is read.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::session::SessionStore;
use open2d::{
    ComponentDef, Element, FixDisposition, HandFix, Layer, Project, ProjectCreateOptions, ReadScope,
    Transform, VectorShape, WardrobeItem, WardrobeSlot, WardrobeSlotDef,
};

fn solid_pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    [pixels[offset], pixels[offset + 1], pixels[offset + 2], pixels[offset + 3]]
}

fn vector_rect(id: &str, x: f32, y: f32, width: f32, height: f32, fill: [u8; 4]) -> Element {
    Element::Vector { id: id.to_owned(), shape: VectorShape::Rect { x, y, width, height }, fill, stroke: None }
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

fn role(
    id: &str,
    fps: u32,
    duration: u32,
    hand_fixes: Vec<HandFix>,
    default_outfit: BTreeMap<WardrobeSlot, Option<String>>,
) -> ComponentDef {
    ComponentDef {
        secondary: Vec::new(),
        id: id.to_owned(),
        name: id.to_owned(),
        fps,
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
        hand_fixes,
    }
}

fn stage_instance(id: &str, component: &str, offset: i32) -> Element {
    Element::Instance {
        id: id.to_owned(),
        component: component.to_owned(),
        time_offset: offset,
        transform: Transform { x: 0.0, y: 0.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    }
}

/// Outfit key sequence fixture: base A, B from frame 137, A over [145, 159).
fn sequence_project() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Sequence".to_owned(),
        width: 320,
        height: 180,
        fps: 24,
        duration_frames: 160,
        loops: false,
    })
    .expect("project create");
    project.components.push(role("role", 24, 160, Vec::new(), BTreeMap::new()));
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(stage_instance("hero", "role", 0));
    stage.elements.push(vector_rect("backdrop", 0.0, 0.0, 4.0, 4.0, [10, 10, 10, 255]));
    stage.layers.push(layer("hero-layer", 10, vec![Some("hero"); 160]));
    project.wardrobe.items = vec![
        WardrobeItem {
            id: "top.a".to_owned(),
            slot: WardrobeSlot::Top,
            element: Some(vector_rect("top-a", 0.0, 0.0, 20.0, 20.0, [200, 200, 200, 255])),
            pieces: Vec::new(),
            local_bones: Vec::new(),
            attach_points: Vec::new(),
            pivot: [0.0, 0.0],
            revision: "1".to_owned(),
        },
        WardrobeItem {
            id: "top.b".to_owned(),
            slot: WardrobeSlot::Top,
            element: Some(vector_rect("top-b", 0.0, 0.0, 20.0, 20.0, [120, 120, 120, 255])),
            pieces: Vec::new(),
            local_bones: Vec::new(),
            attach_points: Vec::new(),
            pivot: [0.0, 0.0],
            revision: "1".to_owned(),
        },
    ];
    validate_stage(&project).expect("valid sequence fixture");
    project
}

/// 32×16 project: committed red rectangle, pending draft blue rectangle.
fn red_blue_project() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "RedBlue".to_owned(),
        width: 32,
        height: 16,
        fps: 24,
        duration_frames: 2,
        loops: false,
    })
    .expect("project create");
    let fix = HandFix {
        id: "red-fix".to_owned(),
        name: "Red retouch".to_owned(),
        item: "top.red".to_owned(),
        disposition: FixDisposition::OriginalOnly,
        piece: None,
        start: 0,
        end: 2,
        points: vec![[2.0, 2.0], [30.0, 14.0]],
        color: [255, 255, 0, 255],
        width: 1.0,
    };
    project.components.push(role(
        "role",
        24,
        2,
        vec![fix],
        BTreeMap::from([(WardrobeSlot::Top, Some("top.red".to_owned()))]),
    ));
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(stage_instance("hero", "role", 0));
    stage.layers.push(layer("hero-layer", 10, vec![Some("hero"); 2]));
    project.wardrobe.items = vec![
        WardrobeItem {
            id: "top.red".to_owned(),
            slot: WardrobeSlot::Top,
            element: Some(vector_rect("top-red", 0.0, 0.0, 32.0, 16.0, [255, 0, 0, 255])),
            pieces: Vec::new(),
            local_bones: Vec::new(),
            attach_points: Vec::new(),
            pivot: [0.0, 0.0],
            revision: "1".to_owned(),
        },
        WardrobeItem {
            id: "top.blue".to_owned(),
            slot: WardrobeSlot::Top,
            element: Some(vector_rect("top-blue", 0.0, 0.0, 32.0, 16.0, [0, 0, 255, 255])),
            pieces: Vec::new(),
            local_bones: Vec::new(),
            attach_points: Vec::new(),
            pivot: [0.0, 0.0],
            revision: "1".to_owned(),
        },
    ];
    validate_stage(&project).expect("valid red-blue fixture");
    project
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

// ---------------------------------------------------------------------------
// Resident handles: open/close return to baseline; unknown handle and stale
// generation are rejected with no side effect.
// ---------------------------------------------------------------------------

#[test]
fn open_close_fifty_times_returns_to_baseline_without_leak() {
    let store = &mut SessionStore::default();
    let baseline_next = store.next_handle();
    for _ in 0..50 {
        let handle = store.open(sequence_project(), 0.0, Some("hero".to_owned())).expect("open");
        let session = store.get(handle, 1).expect("resident session");
        assert_eq!(session.handle, handle);
        store.close(handle, 1).expect("close resident session");
    }
    assert!(store.is_empty(), "all fifty sessions closed");
    assert_eq!(store.next_handle(), baseline_next, "next handle returns to baseline");
}

#[test]
fn unknown_handle_stale_generation_and_wrong_session_are_rejected() {
    let store = &mut SessionStore::default();
    let handle = store.open(red_blue_project(), 0.0, Some("hero".to_owned())).expect("open");

    // Unknown handle rejects, registry unchanged.
    let missing = store.get(999, 1).expect_err("unknown handle rejects");
    assert_eq!(missing.code(), "not_found");
    assert_eq!(store.len(), 1);

    // Stale generation rejects, resident session untouched.
    let stale = store.get(handle, 2).expect_err("old generation rejects");
    assert_eq!(stale.code(), "stale_revision");
    let session = store.get(handle, 1).expect("valid generation still resolves");
    assert_eq!(session.generation, 1);

    // Closing with a stale generation rejects and keeps the session open.
    let close_stale = store.close(handle, 2).expect_err("stale close rejects");
    assert_eq!(close_stale.code(), "stale_revision");
    assert_eq!(store.len(), 1);

    // A ticket carrying a tampered generation cannot read the resident state.
    let mut ticket = store
        .issue_ticket(handle, 1, ReadScope::Committed, 0)
        .expect("ticket from first session");
    ticket.generation = 999;
    let cross = store.observe_table(&ticket).expect_err("tampered generation rejects");
    assert_eq!(cross.code(), "stale_revision");
}

// ---------------------------------------------------------------------------
// 49A §5 A0 frame sequence: base A, B from 137, A over [145, 159).
// ---------------------------------------------------------------------------

#[test]
fn six_point_sequence_resolves_through_resident_session() {
    let store = &mut SessionStore::default();
    let handle = store.open(sequence_project(), 0.0, Some("stage/hero".to_owned())).expect("open");
    let session = store.get_mut(handle, 1).expect("session");
    session.begin_wardrobe("stage/hero").expect("begin");
    session.equip(WardrobeSlot::Top, "top.a").expect("base A");
    session.equip_at(137, None, WardrobeSlot::Top, "top.b").expect("key 137 B");
    session.equip_at(145, Some(159), WardrobeSlot::Top, "top.a").expect("key 145 A");
    session.commit_wardrobe().expect("commit");

    let cases: [(u32, &str); 6] = [(136, "top.a"), (137, "top.b"), (144, "top.b"), (145, "top.a"), (158, "top.a"), (159, "top.b")];
    for (frame, expected) in cases {
        let view = session.frame_outfit_at("stage/hero", frame).expect("frame outfit");
        assert_eq!(
            view.frame_effective.get(&WardrobeSlot::Top),
            Some(&Some(expected.to_owned())),
            "frame {frame} effective item"
        );
    }
}

// ---------------------------------------------------------------------------
// Red-blue closed loop: committed red, draft blue, cancel red, commit equals
// last draft, undo once; old asynchronous result cannot overwrite the new state.
// ---------------------------------------------------------------------------

#[test]
fn red_blue_draft_committed_cancel_commit_undo_and_stale_ticket() {
    let store = &mut SessionStore::default();
    let handle = store.open(red_blue_project(), 0.0, Some("stage/hero".to_owned())).expect("open");

    // Pending blue draft; committed stays red.
    store
        .get_mut(handle, 1)
        .expect("session")
        .begin_wardrobe("stage/hero")
        .expect("begin draft");
    store
        .get_mut(handle, 1)
        .expect("session")
        .equip(WardrobeSlot::Top, "top.blue")
        .expect("draft blue");

    let committed_ticket = store
        .issue_ticket(handle, 1, ReadScope::Committed, 0)
        .expect("committed ticket");
    let draft_ticket = store
        .issue_ticket(handle, 1, ReadScope::Draft, 0)
        .expect("draft ticket");

    let committed = store.observe_table(&committed_ticket).expect("committed table");
    let draft = store.observe_table(&draft_ticket).expect("draft table");
    assert!(committed.layers.iter().any(|layer| layer.item.as_deref() == Some("top.red")));
    assert!(draft.layers.iter().any(|layer| layer.item.as_deref() == Some("top.blue")));

    let committed_frame = store
        .get(handle, 1)
        .expect("session")
        .render_frame_scope(ReadScope::Committed, 0)
        .expect("committed frame");
    let draft_frame = store
        .get(handle, 1)
        .expect("session")
        .render_frame_scope(ReadScope::Draft, 0)
        .expect("draft frame");
    assert_eq!(solid_pixel(&committed_frame.pixels, 32, 28, 4), RED, "committed still red");
    assert_eq!(solid_pixel(&draft_frame.pixels, 32, 28, 4), BLUE, "draft reads blue");

    // Cancel: draft discarded, committed still red with no modification.
    store.get_mut(handle, 1).expect("session").cancel_wardrobe().expect("cancel");
    let after_cancel = store
        .get(handle, 1)
        .expect("session")
        .render_frame_scope(ReadScope::Committed, 0)
        .expect("after cancel");
    assert_eq!(solid_pixel(&after_cancel.pixels, 32, 28, 4), RED, "cancel leaves committed red");

    // Commit: committed frame equals the last draft frame pixel for pixel, revision +1.
    store
        .get_mut(handle, 1)
        .expect("session")
        .begin_wardrobe("stage/hero")
        .expect("begin commit");
    store
        .get_mut(handle, 1)
        .expect("session")
        .equip(WardrobeSlot::Top, "top.blue")
        .expect("commit blue");
    let pre_commit_revision = store.get(handle, 1).expect("session").project.revision;
    let draft_before_commit = store
        .get(handle, 1)
        .expect("session")
        .render_frame_scope(ReadScope::Draft, 0)
        .expect("draft before commit");
    let old_generation = store.get(handle, 1).expect("session").generation;
    store.get_mut(handle, 1).expect("session").commit_wardrobe().expect("commit");
    let committed_gen = old_generation + 1;
    let committed_session = store.get(handle, committed_gen).expect("resident session");
    assert_eq!(committed_session.project.revision, pre_commit_revision + 1, "commit bumps revision once");
    assert!(committed_session.generation > old_generation, "commit bumps the session generation");
    let committed_after = committed_session
        .render_frame_scope(ReadScope::Committed, 0)
        .expect("committed after commit");
    assert_eq!(committed_after.pixels, draft_before_commit.pixels, "committed frame matches last draft");

    // A ticket issued before the commit is now stale: it must not read or write the new state.
    let stale_observe = store.observe_table(&draft_ticket).expect_err("old draft ticket rejects after commit");
    assert_eq!(stale_observe.code(), "stale_revision");
    let committed_now = store
        .get(handle, committed_gen)
        .expect("resident session")
        .render_frame_scope(ReadScope::Committed, 0)
        .expect("committed after stale read");
    assert_eq!(committed_now.pixels, committed_after.pixels, "stale ticket left committed state intact");

    // Undo once returns to red.
    store.get_mut(handle, committed_gen).expect("session").undo().expect("undo");
    let after_undo = store
        .get(handle, committed_gen + 1)
        .expect("session")
        .render_frame_scope(ReadScope::Committed, 0)
        .expect("after undo");
    assert_eq!(solid_pixel(&after_undo.pixels, 32, 28, 4), RED, "undo restores red");
}

#[test]
fn stale_base_revision_rolls_pending_back_without_touching_state() {
    let store = &mut SessionStore::default();
    let handle = store.open(red_blue_project(), 0.0, Some("stage/hero".to_owned())).expect("open");
    let session = store.get_mut(handle, 1).expect("session");
    session.begin_wardrobe("stage/hero").expect("begin stale");
    session.equip(WardrobeSlot::Top, "top.blue").expect("stale draft");

    let mut externally_edited = session.project.clone();
    externally_edited.revision += 1;
    session.set_project(externally_edited).expect("external edit");

    let stale = session.commit_wardrobe().expect_err("stale revision commit");
    assert_eq!(stale.code(), "stale_revision");
    assert!(session.pending.is_none(), "stale commit rolls pending back");
    assert_eq!(session.project.revision, 1, "external revision left intact");
}

// ---------------------------------------------------------------------------
// Explain / Plan: references, recompute, changed values and visible changes are
// separate readings; references are not counted as changed images.
// ---------------------------------------------------------------------------

#[test]
fn plan_reports_references_changed_values_and_visible_changes_separately() {
    let store = &mut SessionStore::default();
    let handle = store.open(red_blue_project(), 0.0, Some("stage/hero".to_owned())).expect("open");
    let session = store.get_mut(handle, 1).expect("session");
    session.begin_wardrobe("stage/hero").expect("begin");
    session.equip(WardrobeSlot::Top, "top.blue").expect("draft blue");

    let plan = session.plan("stage/hero").expect("plan");
    assert!(plan.references.iter().any(|path| path == "stage/hero"), "reference set lists the instance");
    assert!(!plan.references.is_empty(), "reference set is non-empty");

    // Actual value change: top red -> blue over the component's frames.
    assert_eq!(plan.changed_values.len(), 1, "one slot value change");
    let change = &plan.changed_values[0];
    assert_eq!(change.before, Some("top.red".to_owned()));
    assert_eq!(change.after, Some("top.blue".to_owned()));
    assert_eq!(change.frames, [0, 2]);

    // Visible changes are evaluated against the committed frame table, not the
    // reference count; here the whole 2-frame stage visibly differs.
    assert_eq!(plan.visible_changes, [[0, 2]]);
    assert!(!plan.blocked.iter().any(|issue| issue.code == "missing_piece"));

    // Reference count must equal neither changed-value count nor visible count.
    assert_ne!(plan.references.len(), plan.changed_values.len());
}

#[test]
fn explain_reports_source_mapping_and_preserves_handfix_dependency() {
    let store = &mut SessionStore::default();
    let handle = store.open(red_blue_project(), 0.0, Some("stage/hero".to_owned())).expect("open");
    let session = store.get(handle, 1).expect("session");
    let explain = session.explain("stage/hero", 0).expect("explain");

    assert_eq!(explain.instance, "stage/hero");
    assert_eq!(explain.component, "role");
    assert_eq!(explain.root_frame, 0);
    assert_eq!(explain.local_frame, 0);
    assert_eq!(explain.frame_effective.get(&WardrobeSlot::Top), Some(&Some("top.red".to_owned())));

    // The old HandFix keeps its original authored item dependency and bounded
    // disposition; it is not rewritten or deleted by the resident layer.
    assert_eq!(explain.fixes.len(), 1);
    let fix = &explain.fixes[0];
    assert_eq!(fix.item, "top.red", "fix keeps its original authored item");
    assert_eq!(fix.target_item, "top.red");
    assert_eq!(fix.disposition, "original-only");
    assert_eq!(fix.frame_range, [0, 2]);
    assert!(!fix.valid_ranges.is_empty() || !fix.invalid_ranges.is_empty(), "bounded ranges reported");
}

#[test]
fn empty_commit_adds_no_history_or_revision() {
    let store = &mut SessionStore::default();
    let handle = store.open(red_blue_project(), 0.0, Some("stage/hero".to_owned())).expect("open");
    let session = store.get_mut(handle, 1).expect("session");
    let base_revision = session.project.revision;

    // A pending transaction with no assignment and no key is a vacuum batch.
    session.begin_wardrobe("stage/hero").expect("begin");
    session.commit_wardrobe().expect("empty commit");

    assert_eq!(session.project.revision, base_revision, "empty commit keeps revision");
    assert!(session.undo.is_empty(), "empty commit pushes no undo snapshot");
    assert!(session.pending.is_none());
}
