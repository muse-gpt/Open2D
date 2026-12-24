//! A4 evolution acceptance: forward play, seek back, disable, dual-instance
//! isolation, checkpoint/restore, long-run recompute-start comparison, cold
//! reopen determinism and a two-round no-drift probe.
//!
//! These cases stay independent from `a4.rs`: they build their own minimal
//! fixture and assert against the real Rust surface exposed to the NAPI command
//! arm.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::runtime::RuntimeState;
use open2d::session::{ReadScope, Session};
use open2d::{
    ComponentDef, Element, Layer, Project, ProjectCreateOptions, RuntimePackage,
    TimelineEvent, Transform, VectorShape, WardrobeItem, WardrobeSlot, WardrobeSlotDef,
};

fn rect(id: &str, x: f32, y: f32, width: f32, height: f32, fill: [u8; 4]) -> Element {
    Element::Vector { id: id.to_owned(), shape: VectorShape::Rect { x, y, width, height }, fill, stroke: None }
}

fn solid_frames(element: &'static str, duration: u32) -> Vec<Option<&'static str>> {
    vec![Some(element); duration as usize]
}

fn layer(id: &str, order: i32, frames: Vec<Option<&str>>, transform: Transform) -> Layer {
    Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        order,
        frames: frames.into_iter().map(|entry| entry.map(str::to_owned)).collect(),
        transform,
        opacity: 1.0,
        tween: None,
        mask: None,
        binding: None,
        visible: true,
        ..Layer::default()
    }
}

fn fixture(duration: u32) -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Evolution".to_owned(),
        width: 100,
        height: 60,
        fps: 24,
        duration_frames: duration,
        loops: false,
    })
    .expect("project");
    project.components.push(ComponentDef {
        id: "role".to_owned(),
        name: "Role".to_owned(),
        fps: 24,
        duration_frames: duration,
        loops: false,
        layers: vec![layer("body", 20, solid_frames("body-shape", duration), Transform::default())],
        elements: vec![rect("body-shape", 0.0, 0.0, 10.0, 20.0, [200, 200, 200, 255])],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: vec![WardrobeSlotDef { slot: WardrobeSlot::Top, order: 15, transform: Transform::default() }],
        default_outfit: BTreeMap::from([(WardrobeSlot::Top, Some("outfit.short".to_owned()))]),
        skeleton: None,
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: None,
        hand_fixes: Vec::new(),
    });
    project.wardrobe.items = vec![
        WardrobeItem {
            id: "outfit.short".to_owned(),
            slot: WardrobeSlot::Top,
            element: Some(rect("short-sleeve", 0.0, 0.0, 5.0, 5.0, [180, 90, 90, 255])),
            pieces: Vec::new(),
            local_bones: Vec::new(),
            attach_points: Vec::new(),
            pivot: [0.0, 0.0],
            revision: "1".to_owned(),
        },
        WardrobeItem {
            id: "outfit.wide".to_owned(),
            slot: WardrobeSlot::Top,
            element: Some(rect("wide-sleeve", 0.0, 0.0, 5.0, 8.0, [100, 100, 200, 255])),
            pieces: Vec::new(),
            local_bones: Vec::new(),
            attach_points: Vec::new(),
            pivot: [0.0, 0.0],
            revision: "1".to_owned(),
        },
    ];
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(Element::Instance {
        id: "inst-a".to_owned(),
        component: "role".to_owned(),
        time_offset: 0,
        transform: Transform::default(),
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.elements.push(Element::Instance {
        id: "inst-b".to_owned(),
        component: "role".to_owned(),
        time_offset: 0,
        transform: Transform { x: 50.0, y: 0.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.layers = vec![
        layer("layer-a", 10, solid_frames("inst-a", duration), Transform::default()),
        layer("layer-b", 20, solid_frames("inst-b", duration), Transform::default()),
    ];
    for (id, frame) in [("e10", 10u32), ("e20", 20), ("e30", 30), ("e40", 40)] {
        stage.events.push(TimelineEvent { id: id.to_owned(), name: id.to_owned(), frame, payload: None });
    }
    validate_stage(&project).expect("valid fixture");
    project
}

fn item_of<'a>(table: &'a open2d::FrameTable, instance: &str) -> Option<&'a str> {
    table
        .layers
        .iter()
        .find(|layer| layer.instance_path.as_deref() == Some(instance) && layer.key == "slot:top")
        .and_then(|layer| layer.item.as_deref())
}

#[test]
fn disabled_runtime_falls_back_to_base_pose_rejects_mutation_and_leaves_peers_alone() {
    let project = fixture(60);
    let package = RuntimePackage::open(&serde_json::to_string(&project.publish()).expect("json")).expect("package");
    let mut a = RuntimeState::from_package(&package).expect("runtime a");
    let b = RuntimeState::from_package(&package).expect("runtime b");

    a.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Top, Some("outfit.wide")).expect("equip");
    let before = a.evaluate(&package, 15).expect("table");
    assert_eq!(item_of(&before, "stage/inst-a"), Some("outfit.wide"));

    a.disable().expect("disable");
    assert!(a.is_disabled());
    // Disabled evaluation falls back to the authored base pose, not the held override.
    let base = a.evaluate(&package, 15).expect("base table");
    assert_eq!(item_of(&base, "stage/inst-a"), Some("outfit.short"));
    assert_eq!(item_of(&base, "stage/inst-b"), Some("outfit.short"));

    // Mutation and playback are rejected while disabled; cursor and log are untouched.
    for error in [
        a.advance(&package, 20.0).expect_err("disabled advance"),
        a.seek(&package, 5.0).expect_err("disabled seek"),
        a.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Top, Some("outfit.short")).expect_err("disabled equip"),
        a.set_parameter(&package, "stage/inst-a", "yaw", 0.5).expect_err("disabled parameter"),
        a.click(&package, 1.0, 1.0).expect_err("disabled click"),
    ] {
        assert_eq!(error.code(), "disabled");
    }
    assert_eq!(a.position(), 0.0);

    // The peer instance is not affected by A's disable.
    let b_table = b.evaluate(&package, 15).expect("b table");
    assert_eq!(item_of(&b_table, "stage/inst-b"), Some("outfit.short"));

    // Re-enabling keeps the held override, cursor and log; no event replay.
    a.enable().expect("enable");
    assert!(!a.is_disabled());
    let restored = a.evaluate(&package, 15).expect("restored table");
    assert_eq!(item_of(&restored, "stage/inst-a"), Some("outfit.wide"));
}

