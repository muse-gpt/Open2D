//! B0 acceptance: stable instance paths, frame-aware outfit views, draft/committed
//! read scopes, token lifecycle and the red-to-blue rectangle closed loop.
//!
//! All fixtures are synthetic: numeric values, solid color rectangles and a
//! minimal topology. No artwork, example project or golden reference is read.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::session::instance_outfit;
use open2d::{
    ComponentDef, Element, FixDisposition, HandFix, Layer, Project, ProjectCreateOptions, ReadScope, Transform,
    VectorShape, WardrobeItem, WardrobeSlot, WardrobeSlotDef,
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
    loops: bool,
    hand_fixes: Vec<HandFix>,
    default_outfit: BTreeMap<WardrobeSlot, Option<String>>,
) -> ComponentDef {
    ComponentDef {
        secondary: Vec::new(),
        id: id.to_owned(),
        name: id.to_owned(),
        fps,
        duration_frames: duration,
        loops,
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
    let role = role("role", 24, 160, false, Vec::new(), BTreeMap::new());
    project.components.push(role);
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

/// 24 fps parent, 12 fps child; zero-offset hero, offset twin, looping cycler.
fn mapping_project() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Mapping".to_owned(),
        width: 320,
        height: 180,
        fps: 24,
        duration_frames: 10,
        loops: false,
    })
    .expect("project create");
    project.components.push(role("role", 12, 10, false, Vec::new(), BTreeMap::new()));
    project.components.push(role("role-loop", 12, 4, true, Vec::new(), BTreeMap::new()));
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(stage_instance("hero", "role", 0));
    stage.elements.push(stage_instance("twin", "role", 1));
    stage.elements.push(stage_instance("cycler", "role-loop", 0));
    stage.layers.push(layer("hero-layer", 10, vec![Some("hero"); 10]));
    stage.layers.push(layer("twin-layer", 20, vec![Some("twin"); 10]));
    stage.layers.push(layer("cycler-layer", 30, vec![Some("cycler"); 10]));
    validate_stage(&project).expect("valid mapping fixture");
    project
}

// ---------------------------------------------------------------------------
// B0a: path listing, consistent resolution and non-role wardrobe rejection.
// ---------------------------------------------------------------------------

#[test]
fn list_selection_exposes_role_slots_and_stage_cels() {
    let project = sequence_project();
    let entries = open2d::session::list_selection(&project);
    let by_path: BTreeMap<&str, &open2d::session::SelectionEntry> =
        entries.iter().map(|entry| (entry.path.as_str(), entry)).collect();

    let hero = by_path.get("stage/hero").expect("hero entry listed");
    assert!(hero.is_role, "hero references a role component");
    assert_eq!(hero.component.as_deref(), Some("role"));
    assert_eq!(hero.slots.len(), 1);
    assert_eq!(hero.slots[0].slot, "top");

    let backdrop = by_path.get("stage/backdrop").expect("backdrop entry listed");
    assert!(!backdrop.is_role, "a stage cel is selectable but has no wardrobe");
    assert!(backdrop.slots.is_empty());
}

#[test]
fn short_name_resolves_uniquely_and_errors_carry_candidates() {
    let project = sequence_project();
    let session = open2d::Session::create(project, 0.0, Some("hero".to_owned())).expect("short name resolves");
    assert_eq!(session.selection.as_deref(), Some("stage/hero"), "unique short name normalizes to full path");

    let unknown = open2d::Session::create(sequence_project(), 0.0, Some("answer".to_owned()))
        .expect_err("unknown short name must fail at create");
    assert_eq!(unknown.code(), "not_found");
    assert!(!unknown.candidates().is_empty(), "unknown path returns resolvable candidates");
    assert!(unknown.candidates().iter().any(|path| path == "stage/hero"));

    let missing = open2d::Session::create(sequence_project(), 0.0, Some("stage/ghost".to_owned()))
        .expect_err("missing full path must fail at create");
    assert!(!missing.candidates().is_empty());
}

#[test]
fn non_role_selection_is_allowed_but_rejects_wardrobe_with_candidates() {
    let project = sequence_project();
    let mut session = open2d::Session::create(project, 0.0, None).expect("session");
    let entry = session.select(Some("stage/backdrop".to_owned())).expect("select backdrop");
    assert!(!entry.is_role);

    let begin = session.begin_wardrobe("stage/backdrop").expect_err("cel cannot open wardrobe");
    assert_eq!(begin.code(), "invalid_input");
    assert!(begin.candidates().iter().any(|path| path == "stage/hero"), "role candidates returned");

    let frame = session.frame_outfit_at("stage/backdrop", 0).expect_err("cel has no frame outfit");
    assert!(frame.candidates().iter().any(|path| path == "stage/hero"));
}

// ---------------------------------------------------------------------------
// B0a: base outfit, frame-effective outfit, source keys and frame mapping.
// ---------------------------------------------------------------------------

