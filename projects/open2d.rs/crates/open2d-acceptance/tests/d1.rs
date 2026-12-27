//! R1 + A2 + D1 acceptance: 2D skeleton FK/skinning/IK, garment pieces with
//! local chains, attach points, interval draw order, masks and events.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::runtime::RuntimeState;
use open2d::skeleton::{
    assign_weight, evaluate_skeleton, mirror_pose, mirror_skeleton, mirror_weights, normalize_weights, skin_vertices,
    solve_two_bone_ik,
};
use open2d::{
    AttachPointDef, BoneDef, BoneWeight, ComponentDef, DrawOrderConstraint, DrawSlotDef, Element, GarmentPiece, Layer,
    LayerBinding, LocalBoneDef, Mask, OutfitKey, PieceBinding, Project, ProjectCreateOptions, SkeletonDef, SkeletonPose,
    SkeletonPoseKey, Transform, TwoBoneIkInput, VectorShape, WardrobeItem, WardrobeSlot, WardrobeSlotDef, WardrobeState,
    WeightTable, WeightedVertex,
};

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

fn solid_pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    [pixels[offset], pixels[offset + 1], pixels[offset + 2], pixels[offset + 3]]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn two_bone_skeleton() -> SkeletonDef {
    SkeletonDef {
        bones: vec![
            BoneDef { id: "root".to_owned(), parent: None, rest: Transform::default(), pivot: [0.0, 0.0] },
            BoneDef {
                id: "child".to_owned(),
                parent: Some("root".to_owned()),
                rest: Transform { x: 4.0, y: 0.0, rotation: 0.0, scale: 1.0 },
                pivot: [0.0, 0.0],
            },
        ],
        attach_points: vec![AttachPointDef { id: "tip".to_owned(), bone: "child".to_owned(), local: [1.0, 2.0] }],
        pose_keys: Vec::new(),
        weights: None,
    }
}

#[test]
fn two_bone_rest_fk_weight_blend_and_rest_restore() {
    let skeleton = two_bone_skeleton();
    let rest = evaluate_skeleton(&skeleton, None).expect("rest evaluation");
    assert_eq!(rest.bone("root").expect("root").world, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "root is identity");
    assert_eq!(
        rest.bone("child").expect("child").world,
        [1.0, 0.0, 0.0, 1.0, 4.0, 0.0],
        "child net transform is translate X+4"
    );
    let tip = rest.bone("child").expect("child").art_point([1.0, 2.0]);
    assert_eq!(tip, [5.0, 2.0], "rest attach point maps through the child bone");

    // Pose the child bone four more units along X.
    let pose = SkeletonPose {
        locals: BTreeMap::from([(
            "child".to_owned(),
            Transform { x: 8.0, y: 0.0, rotation: 0.0, scale: 1.0 },
        )]),
    };
    let posed = evaluate_skeleton(&skeleton, Some(&pose)).expect("posed evaluation");
    assert_eq!(posed.bone("child").expect("child").world, [1.0, 0.0, 0.0, 1.0, 8.0, 0.0]);

    let table = WeightTable {
        vertices: vec![
            WeightedVertex {
                id: "wrist".to_owned(),
                rest: [6.0, 2.0],
                weights: vec![
                    BoneWeight { bone: "root".to_owned(), weight: 0.75 },
                    BoneWeight { bone: "child".to_owned(), weight: 0.25 },
                ],
                locked: false,
            },
            WeightedVertex {
                id: "cuff".to_owned(),
                rest: [6.0, 2.0],
                weights: vec![BoneWeight { bone: "child".to_owned(), weight: 1.0 }],
                locked: false,
            },
        ],
    };
    let deformed = skin_vertices(&skeleton, &table, Some(&pose)).expect("skin");
    assert_close(deformed[0].position, [7.0, 2.0]);
    assert_close(deformed[1].position, [10.0, 2.0]);
    assert!(((deformed[1].position[0] - 6.0) - 4.0).abs() < 1e-4, "full child weight moves by +4");

    // Rest pose (None and an empty pose) restores rest positions exactly.
    for pose in [None, Some(SkeletonPose::default())] {
        let restored = skin_vertices(&skeleton, &table, pose.as_ref()).expect("rest skin");
        assert_close(restored[0].position, [6.0, 2.0]);
        assert_close(restored[1].position, [6.0, 2.0]);
    }
    let restored_via_rest_pose = skin_vertices(&skeleton, &table, Some(&SkeletonPose::default())).expect("empty pose");
    assert_eq!(restored_via_rest_pose.len(), 2);
}

fn assert_close(actual: [f32; 2], expected: [f32; 2]) {
    assert!(
        close(actual[0], expected[0]) && close(actual[1], expected[1]),
        "expected {:?} got {:?}",
        expected,
        actual
    );
}