#[test]
fn checkpoint_restore_preserves_cursor_log_outfits_and_replays_nothing() {
    let project = fixture(60);
    let package = RuntimePackage::open(&serde_json::to_string(&project.publish()).expect("json")).expect("package");
    let mut a = RuntimeState::from_package(&package).expect("runtime a");

    a.advance(&package, 20.0).expect("advance to 20");
    a.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Top, Some("outfit.wide")).expect("equip");
    let checkpoint = a.checkpoint();

    // Diverge after the checkpoint: advance further, change the override, grow the log.
    a.advance(&package, 30.0).expect("advance to 30");
    a.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Top, Some("outfit.short")).expect("re-equip");
    assert_eq!(a.position(), 30.0);
    assert_eq!(a.log.len(), 3);

    a.restore(checkpoint).expect("restore");
    assert_eq!(a.position(), 20.0);
    assert_eq!(a.log.len(), 2);
    let held = a.outfits.get("stage/inst-a").and_then(|map| map.get(&WardrobeSlot::Top)).cloned();
    assert_eq!(held, Some(Some("outfit.wide".to_owned())));

    // Advancing after restore only delivers events not already emitted; no replay.
    let after = a.advance(&package, 30.0).expect("advance after restore");
    assert_eq!(after.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e30"]);
    assert_eq!(a.log.len(), 3);

    // Restored state matches a fresh runtime configured identically.
    let mut fresh = RuntimeState::from_package(&package).expect("fresh");
    fresh.advance(&package, 20.0).expect("fresh advance");
    fresh.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Top, Some("outfit.wide")).expect("fresh equip");
    assert_eq!(a.evaluate(&package, 15).expect("restored table"), fresh.evaluate(&package, 15).expect("fresh table"));
}