#[test]
fn six_point_sequence_splits_base_from_frame_effective() {
    let project = sequence_project();
    let mut session = open2d::Session::create(project, 0.0, Some("stage/hero".to_owned())).expect("session");
    session.begin_wardrobe("stage/hero").expect("begin");
    session.equip(WardrobeSlot::Top, "top.a").expect("base assignment A");
    session.equip_at(137, None, WardrobeSlot::Top, "top.b").expect("key 137 B");
    session.equip_at(145, Some(159), WardrobeSlot::Top, "top.a").expect("key 145 A");
    session.commit_wardrobe().expect("commit");

    // Legacy base view keeps its original semantic: assignment over defaults.
    let legacy = instance_outfit(&session.project, "stage/hero").expect("legacy outfit");
    assert_eq!(legacy.effective.get(&WardrobeSlot::Top), Some(&Some("top.a".to_owned())));

    let cases: [(u32, &str, &str, Option<u32>, Option<u32>); 6] = [
        (136, "top.a", "assignment", None, None),
        (137, "top.b", "key", Some(137), None),
        (144, "top.b", "key", Some(137), None),
        (145, "top.a", "key", Some(145), Some(159)),
        (158, "top.a", "key", Some(145), Some(159)),
        (159, "top.b", "key", Some(137), None),
    ];
    for (frame, expected, source_kind, source_frame, source_end) in cases {
        let view = session.frame_outfit_at("stage/hero", frame).expect("frame outfit");
        assert_eq!(view.base.get(&WardrobeSlot::Top), Some(&Some("top.a".to_owned())), "base stays A at frame {frame}");
        assert_eq!(
            view.frame_effective.get(&WardrobeSlot::Top),
            Some(&Some(expected.to_owned())),
            "frame {frame} effective item"
        );
        assert_eq!(view.root_frame, frame);
        assert_eq!(view.local_frame, frame, "same fps, zero offset: local frame equals root frame");
        let source = view.sources.get(&WardrobeSlot::Top).expect("slot source");
        assert_eq!(source.kind, source_kind, "frame {frame} source kind");
        assert_eq!(source.frame, source_frame);
        assert_eq!(source.end, source_end);
        let range = source.range.expect("source range");
        assert!(frame >= range[0] && frame < range[1], "frame {frame} lies in source range {range:?}");
    }
}

#[test]
fn child_frame_mapping_covers_offset_loop_and_sibling_phase() {
    let project = mapping_project();
    let session = open2d::Session::create(project, 0.0, None).expect("session");

    // 24 fps parent, 12 fps child, zero offset: floor(root * 12 / 24) = floor(root / 2).
    let zero: [(u32, u32); 5] = [(4, 2), (5, 2), (6, 3), (7, 3), (8, 4)];
    for (root, local) in zero {
        let view = session.frame_outfit_at("stage/hero", root).expect("hero view");
        assert_eq!(view.local_frame, local, "zero-offset hero root {root}");
        assert_eq!(view.offset, 0);
    }

    // Offset 1 shifts the local frame; sibling stays out of phase.
    let twin = session.frame_outfit_at("stage/twin", 4).expect("twin view");
    assert_eq!(twin.local_frame, 3, "offset 1: root 4 maps to local 3");
    assert_eq!(twin.offset, 1);
    let twin8 = session.frame_outfit_at("stage/twin", 8).expect("twin view");
    assert_eq!(twin8.local_frame, 5, "offset 1: root 8 maps to local 5");

    // Looping child wraps with rem_euclid over its 4-frame duration.
    let cycler = session.frame_outfit_at("stage/cycler", 9).expect("cycler view");
    assert_eq!(cycler.local_frame, 0, "loop wrap: floor(9/2)=4 rem_euclid 4 = 0");
}

// ---------------------------------------------------------------------------
// B0b: draft/committed read separation, lifecycle and no draft leak.
// ---------------------------------------------------------------------------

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
        false,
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

