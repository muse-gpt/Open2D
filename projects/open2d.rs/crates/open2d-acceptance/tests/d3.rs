//! D3 acceptance: the combined `回头应答` synthetic stage with twos exposures,
//! camera on ones, a mid-shot outfit switch, interval draw order, hand-fix
//! invalidation, undo, jump evaluation, cold reopen and runtime event parity.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::runtime::RuntimeState;
use open2d::{
    AttachPointDef, BoneDef, ComponentDef, DrawOrderConstraint, DrawSlotDef, Element, FrameTable, GarmentPiece, HandFix,
    Layer, LayerBinding, LocalBoneDef, Mask, PieceBinding, Project, ProjectCreateOptions, RuntimePackage, SkeletonDef,
    SkeletonPoseKey, TimelineEvent, Transform, Tween, TweenKey, VectorShape, WardrobeItem, WardrobeSlot, WardrobeSlotDef,
};

const DURATION: u32 = 192;

fn rect(id: &str, x: f32, y: f32, width: f32, height: f32, fill: [u8; 4]) -> Element {
    Element::Vector { id: id.to_owned(), shape: VectorShape::Rect { x, y, width, height }, fill, stroke: None }
}

fn layer(id: &str, order: i32, frames: Vec<Option<String>>) -> Layer {
    Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        order,
        frames,
        transform: Transform::default(),
        opacity: 1.0,
        tween: None,
        mask: None,
        binding: None,
        visible: true,
        ..Layer::default()
    }
}

