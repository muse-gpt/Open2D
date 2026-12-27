//! A4 / X1 acceptance: runtime publishing, validation, embedding, instance
//! independence, destruction and version/dependency rejection.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::runtime::RuntimeState;
use open2d::{
    AttachPointDef, BitmapAsset, BoneDef, ComponentDef, DrawOrderConstraint, DrawSlotDef, Element, GarmentPiece, HandFix,
    Layer, LayerBinding, LocalBoneDef, Mask, OutfitKey, ParametricDef, ParametricElementKey, ParametricLayerDef,
    ParametricViewDef, ParameterDef, PieceBinding, Project, ProjectCreateOptions, PublishOptions, RuntimePackage,
    SkeletonDef, TimelineEvent, Transform, VectorShape, ViewPiece, WardrobeItem, WardrobeSlot, WardrobeSlotDef, WardrobeState,
};

fn rect(id: &str, x: f32, y: f32, width: f32, height: f32, fill: [u8; 4]) -> Element {
    Element::Vector { id: id.to_owned(), shape: VectorShape::Rect { x, y, width, height }, fill, stroke: None }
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

fn solid_frames(element: &'static str, duration: u32) -> Vec<Option<&'static str>> {
    vec![Some(element); duration as usize]
}

fn combined_project() -> Project {
    let duration = 192u32;
    let mut project = Project::create(ProjectCreateOptions {
        name: "A4 Combined".to_owned(),
        width: 240,
        height: 140,
        fps: 24,
        duration_frames: duration,
        loops: false,
    })
    .expect("project");
    let performer = ComponentDef {
        secondary: Vec::new(),
        id: "performer".to_owned(),
        name: "Performer".to_owned(),
        fps: 24,
        duration_frames: duration,
        loops: false,
        layers: vec![
            {
                let mut entry = layer("upper-arm", 10, solid_frames("upper-arm-shape", duration), Transform::default());
                entry.binding = Some(LayerBinding::Bone { bone: "upper-arm".to_owned() });
                entry
            },
            {
                let mut entry = layer("torso", 20, solid_frames("torso-shape", duration), Transform::default());
                entry.binding = Some(LayerBinding::Bone { bone: "torso".to_owned() });
                entry
            },
            layer("face", 30, solid_frames("face-shape", duration), Transform::default()),
            {
                let mut entry = layer("wrist", 25, solid_frames("wrist-shape", duration), Transform::default());
                entry.binding = Some(LayerBinding::Bone { bone: "forearm".to_owned() });
                entry
            },
        ],
        elements: vec![
            rect("upper-arm-shape", 0.0, 0.0, 8.0, 30.0, [120, 120, 200, 255]),
            rect("torso-shape", 10.0, 10.0, 30.0, 50.0, [90, 140, 90, 255]),
            rect("face-shape", 20.0, 6.0, 12.0, 14.0, [240, 200, 180, 255]),
            rect("wrist-shape", 0.0, 0.0, 6.0, 8.0, [230, 180, 140, 255]),
        ],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: vec![WardrobeSlotDef { slot: WardrobeSlot::Top, order: 15, transform: Transform::default() }],
        default_outfit: BTreeMap::from([(WardrobeSlot::Top, Some("outfit.short".to_owned()))]),
        skeleton: Some(SkeletonDef {
            bones: vec![
                BoneDef { id: "torso".to_owned(), parent: None, rest: Transform::default(), pivot: [0.0, 0.0] },
                BoneDef {
                    id: "upper-arm".to_owned(),
                    parent: Some("torso".to_owned()),
                    rest: Transform { x: 40.0, y: 30.0, rotation: 0.0, scale: 1.0 },
                    pivot: [0.0, 0.0],
                },
                BoneDef {
                    id: "forearm".to_owned(),
                    parent: Some("upper-arm".to_owned()),
                    rest: Transform { x: 0.0, y: 40.0, rotation: 0.0, scale: 1.0 },
                    pivot: [0.0, 0.0],
                },
            ],
            attach_points: vec![AttachPointDef { id: "hand".to_owned(), bone: "forearm".to_owned(), local: [0.0, 0.0] }],
            pose_keys: Vec::new(),
            weights: None,
        }),
        draw_slots: vec![
            DrawSlotDef { id: "upper-arm".to_owned(), order: 10, required: true },
            DrawSlotDef { id: "torso".to_owned(), order: 20, required: true },
            DrawSlotDef { id: "sleeve.back".to_owned(), order: 24, required: false },
            DrawSlotDef { id: "wrist".to_owned(), order: 25, required: true },
            DrawSlotDef { id: "sleeve.front".to_owned(), order: 26, required: false },
            DrawSlotDef { id: "face".to_owned(), order: 30, required: true },
        ],
        draw_order: vec![DrawOrderConstraint {
            id: "upper-behind-torso".to_owned(),
            before: "upper-arm".to_owned(),
            after: "torso".to_owned(),
            start: 0,
            end: duration,
        }],
        parametric: None,
        hand_fixes: vec![HandFix {
            id: "cuff-fix".to_owned(),
            name: "Old sleeve cuff retouch".to_owned(),
            item: "outfit.short".to_owned(),
            disposition: open2d::FixDisposition::Pending,
            piece: None,
            start: 150,
            end: 154,
            points: vec![[0.0, 0.0], [2.0, 1.0]],
            color: [240, 240, 240, 255],
            width: 1.0,
        }],
    };
    let head = ComponentDef {
        secondary: Vec::new(),
        id: "head".to_owned(),
        name: "Head".to_owned(),
        fps: 24,
        duration_frames: duration,
        loops: false,
        layers: vec![layer(
            "eyes",
            10,
            vec![None; duration as usize],
            Transform { x: 30.0, y: 12.0, rotation: 0.0, scale: 1.0 },
        )],
        elements: vec![
            rect("eye.open", 2.0, 8.0, 4.0, 2.0, [30, 30, 30, 255]),
            rect("eye.closed", 2.0, 10.0, 4.0, 1.0, [30, 30, 30, 255]),
            rect("eye.far", 2.0, 8.0, 3.0, 2.0, [30, 30, 30, 255]),
        ],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: Vec::new(),
        default_outfit: BTreeMap::new(),
        skeleton: None,
        draw_slots: vec![DrawSlotDef { id: "eyes".to_owned(), order: 10, required: true }],
        draw_order: Vec::new(),
        parametric: Some(ParametricDef {
            parameters: vec![
                ParameterDef { id: "yaw".to_owned(), min: -1.0, max: 1.0, neutral: 0.0 },
                ParameterDef { id: "blink".to_owned(), min: 0.0, max: 1.0, neutral: 0.0 },
            ],
            views: vec![
                ParametricViewDef {
                    id: "front".to_owned(),
                    parameter: "yaw".to_owned(),
                    min: -1.0,
                    max: 0.5,
                    frames: None,
                    required: vec![ViewPiece {
                        layer: "eyes".to_owned(),
                        element: "eye.open".to_owned(),
                        parameter: "blink".to_owned(),
                    }],
                },
                ParametricViewDef {
                    id: "three-quarter".to_owned(),
                    parameter: "yaw".to_owned(),
                    min: 0.5,
                    max: 1.0,
                    frames: None,
                    required: vec![ViewPiece {
                        layer: "eyes".to_owned(),
                        element: "eye.far".to_owned(),
                        parameter: "blink".to_owned(),
                    }],
                },
            ],
            layers: vec![ParametricLayerDef {
                layer: "eyes".to_owned(),
                views: Vec::new(),
                elements: vec![
                    ParametricElementKey { parameter: "blink".to_owned(), value: 0.0, element: "eye.open".to_owned(), view: None },
                    ParametricElementKey { parameter: "blink".to_owned(), value: 1.0, element: "eye.closed".to_owned(), view: None },
                ],
                nodes: Vec::new(),
                grid: None,
                grid_keys: Vec::new(),
            }],
            corrections: Vec::new(),
            tracks: Vec::new(),
        }),
        hand_fixes: Vec::new(),
    };
    project.components.push(performer);
    project.components.push(head);
    project.wardrobe.items = vec![
        WardrobeItem {
            id: "outfit.short".to_owned(),
            slot: WardrobeSlot::Top,
            element: Some(rect("short-sleeve", 38.0, 28.0, 12.0, 18.0, [180, 90, 90, 255])),
            pieces: Vec::new(),
            local_bones: Vec::new(),
            attach_points: Vec::new(),
            pivot: [0.0, 0.0],
            revision: "1".to_owned(),
        },
        WardrobeItem {
            id: "outfit.wide".to_owned(),
            slot: WardrobeSlot::Top,
            element: None,
            pieces: vec![
                GarmentPiece {
                    slot: "sleeve.back".to_owned(),
                    element: rect("sleeve-back", 0.0, 0.0, 10.0, 40.0, [140, 70, 140, 255]),
                    binding: PieceBinding::Rigid { bone: "upper-arm".to_owned() },
                    transform: Transform { x: 0.0, y: 30.0, rotation: 0.0, scale: 1.0 },
                    order: None,
                    mask: None,
                },
                GarmentPiece {
                    slot: "sleeve.front".to_owned(),
                    element: rect("sleeve-front", 0.0, 0.0, 12.0, 42.0, [200, 100, 200, 255]),
                    binding: PieceBinding::LocalBone { bone: "cuff.tip".to_owned() },
                    transform: Transform::default(),
                    order: None,
                    mask: Some(Mask::Rect { x: 0.0, y: 0.0, width: 10.0, height: 40.0 }),
                },
            ],
            local_bones: vec![
                LocalBoneDef {
                    id: "cuff".to_owned(),
                    parent: "forearm".to_owned(),
                    rest: Transform { x: 2.0, y: 0.0, rotation: 0.0, scale: 1.0 },
                    pivot: [0.0, 0.0],
                },
                LocalBoneDef {
                    id: "cuff.tip".to_owned(),
                    parent: "cuff".to_owned(),
                    rest: Transform { x: 0.0, y: 10.0, rotation: 0.0, scale: 1.0 },
                    pivot: [0.0, 0.0],
                },
            ],
            attach_points: vec![AttachPointDef { id: "cuff.tip".to_owned(), bone: "cuff.tip".to_owned(), local: [1.0, 1.0] }],
            pivot: [0.0, 0.0],
            revision: "1".to_owned(),
        },
    ];
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(Element::Instance {
        id: "inst-a".to_owned(),
        component: "performer".to_owned(),
        time_offset: 0,
        transform: Transform::default(),
        overrides: Vec::new(),
        wardrobe: Some(WardrobeState {
            assignments: BTreeMap::new(),
            keys: vec![OutfitKey {
                frame: 137,
                end: None,
                assignments: BTreeMap::from([(WardrobeSlot::Top, Some("outfit.wide".to_owned()))]),
            }],
        }),
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.elements.push(Element::Instance {
        id: "inst-b".to_owned(),
        component: "performer".to_owned(),
        time_offset: 0,
        transform: Transform { x: 120.0, y: 0.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.elements.push(Element::Instance {
        id: "head-inst".to_owned(),
        component: "head".to_owned(),
        time_offset: 0,
        transform: Transform { x: 160.0, y: 10.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::from([("yaw".to_owned(), 0.25), ("blink".to_owned(), 0.5)]),
        attachment: None,
    });
    stage.layers = vec![
        layer("role-a", 10, solid_frames("inst-a", duration), Transform::default()),
        layer("role-b", 20, solid_frames("inst-b", duration), Transform::default()),
        layer("head-layer", 30, solid_frames("head-inst", duration), Transform::default()),
    ];
    stage.draw_slots = Vec::new();
    for (id, frame) in [("e10", 10u32), ("e20", 20), ("e30", 30), ("e40", 40)] {
        stage.events.push(TimelineEvent { id: id.to_owned(), name: id.to_owned(), frame, payload: None });
    }
    validate_stage(&project).expect("valid combined fixture");
    project
}

fn runtime_project() -> Project {
    let duration = 60u32;
    let mut project = Project::create(ProjectCreateOptions {
        name: "Runtime".to_owned(),
        width: 100,
        height: 60,
        fps: 24,
        duration_frames: duration,
        loops: false,
    })
    .expect("project");
    project.components.push(ComponentDef {
        secondary: Vec::new(),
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
    validate_stage(&project).expect("valid runtime fixture");
    project
}

fn runtime_param_project() -> Project {
    let duration = 8u32;
    let mut project = Project::create(ProjectCreateOptions {
        name: "Param Runtime".to_owned(),
        width: 60,
        height: 60,
        fps: 24,
        duration_frames: duration,
        loops: false,
    })
    .expect("project");
    let stage = project.component_mut("stage").expect("stage");
    *stage = ComponentDef {
        secondary: Vec::new(),
        id: "stage".to_owned(),
        name: "Head".to_owned(),
        fps: 24,
        duration_frames: duration,
        loops: false,
        layers: vec![layer(
            "eyes",
            10,
            vec![None; duration as usize],
            Transform { x: 10.0, y: 10.0, rotation: 0.0, scale: 1.0 },
        )],
        elements: vec![
            rect("eye.open", 0.0, 0.0, 4.0, 2.0, [30, 30, 30, 255]),
            rect("eye.closed", 0.0, 0.0, 4.0, 1.0, [30, 30, 30, 255]),
        ],
        labels: Vec::new(),
        events: vec![TimelineEvent { id: "tick-2".to_owned(), name: "tick".to_owned(), frame: 2, payload: None }],
        hit_regions: Vec::new(),
        wardrobe_slots: Vec::new(),
        default_outfit: BTreeMap::new(),
        skeleton: None,
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: Some(ParametricDef {
            parameters: vec![
                ParameterDef { id: "yaw".to_owned(), min: -1.0, max: 1.0, neutral: 0.0 },
                ParameterDef { id: "blink".to_owned(), min: 0.0, max: 1.0, neutral: 0.0 },
            ],
            views: Vec::new(),
            layers: vec![ParametricLayerDef {
                layer: "eyes".to_owned(),
                views: Vec::new(),
                elements: vec![
                    ParametricElementKey { parameter: "blink".to_owned(), value: 0.0, element: "eye.open".to_owned(), view: None },
                    ParametricElementKey { parameter: "blink".to_owned(), value: 1.0, element: "eye.closed".to_owned(), view: None },
                ],
                nodes: Vec::new(),
                grid: None,
                grid_keys: Vec::new(),
            }],
            corrections: Vec::new(),
            tracks: Vec::new(),
        }),
        hand_fixes: Vec::new(),
    };
    validate_stage(&project).expect("valid runtime param fixture");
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
fn publish_validation_packs_outfits_masks_deformers_chains_and_reports_losses() {
    let project = combined_project();
    let full = project
        .validate_publish(&PublishOptions { start_frame: 0, end_frame: 192 })
        .expect("full publish validation");
    assert_eq!(full.frames_checked, 192);
    assert_eq!(full.action_range, [0, 192]);
    assert_eq!(full.package.action_range, Some([0, 192]));
    for capability in ["wardrobe", "skeleton", "parametric", "draw-order", "hand-fix", "masks", "events"] {
        assert!(
            full.required_capabilities.iter().any(|entry| entry == capability),
            "capability `{capability}` missing from {:?}",
            full.required_capabilities
        );
    }
    let package = &full.package;
    assert_eq!(package.wardrobe.items.len(), 2, "all wearable outfits are packed");
    let wide = package.wardrobe.items.iter().find(|item| item.id == "outfit.wide").expect("wide outfit");
    assert_eq!(wide.pieces.len(), 2);
    assert!(wide.pieces.iter().any(|piece| piece.mask.is_some()), "piece masks are packed");
    assert_eq!(wide.local_bones.len(), 2, "local cuff chain is packed");
    assert_eq!(wide.attach_points.len(), 1, "garment attach points are packed");
    let performer = package.component("performer").expect("performer");
    assert!(performer.skeleton.is_some());
    assert!(!performer.draw_order.is_empty());
    assert_eq!(performer.hand_fixes.len(), 1);
    let head = package.component("head").expect("head");
    let parametric = head.parametric.as_ref().expect("parametric controls packed");
    assert_eq!(parametric.parameters.len(), 2);
    assert_eq!(parametric.views.len(), 2);
    assert_eq!(parametric.layers.len(), 1);
    assert_eq!(parametric.layers[0].elements.len(), 2);

    // Round-trip through a package JSON string without the editor project.
    let package_json = serde_json::to_string(package).expect("package json");
    let reopened = RuntimePackage::open(&package_json).expect("package open");
    assert_eq!(&reopened, package);
    for frame in [0u32, 136, 137, 150, 152, 170] {
        assert_eq!(
            open2d::evaluate(&reopened, frame).expect("runtime table"),
            open2d::evaluate(&project, frame).expect("project table"),
            "package frame {frame} matches the project"
        );
    }

    // Baked loss: the old-sleeve stroke is invalid on A over [150,154) and valid on B.
    assert_eq!(full.losses.len(), 1, "one loss entry for the switched instance: {:?}", full.losses);
    let loss = &full.losses[0];
    assert_eq!(loss.kind, "hand-fix-invalid");
    assert_eq!(loss.fix.as_deref(), Some("cuff-fix"));
    assert_eq!(loss.instance.as_deref(), Some("stage/inst-a"));
    assert_eq!(loss.item.as_deref(), Some("outfit.short"));
    assert_eq!(loss.frames, Some([150, 154]));
    assert_eq!(loss.ranges, vec![[150, 154]]);
    assert!(loss.message.contains("cuff-fix") && loss.message.contains("stage/inst-a"));

    // The declared action range changes what is validated.
    let before = project
        .validate_publish(&PublishOptions { start_frame: 0, end_frame: 150 })
        .expect("range before the fix");
    assert_eq!(before.frames_checked, 150);
    assert_eq!(before.package.action_range, Some([0, 150]));
    assert!(before.losses.is_empty(), "no loss outside the declared action range");
    let scoped = project
        .validate_publish(&PublishOptions { start_frame: 150, end_frame: 154 })
        .expect("scoped range");
    assert_eq!(scoped.frames_checked, 4);
    assert_eq!(scoped.package.action_range, Some([150, 154]));
    assert_eq!(scoped.losses.len(), 1);
    assert_eq!(scoped.losses[0].ranges, vec![[150, 154]]);

    // Bad action ranges are rejected.
    assert_eq!(
        project.validate_publish(&PublishOptions { start_frame: 10, end_frame: 10 }).expect_err("empty").code(),
        "invalid_input"
    );
    assert_eq!(
        project.validate_publish(&PublishOptions { start_frame: 0, end_frame: 193 }).expect_err("past end").code(),
        "invalid_input"
    );

    // Missing per-view parametric piece blocks publish with exact identity.
    let mut missing_piece = combined_project();
    {
        let stage = missing_piece.component_mut("stage").expect("stage");
        for element in &mut stage.elements {
            if let Element::Instance { id, parameters, .. } = element
                && id == "head-inst"
            {
                parameters.insert("yaw".to_owned(), 0.75);
            }
        }
    }
    let error = missing_piece
        .validate_publish(&PublishOptions { start_frame: 0, end_frame: 48 })
        .expect_err("missing three-quarter piece");
    assert_eq!(error.code(), "missing_piece");
    assert!(error.message().contains("eye.far"), "{}", error.message());
    assert!(error.message().contains("three-quarter"), "{}", error.message());
    assert!(error.message().contains("blink"), "{}", error.message());

    // A required draw slot missing from one outfit blocks publish at the real frame.
    let mut missing_slot = combined_project();
    {
        let performer = missing_slot.component_mut("performer").expect("performer");
        performer
            .draw_slots
            .iter_mut()
            .find(|slot| slot.id == "sleeve.front")
            .expect("sleeve slot")
            .required = true;
    }
    let error = missing_slot
        .validate_publish(&PublishOptions { start_frame: 0, end_frame: 192 })
        .expect_err("short sleeve instance lacks required sleeve piece");
    assert_eq!(error.code(), "missing_piece");
    assert!(error.message().contains("sleeve.front"), "{}", error.message());
    assert!(error.message().contains("stage/inst-a"), "{}", error.message());
    assert!(error.message().contains("performer"), "{}", error.message());
}

#[test]
fn runtime_outfit_switch_preserves_cursor_and_events_and_destroy_leaves_other_instance() {
    let project = runtime_project();
    let package = RuntimePackage::open(&serde_json::to_string(&project.publish()).expect("json")).expect("package");
    let mut a = RuntimeState::from_package(&package).expect("runtime a");
    let mut b = RuntimeState::from_package(&package).expect("runtime b");

    let first = a.advance(&package, 15.0).expect("advance to 15");
    assert_eq!(first.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e10"]);
    assert_eq!(a.position(), 15.0);
    let log_before = a.log.clone();

    // Runtime outfit switch changes evaluation without resetting cursor, events or log.
    a.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Top, Some("outfit.wide")).expect("runtime equip");
    assert_eq!(a.position(), 15.0, "outfit switch keeps the cursor");
    assert_eq!(a.log, log_before, "outfit switch keeps the event log");
    let table_15 = a.evaluate(&package, 15).expect("A table");
    assert_eq!(item_of(&table_15, "stage/inst-a"), Some("outfit.wide"));
    assert_eq!(item_of(&table_15, "stage/inst-b"), Some("outfit.short"));
    let b_table_15 = b.evaluate(&package, 15).expect("B table");
    assert_eq!(item_of(&b_table_15, "stage/inst-a"), Some("outfit.short"), "B does not inherit A runtime switch");
    assert_eq!(item_of(&b_table_15, "stage/inst-b"), Some("outfit.short"));
    // The pristine package still evaluates the authored defaults.
    assert_eq!(item_of(&open2d::evaluate(&package, 15).expect("package table"), "stage/inst-a"), Some("outfit.short"));

    let second = a.advance(&package, 25.0).expect("advance to 25");
    assert_eq!(second.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e20"], "events are not replayed after switching");
    assert_eq!(a.log.len(), 2);

    // Explicit runtime unequip is distinct from the authored default.
    a.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Top, None).expect("runtime unequip");
    let unequipped = a.evaluate(&package, 25).expect("unequipped table");
    assert_eq!(item_of(&unequipped, "stage/inst-a"), None);
    assert_eq!(item_of(&unequipped, "stage/inst-b"), Some("outfit.short"));
    assert_eq!(a.position(), 25.0);
    assert_eq!(a.log.len(), 2);

    // Wrong slot or item is rejected without changing cursor or state.
    assert_eq!(
        a.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Hat, Some("outfit.wide")).expect_err("slot").code(),
        "invalid_input"
    );
    assert_eq!(
        a.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Top, Some("ghost")).expect_err("item").code(),
        "not_found"
    );
    assert_eq!(
        a.equip_outfit(&package, "stage/nope", WardrobeSlot::Top, Some("outfit.short")).expect_err("missing instance").code(),
        "not_found"
    );
    assert_eq!(a.position(), 25.0);

    // B runs independently and reaches its own event sequence.
    let b_events = b.advance(&package, 25.0).expect("b advance");
    assert_eq!(b_events.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e10", "e20"]);

    // Destroying A leaves B and the shared package fully usable.
    a.destroy().expect("destroy a");
    assert!(a.is_destroyed());
    for error in [
        a.advance(&package, 30.0).expect_err("destroyed advance"),
        a.seek(&package, 5.0).expect_err("destroyed seek"),
        a.evaluate(&package, 5).expect_err("destroyed evaluate"),
        a.scrub(&package, 5.0).expect_err("destroyed scrub"),
        a.hit_test(&package, 1.0, 1.0).expect_err("destroyed hit"),
        a.equip_outfit(&package, "stage/inst-a", WardrobeSlot::Top, Some("outfit.short")).expect_err("destroyed equip"),
    ] {
        assert_eq!(error.code(), "destroyed");
    }
    let b_after = b.advance(&package, 35.0).expect("b survives");
    assert_eq!(b_after.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e30"]);
    assert_eq!(item_of(&b.evaluate(&package, 35).expect("b table"), "stage/inst-b"), Some("outfit.short"));
    let mut fresh = RuntimeState::from_package(&package).expect("fresh runtime from shared package");
    let fresh_events = fresh.advance(&package, 45.0).expect("fresh advance");
    assert_eq!(
        fresh_events.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(),
        vec!["e10", "e20", "e30", "e40"]
    );
    assert_eq!(
        fresh.evaluate(&package, 15).expect("fresh table"),
        open2d::evaluate(&project.publish(), 15).expect("project frame"),
    );
}

#[test]
fn runtime_parameters_drive_parametric_preview_without_resetting_cursor() {
    let project = runtime_param_project();
    let package = project.publish();
    let mut runtime = RuntimeState::from_package(&package).expect("runtime");
    let events = runtime.advance(&package, 3.0).expect("advance");
    assert_eq!(events.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["tick-2"]);
    assert_eq!(runtime.position(), 3.0);
    let log_before = runtime.log.clone();

    runtime.set_parameter(&package, "stage", "blink", 1.0).expect("set blink");
    assert_eq!(runtime.position(), 3.0, "parameter change keeps cursor");
    assert_eq!(runtime.log, log_before, "parameter change keeps events");
    let table = runtime.evaluate(&package, 3).expect("table");
    assert_eq!(table.layers[0].element, "eye.closed");
    assert_eq!(runtime.evaluate(&package, 0).expect("frame 0").layers[0].element, "eye.closed");

    // Out-of-range runtime inputs clamp and report diagnostics rather than failing.
    runtime.set_parameter(&package, "stage", "blink", 1.5).expect("clamped runtime param");
    let clamped = runtime.evaluate(&package, 3).expect("clamped table");
    assert_eq!(clamped.layers[0].element, "eye.closed");
    assert_eq!(clamped.diagnostics.len(), 1);
    assert_eq!(clamped.diagnostics[0].requested, Some(1.5));
    assert_eq!(clamped.diagnostics[0].clamped, Some(1.0));

    assert_eq!(
        runtime.set_parameter(&package, "stage", "sparkle", 1.0).expect_err("unknown parameter").code(),
        "invalid_input"
    );
    assert_eq!(
        runtime.set_parameter(&package, "stage", "blink", f32::NAN).expect_err("nan").code(),
        "invalid_input"
    );
    assert_eq!(runtime.position(), 3.0);

    runtime.destroy().expect("destroy");
    assert_eq!(runtime.set_parameter(&package, "stage", "blink", 0.0).expect_err("destroyed").code(), "destroyed");
    assert_eq!(runtime.evaluate(&package, 0).expect_err("destroyed evaluate").code(), "destroyed");
}

#[test]
fn package_version_and_dependency_validation_rejects_missing_or_incompatible_assets() {
    let mut project = combined_project();
    project.assets.push(BitmapAsset { id: "dot".to_owned(), width: 1, height: 1, rgba: vec![255, 0, 0, 255] });
    {
        let performer = project.component_mut("performer").expect("performer");
        performer.elements.push(Element::Bitmap {
            id: "dot".to_owned(),
            asset: "dot".to_owned(),
            x: 0.0,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        });
    }
    validate_stage(&project).expect("bitmap fixture valid");
    let package = project.publish();
    assert!(package.required_capabilities.iter().any(|entry| entry == "assets"));
    let text = serde_json::to_string(&package).expect("package json");
    RuntimePackage::open(&text).expect("valid package");

    // Wrong schema version is incompatible.
    let wrong_schema = text.replace("open-2d.runtime/v0", "open-2d.runtime/v1");
    let error = RuntimePackage::open(&wrong_schema).expect_err("wrong schema");
    assert_eq!(error.code(), "incompatible");
    let command_error = open2d::execute(
        &serde_json::json!({ "cmd": "runtime.create", "package": wrong_schema }).to_string(),
    )
    .expect_err("wrong schema command");
    assert_eq!(command_error.code(), "incompatible");

    // Unknown required capability is incompatible.
    let mut unknown_capability = package.clone();
    unknown_capability.required_capabilities.push("quantum-canvas".to_owned());
    let error = RuntimePackage::open(&serde_json::to_string(&unknown_capability).expect("json")).expect_err("capability");
    assert_eq!(error.code(), "incompatible");
    assert!(error.message().contains("quantum-canvas"), "{}", error.message());
    assert_eq!(
        RuntimeState::from_package(&unknown_capability).expect_err("runtime rejects capability").code(),
        "incompatible"
    );

    // Invalid action range is incompatible.
    let mut bad_range = package.clone();
    bad_range.action_range = Some([10, 5]);
    assert_eq!(RuntimePackage::open(&serde_json::to_string(&bad_range).expect("json")).expect_err("range").code(), "incompatible");

    // Missing bitmap asset is a missing dependency.
    let mut missing_asset = package.clone();
    missing_asset.assets.clear();
    let missing_text = serde_json::to_string(&missing_asset).expect("json");
    let error = RuntimePackage::open(&missing_text).expect_err("missing asset");
    assert_eq!(error.code(), "missing_dependency");
    assert!(error.message().contains("dot"), "{}", error.message());
    assert_eq!(RuntimeState::from_package(&missing_asset).expect_err("runtime missing asset").code(), "missing_dependency");

    // Missing referenced component is a missing dependency.
    let mut missing_component = package.clone();
    missing_component.components.retain(|component| component.id != "performer");
    let error = RuntimePackage::open(&serde_json::to_string(&missing_component).expect("json")).expect_err("missing component");
    assert_eq!(error.code(), "missing_dependency");
    assert!(error.message().contains("performer"), "{}", error.message());

    // Missing wardrobe item referenced by the default outfit is a missing dependency.
    let mut missing_item = package.clone();
    missing_item.wardrobe.items.retain(|item| item.id != "outfit.short");
    let error = RuntimePackage::open(&serde_json::to_string(&missing_item).expect("json")).expect_err("missing wardrobe item");
    assert_eq!(error.code(), "missing_dependency");
    assert!(error.message().contains("outfit.short"), "{}", error.message());

    // Runtime create command rejects a tampered package with the same codes.
    let command_error = open2d::execute(
        &serde_json::json!({ "cmd": "runtime.create", "package": missing_asset }).to_string(),
    )
    .expect_err("missing asset command");
    assert_eq!(command_error.code(), "missing_dependency");
}