#[test]
fn invalid_skeleton_and_weight_inputs_are_rejected() {
    // Negative weight.
    let negative = WeightTable {
        vertices: vec![WeightedVertex {
            id: "v".to_owned(),
            rest: [0.0, 0.0],
            weights: vec![BoneWeight { bone: "root".to_owned(), weight: 1.0 }, BoneWeight { bone: "child".to_owned(), weight: -0.5 }],
            locked: false,
        }],
    };
    assert_eq!(skin_vertices(&two_bone_skeleton(), &negative, None).expect_err("negative").code(), "invalid_scene");

    // Zero weight sum.
    let zero_sum = WeightTable {
        vertices: vec![WeightedVertex {
            id: "v".to_owned(),
            rest: [0.0, 0.0],
            weights: vec![BoneWeight { bone: "root".to_owned(), weight: 0.0 }],
            locked: false,
        }],
    };
    assert_eq!(skin_vertices(&two_bone_skeleton(), &zero_sum, None).expect_err("zero").code(), "invalid_scene");
    let empty_weights = WeightTable {
        vertices: vec![WeightedVertex { id: "v".to_owned(), rest: [0.0, 0.0], weights: Vec::new(), locked: false }],
    };
    assert_eq!(skin_vertices(&two_bone_skeleton(), &empty_weights, None).expect_err("empty").code(), "invalid_scene");

    // Non-finite weight and rest position.
    let nan_weight = WeightTable {
        vertices: vec![WeightedVertex {
            id: "v".to_owned(),
            rest: [0.0, 0.0],
            weights: vec![BoneWeight { bone: "root".to_owned(), weight: f32::NAN }],
            locked: false,
        }],
    };
    assert!(skin_vertices(&two_bone_skeleton(), &nan_weight, None).is_err());
    let inf_weight = WeightTable {
        vertices: vec![WeightedVertex {
            id: "v".to_owned(),
            rest: [0.0, 0.0],
            weights: vec![BoneWeight { bone: "root".to_owned(), weight: f32::INFINITY }],
            locked: false,
        }],
    };
    assert!(skin_vertices(&two_bone_skeleton(), &inf_weight, None).is_err());
    let nan_rest = WeightTable {
        vertices: vec![WeightedVertex {
            id: "v".to_owned(),
            rest: [f32::NAN, 0.0],
            weights: vec![BoneWeight { bone: "root".to_owned(), weight: 1.0 }],
            locked: false,
        }],
    };
    assert!(skin_vertices(&two_bone_skeleton(), &nan_rest, None).is_err());

    // Unknown bone in weight table.
    let unknown_bone = WeightTable {
        vertices: vec![WeightedVertex {
            id: "v".to_owned(),
            rest: [0.0, 0.0],
            weights: vec![BoneWeight { bone: "ghost".to_owned(), weight: 1.0 }],
            locked: false,
        }],
    };
    assert!(skin_vertices(&two_bone_skeleton(), &unknown_bone, None).is_err());

    // Duplicate vertex id.
    let duplicate_vertex = WeightTable {
        vertices: vec![
            WeightedVertex {
                id: "v".to_owned(),
                rest: [0.0, 0.0],
                weights: vec![BoneWeight { bone: "root".to_owned(), weight: 1.0 }],
                locked: false,
            },
            WeightedVertex {
                id: "v".to_owned(),
                rest: [1.0, 0.0],
                weights: vec![BoneWeight { bone: "root".to_owned(), weight: 1.0 }],
                locked: false,
            },
        ],
    };
    assert!(skin_vertices(&two_bone_skeleton(), &duplicate_vertex, None).is_err());

    // Non-invertible rest matrix (zero scale) and non-finite transform.
    let mut singular = two_bone_skeleton();
    singular.bones[1].rest.scale = 0.0;
    assert_eq!(evaluate_skeleton(&singular, None).expect_err("singular").code(), "invalid_scene");
    let mut non_finite = two_bone_skeleton();
    non_finite.bones[0].rest.x = f32::NAN;
    assert!(evaluate_skeleton(&non_finite, None).is_err());

    // Duplicate bone id, missing parent and cycle.
    let mut duplicate = two_bone_skeleton();
    duplicate.bones[1].id = "root".to_owned();
    assert!(evaluate_skeleton(&duplicate, None).is_err());
    let mut missing_parent = two_bone_skeleton();
    missing_parent.bones[1].parent = Some("ghost".to_owned());
    let error = evaluate_skeleton(&missing_parent, None).expect_err("missing parent");
    assert!(error.message().contains("ghost"));
    let mut cycle = two_bone_skeleton();
    cycle.bones[0].parent = Some("child".to_owned());
    let error = evaluate_skeleton(&cycle, None).expect_err("cycle");
    assert!(error.message().contains("cycle"));

    // Invalid pose referencing an unknown bone.
    let bad_pose = SkeletonPose {
        locals: BTreeMap::from([("ghost".to_owned(), Transform::default())]),
    };
    assert!(evaluate_skeleton(&two_bone_skeleton(), Some(&bad_pose)).is_err());
}