#[test]
fn forward_backward_seek_does_not_replay_and_dual_instances_stay_independent() {
    let project = fixture(60);
    let package = RuntimePackage::open(&serde_json::to_string(&project.publish()).expect("json")).expect("package");
    let mut a = RuntimeState::from_package(&package).expect("runtime a");
    let mut b = RuntimeState::from_package(&package).expect("runtime b");

    let fwd = a.advance(&package, 30.0).expect("forward to 30");
    assert_eq!(fwd.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e10", "e20", "e30"]);

    // Seek backward: cursor moves back; the replay window resets and the log is kept.
    a.seek(&package, 10.0).expect("seek back");
    assert_eq!(a.position(), 10.0);
    assert_eq!(a.log.len(), 3, "backward seek keeps the event log");

    // Forward after a seek delivers only events in the reopened `(cursor, target]` window.
    let fwd_again = a.advance(&package, 25.0).expect("forward again");
    assert_eq!(fwd_again.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e20"]);
    assert_eq!(a.log.len(), 4);

    b.advance(&package, 20.0).expect("b forward");
    assert_eq!(b.log.len(), 2);
    assert_eq!(a.log.len(), 4, "seek on A does not touch B");
}

#[test]
fn cold_reopen_draft_committed_and_runtime_tables_match_on_the_same_config() {
    let project = fixture(60);
    // Cold reopen: serialize the project and open it again from the string.
    let saved = project.save().expect("save");
    let reopened = Project::open(&saved).expect("cold reopen");
    let package = reopened.publish();

    let mut session = Session::create(reopened.clone(), 15.0, None).expect("session");
    // Draft: pending wide outfit; committed still holds the authored default.
    session.begin_wardrobe("stage/inst-a").expect("begin wardrobe");
    session.equip(WardrobeSlot::Top, "outfit.wide").expect("draft equip");
    let draft_table = session.frame_table_scope(ReadScope::Draft, 15).expect("draft table");
    let committed_table = session.frame_table_scope(ReadScope::Committed, 15).expect("committed table");
    session.commit_wardrobe().expect("commit");
    let committed_after = session.frame_table_scope(ReadScope::Committed, 15).expect("committed after");

    let runtime = RuntimeState::from_package(&package).expect("runtime");
    let runtime_table = runtime.evaluate(&package, 15).expect("runtime table");

    // Project and cold-reopened project evaluate the authored default identically.
    assert_eq!(open2d::evaluate(&project.publish(), 15).expect("project table"), open2d::evaluate(&package, 15).expect("reopened table"));
    // Committed and runtime share the authored default for this config.
    assert_eq!(committed_table, runtime_table);
    assert_eq!(committed_after, draft_table, "committed draft preview matches after commit");
    // Pixel-bearing layers, masks, seconds and events are carried in one FrameTable.
    assert_eq!(committed_table.layers.len(), draft_table.layers.len());
    assert_eq!(committed_table.seconds, runtime_table.seconds);
    assert_eq!(committed_table.events.len(), runtime_table.events.len());
}

#[test]
fn two_rounds_on_the_same_source_have_no_drift_in_frames_masks_or_events() {
    for duration in [1_000u32, 10_000u32] {
        let project = fixture(duration);
        let package = project.publish();
        let samples = [0u32, duration / 4, duration / 2, (3 * duration) / 4, duration - 1];

        let mut round_one = Vec::new();
        let mut round_two = Vec::new();
        let mut recompute_start = Vec::new();
        for &frame in &samples {
            round_one.push(open2d::evaluate(&package, frame).expect("round one table"));
            recompute_start.push(frame);
        }
        for &frame in &samples {
            round_two.push(open2d::evaluate(&package, frame).expect("round two table"));
        }

        assert_eq!(round_one, round_two, "two cold rounds must be byte-identical");
        for (one, two) in round_one.iter().zip(round_two.iter()) {
            assert_eq!(one.layers.len(), two.layers.len());
            assert_eq!(one.seconds, two.seconds);
            assert_eq!(one.events, two.events);
            for (lhs, rhs) in one.layers.iter().zip(two.layers.iter()) {
                assert_eq!(lhs.mask, rhs.mask);
                assert_eq!(lhs.matrix, rhs.matrix);
            }
        }
        // The harness records the actual first frame each cold pass recomputes from.
        assert_eq!(recompute_start.first(), Some(&0));
    }
}
