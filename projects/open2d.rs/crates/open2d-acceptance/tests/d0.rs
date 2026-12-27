//! D0 acceptance: wardrobe slots, explicit unequip, transactions and rigid attachments.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::session::instance_outfit;
use open2d::{
    ComponentDef, Element, Layer, Project, ProjectCreateOptions, Transform, VectorShape, WardrobeItem, WardrobeSlot,
    WardrobeSlotDef, WardrobeState,
};

fn solid_pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    [pixels[offset], pixels[offset + 1], pixels[offset + 2], pixels[offset + 3]]
}

fn vector_rect(id: &str, x: f32, y: f32, width: f32, height: f32, fill: [u8; 4]) -> Element {
    Element::Vector {
        id: id.to_owned(),
        shape: VectorShape::Rect { x, y, width, height },
        fill,
        stroke: None,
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

fn wardrobes() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Wardrobe".to_owned(),
        width: 80,
        height: 60,
        fps: 24,
        duration_frames: 4,
        loops: false,
    })
    .expect("project create");
    let role = ComponentDef {
        secondary: Vec::new(),
        id: "role".to_owned(),
        name: "Role".to_owned(),
        fps: 24,
        duration_frames: 4,
        loops: false,
        layers: vec![layer("body-layer", 20, vec![Some("body"); 4])],
        elements: vec![vector_rect("body", 0.0, 0.0, 10.0, 20.0, [200, 200, 200, 255])],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: vec![
            WardrobeSlotDef { slot: WardrobeSlot::BackHair, order: 10, transform: Transform::default() },
            WardrobeSlotDef { slot: WardrobeSlot::FrontHair, order: 30, transform: Transform::default() },
            WardrobeSlotDef { slot: WardrobeSlot::Hat, order: 40, transform: Transform::default() },
            WardrobeSlotDef {
                slot: WardrobeSlot::HeldItem,
                order: 50,
                transform: Transform { x: 30.0, y: 10.0, rotation: 0.0, scale: 1.0 },
            },
        ],
        default_outfit: BTreeMap::from([(WardrobeSlot::FrontHair, Some("hair.front.default".to_owned()))]),
        skeleton: None,
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: None,
        hand_fixes: Vec::new(),
    };
    project.components.push(role);
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(Element::Instance {
        id: "inst-a".to_owned(),
        component: "role".to_owned(),
        time_offset: 0,
        transform: Transform { x: 10.0, y: 10.0, rotation: 0.0, scale: 1.0 },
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
        transform: Transform { x: 50.0, y: 10.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.layers.push(layer("layer-a", 10, vec![Some("inst-a"); 4]));
    stage.layers.push(layer("layer-b", 20, vec![Some("inst-b"); 4]));
    let item = |id: &str, slot: WardrobeSlot, element: Element, pivot: [f32; 2]| WardrobeItem {
        id: id.to_owned(),
        slot,
        element: Some(element),
        pieces: Vec::new(),
        local_bones: Vec::new(),
        attach_points: Vec::new(),
        pivot,
        revision: "1".to_owned(),
    };
    project.wardrobe.items = vec![
        item(
            "hair.back.a",
            WardrobeSlot::BackHair,
            vector_rect("hair-back", 0.0, 0.0, 4.0, 20.0, [0, 0, 255, 255]),
            [0.0, 0.0],
        ),
        item(
            "hair.front.default",
            WardrobeSlot::FrontHair,
            vector_rect("hair-front-default", 0.0, 0.0, 10.0, 4.0, [255, 0, 0, 255]),
            [0.0, 0.0],
        ),
        item(
            "hair.front.b",
            WardrobeSlot::FrontHair,
            vector_rect("hair-front-b", 0.0, 0.0, 10.0, 4.0, [160, 80, 40, 255]),
            [0.0, 0.0],
        ),
        item(
            "hat.a",
            WardrobeSlot::Hat,
            vector_rect("hat-a", 0.0, 0.0, 10.0, 2.0, [0, 255, 0, 255]),
            [0.0, 0.0],
        ),
        item(
            "hat.b",
            WardrobeSlot::Hat,
            vector_rect("hat-b", 0.0, 0.0, 10.0, 2.0, [0, 128, 255, 255]),
            [0.0, 0.0],
        ),
        item(
            "item.sword",
            WardrobeSlot::HeldItem,
            vector_rect("sword", 0.0, 0.0, 2.0, 8.0, [255, 255, 0, 255]),
            [2.0, 0.0],
        ),
        item(
            "item.lantern",
            WardrobeSlot::HeldItem,
            vector_rect("lantern", 0.0, 0.0, 4.0, 4.0, [255, 128, 0, 255]),
            [0.0, 0.0],
        ),
    ];
    validate_stage(&project).expect("valid wardrobe fixture");
    project
}

fn element_wardrobe(project: &Project, instance_id: &str) -> Option<WardrobeState> {
    let stage = project.component("stage").expect("stage");
    stage.elements.iter().find_map(|element| match element {
        Element::Instance { id, wardrobe, .. } if id == instance_id => wardrobe.clone(),
        _ => None,
    })
}

fn set_slot_override(project: &mut Project, instance_id: &str, slot: WardrobeSlot, transform: Transform) {
    let stage = project.component_mut("stage").expect("stage");
    let element = stage
        .elements
        .iter_mut()
        .find(|element| element.id() == instance_id)
        .expect("instance element");
    match element {
        Element::Instance { slot_transforms, .. } => {
            slot_transforms.insert(slot, transform);
        }
        _ => panic!("instance element expected"),
    }
}

#[test]
fn equip_swap_explicit_unequip_layering_and_reopen() {
    let project = wardrobes();
    let role_before = project.component("role").expect("role").clone();
    let initial = instance_outfit(&project, "stage/inst-a").expect("outfit");
    assert!(initial.assignments.is_empty());
    assert_eq!(initial.effective.get(&WardrobeSlot::FrontHair), Some(&Some("hair.front.default".to_owned())));
    assert_eq!(initial.effective.get(&WardrobeSlot::Hat), Some(&None));

    let mut session = open2d::Session::create(project, 7.0, Some("stage/inst-a".to_owned())).expect("session");
    session.begin_wardrobe("stage/inst-a").expect("begin");
    session.equip(WardrobeSlot::BackHair, "hair.back.a").expect("back hair");
    session.equip(WardrobeSlot::FrontHair, "hair.front.b").expect("front hair swap");
    session.equip(WardrobeSlot::Hat, "hat.a").expect("hat");
    session.equip(WardrobeSlot::HeldItem, "item.sword").expect("held item");
    let committed = session.commit_wardrobe().expect("commit");
    assert!(session.pending.is_none());
    assert_eq!(session.playhead, 7.0, "commit keeps the playhead");
    assert_eq!(session.selection.as_deref(), Some("stage/inst-a"), "commit keeps the selection");
    assert_eq!(session.project.revision, 1);
    assert_eq!(committed.effective.get(&WardrobeSlot::BackHair), Some(&Some("hair.back.a".to_owned())));
    assert_eq!(committed.effective.get(&WardrobeSlot::FrontHair), Some(&Some("hair.front.b".to_owned())));
    assert_eq!(committed.effective.get(&WardrobeSlot::Hat), Some(&Some("hat.a".to_owned())));
    assert_eq!(committed.effective.get(&WardrobeSlot::HeldItem), Some(&Some("item.sword".to_owned())));
    assert_eq!(session.project.component("role").expect("role"), &role_before, "shared component source is untouched");

    let table = open2d::evaluate(&session.project, 0).expect("frame table");
    let paths: Vec<&str> = table.layers.iter().map(|layer| layer.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "stage/inst-a/slot/back-hair",
            "stage/inst-a/body-layer",
            "stage/inst-a/slot/front-hair",
            "stage/inst-a/slot/hat",
            "stage/inst-a/slot/held-item",
            "stage/inst-b/body-layer",
            "stage/inst-b/slot/front-hair",
        ],
        "back hair draws behind body, front hair and hat in front, held item last"
    );
    let items: Vec<Option<&str>> = table.layers.iter().map(|layer| layer.item.as_deref()).collect();
    assert_eq!(
        items,
        vec![
            Some("hair.back.a"),
            None,
            Some("hair.front.b"),
            Some("hat.a"),
            Some("item.sword"),
            None,
            Some("hair.front.default"),
        ],
        "instance B keeps its inherited default outfit"
    );
    let slots: Vec<Option<WardrobeSlot>> = table.layers.iter().map(|layer| layer.slot).collect();
    assert_eq!(
        slots,
        vec![
            Some(WardrobeSlot::BackHair),
            None,
            Some(WardrobeSlot::FrontHair),
            Some(WardrobeSlot::Hat),
            Some(WardrobeSlot::HeldItem),
            None,
            Some(WardrobeSlot::FrontHair),
        ]
    );

    let rendered = open2d::render_frame(&session.project, 0).expect("render");
    assert_eq!(solid_pixel(&rendered.pixels, 80, 11, 20), [200, 200, 200, 255], "body covers back hair");
    assert_eq!(solid_pixel(&rendered.pixels, 80, 11, 11), [0, 255, 0, 255], "hat draws over front hair and body");
    assert_eq!(solid_pixel(&rendered.pixels, 80, 11, 12), [160, 80, 40, 255], "swapped front hair draws over body");
    assert_eq!(solid_pixel(&rendered.pixels, 80, 39, 22), [255, 255, 0, 255], "rigid held item lands at its slot");

    // Swap hat and explicitly unequip both hair slots; unspecified held item stays.
    session.begin_wardrobe("stage/inst-a").expect("begin swap");
    session.equip(WardrobeSlot::Hat, "hat.b").expect("swap hat");
    let unequipped = session.unequip(WardrobeSlot::FrontHair).expect("unequip front hair");
    assert_eq!(unequipped.assignments.get(&WardrobeSlot::FrontHair), Some(&None));
    assert_eq!(unequipped.effective.get(&WardrobeSlot::FrontHair), Some(&None));
    session.unequip(WardrobeSlot::BackHair).expect("unequip back hair");
    let committed = session.commit_wardrobe().expect("commit swap");
    assert_eq!(committed.effective.get(&WardrobeSlot::Hat), Some(&Some("hat.b".to_owned())));
    assert_eq!(committed.effective.get(&WardrobeSlot::FrontHair), Some(&None));
    assert_eq!(committed.effective.get(&WardrobeSlot::BackHair), Some(&None));
    assert_eq!(committed.effective.get(&WardrobeSlot::HeldItem), Some(&Some("item.sword".to_owned())));

    // Explicit unequip is distinct from unspecified: instance A has a null key,
    // instance B has no key and inherits the default front hair.
    let state_a = element_wardrobe(&session.project, "inst-a").expect("instance A state");
    assert_eq!(state_a.assignments.get(&WardrobeSlot::FrontHair), Some(&None));
    assert_eq!(state_a.assignments.get(&WardrobeSlot::BackHair), Some(&None));
    let state_b = element_wardrobe(&session.project, "inst-b");
    assert!(state_b.is_none() || state_b.as_ref().is_some_and(|state| state.assignments.is_empty()));
    let outfit_b = instance_outfit(&session.project, "stage/inst-b").expect("outfit B");
    assert_eq!(outfit_b.effective.get(&WardrobeSlot::FrontHair), Some(&Some("hair.front.default".to_owned())));
    assert!(outfit_b.assignments.is_empty());

    let json_value = serde_json::to_value(&session.project).expect("project json");
    let assignments_a = &json_value["components"][0]["elements"][0]["wardrobe"]["assignments"];
    assert!(assignments_a["front-hair"].is_null(), "explicit unequip serializes as null");
    assert!(assignments_a["back-hair"].is_null());
    assert!(assignments_a.get("hat").is_some());
    let assignments_b = json_value["components"][0]["elements"][1].get("wardrobe");
    assert!(assignments_b.is_none() || assignments_b.unwrap()["assignments"].as_object().is_none_or(|map| map.is_empty()));

    // Save, reopen, and compare outfit and frame tables.
    let saved = session.project.save().expect("save");
    let reopened = Project::open(&saved).expect("reopen");
    assert_eq!(reopened, session.project);
    assert_eq!(
        instance_outfit(&reopened, "stage/inst-a").expect("outfit reopened"),
        instance_outfit(&session.project, "stage/inst-a").expect("outfit original")
    );
    for frame in 0..4 {
        assert_eq!(
            open2d::evaluate(&reopened, frame).expect("reopened table"),
            open2d::evaluate(&session.project, frame).expect("original table"),
            "frame {frame} keeps wardrobe draw order and items"
        );
    }
}

#[test]
fn cancel_and_stale_commit_roll_back_without_moving_playhead_or_selection() {
    let project = wardrobes();
    let mut session = open2d::Session::create(project, 7.0, Some("stage/inst-a".to_owned())).expect("session");
    session.begin_wardrobe("stage/inst-a").expect("begin baseline");
    session.equip(WardrobeSlot::BackHair, "hair.back.a").expect("baseline back hair");
    session.commit_wardrobe().expect("baseline commit");
    assert_eq!(session.project.revision, 1);
    let previous_outfit = instance_outfit(&session.project, "stage/inst-a").expect("previous outfit");
    let previous_state = element_wardrobe(&session.project, "inst-a");

    // Cancel restores the previous outfit and leaves playhead and selection alone.
    session.begin_wardrobe("stage/inst-a").expect("begin cancel");
    session.equip(WardrobeSlot::Hat, "hat.a").expect("draft hat");
    session.unequip(WardrobeSlot::BackHair).expect("draft unequip");
    let cancelled = session.cancel_wardrobe().expect("cancel");
    assert_eq!(cancelled, previous_outfit, "cancel returns the previous outfit");
    assert!(session.pending.is_none());
    assert_eq!(session.project.revision, 1, "cancel never bumps the revision");
    assert_eq!(element_wardrobe(&session.project, "inst-a"), previous_state);
    assert_eq!(session.playhead, 7.0);
    assert_eq!(session.selection.as_deref(), Some("stage/inst-a"));

    // A stale revision rolls the transaction back and changes nothing.
    session.begin_wardrobe("stage/inst-a").expect("begin stale");
    session.equip(WardrobeSlot::Hat, "hat.a").expect("stale draft hat");
    let mut externally_edited = session.project.clone();
    externally_edited.revision += 1;
    session.set_project(externally_edited).expect("external edit");
    let error = session.commit_wardrobe().expect_err("stale commit must fail");
    assert_eq!(error.code(), "stale_revision");
    assert!(session.pending.is_none(), "stale commit rolls the pending transaction back");
    assert_eq!(session.project.revision, 2, "the external revision is left intact");
    assert_eq!(session.playhead, 7.0, "stale rollback keeps the playhead");
    assert_eq!(session.selection.as_deref(), Some("stage/inst-a"), "stale rollback keeps selection");
    let after = instance_outfit(&session.project, "stage/inst-a").expect("outfit after stale");
    assert_eq!(after, previous_outfit, "stale rollback restores the previous outfit");
    assert_eq!(element_wardrobe(&session.project, "inst-a"), previous_state);
}

#[test]
fn instances_sharing_a_component_stay_independent() {
    let project = wardrobes();
    let role_before = project.component("role").expect("role").clone();
    let b_before: Vec<_> = open2d::evaluate(&project, 0)
        .expect("table before")
        .layers
        .into_iter()
        .filter(|layer| layer.instance_path.as_deref() == Some("stage/inst-b"))
        .collect();
    let mut session = open2d::Session::create(project, 0.0, Some("stage/inst-a".to_owned())).expect("session");
    session.begin_wardrobe("stage/inst-a").expect("begin");
    session.equip(WardrobeSlot::HeldItem, "item.sword").expect("sword");
    session.equip(WardrobeSlot::Hat, "hat.a").expect("hat");
    session.commit_wardrobe().expect("commit");
    assert_eq!(session.project.component("role").expect("role"), &role_before);
    let table = open2d::evaluate(&session.project, 0).expect("table after");
    let b_after: Vec<_> = table
        .layers
        .into_iter()
        .filter(|layer| layer.instance_path.as_deref() == Some("stage/inst-b"))
        .collect();
    assert_eq!(b_before, b_after, "changing instance A leaves instance B identical");
    let b_outfit = instance_outfit(&session.project, "stage/inst-b").expect("outfit B");
    assert_eq!(b_outfit.assignments, BTreeMap::new());
    let a_outfit = instance_outfit(&session.project, "stage/inst-a").expect("outfit A");
    assert_eq!(a_outfit.effective.get(&WardrobeSlot::HeldItem), Some(&Some("item.sword".to_owned())));
    assert_eq!(b_outfit.effective.get(&WardrobeSlot::HeldItem), Some(&None));

    let saved = session.project.save().expect("save");
    let reopened = Project::open(&saved).expect("reopen");
    assert_eq!(instance_outfit(&reopened, "stage/inst-a").expect("reopened A"), a_outfit);
    assert_eq!(instance_outfit(&reopened, "stage/inst-b").expect("reopened B"), b_outfit);
}

#[test]
fn rigid_held_item_follows_its_slot_transform() {
    let mut project = wardrobes();
    set_slot_override(
        &mut project,
        "inst-a",
        WardrobeSlot::HeldItem,
        Transform { x: 30.0, y: 10.0, rotation: 90.0, scale: 1.0 },
    );
    let mut session = open2d::Session::create(project, 0.0, Some("stage/inst-a".to_owned())).expect("session");
    session.begin_wardrobe("stage/inst-a").expect("begin");
    session.equip(WardrobeSlot::BackHair, "hair.back.a").expect("back hair");
    session.equip(WardrobeSlot::FrontHair, "hair.front.default").expect("front hair");
    session.equip(WardrobeSlot::Hat, "hat.a").expect("hat");
    session.equip(WardrobeSlot::HeldItem, "item.sword").expect("held item");
    session.commit_wardrobe().expect("commit");

    let table = open2d::evaluate(&session.project, 0).expect("frame table");
    let held = table
        .layers
        .iter()
        .find(|layer| layer.instance_path.as_deref() == Some("stage/inst-a") && layer.slot == Some(WardrobeSlot::HeldItem))
        .expect("held item layer");
    assert_eq!(held.item.as_deref(), Some("item.sword"));
    let expected_matrix = [0.0_f32, 1.0, -1.0, 0.0, 40.0, 18.0];
    for (index, (actual, expected)) in held.matrix.iter().zip(expected_matrix.iter()).enumerate() {
        assert!(
            (actual - expected).abs() < 1e-4,
            "matrix component {index} of T(10,10) * T(30,10) * R(90) * T(-2,0): got {} expected {}",
            held.matrix[index],
            expected
        );
    }
    assert!((held.rotation - 90.0).abs() < 1e-4, "item rotation follows slot rotation");
    assert!((held.scale - 1.0).abs() < 1e-4);
    assert!((held.x - 40.0).abs() < 1e-4 && (held.y - 18.0).abs() < 1e-4);

    // Applying the matrix: pivot (2, 0) lands on the slot attach point
    // (30, 10) + instance (10, 10) = (40, 20); a unit step along item X maps
    // to a unit step along world Y, a rigid rotation.
    let apply = |matrix: [f32; 6], point: [f32; 2]| -> [f32; 2] {
        [
            matrix[0] * point[0] + matrix[2] * point[1] + matrix[4],
            matrix[1] * point[0] + matrix[3] * point[1] + matrix[5],
        ]
    };
    let anchor = apply(held.matrix, [2.0, 0.0]);
    assert!((anchor[0] - 40.0).abs() < 1e-4 && (anchor[1] - 20.0).abs() < 1e-4, "anchor lands on slot attach");
    let tip = apply(held.matrix, [3.0, 0.0]);
    assert!((tip[0] - 40.0).abs() < 1e-4 && (tip[1] - 21.0).abs() < 1e-4, "local +X rotates to world +Y");
    let side = apply(held.matrix, [2.0, 1.0]);
    assert!((side[0] - 39.0).abs() < 1e-4 && (side[1] - 20.0).abs() < 1e-4, "local +Y rotates to world -X");
    let distance = ((tip[0] - side[0]).powi(2) + (tip[1] - side[1]).powi(2)).sqrt();
    assert!((distance - 2.0_f32.sqrt()).abs() < 1e-4, "rigid transform preserves distances");

    let paths: Vec<&str> = table
        .layers
        .iter()
        .filter(|layer| layer.instance_path.as_deref() == Some("stage/inst-a"))
        .map(|layer| layer.layer.as_str())
        .collect();
    assert_eq!(
        paths,
        vec!["slot:back-hair", "body-layer", "slot:front-hair", "slot:hat", "slot:held-item"],
        "rigid item keeps the slot draw order in front"
    );

    // The rendered frame places the rotated item at its rigid slot position:
    // the sword spans world x 32..40, y 18..20 after the 90 degree slot turn.
    let rendered = open2d::render_frame(&session.project, 0).expect("render");
    assert_eq!(solid_pixel(&rendered.pixels, 80, 35, 19), [255, 255, 0, 255], "rotated sword pixel");
    assert_eq!(solid_pixel(&rendered.pixels, 80, 39, 22), [0, 0, 0, 0], "unrotated sword location is empty");
}

#[test]
fn wardrobe_json_commands_round_trip() {
    let project = wardrobes();
    let project_value = serde_json::to_value(&project).expect("project value");
    let created: serde_json::Value = serde_json::from_str(
        &open2d::execute(
            &serde_json::json!({
                "cmd": "session.create",
                "project": project_value,
                "playhead": 7,
                "selection": "stage/inst-a"
            })
            .to_string(),
        )
        .expect("session create"),
    )
    .expect("json");
    let session = created["session"].clone();
    let begun: serde_json::Value = serde_json::from_str(
        &open2d::execute(&serde_json::json!({"cmd":"session.beginWardrobe","session":session,"instance":"stage/inst-a"}).to_string())
            .expect("begin"),
    )
    .expect("json");
    let session = begun["session"].clone();
    let equipped: serde_json::Value = serde_json::from_str(
        &open2d::execute(
            &serde_json::json!({"cmd":"session.equip","session":session,"slot":"hat","item":"hat.a"}).to_string(),
        )
        .expect("equip"),
    )
    .expect("json");
    let session = equipped["session"].clone();
    let committed: serde_json::Value = serde_json::from_str(
        &open2d::execute(&serde_json::json!({"cmd":"session.commitWardrobe","session":session}).to_string())
            .expect("commit"),
    )
    .expect("json");
    assert_eq!(committed["outfit"]["effective"]["hat"], "hat.a");
    assert_eq!(committed["session"]["playhead"], 7.0);
    assert_eq!(committed["session"]["selection"], "stage/inst-a");
    let project: Project = serde_json::from_value(committed["session"]["project"].clone()).expect("project");
    assert_eq!(instance_outfit(&project, "stage/inst-a").expect("outfit").effective.get(&WardrobeSlot::Hat), Some(&Some("hat.a".to_owned())));
}