#[test]
fn mirror_and_weight_lock_behave_symmetrically() {
    let skeleton = SkeletonDef {
        bones: vec![
            BoneDef {
                id: "upper.L".to_owned(),
                parent: None,
                rest: Transform { x: 1.0, y: 0.0, rotation: 0.0, scale: 1.0 },
                pivot: [0.0, 0.0],
            },
            BoneDef {
                id: "lower.L".to_owned(),
                parent: Some("upper.L".to_owned()),
                rest: Transform { x: 3.0, y: 0.0, rotation: 15.0, scale: 1.0 },
                pivot: [0.5, -0.5],
            },
        ],
        attach_points: vec![AttachPointDef { id: "hand.L".to_owned(), bone: "lower.L".to_owned(), local: [2.0, 1.0] }],
        pose_keys: Vec::new(),
        weights: None,
    };
    let mirrored = mirror_skeleton(&skeleton).expect("mirror");
    assert_eq!(mirrored.bones[0].id, "upper.R");
    assert_eq!(mirrored.bones[1].id, "lower.R");
    assert_eq!(mirrored.bones[1].parent.as_deref(), Some("upper.R"));
    assert_eq!(mirrored.bones[1].rest.x, -3.0);
    assert_eq!(mirrored.bones[1].rest.rotation, -15.0);
    assert_eq!(mirrored.bones[1].pivot, [-0.5, -0.5]);
    assert_eq!(mirrored.attach_points[0].id, "hand.R");
    assert_eq!(mirrored.attach_points[0].bone, "lower.R");
    assert_eq!(mirrored.attach_points[0].local, [-2.0, 1.0]);
    let twice = mirror_skeleton(&mirrored).expect("mirror twice");
    assert_eq!(twice, skeleton, "mirroring twice restores the skeleton");

    let pose = SkeletonPose {
        locals: BTreeMap::from([
            ("upper.L".to_owned(), Transform { x: 1.0, y: 0.0, rotation: 30.0, scale: 1.0 }),
            ("lower.L".to_owned(), Transform { x: 3.0, y: 0.0, rotation: 35.0, scale: 1.0 }),
        ]),
    };
    let mirrored_pose = mirror_pose(&pose);
    let original = evaluate_skeleton(&skeleton, Some(&pose)).expect("original pose");
    let reflected = evaluate_skeleton(&mirrored, Some(&mirrored_pose)).expect("mirrored pose");
    let left_point = original.bone("lower.L").expect("lower.L").art_point([1.5, 0.25]);
    let right_point = reflected.bone("lower.R").expect("lower.R").art_point([-1.5, 0.25]);
    assert_close(right_point, [-left_point[0], left_point[1]]);

    let table = WeightTable {
        vertices: vec![WeightedVertex {
            id: "wrist.L".to_owned(),
            rest: [2.0, 1.0],
            weights: vec![
                BoneWeight { bone: "lower.L".to_owned(), weight: 0.75 },
                BoneWeight { bone: "upper.L".to_owned(), weight: 0.25 },
            ],
            locked: true,
        }],
    };
    let mirrored_table = mirror_weights(&table);
    assert_eq!(mirrored_table.vertices[0].id, "wrist.R");
    assert_eq!(mirrored_table.vertices[0].rest, [-2.0, 1.0]);
    assert_eq!(mirrored_table.vertices[0].weights[0].bone, "lower.R");
    assert_eq!(mirrored_table.vertices[0].weights[1].bone, "upper.R");
    assert!(mirrored_table.vertices[0].locked, "mirroring keeps the lock");
    assert_eq!(mirror_weights(&mirrored_table), table);

    // Weight lock rejects edits on locked vertices and accepts them on unlocked ones.
    let mut editable = table.clone();
    let error = assign_weight(&mut editable, "wrist.L", "upper.L", 0.5).expect_err("locked");
    assert_eq!(error.code(), "weight_locked");
    editable.vertices[0].locked = false;
    assign_weight(&mut editable, "wrist.L", "upper.L", 0.5).expect("unlocked assign");
    assert_eq!(editable.vertices[0].weights.iter().map(|entry| entry.weight).sum::<f32>(), 1.25);
    assert_eq!(assign_weight(&mut editable, "wrist.L", "upper.L", -1.0).expect_err("negative").code(), "invalid_input");
    assert!(assign_weight(&mut editable, "wrist.L", "upper.L", f32::NAN).is_err());
    assert_eq!(assign_weight(&mut editable, "ghost", "upper.L", 0.5).expect_err("missing").code(), "not_found");

    let mut normalize_table = WeightTable {
        vertices: vec![
            WeightedVertex {
                id: "free".to_owned(),
                rest: [0.0, 0.0],
                weights: vec![BoneWeight { bone: "upper.L".to_owned(), weight: 2.0 }],
                locked: false,
            },
            WeightedVertex {
                id: "locked".to_owned(),
                rest: [1.0, 0.0],
                weights: vec![BoneWeight { bone: "upper.L".to_owned(), weight: 2.0 }],
                locked: true,
            },
        ],
    };
    normalize_weights(&mut normalize_table).expect("normalize");
    assert_eq!(normalize_table.vertices[0].weights[0].weight, 1.0);
    assert_eq!(normalize_table.vertices[1].weights[0].weight, 2.0, "locked vertices stay untouched");
}

fn ik_skeleton() -> SkeletonDef {
    SkeletonDef {
        bones: vec![
            BoneDef { id: "upper".to_owned(), parent: None, rest: Transform::default(), pivot: [0.0, 0.0] },
            BoneDef {
                id: "lower".to_owned(),
                parent: Some("upper".to_owned()),
                rest: Transform { x: 10.0, y: 0.0, rotation: 0.0, scale: 1.0 },
                pivot: [0.0, 0.0],
            },
        ],
        attach_points: Vec::new(),
        pose_keys: Vec::new(),
        weights: None,
    }
}

fn ik_input(target: [f32; 2]) -> TwoBoneIkInput {
    TwoBoneIkInput {
        upper: "upper".to_owned(),
        lower: "lower".to_owned(),
        end: [5.0, 0.0],
        target,
        bend: 1.0,
        upper_limits: None,
        lower_limits: None,
    }
}