#[test]
fn draft_reads_blue_while_committed_stays_red_then_cancel_commit_undo() {
    let project = red_blue_project();
    let mut session = open2d::Session::create(project, 0.0, Some("stage/hero".to_owned())).expect("session");

    // Pending blue draft.
    session.begin_wardrobe("stage/hero").expect("begin draft");
    session.equip(WardrobeSlot::Top, "top.blue").expect("draft blue");

    let committed = session.render_frame_scope(ReadScope::Committed, 0).expect("committed frame");
    let draft = session.render_frame_scope(ReadScope::Draft, 0).expect("draft frame");
    assert_eq!(solid_pixel(&committed.pixels, 32, 28, 4), RED, "committed still red");
    assert_eq!(solid_pixel(&draft.pixels, 32, 28, 4), BLUE, "draft reads blue");

    let committed_table = session.frame_table_scope(ReadScope::Committed, 0).expect("committed table");
    let draft_table = session.frame_table_scope(ReadScope::Draft, 0).expect("draft table");
    assert!(committed_table.layers.iter().any(|layer| layer.item.as_deref() == Some("top.red")));
    assert!(draft_table.layers.iter().any(|layer| layer.item.as_deref() == Some("top.blue")));

    let committed_hit = session.hit_test_scope(ReadScope::Committed, 0, 16.0, 8.0).expect("committed hit");
    let draft_hit = session.hit_test_scope(ReadScope::Draft, 0, 16.0, 8.0).expect("draft hit");
    assert_eq!(committed_hit.is_some(), draft_hit.is_some(), "hit presence matches across scopes");

    let committed_report = session.hand_fix_report_scope("stage/hero", "red-fix", ReadScope::Committed).expect("committed report");
    let draft_report = session.hand_fix_report_scope("stage/hero", "red-fix", ReadScope::Draft).expect("draft report");
    assert_eq!(committed_report.item, "top.red");
    assert_eq!(draft_report.instance, committed_report.instance);

    // Save and publish must not carry the pending draft outfit: the reopened
    // committed project still resolves red, and no persisted assignment points
    // at the blue draft item.
    let saved = session.project.save().expect("save committed project");
    let reopened = Project::open(&saved).expect("reopen committed project");
    let reopened_outfit = instance_outfit(&reopened, "stage/hero").expect("reopened outfit");
    assert_eq!(reopened_outfit.effective.get(&WardrobeSlot::Top), Some(&Some("top.red".to_owned())));
    assert_ne!(
        reopened_outfit.assignments.get(&WardrobeSlot::Top),
        Some(&Some("top.blue".to_owned())),
        "draft assignment never persists to the committed project"
    );
    let _package = serde_json::to_string(&reopened.publish()).expect("publish package from committed project");

    // Cancel: draft discarded, committed still red.
    session.cancel_wardrobe().expect("cancel");
    assert!(session.pending.is_none());
    let after_cancel = session.render_frame_scope(ReadScope::Committed, 0).expect("after cancel");
    assert_eq!(solid_pixel(&after_cancel.pixels, 32, 28, 4), RED, "cancel leaves committed red");

    // Commit: committed frame equals the last draft frame pixel for pixel, revision +1.
    session.begin_wardrobe("stage/hero").expect("begin commit");
    session.equip(WardrobeSlot::Top, "top.blue").expect("commit blue");
    let pre_commit_revision = session.project.revision;
    let draft_before_commit = session.render_frame_scope(ReadScope::Draft, 0).expect("draft before commit");
    session.commit_wardrobe().expect("commit");
    assert_eq!(session.project.revision, pre_commit_revision + 1, "commit bumps revision once");
    let committed_after = session.render_frame_scope(ReadScope::Committed, 0).expect("committed after commit");
    assert_eq!(committed_after.pixels, draft_before_commit.pixels, "committed frame matches last draft");

    // No pending: draft scope reads the committed project.
    let draft_after_commit = session.render_frame_scope(ReadScope::Draft, 0).expect("draft after commit");
    assert_eq!(draft_after_commit.pixels, committed_after.pixels, "draft scope falls back to committed");

    // Undo once returns to red.
    session.undo().expect("undo");
    let after_undo = session.render_frame_scope(ReadScope::Committed, 0).expect("after undo");
    assert_eq!(solid_pixel(&after_undo.pixels, 32, 28, 4), RED, "undo restores red");
}

#[test]
fn token_and_revision_lifecycle_reject_stale_or_repeated_operations() {
    let project = red_blue_project();
    let mut session = open2d::Session::create(project, 0.0, Some("stage/hero".to_owned())).expect("session");

    session.begin_wardrobe("stage/hero").expect("begin");
    let token = session.pending.as_ref().expect("pending").token;

    // Wrong token rejects and leaves the pending transaction intact.
    let wrong_token = session.commit_wardrobe_token(Some(token + 1)).expect_err("stale token commit");
    assert_eq!(wrong_token.code(), "stale_revision");
    assert!(session.pending.is_some(), "mismatched token does not touch pending");

    let wrong_cancel = session.cancel_wardrobe_token(Some(token + 1)).expect_err("stale token cancel");
    assert_eq!(wrong_cancel.code(), "stale_revision");
    assert!(session.pending.is_some(), "mismatched cancel keeps pending");

    // Valid token commits once; a second commit has no pending transaction.
    session.equip(WardrobeSlot::Top, "top.blue").expect("equip");
    session.commit_wardrobe_token(Some(token)).expect("commit with token");
    assert!(session.pending.is_none());
    let repeated = session.commit_wardrobe().expect_err("repeated commit");
    assert_eq!(repeated.code(), "invalid_input");

    // Stale base revision after a project swap rolls the draft back, state intact.
    session.begin_wardrobe("stage/hero").expect("begin stale");
    session.equip(WardrobeSlot::Top, "top.blue").expect("stale draft");
    let mut externally_edited = session.project.clone();
    externally_edited.revision += 1;
    session.set_project(externally_edited).expect("external edit");
    let stale = session.commit_wardrobe().expect_err("stale revision commit");
    assert_eq!(stale.code(), "stale_revision");
    assert!(session.pending.is_none(), "stale commit rolls pending back");
    assert_eq!(session.project.revision, 2, "external revision left intact");
    let legacy = instance_outfit(&session.project, "stage/hero").expect("outfit after stale");
    assert_eq!(legacy.effective.get(&WardrobeSlot::Top), Some(&Some("top.blue".to_owned())));
}