fn solid_frames(element: &str) -> Vec<Option<String>> {
    vec![Some(element.to_owned()); DURATION as usize]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn performer_component() -> ComponentDef {
    let raised = Transform { x: -16.0, y: -22.0, rotation: 0.0, scale: 1.0 };
    let mut pose_keys = Vec::new();
    let mut elements = vec![
        rect("upper-arm-shape", 0.0, 0.0, 8.0, 30.0, [120, 120, 200, 255]),
        rect("face-shape", 20.0, 6.0, 12.0, 14.0, [240, 200, 180, 255]),
        rect("wrist-shape", 0.0, 0.0, 6.0, 8.0, [230, 180, 140, 255]),
    ];
    let mut torso_frames: Vec<Option<String>> = Vec::with_capacity(DURATION as usize);
    for frame in 0..DURATION {
        let even = frame - frame % 2;
        let id = format!("pose-{even}");
        if frame == even {
            elements.push(rect(&id, 10.0, 10.0, 30.0, 50.0, [90, 140, 90, 255]));
        }
        torso_frames.push(Some(id));
    }
    for even in (0..DURATION).step_by(2) {
        let locals = if (144..168).contains(&even) {
            BTreeMap::from([("forearm".to_owned(), raised)])
        }
        else {
            BTreeMap::new()
        };
        pose_keys.push(SkeletonPoseKey { frame: even, name: Some(format!("pose-{even}")), locals });
    }
    let skeleton = SkeletonDef {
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
        pose_keys,
        weights: None,
    };
    let mut upper = layer("upper-arm", 10, solid_frames("upper-arm-shape"));
    upper.binding = Some(LayerBinding::Bone { bone: "upper-arm".to_owned() });
    let mut torso = layer("torso", 20, torso_frames);
    torso.binding = Some(LayerBinding::Bone { bone: "torso".to_owned() });
    let mut wrist = layer("wrist", 25, solid_frames("wrist-shape"));
    wrist.binding = Some(LayerBinding::Bone { bone: "forearm".to_owned() });
    ComponentDef {
        secondary: Vec::new(),
        id: "performer".to_owned(),
        name: "Performer".to_owned(),
        fps: 24,
        duration_frames: DURATION,
        loops: false,
        layers: vec![upper, torso, layer("face", 30, solid_frames("face-shape")), wrist],
        elements,
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: vec![WardrobeSlotDef { slot: WardrobeSlot::Top, order: 15, transform: Transform::default() }],
        default_outfit: BTreeMap::from([(WardrobeSlot::Top, Some("outfit.short".to_owned()))]),
        skeleton: Some(skeleton),
        draw_slots: vec![
            DrawSlotDef { id: "upper-arm".to_owned(), order: 10, required: true },
            DrawSlotDef { id: "torso".to_owned(), order: 20, required: true },
            DrawSlotDef { id: "sleeve.back".to_owned(), order: 24, required: false },
            DrawSlotDef { id: "wrist".to_owned(), order: 25, required: true },
            DrawSlotDef { id: "sleeve.front".to_owned(), order: 26, required: false },
            DrawSlotDef { id: "face".to_owned(), order: 30, required: true },
        ],
        draw_order: vec![
            DrawOrderConstraint { id: "upper-behind-torso".to_owned(), before: "upper-arm".to_owned(), after: "torso".to_owned(), start: 0, end: DURATION },
            DrawOrderConstraint { id: "sleeve-back-behind-wrist".to_owned(), before: "sleeve.back".to_owned(), after: "wrist".to_owned(), start: 0, end: DURATION },
            DrawOrderConstraint { id: "wrist-behind-sleeve-front".to_owned(), before: "wrist".to_owned(), after: "sleeve.front".to_owned(), start: 0, end: DURATION },
            DrawOrderConstraint { id: "face-behind-wrist-raised".to_owned(), before: "face".to_owned(), after: "wrist".to_owned(), start: 144, end: 168 },
            DrawOrderConstraint { id: "face-behind-sleeve-raised".to_owned(), before: "face".to_owned(), after: "sleeve.back".to_owned(), start: 144, end: 168 },
        ],
        parametric: None,
        hand_fixes: vec![
            HandFix {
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
            },
            HandFix {
                id: "long-fix".to_owned(),
                name: "Long retouch across the switch".to_owned(),
                item: "outfit.short".to_owned(),
                disposition: open2d::FixDisposition::Pending,
                piece: None,
                start: 130,
                end: 160,
                points: vec![[1.0, 1.0], [3.0, 1.0]],
                color: [240, 240, 240, 255],
                width: 1.0,
            },
        ],
    }
}

fn d3_project() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "回头应答".to_owned(),
        width: 240,
        height: 140,
        fps: 24,
        duration_frames: DURATION,
        loops: false,
    })
    .expect("project");
    project.components.push(performer_component());
    let short = WardrobeItem {
        id: "outfit.short".to_owned(),
        slot: WardrobeSlot::Top,
        element: Some(rect("short-sleeve", 38.0, 28.0, 12.0, 18.0, [180, 90, 90, 255])),
        pieces: Vec::new(),
        local_bones: Vec::new(),
        attach_points: Vec::new(),
        pivot: [0.0, 0.0],
        revision: "1".to_owned(),
    };
    let wide = WardrobeItem {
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
    };
    project.wardrobe.items = vec![short, wide];

    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(rect("camera-line", 0.0, 130.0, 30.0, 2.0, [10, 10, 10, 255]));
    stage.elements.push(rect("leaf-shape", 20.0, 2.0, 16.0, 10.0, [40, 180, 60, 255]));
    stage.elements.push(Element::Instance {
        id: "inst-a".to_owned(),
        component: "performer".to_owned(),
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
        component: "performer".to_owned(),
        time_offset: 0,
        transform: Transform { x: 120.0, y: 0.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    let mut camera = layer("camera", 5, solid_frames("camera-line"));
    camera.tween = Some(Tween {
        keys: vec![
            TweenKey { frame: 0, transform: Transform::default() },
            TweenKey { frame: 191, transform: Transform { x: 191.0, y: 0.0, rotation: 0.0, scale: 1.0 } },
        ],
    });
    stage.layers = vec![
        camera,
        layer("role-a", 10, solid_frames("inst-a")),
        layer("role-b", 20, solid_frames("inst-b")),
        layer("foreground-leaf", 30, solid_frames("leaf-shape")),
    ];
    stage.draw_slots = vec![
        DrawSlotDef { id: "camera".to_owned(), order: 5, required: true },
        DrawSlotDef { id: "role-a".to_owned(), order: 10, required: true },
        DrawSlotDef { id: "role-b".to_owned(), order: 20, required: true },
        DrawSlotDef { id: "foreground-leaf".to_owned(), order: 30, required: true },
    ];
    stage.draw_order = vec![
        DrawOrderConstraint { id: "leaf-after-a".to_owned(), before: "role-a".to_owned(), after: "foreground-leaf".to_owned(), start: 0, end: DURATION },
        DrawOrderConstraint { id: "leaf-after-b".to_owned(), before: "role-b".to_owned(), after: "foreground-leaf".to_owned(), start: 0, end: DURATION },
        DrawOrderConstraint { id: "leaf-after-camera".to_owned(), before: "camera".to_owned(), after: "foreground-leaf".to_owned(), start: 0, end: DURATION },
    ];
    for beat in [0u32, 24, 48, 72, 96, 120, 144, 168] {
        stage.events.push(TimelineEvent {
            id: format!("beat-{beat}"),
            name: "beat".to_owned(),
            frame: beat,
            payload: Some(serde_json::json!({ "beat": beat })),
        });
    }
    stage.events.push(TimelineEvent {
        id: "answer".to_owned(),
        name: "answer".to_owned(),
        frame: 148,
        payload: Some(serde_json::json!({ "line": "here" })),
    });
    validate_stage(&project).expect("valid D3 fixture");
    project
}

fn session_with_switch(project: Project) -> open2d::Session {
    let mut session = open2d::Session::create(project, 0.0, Some("stage/inst-a".to_owned())).expect("session");
    session.begin_wardrobe("stage/inst-a").expect("begin");
    session.equip_at(137, None, WardrobeSlot::Top, "outfit.wide").expect("equip at 137");
    session.commit_wardrobe().expect("commit");
    session
}

fn paths_for(table: &FrameTable, instance: &str) -> Vec<String> {
    table.layers.iter().filter(|layer| layer.instance_path.as_deref() == Some(instance)).map(|layer| layer.path.clone()).collect()
}

#[test]
fn d3_hand_computed_frame_table_order_masks_poses_and_outfit_switch() {
    let project = d3_project();
    // Before the switch both instances are short-sleeved.
    let pre = open2d::evaluate(&project, 137).expect("frame 137 before switch");
    assert_eq!(
        paths_for(&pre, "stage/inst-a"),
        vec![
            "stage/inst-a/upper-arm",
            "stage/inst-a/slot/top",
            "stage/inst-a/torso",
            "stage/inst-a/wrist",
            "stage/inst-a/face",
        ]
    );

    let base_revision = project.revision;
    let mut session = open2d::Session::create(project, 0.0, Some("stage/inst-a".to_owned())).expect("session");
    session.begin_wardrobe("stage/inst-a").expect("begin");
    let draft = session.equip_at(137, None, WardrobeSlot::Top, "outfit.wide").expect("key");
    assert_eq!(draft.keys.len(), 1);
    assert_eq!(draft.keys[0].frame, 137);
    assert_eq!(draft.keys[0].end, None);
    session.cancel_wardrobe().expect("cancel");
    assert_eq!(session.project.revision, base_revision, "cancel keeps the revision");
    assert_eq!(
        paths_for(&open2d::evaluate(&session.project, 137).expect("after cancel"), "stage/inst-a"),
        paths_for(&pre, "stage/inst-a"),
        "cancel restores the short-sleeve outfit"
    );

    session.begin_wardrobe("stage/inst-a").expect("begin again");
    session.equip_at(137, None, WardrobeSlot::Top, "outfit.wide").expect("key again");
    session.commit_wardrobe().expect("commit");
    let switched_revision = session.project.revision;
    assert_eq!(switched_revision, base_revision + 1);
    assert_eq!(session.playhead, 0.0);
    assert_eq!(session.selection.as_deref(), Some("stage/inst-a"));
    assert!(session.can_undo());

    // Frames 0..3 expose the body on twos: pose 0, 0, 2, 2 while camera runs on ones.
    let mut body_elements = Vec::new();
    let mut pose_frames = Vec::new();
    let mut camera_x = Vec::new();
    for frame in 0..4u32 {
        let table = open2d::evaluate(&session.project, frame).expect("early frame");
        let torso = table.layers.iter().find(|layer| layer.path == "stage/inst-a/torso" && layer.key == "torso").expect("torso");
        body_elements.push(torso.element.clone());
        let pose = table.poses.iter().find(|pose| pose.instance == "stage/inst-a").expect("pose");
        pose_frames.push(pose.pose_frame.expect("pose frame"));
        let camera = table.layers.iter().find(|layer| layer.key == "camera").expect("camera");
        camera_x.push(camera.x);
    }
    assert_eq!(body_elements, vec!["pose-0", "pose-0", "pose-2", "pose-2"]);
    assert_eq!(pose_frames, vec![0, 0, 2, 2]);
    for (actual, expected) in camera_x.iter().zip([0.0_f32, 1.0, 2.0, 3.0]) {
        assert!(close(*actual, expected), "camera samples every frame: {actual} vs {expected}");
    }

    // Frames 136 and 137 share the same body pose while the outfit switches at 137.
    let table_136 = open2d::evaluate(&session.project, 136).expect("frame 136");
    let table_137 = open2d::evaluate(&session.project, 137).expect("frame 137");
    let torso_136 = table_136.layers.iter().find(|layer| layer.path == "stage/inst-a/torso").expect("torso 136");
    let torso_137 = table_137.layers.iter().find(|layer| layer.path == "stage/inst-a/torso").expect("torso 137");
    assert_eq!(torso_136.element, "pose-136");
    assert_eq!(torso_137.element, "pose-136", "137 still shows the body drawing started at 136");
    assert_eq!(torso_136.source_frame, 136);
    assert_eq!(torso_137.source_frame, 137);
    let pose_136 = table_136.poses.iter().find(|pose| pose.instance == "stage/inst-a").expect("pose 136");
    let pose_137 = table_137.poses.iter().find(|pose| pose.instance == "stage/inst-a").expect("pose 137");
    assert_eq!(pose_136.pose_frame, Some(136));
    assert_eq!(pose_137.pose_frame, Some(136), "136 and 137 share the same body pose key");
    assert_eq!(pose_136.pose.as_deref(), Some("pose-136"));
    assert_eq!(pose_137.pose.as_deref(), Some("pose-136"));
    assert!(close(table_136.layers.iter().find(|layer| layer.key == "camera").unwrap().x, 136.0));
    assert!(close(table_137.layers.iter().find(|layer| layer.key == "camera").unwrap().x, 137.0));

    // 136 keeps short sleeve on A; B stays short sleeve all along.
    let a_136_items: Vec<Option<&str>> = table_136.layers.iter().filter(|layer| layer.instance_path.as_deref() == Some("stage/inst-a")).map(|layer| layer.item.as_deref()).collect();
    assert_eq!(a_136_items, vec![None, Some("outfit.short"), None, None, None]);
    assert_eq!(
        paths_for(&table_137, "stage/inst-a"),
        vec![
            "stage/inst-a/upper-arm",
            "stage/inst-a/torso",
            "stage/inst-a/piece/sleeve.back",
            "stage/inst-a/wrist",
            "stage/inst-a/piece/sleeve.front",
            "stage/inst-a/face",
        ],
        "wide sleeves start at frame 137 and sit behind the face while lowered"
    );
    assert_eq!(
        paths_for(&table_137, "stage/inst-b"),
        vec![
            "stage/inst-b/upper-arm",
            "stage/inst-b/slot/top",
            "stage/inst-b/torso",
            "stage/inst-b/wrist",
            "stage/inst-b/face",
        ],
        "after the face event ends at 168? no, 137 is before 144 so hand stays behind face"
    );
    assert!(
        table_137.layers.iter().filter(|layer| layer.instance_path.as_deref() == Some("stage/inst-a")).all(|layer| layer.item.as_deref() != Some("outfit.short") && layer.element != "short-sleeve"),
        "no old-sleeve residue on instance A at frame 137"
    );

    // Inside [144,168): hand and sleeves pass in front of the face, leaf stays on top.
    let table_152 = open2d::evaluate(&session.project, 152).expect("frame 152");
    let full_order_152: Vec<&str> = table_152.layers.iter().map(|layer| layer.path.as_str()).collect();
    assert_eq!(
        full_order_152,
        vec![
            "stage/camera",
            "stage/inst-a/upper-arm",
            "stage/inst-a/torso",
            "stage/inst-a/face",
            "stage/inst-a/piece/sleeve.back",
            "stage/inst-a/wrist",
            "stage/inst-a/piece/sleeve.front",
            "stage/inst-b/upper-arm",
            "stage/inst-b/slot/top",
            "stage/inst-b/torso",
            "stage/inst-b/face",
            "stage/inst-b/wrist",
            "stage/foreground-leaf",
        ],
        "hand-computed back-to-front order at frame 152"
    );
    assert_eq!(
        paths_for(&table_152, "stage/inst-a"),
        vec![
            "stage/inst-a/upper-arm",
            "stage/inst-a/torso",
            "stage/inst-a/face",
            "stage/inst-a/piece/sleeve.back",
            "stage/inst-a/wrist",
            "stage/inst-a/piece/sleeve.front",
        ]
    );
    assert_eq!(
        paths_for(&table_152, "stage/inst-b"),
        vec![
            "stage/inst-b/upper-arm",
            "stage/inst-b/slot/top",
            "stage/inst-b/torso",
            "stage/inst-b/face",
            "stage/inst-b/wrist",
        ]
    );
    assert!(
        table_152.layers.iter().filter(|layer| layer.instance_path.as_deref() == Some("stage/inst-a")).all(|layer| layer.item.as_deref() != Some("outfit.short") && layer.element != "short-sleeve"),
        "wide outfit fully replaces short sleeve on A"
    );
    let sleeve_front = table_152
        .layers
        .iter()
        .find(|layer| layer.path == "stage/inst-a/piece/sleeve.front")
        .expect("sleeve front");
    assert_eq!(sleeve_front.item.as_deref(), Some("outfit.wide"));
    assert_eq!(sleeve_front.slot, Some(WardrobeSlot::Top));
    assert_eq!(sleeve_front.mask, Some(Mask::Rect { x: 0.0, y: 0.0, width: 10.0, height: 40.0 }));
    assert!(close(sleeve_front.x, 26.0) && close(sleeve_front.y, 18.0), "sleeve front origin {:?}", (sleeve_front.x, sleeve_front.y));
    let b_152_items: Vec<Option<&str>> = table_152.layers.iter().filter(|layer| layer.instance_path.as_deref() == Some("stage/inst-b")).map(|layer| layer.item.as_deref()).collect();
    assert_eq!(b_152_items, vec![None, Some("outfit.short"), None, None, None], "B stays short-sleeved");

    // Poses and attach points at 152: raised forearm lands at (24, 8); B is shifted by +120.
    let pose_152_a = table_152.poses.iter().find(|pose| pose.instance == "stage/inst-a").expect("pose 152");
    assert_eq!(pose_152_a.pose_frame, Some(152));
    assert_eq!(pose_152_a.pose.as_deref(), Some("pose-152"));
    let forearm = pose_152_a.bones.iter().find(|bone| bone.id == "forearm").expect("forearm");
    assert!(close(forearm.world[4], 24.0) && close(forearm.world[5], 8.0), "forearm world {:?}", forearm.world);
    let wrist_a = table_152.layers.iter().find(|layer| layer.path == "stage/inst-a/wrist").expect("wrist");
    assert!(close(wrist_a.x, 24.0) && close(wrist_a.y, 8.0));
    let wrist_b = table_152.layers.iter().find(|layer| layer.path == "stage/inst-b/wrist").expect("wrist b");
    assert!(close(wrist_b.x, 144.0) && close(wrist_b.y, 8.0));
    let hand_a = table_152.attach_points.iter().find(|point| point.instance == "stage/inst-a" && point.id == "hand").expect("hand a");
    assert!(close(hand_a.position[0], 24.0) && close(hand_a.position[1], 8.0));
    let hand_b = table_152.attach_points.iter().find(|point| point.instance == "stage/inst-b" && point.id == "hand").expect("hand b");
    assert!(close(hand_b.position[0], 144.0) && close(hand_b.position[1], 8.0));
    let cuff_tip = table_152.attach_points.iter().find(|point| point.instance == "stage/inst-a" && point.id == "cuff.tip").expect("cuff tip");
    assert!(close(cuff_tip.position[0], 27.0) && close(cuff_tip.position[1], 19.0), "cuff tip {:?}", cuff_tip.position);
    let local_bones: Vec<&open2d::ResolvedLocalBone> = table_152.local_bones.iter().filter(|bone| bone.instance == "stage/inst-a").collect();
    assert_eq!(local_bones.len(), 2);
    assert_eq!(local_bones[0].id, "cuff");
    assert!(close(local_bones[0].art[4], 26.0) && close(local_bones[0].art[5], 8.0));
    assert!(close(local_bones[1].art[4], 26.0) && close(local_bones[1].art[5], 18.0));

    // Frame 168 ends the event interval; frame 170 returns the arm and order to rest.
    let table_168 = open2d::evaluate(&session.project, 168).expect("frame 168");
    assert_eq!(
        paths_for(&table_168, "stage/inst-a"),
        vec![
            "stage/inst-a/upper-arm",
            "stage/inst-a/torso",
            "stage/inst-a/piece/sleeve.back",
            "stage/inst-a/wrist",
            "stage/inst-a/piece/sleeve.front",
            "stage/inst-a/face",
        ]
    );
    let table_170 = open2d::evaluate(&session.project, 170).expect("frame 170");
    let pose_170 = table_170.poses.iter().find(|pose| pose.instance == "stage/inst-a").expect("pose 170");
    assert_eq!(pose_170.pose_frame, Some(170));
    let forearm_170 = pose_170.bones.iter().find(|bone| bone.id == "forearm").expect("forearm 170");
    assert!(close(forearm_170.world[4], 40.0) && close(forearm_170.world[5], 70.0), "forearm dropped to {:?}", forearm_170.world);

    // Hand-fix invalidation: the old-sleeve stroke is valid on B and invalid on A after the swap.
    let report_a = session.hand_fix_report("stage/inst-a", "cuff-fix").expect("report a");
    assert_eq!(report_a.frame_range, [150, 154]);
    assert_eq!(report_a.invalid_ranges, vec![[150, 154]]);
    assert!(report_a.valid_ranges.is_empty());
    let report_b = session.hand_fix_report("stage/inst-b", "cuff-fix").expect("report b");
    assert_eq!(report_b.valid_ranges, vec![[150, 154]]);
    assert!(report_b.invalid_ranges.is_empty());
    let long_a = session.hand_fix_report("stage/inst-a", "long-fix").expect("long a");
    assert_eq!(long_a.valid_ranges, vec![[130, 137]]);
    assert_eq!(long_a.invalid_ranges, vec![[137, 160]], "the switch boundary 137 splits the retouch range exactly");
    let long_b = session.hand_fix_report("stage/inst-b", "long-fix").expect("long b");
    assert_eq!(long_b.valid_ranges, vec![[130, 160]]);
    assert!(long_b.invalid_ranges.is_empty());

    let fixes_150: Vec<(&str, bool)> = table_152.fixes.iter().map(|fix| (fix.id.as_str(), fix.valid)).collect();
    assert_eq!(
        fixes_150,
        vec![("cuff-fix", false), ("long-fix", false), ("cuff-fix", true), ("long-fix", true)],
        "frame 152 exposes fix validity per instance"
    );
    let fix_a = table_152.fixes.iter().find(|fix| fix.instance == "stage/inst-a" && fix.id == "cuff-fix").expect("fix a");
    assert_eq!(fix_a.item, "outfit.short");
    assert!(fix_a.reason.as_deref().unwrap_or_default().contains("outfit.short"));
    let table_149 = open2d::evaluate(&session.project, 149).expect("frame 149");
    assert_eq!(table_149.fixes.len(), 2, "cuff-fix starts at 150, long-fix covers 149");
    assert_eq!(table_149.fixes.iter().map(|fix| fix.id.as_str()).collect::<Vec<_>>(), vec!["long-fix", "long-fix"]);
    let table_154 = open2d::evaluate(&session.project, 154).expect("frame 154");
    assert_eq!(table_154.fixes.len(), 2, "cuff-fix is half-open at 154");
    assert_eq!(table_154.fixes.iter().map(|fix| fix.id.as_str()).collect::<Vec<_>>(), vec!["long-fix", "long-fix"]);

    // One wardrobe transaction is one undo and one redo.
    session.undo().expect("undo");
    assert_eq!(session.project.revision, base_revision);
    assert_eq!(
        paths_for(&open2d::evaluate(&session.project, 137).expect("after undo"), "stage/inst-a"),
        paths_for(&pre, "stage/inst-a"),
        "undo restores the short-sleeve outfit on A"
    );
    assert_eq!(session.hand_fix_report("stage/inst-a", "cuff-fix").expect("report after undo").valid_ranges, vec![[150, 154]]);
    assert!(!session.can_undo());
    assert!(session.can_redo());
    session.redo().expect("redo");
    assert_eq!(session.project.revision, switched_revision);
    assert_eq!(
        paths_for(&open2d::evaluate(&session.project, 137).expect("after redo"), "stage/inst-a"),
        vec![
            "stage/inst-a/upper-arm",
            "stage/inst-a/torso",
            "stage/inst-a/piece/sleeve.back",
            "stage/inst-a/wrist",
            "stage/inst-a/piece/sleeve.front",
            "stage/inst-a/face",
        ]
    );
    assert_eq!(session.hand_fix_report("stage/inst-a", "cuff-fix").expect("report after redo").invalid_ranges, vec![[150, 154]]);
}

#[test]
fn d3_jump_evaluation_matches_sequential_playback_and_cold_reopen_has_no_duplicates() {
    let project = d3_project();
    let session = session_with_switch(project);
    let edited = session.project.clone();
    let package = edited.publish();

    // Sequential playback on ones: evaluate every frame in order while advancing a runtime.
    let mut sequential = Vec::with_capacity(DURATION as usize);
    let mut sequential_runtime = RuntimeState::from_package(&package).expect("runtime");
    sequential.push(sequential_runtime.evaluate(&package, 0).expect("frame 0"));
    for frame in 1..=DURATION {
        sequential_runtime.advance(&package, frame as f64).expect("advance");
        sequential.push(sequential_runtime.evaluate(&package, frame.min(DURATION - 1)).expect("table"));
    }
    let events = sequential_runtime.log.clone();
    assert_eq!(events.len(), 8, "seven beats after frame 0 plus one answer line: {:?}", events.iter().map(|event| event.id.as_str()).collect::<Vec<_>>());
    assert_eq!(
        events.iter().map(|event| (event.id.as_str(), event.frame, event.at)).collect::<Vec<_>>(),
        vec![
            ("beat-24", 24, 24.0),
            ("beat-48", 48, 48.0),
            ("beat-72", 72, 72.0),
            ("beat-96", 96, 96.0),
            ("beat-120", 120, 120.0),
            ("beat-144", 144, 144.0),
            ("answer", 148, 148.0),
            ("beat-168", 168, 168.0),
        ]
    );
    let identities: std::collections::BTreeSet<(String, i64, u64)> =
        events.iter().map(|event| (event.id.clone(), event.cycle, event.at.to_bits())).collect();
    assert_eq!(identities.len(), events.len(), "no duplicate event occurrences");

    // Jump evaluation at 136, 137, 152 and 170 equals sequential playback frame-for-frame.
    for frame in [136usize, 137, 152, 170] {
        let uframe = frame as u32;
        let jumped = open2d::evaluate(&package, uframe).expect("jump evaluate");
        assert_eq!(jumped, sequential[frame], "jump evaluate at {frame} equals sequential playback");
        assert_eq!(open2d::evaluate(&edited, uframe).expect("project jump"), sequential[frame]);
        let mut jumper = RuntimeState::from_package(&package).expect("jumper");
        jumper.seek(&package, 190.0).expect("far seek");
        let seeked = jumper.seek(&package, frame as f64).expect("jump seek");
        assert_eq!(seeked, sequential[frame], "runtime jump seek at {frame}");
        assert!(jumper.log.is_empty(), "seeking never emits events");
    }

    // Save, cold reopen and re-publish compare frame tables and runtime event logs.
    let saved = edited.save().expect("save");
    let reopened = Project::open(&saved).expect("reopen");
    let reopened_package = reopened.publish();
    let cold_package = RuntimePackage::open(&serde_json::to_string(&package).expect("package json")).expect("cold package");
    for frame in [0u32, 2, 136, 137, 143, 144, 152, 167, 168, 170, 191] {
        let reference = open2d::evaluate(&edited, frame).expect("edited table");
        assert_eq!(open2d::evaluate(&reopened, frame).expect("reopened table"), reference, "reopen frame {frame}");
        assert_eq!(open2d::evaluate(&reopened_package, frame).expect("reopened package table"), reference, "republished frame {frame}");
        assert_eq!(open2d::evaluate(&cold_package, frame).expect("cold package table"), reference, "cold package frame {frame}");
    }
    // No old-sleeve residue and no duplicate events after cold restart.
    let cold_table = open2d::evaluate(&cold_package, 152).expect("cold 152");
    assert!(
        cold_table.layers.iter().filter(|layer| layer.instance_path.as_deref() == Some("stage/inst-a")).all(|layer| layer.item.as_deref() != Some("outfit.short")),
        "cold replay has no old-sleeve residue"
    );
    assert_eq!(cold_table.fixes.iter().filter(|fix| fix.instance == "stage/inst-a" && !fix.valid).count(), 2);
    let mut cold_runtime = RuntimeState::from_package(&cold_package).expect("cold runtime");
    let mut cold_events = Vec::new();
    for step in [12.5, 24.0, 48.5, 72.0, 96.0, 120.5, 144.0, 148.0, 168.0, 192.0] {
        cold_events.extend(cold_runtime.advance(&cold_package, step).expect("cold advance"));
    }
    assert_eq!(cold_events, events, "cold runtime delivers the same events without duplicates");
    let cold_identities: std::collections::BTreeSet<(String, i64, u64)> =
        cold_events.iter().map(|event| (event.id.clone(), event.cycle, event.at.to_bits())).collect();
    assert_eq!(cold_identities.len(), cold_events.len());
    assert_eq!(cold_runtime.log, events);
    assert_eq!(reopened_package, package, "package body is stable across cold reopen");
}