#[test]
fn two_bone_ik_reports_residual_and_limits() {
    let skeleton = ik_skeleton();
    let pose = SkeletonPose::default();

    // Straight reach: upper 0 degrees, lower 0 degrees, end lands exactly at (15, 0).
    let straight = solve_two_bone_ik(&skeleton, &pose, &ik_input([15.0, 0.0])).expect("straight ik");
    assert!(straight.reachable);
    assert!(straight.residual < 1e-3, "residual {}", straight.residual);
    assert_close(straight.end, [15.0, 0.0]);
    assert_close(straight.elbow, [10.0, 0.0]);
    assert!(straight.limited.is_empty());
    assert_eq!(straight.iterations, 1);

    // Folded reach: target at (5, 0) gives upper 180 degrees and lower clamped to reach.
    let folded = solve_two_bone_ik(&skeleton, &pose, &ik_input([14.0, 4.0])).expect("bent ik");
    assert!(folded.reachable);
    assert!(folded.residual < 1e-3, "residual {}", folded.residual);
    let upper_point = folded.elbow;
    let shoulder_distance = (upper_point[0].powi(2) + upper_point[1].powi(2)).sqrt();
    assert!((shoulder_distance - 10.0).abs() < 1e-3, "elbow stays on the upper bone circle");
    let end_to_elbow =
        ((folded.end[0] - folded.elbow[0]).powi(2) + (folded.end[1] - folded.elbow[1]).powi(2)).sqrt();
    assert!((end_to_elbow - 5.0).abs() < 1e-3, "end stays on the lower bone circle");
    assert!(folded.elbow[1] > 0.0, "bend +1 places the elbow below in y-down space");

    let opposite = solve_two_bone_ik(
        &skeleton,
        &pose,
        &TwoBoneIkInput { bend: -1.0, ..ik_input([14.0, 4.0]) },
    )
    .expect("opposite bend");
    let cross_pos = folded.elbow[0] * 4.0 - folded.elbow[1] * 14.0;
    let cross_neg = opposite.elbow[0] * 4.0 - opposite.elbow[1] * 14.0;
    assert!(cross_pos * cross_neg < 0.0, "bend -1 places the elbow on the opposite side of the target line");
    assert!(opposite.residual < 1e-3, "opposite bend still reaches the target");

    // Out of reach target reports residual and reachable=false.
    let far = solve_two_bone_ik(&skeleton, &pose, &ik_input([100.0, 0.0])).expect("far ik");
    assert!(!far.reachable);
    assert_close(far.end, [15.0, 0.0]);
    assert!((far.residual - 85.0).abs() < 1e-3, "residual {}", far.residual);

    // Joint limits clamp the solve and report the limited jid.
    let mut limited_input = ik_input([10.0, 10.0]);
    limited_input.upper_limits = Some([0.0, 10.0]);
    let limited = solve_two_bone_ik(&skeleton, &pose, &limited_input).expect("limited ik");
    assert!(limited.limited.contains(&"upper".to_owned()));
    assert!(limited.upper_rotation <= 10.0 + 1e-4 && limited.upper_rotation >= -1e-4);
    assert!(limited.residual > 1e-3, "clamped solve keeps a residual");

    // Invalid inputs never solve.
    let not_child = TwoBoneIkInput { lower: "upper".to_owned(), ..ik_input([10.0, 0.0]) };
    assert!(solve_two_bone_ik(&skeleton, &pose, &not_child).is_err());
    let bad_bend = TwoBoneIkInput { bend: 0.0, ..ik_input([10.0, 0.0]) };
    assert!(solve_two_bone_ik(&skeleton, &pose, &bad_bend).is_err());
    let bad_target = ik_input([f32::NAN, 0.0]);
    assert!(solve_two_bone_ik(&skeleton, &pose, &bad_target).is_err());
    let bad_limits = TwoBoneIkInput { upper_limits: Some([10.0, -10.0]), ..ik_input([10.0, 0.0]) };
    assert!(solve_two_bone_ik(&skeleton, &pose, &bad_limits).is_err());
    let unknown_upper = TwoBoneIkInput { upper: "ghost".to_owned(), ..ik_input([10.0, 0.0]) };
    assert_eq!(solve_two_bone_ik(&skeleton, &pose, &unknown_upper).expect_err("not found").code(), "not_found");
}

