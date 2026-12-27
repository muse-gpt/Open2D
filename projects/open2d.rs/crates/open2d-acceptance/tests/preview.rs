//! Structured wardrobe transaction preview: replacements, affected frames and fix reports.

use std::collections::BTreeMap;

use open2d::{
    ComponentDef, Element, FixDisposition, HandFix, Layer, Project, ProjectCreateOptions, Session, Transform, VectorShape,
    WardrobeItem, WardrobePreviewChange, WardrobeSlot, WardrobeSlotDef,
};

fn rect(id: &str, width: f32, height: f32, fill: [u8; 4]) -> Element {
    Element::Vector {
        id: id.to_owned(),
        shape: VectorShape::Rect { x: 0.0, y: 0.0, width, height },
        fill,
        stroke: None,
    }
}

fn layer(id: &str, order: i32, frames: Vec<Option<&str>>) -> Layer {
    Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        order,
        frames: frames.into_iter().map(|frame| frame.map(str::to_owned)).collect(),
        transform: Transform::default(),
        opacity: 1.0,
        tween: None,
        mask: None,
        binding: None,
        visible: true,
        ..Layer::default()
    }
}

fn project() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Preview".to_owned(),
        width: 64,
        height: 64,
        fps: 24,
        duration_frames: 4,
        loops: false,
    })
    .expect("project");
    let role = ComponentDef {
        secondary: Vec::new(),
        id: "role".to_owned(),
        name: "Role".to_owned(),
        fps: 24,
        duration_frames: 4,
        loops: false,
        layers: vec![layer("torso", 10, vec![Some("shape"); 4])],
        elements: vec![rect("shape", 20.0, 20.0, [200, 180, 160, 255])],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: vec![WardrobeSlotDef { slot: WardrobeSlot::Top, order: 10, transform: Transform::default() }],
        default_outfit: BTreeMap::from([(WardrobeSlot::Top, Some("outfit.short".to_owned()))]),
        skeleton: None,
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: None,
        hand_fixes: vec![HandFix {
            id: "cuff-fix".to_owned(),
            name: "Cuff retouch".to_owned(),
            item: "outfit.short".to_owned(),
            disposition: FixDisposition::Pending,
            piece: None,
            start: 1,
            end: 3,
            points: vec![[2.0, 2.0], [10.0, 2.0]],
            color: [255, 240, 180, 255],
            width: 2.0,
        }],
    };
    project.components.push(role);
    let item = |id: &str, fill: [u8; 4]| WardrobeItem {
        id: id.to_owned(),
        slot: WardrobeSlot::Top,
        element: Some(rect(id, 20.0, 20.0, fill)),
        pieces: Vec::new(),
        local_bones: Vec::new(),
        attach_points: Vec::new(),
        pivot: [0.0, 0.0],
        revision: "1".to_owned(),
    };
    project.wardrobe.items = vec![
        item("outfit.short", [180, 90, 90, 255]),
        item("outfit.wide", [90, 90, 180, 255]),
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
    stage.layers.push(layer("role-layer", 10, vec![Some("inst-a"); 4]));
    project
}

#[test]
fn preview_reports_replacements_affected_frames_and_fix_invalidations_without_mutating() {
    let mut session = Session::create(project(), 2.0, Some("stage/inst-a".to_owned())).expect("session");
    session.begin_wardrobe("stage/inst-a").expect("begin");
    session.equip_at(2, None, WardrobeSlot::Top, "outfit.wide").expect("equip at frame 2");
    let before_revision = session.project.revision;
    let before_playhead = session.playhead;
    let before_selection = session.selection.clone();

    let preview = session.preview_wardrobe().expect("preview");
    assert_eq!(preview.instance, "stage/inst-a");
    assert_eq!(
        preview.replacements,
        vec![WardrobePreviewChange {
            slot: WardrobeSlot::Top,
            before: Some("outfit.short".to_owned()),
            after: Some("outfit.wide".to_owned()),
            frames: [2, 4],
        }]
    );
    assert_eq!(preview.affected_frames, vec![[2, 4]]);
    assert_eq!(preview.fix_reports.len(), 1);
    let fix = &preview.fix_reports[0];
    assert_eq!(fix.fix, "cuff-fix");
    assert_eq!(fix.valid_ranges, vec![[1, 2]]);
    assert_eq!(fix.invalid_ranges, vec![[2, 3]]);
    assert_eq!(fix.pending_ranges, vec![[2, 3]]);
    assert!(fix.pending);
    assert!(preview.issues.is_empty(), "{:?}", preview.issues);

    assert_eq!(session.project.revision, before_revision, "preview keeps project revision");
    assert_eq!(session.playhead, before_playhead, "preview keeps playhead");
    assert_eq!(session.selection, before_selection, "preview keeps selection");
    assert!(session.commit_wardrobe().is_ok());
    let table = open2d::evaluate(&session.project, 2).expect("frame 2");
    assert!(table.layers.iter().any(|entry| entry.key == "slot:top"), "committed draft is visible");
}

#[test]
fn preview_without_pending_transaction_is_rejected() {
    let session = Session::create(project(), 0.0, None).expect("session");
    let error = session.preview_wardrobe().expect_err("no pending transaction");
    assert_eq!(error.code(), "invalid_input");
}