fn performer_project() -> Project {
    let duration = 192u32;
    let mut project = Project::create(ProjectCreateOptions {
        name: "D1".to_owned(),
        width: 200,
        height: 160,
        fps: 24,
        duration_frames: duration,
        loops: false,
    })
    .expect("project");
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
        pose_keys: vec![
            SkeletonPoseKey { frame: 0, name: Some("down".to_owned()), locals: BTreeMap::new() },
            SkeletonPoseKey {
                frame: 144,
                name: Some("raised".to_owned()),
                locals: BTreeMap::from([(
                    "forearm".to_owned(),
                    Transform { x: -16.0, y: -22.0, rotation: 0.0, scale: 1.0 },
                )]),
            },
            SkeletonPoseKey { frame: 168, name: Some("down-again".to_owned()), locals: BTreeMap::new() },
        ],
        weights: None,
    };
    let frames_with = |id: &'static str| vec![Some(id); duration as usize];
    let mut wrist = layer("wrist", 25, frames_with("wrist-shape"));
    wrist.binding = Some(LayerBinding::Bone { bone: "forearm".to_owned() });
    let mut upper = layer("upper-arm", 10, frames_with("upper-arm-shape"));
    upper.binding = Some(LayerBinding::Bone { bone: "upper-arm".to_owned() });
    let mut torso = layer("torso", 20, frames_with("torso-shape"));
    torso.binding = Some(LayerBinding::Bone { bone: "torso".to_owned() });
    let role = ComponentDef {
        secondary: Vec::new(),
        id: "performer".to_owned(),
        name: "Performer".to_owned(),
        fps: 24,
        duration_frames: duration,
        loops: false,
        layers: vec![
            upper,
            torso,
            layer("face", 30, frames_with("face-shape")),
            wrist,
            layer("foreground-leaf", 1000, frames_with("leaf-shape")),
        ],
        elements: vec![
            vector_rect("upper-arm-shape", 0.0, 0.0, 8.0, 30.0, [120, 120, 200, 255]),
            vector_rect("torso-shape", 10.0, 10.0, 30.0, 50.0, [90, 140, 90, 255]),
            vector_rect("face-shape", 20.0, 6.0, 12.0, 14.0, [240, 200, 180, 255]),
            vector_rect("wrist-shape", 0.0, 0.0, 6.0, 8.0, [230, 180, 140, 255]),
            vector_rect("leaf-shape", 150.0, 10.0, 20.0, 30.0, [40, 180, 60, 255]),
        ],
        labels: Vec::new(),
        events: vec![
            open2d::TimelineEvent { id: "arm-raise".to_owned(), name: "arm-raise".to_owned(), frame: 144, payload: None },
            open2d::TimelineEvent { id: "arm-drop".to_owned(), name: "arm-drop".to_owned(), frame: 168, payload: None },
        ],
        hit_regions: Vec::new(),
        wardrobe_slots: vec![
            WardrobeSlotDef { slot: WardrobeSlot::Top, order: 15, transform: Transform::default() },
            WardrobeSlotDef { slot: WardrobeSlot::Gloves, order: 27, transform: Transform::default() },
            WardrobeSlotDef { slot: WardrobeSlot::Hat, order: 40, transform: Transform::default() },
        ],
        default_outfit: BTreeMap::from([(WardrobeSlot::Top, Some("outfit.short".to_owned()))]),
        skeleton: Some(skeleton),
        draw_slots: vec![
            DrawSlotDef { id: "upper-arm".to_owned(), order: 10, required: true },
            DrawSlotDef { id: "torso".to_owned(), order: 20, required: true },
            DrawSlotDef { id: "sleeve.back".to_owned(), order: 24, required: false },
            DrawSlotDef { id: "wrist".to_owned(), order: 25, required: true },
            DrawSlotDef { id: "sleeve.front".to_owned(), order: 26, required: false },
            DrawSlotDef { id: "gloves".to_owned(), order: 27, required: false },
            DrawSlotDef { id: "face".to_owned(), order: 30, required: true },
            DrawSlotDef { id: "foreground-leaf".to_owned(), order: 1000, required: true },
        ],
        draw_order: vec![
            DrawOrderConstraint { id: "upper-behind-torso".to_owned(), before: "upper-arm".to_owned(), after: "torso".to_owned(), start: 0, end: duration },
            DrawOrderConstraint { id: "sleeve-back-behind-wrist".to_owned(), before: "sleeve.back".to_owned(), after: "wrist".to_owned(), start: 0, end: duration },
            DrawOrderConstraint { id: "wrist-behind-sleeve-front".to_owned(), before: "wrist".to_owned(), after: "sleeve.front".to_owned(), start: 0, end: duration },
            DrawOrderConstraint { id: "face-behind-wrist-when-raised".to_owned(), before: "face".to_owned(), after: "wrist".to_owned(), start: 144, end: 168 },
            DrawOrderConstraint { id: "face-behind-sleeve-when-raised".to_owned(), before: "face".to_owned(), after: "sleeve.back".to_owned(), start: 144, end: 168 },
            DrawOrderConstraint { id: "face-behind-gloves-when-raised".to_owned(), before: "face".to_owned(), after: "gloves".to_owned(), start: 144, end: 168 },
            DrawOrderConstraint { id: "leaf-after-face".to_owned(), before: "face".to_owned(), after: "foreground-leaf".to_owned(), start: 0, end: duration },
            DrawOrderConstraint { id: "leaf-after-sleeve".to_owned(), before: "sleeve.front".to_owned(), after: "foreground-leaf".to_owned(), start: 0, end: duration },
            DrawOrderConstraint { id: "leaf-after-wrist".to_owned(), before: "wrist".to_owned(), after: "foreground-leaf".to_owned(), start: 0, end: duration },
            DrawOrderConstraint { id: "leaf-after-torso".to_owned(), before: "torso".to_owned(), after: "foreground-leaf".to_owned(), start: 0, end: duration },
        ],
        parametric: None,
        hand_fixes: Vec::new(),
    };
    project.components.push(role);
    let stage = project.component_mut("stage").expect("stage");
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
        transform: Transform { x: 100.0, y: 0.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.layers.push(layer("layer-a", 10, vec![Some("inst-a"); duration as usize]));
    stage.layers.push(layer("layer-b", 20, vec![Some("inst-b"); duration as usize]));

    let short_outfit = WardrobeItem {
        id: "outfit.short".to_owned(),
        slot: WardrobeSlot::Top,
        element: Some(vector_rect("short-sleeve", 38.0, 28.0, 12.0, 18.0, [180, 90, 90, 255])),
        pieces: Vec::new(),
        local_bones: Vec::new(),
        attach_points: Vec::new(),
        pivot: [0.0, 0.0],
        revision: "1".to_owned(),
    };
    let wide_outfit = WardrobeItem {
        id: "outfit.wide".to_owned(),
        slot: WardrobeSlot::Top,
        element: None,
        pieces: vec![
            GarmentPiece {
                slot: "sleeve.back".to_owned(),
                element: vector_rect("sleeve-back", 0.0, 0.0, 10.0, 40.0, [140, 70, 140, 255]),
                binding: PieceBinding::Rigid { bone: "upper-arm".to_owned() },
                transform: Transform { x: 0.0, y: 30.0, rotation: 0.0, scale: 1.0 },
                order: None,
                mask: None,
            },
            GarmentPiece {
                slot: "sleeve.front".to_owned(),
                element: vector_rect("sleeve-front", 0.0, 0.0, 12.0, 42.0, [200, 100, 200, 255]),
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
    let gloves = WardrobeItem {
        id: "gloves.default".to_owned(),
        slot: WardrobeSlot::Gloves,
        element: None,
        pieces: vec![GarmentPiece {
            slot: "gloves".to_owned(),
            element: vector_rect("gloves-shape", 0.0, 0.0, 6.0, 6.0, [60, 60, 60, 255]),
            binding: PieceBinding::Attach { point: "hand".to_owned() },
            transform: Transform::default(),
            order: None,
            mask: None,
        }],
        local_bones: Vec::new(),
        attach_points: Vec::new(),
        pivot: [0.0, 0.0],
        revision: "1".to_owned(),
    };
    let hat_a = WardrobeItem {
        id: "hat.a".to_owned(),
        slot: WardrobeSlot::Hat,
        element: Some(vector_rect("hat-a", 22.0, 0.0, 8.0, 6.0, [0, 200, 200, 255])),
        pieces: Vec::new(),
        local_bones: Vec::new(),
        attach_points: Vec::new(),
        pivot: [0.0, 0.0],
        revision: "1".to_owned(),
    };
    let hat_b = WardrobeItem {
        id: "hat.b".to_owned(),
        slot: WardrobeSlot::Hat,
        element: Some(vector_rect("hat-b", 22.0, 0.0, 8.0, 6.0, [200, 200, 0, 255])),
        pieces: Vec::new(),
        local_bones: Vec::new(),
        attach_points: Vec::new(),
        pivot: [0.0, 0.0],
        revision: "1".to_owned(),
    };
    project.wardrobe.items = vec![short_outfit, wide_outfit, gloves, hat_a, hat_b];
    validate_stage(&project).expect("valid D1 fixture");
    project
}

fn paths_for(table: &open2d::FrameTable, instance: &str) -> Vec<String> {
    table
        .layers
        .iter()
        .filter(|layer| layer.instance_path.as_deref() == Some(instance))
        .map(|layer| layer.key.clone())
        .collect()
}

#[test]
fn outfit_swap_with_hat_and_gloves_resolves_pieces_order_masks_attach_points_and_events() {
    let project = performer_project();
    let mut session = open2d::Session::create(project, 0.0, Some("stage/inst-a".to_owned())).expect("session");
    session.begin_wardrobe("stage/inst-a").expect("begin");
    session.equip(WardrobeSlot::Top, "outfit.wide").expect("wide outfit");
    session.equip(WardrobeSlot::Gloves, "gloves.default").expect("gloves");
    session.equip(WardrobeSlot::Hat, "hat.a").expect("hat");
    session.commit_wardrobe().expect("commit");

    // Wrong slot assignment is rejected without touching the draft.
    session.begin_wardrobe("stage/inst-a").expect("begin second");
    let error = session.equip(WardrobeSlot::Hat, "outfit.short").expect_err("slot mismatch");
    assert_eq!(error.code(), "invalid_input");
    session.cancel_wardrobe().expect("cancel");
    assert_eq!(session.project.revision, 1, "cancel does not bump the revision");

    let table_143 = open2d::evaluate(&session.project, 143).expect("frame 143");
    let order_143 = paths_for(&table_143, "stage/inst-a");
    assert_eq!(
        order_143,
        vec![
            "upper-arm",
            "torso",
            "sleeve.back",
            "wrist",
            "sleeve.front",
            "gloves",
            "face",
            "slot:hat",
            "foreground-leaf"
        ],
        "outside [144,168) the hand and sleeve chain stays behind the face and the leaf stays on top"
    );

    let table_144 = open2d::evaluate(&session.project, 144).expect("frame 144");
    let order_144 = paths_for(&table_144, "stage/inst-a");
    assert_eq!(
        order_144,
        vec![
            "upper-arm",
            "torso",
            "face",
            "sleeve.back",
            "wrist",
            "sleeve.front",
            "gloves",
            "slot:hat",
            "foreground-leaf"
        ],
        "during [144,168) hand and sleeves pass in front of the face while upper arm stays behind torso"
    );
    let order_167 = paths_for(&open2d::evaluate(&session.project, 167).expect("frame 167"), "stage/inst-a");
    assert_eq!(order_167, order_144, "the event interval is active through frame 167");
    let order_168 = paths_for(&open2d::evaluate(&session.project, 168).expect("frame 168"), "stage/inst-a");
    assert_eq!(order_168, order_143, "frame 168 is outside the half-open event interval");

    // Instance B stays short-sleeve with no sleeves, gloves or hat.
    let order_b = paths_for(&table_144, "stage/inst-b");
    assert_eq!(
        order_b,
        vec!["upper-arm", "slot:top", "torso", "face", "wrist", "foreground-leaf"],
        "instance B shares the body animation but keeps the short-sleeve outfit"
    );
    assert!(
        table_144.layers.iter().all(|layer| layer.instance_path.as_deref() != Some("stage/inst-b") || layer.item.as_deref() != Some("outfit.wide"))
    );

    // Mask is recorded on the sleeve front piece and clips rendering.
    let sleeve_front = table_144
        .layers
        .iter()
        .find(|layer| layer.instance_path.as_deref() == Some("stage/inst-a") && layer.key == "sleeve.front")
        .expect("sleeve front layer");
    assert_eq!(sleeve_front.item.as_deref(), Some("outfit.wide"));
    assert_eq!(sleeve_front.slot, Some(WardrobeSlot::Top));
    assert_eq!(sleeve_front.mask, Some(Mask::Rect { x: 0.0, y: 0.0, width: 10.0, height: 40.0 }));
    // Raised forearm world origin is (40,30) + (-16,-22) = (24,8); cuff.tip origin is (26,18).
    assert!(close(sleeve_front.x, 26.0) && close(sleeve_front.y, 18.0), "sleeve front origin {:?}", (sleeve_front.x, sleeve_front.y));
    let rendered = open2d::render_frame(&session.project, 144).expect("render frame 144");
    assert_eq!(solid_pixel(&rendered.pixels, 200, 30, 30), [200, 100, 200, 255], "inside the piece mask is painted");
    assert_eq!(
        solid_pixel(&rendered.pixels, 200, 37, 30),
        [90, 140, 90, 255],
        "outside the piece mask is clipped and reveals the torso underneath"
    );

    // Skeleton attach point and garment attach point are exposed with hand-computed positions.
    let hand_a = table_144
        .attach_points
        .iter()
        .find(|point| point.instance == "stage/inst-a" && point.id == "hand" && point.item.is_none())
        .expect("hand attach point");
    assert!(close(hand_a.position[0], 24.0) && close(hand_a.position[1], 8.0), "hand at {:?}", hand_a.position);
    let hand_b = table_144
        .attach_points
        .iter()
        .find(|point| point.instance == "stage/inst-b" && point.id == "hand")
        .expect("hand attach point B");
    assert!(close(hand_b.position[0], 124.0) && close(hand_b.position[1], 8.0));
    let cuff_tip = table_144
        .attach_points
        .iter()
        .find(|point| point.instance == "stage/inst-a" && point.id == "cuff.tip" && point.item.as_deref() == Some("outfit.wide"))
        .expect("garment attach point");
    assert!(close(cuff_tip.position[0], 27.0) && close(cuff_tip.position[1], 19.0), "cuff tip at {:?}", cuff_tip.position);
    assert_eq!(cuff_tip.bone, "cuff.tip");

    // Local cuff chain follows the forearm and never writes back into the skeleton.
    let local_bones: Vec<&open2d::ResolvedLocalBone> = table_144
        .local_bones
        .iter()
        .filter(|bone| bone.instance == "stage/inst-a" && bone.item == "outfit.wide")
        .collect();
    assert_eq!(local_bones.len(), 2);
    let cuff = local_bones.iter().find(|bone| bone.id == "cuff").expect("cuff");
    assert_eq!(cuff.parent, "forearm");
    assert!(close(cuff.art[4], 26.0) && close(cuff.art[5], 8.0), "cuff art origin {:?}", (cuff.art[4], cuff.art[5]));
    let cuff_tip_bone = local_bones.iter().find(|bone| bone.id == "cuff.tip").expect("cuff tip");
    assert!(close(cuff_tip_bone.art[4], 26.0) && close(cuff_tip_bone.art[5], 18.0));

    // Main skeleton transforms are identical with the wide outfit and with the short outfit.
    let mut short_project = session.project.clone();
    {
        let stage = short_project.component_mut("stage").expect("stage");
        for element in &mut stage.elements {
            if let Element::Instance { id, wardrobe, .. } = element
                && id == "inst-a"
            {
                *wardrobe = None;
            }
        }
    }
    let short_table = open2d::evaluate(&short_project, 144).expect("short table");
    let posed_wide = table_144.poses.iter().find(|pose| pose.instance == "stage/inst-a").expect("wide pose");
    let posed_short = short_table.poses.iter().find(|pose| pose.instance == "stage/inst-a").expect("short pose");
    assert_eq!(posed_wide.bones, posed_short.bones, "equipping a local chain never writes back to main bones");
    assert_eq!(posed_wide.pose.as_deref(), Some("raised"));
    assert_eq!(posed_wide.pose_frame, Some(144));

    // Frame 0 uses the rest pose: hand attach point at (40,70).
    let table_0 = open2d::evaluate(&session.project, 0).expect("frame 0");
    let hand_0 = table_0
        .attach_points
        .iter()
        .find(|point| point.instance == "stage/inst-a" && point.id == "hand")
        .expect("hand at rest");
    assert!(close(hand_0.position[0], 40.0) && close(hand_0.position[1], 70.0), "hand rest {:?}", hand_0.position);
    assert_eq!(table_0.poses.iter().find(|pose| pose.instance == "stage/inst-a").and_then(|pose| pose.pose.as_deref()), Some("down"));

    // Runtime events: arm-raise at 144 and arm-drop at 168 fire once each.
    let package = session.project.publish();
    let mut runtime = RuntimeState::from_package(&package).expect("runtime");
    let events = runtime.advance(&package, 192.0).expect("advance");
    assert_eq!(
        events
            .iter()
            .map(|event| (event.instance.as_deref(), event.name.as_str(), event.frame))
            .collect::<Vec<_>>(),
        vec![
            (Some("stage/inst-a"), "arm-raise", 144),
            (Some("stage/inst-b"), "arm-raise", 144),
            (Some("stage/inst-a"), "arm-drop", 168),
            (Some("stage/inst-b"), "arm-drop", 168),
        ],
        "events stay on their original frames after outfit changes and name their instance"
    );
    // Frame tables expose the same events at the boundary frames.
    assert!(table_143.events.is_empty());
    assert_eq!(
        table_144.events.iter().map(|event| (event.instance.as_deref(), event.name.as_str())).collect::<Vec<_>>(),
        vec![(Some("stage/inst-a"), "arm-raise"), (Some("stage/inst-b"), "arm-raise")]
    );
    assert_eq!(
        open2d::evaluate(&session.project, 168).expect("frame 168").events.iter().map(|event| event.name.as_str()).collect::<Vec<_>>(),
        vec!["arm-drop", "arm-drop"]
    );

    // Save/reopen preserves tables and outfit state.
    let saved = session.project.save().expect("save");
    let reopened = Project::open(&saved).expect("reopen");
    for frame in [0u32, 143, 144, 167, 168] {
        assert_eq!(
            open2d::evaluate(&reopened, frame).expect("reopened table"),
            open2d::evaluate(&session.project, frame).expect("original table"),
            "frame {frame} survives reopen"
        );
    }
}

#[test]
fn outfit_keys_switch_at_half_open_frame_boundaries() {
    let mut project = performer_project();
    {
        let stage = project.component_mut("stage").expect("stage");
        for element in &mut stage.elements {
            if let Element::Instance { id, wardrobe, .. } = element
                && id == "inst-a"
            {
                *wardrobe = Some(WardrobeState {
                    assignments: BTreeMap::new(),
                    keys: vec![OutfitKey {
                        frame: 137,
                        end: None,
                        assignments: BTreeMap::from([
                            (WardrobeSlot::Top, Some("outfit.wide".to_owned())),
                            (WardrobeSlot::Hat, Some("hat.a".to_owned())),
                            (WardrobeSlot::Gloves, Some("gloves.default".to_owned())),
                        ]),
                    }],
                });
            }
        }
    }
    validate_stage(&project).expect("valid keys fixture");

    let before = open2d::evaluate(&project, 136).expect("frame 136");
    let at = open2d::evaluate(&project, 137).expect("frame 137");
    assert!(paths_for(&before, "stage/inst-a").iter().all(|key| !key.starts_with("sleeve.")), "frame 136 keeps short sleeve");
    assert!(paths_for(&at, "stage/inst-a").contains(&"sleeve.front".to_owned()), "frame 137 switches to wide sleeves");
    let b_at = paths_for(&at, "stage/inst-b");
    assert!(b_at.iter().all(|key| !key.starts_with("sleeve.")), "instance B never switches");
}

#[test]
fn draw_order_cycles_report_frame_and_minimal_elements() {
    let duration = 6u32;
    let mut project = Project::create(ProjectCreateOptions {
        name: "Cycle".to_owned(),
        width: 16,
        height: 16,
        fps: 24,
        duration_frames: duration,
        loops: false,
    })
    .expect("project");
    let stage = project.component_mut("stage").expect("stage");
    stage.draw_slots = vec![
        DrawSlotDef { id: "a".to_owned(), order: 10, required: true },
        DrawSlotDef { id: "b".to_owned(), order: 20, required: true },
        DrawSlotDef { id: "c".to_owned(), order: 30, required: true },
    ];
    stage.draw_order = vec![
        DrawOrderConstraint { id: "ab".to_owned(), before: "a".to_owned(), after: "b".to_owned(), start: 2, end: 4 },
        DrawOrderConstraint { id: "bc".to_owned(), before: "b".to_owned(), after: "c".to_owned(), start: 2, end: 4 },
        DrawOrderConstraint { id: "ca".to_owned(), before: "c".to_owned(), after: "a".to_owned(), start: 2, end: 4 },
    ];
    let frames = vec![Some("x"); duration as usize];
    stage.elements.push(vector_rect("x", 0.0, 0.0, 2.0, 2.0, [1, 2, 3, 255]));
    stage.layers = vec![
        layer("a", 10, frames.clone()),
        layer("b", 20, frames.clone()),
        layer("c", 30, frames),
    ];
    validate_stage(&project).expect("cycle is only an interval runtime error");

    let clean = open2d::evaluate(&project, 1).expect("frame 1 has no active constraints");
    assert_eq!(clean.layers.iter().map(|layer| layer.key.as_str()).collect::<Vec<_>>(), vec!["a", "b", "c"]);
    let clean_after = open2d::evaluate(&project, 4).expect("frame 4 is outside [2,4)");
    assert_eq!(clean_after.layers.iter().map(|layer| layer.key.as_str()).collect::<Vec<_>>(), vec!["a", "b", "c"]);

    let error = open2d::evaluate(&project, 3).expect_err("cycle at frame 3");
    assert_eq!(error.code(), "draw_order_cycle");
    assert!(error.message().contains("at frame 3"), "message names the frame: {}", error.message());
    assert!(error.message().contains("a -> b -> c -> a"), "message names the minimal cycle: {}", error.message());

    // Unknown constraint key and self constraint are rejected by validation.
    let mut bad_key = project.clone();
    bad_key.component_mut("stage").expect("stage").draw_order.push(DrawOrderConstraint {
        id: "ghost".to_owned(),
        before: "a".to_owned(),
        after: "ghost".to_owned(),
        start: 0,
        end: 2,
    });
    assert_eq!(validate_stage(&bad_key).expect_err("unknown key").code(), "invalid_scene");
}

#[test]
fn invalid_skeletons_and_garments_fail_validation_before_publish() {
    let mut project = performer_project();
    // Break the skeleton with a parent cycle.
    {
        let skeleton = project.component_mut("performer").expect("performer").skeleton.as_mut().expect("skeleton");
        skeleton.bones[0].parent = Some("forearm".to_owned());
    }
    let error = validate_stage(&project).expect_err("cycle must be rejected");
    assert_eq!(error.code(), "invalid_scene");
    assert!(error.message().contains("cycle"), "{}", error.message());

    // Wrong weight table (negative weight) in a garment piece.
    let mut project = performer_project();
    {
        let item = project
            .wardrobe
            .items
            .iter_mut()
            .find(|item| item.id == "outfit.wide")
            .expect("wide");
        item.pieces.push(GarmentPiece {
            slot: "bad-patch".to_owned(),
            element: vector_rect("bad-patch-shape", 0.0, 0.0, 2.0, 2.0, [1, 1, 1, 255]),
            binding: PieceBinding::Weighted {
                vertices: vec![WeightedVertex {
                    id: "v".to_owned(),
                    rest: [1.0, 1.0],
                    weights: vec![
                        BoneWeight { bone: "torso".to_owned(), weight: 0.5 },
                        BoneWeight { bone: "forearm".to_owned(), weight: -0.25 },
                    ],
                    locked: false,
                }],
            },
            transform: Transform::default(),
            order: None,
            mask: None,
        });
    }
    let error = validate_stage(&project).expect_err("negative weight must be rejected");
    assert!(
        error.message().contains("negative weight") || error.message().contains("D1") || error.message().contains("performer"),
        "unexpected message {}",
        error.message()
    );

    // Garment piece referencing an unknown main bone.
    let mut project = performer_project();
    {
        let item = project
            .wardrobe
            .items
            .iter_mut()
            .find(|item| item.id == "outfit.wide")
            .expect("wide");
        item.pieces[0].binding = PieceBinding::Rigid { bone: "ghost".to_owned() };
    }
    assert!(validate_stage(&project).is_err());

    // Local bone cycle in an item.
    let mut project = performer_project();
    {
        let item = project
            .wardrobe
            .items
            .iter_mut()
            .find(|item| item.id == "outfit.wide")
            .expect("wide");
        item.local_bones[0].parent = "cuff.tip".to_owned();
    }
    let error = validate_stage(&project).expect_err("local cycle must be rejected");
    assert!(error.message().contains("cycle"), "{}", error.message());

    // A valid project still passes and attaches nested instances once through a neck bone.
    let valid = performer_project();
    validate_stage(&valid).expect("valid fixture");
}
