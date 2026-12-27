//! A3 + D2 acceptance: boneless parametric head, key shapes, corrections,
//! view coverage, clamping diagnostics and a single neck attachment transform.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::{
    AttachPointDef, BoneDef, ComponentDef, DrawOrderConstraint, DrawSlotDef, Element, EvalOverrides, FrameTable,
    InstanceAttachment, Layer, Mask, ParametricCorrection, ParametricDef, ParametricElementKey, ParametricGridDef,
    ParametricGridKey, ParametricLayerDef, ParametricNodeCorrection, ParametricNodeKey, ParametricRotationNode,
    ParametricViewDef, ParameterDef, Project, ProjectCreateOptions, SkeletonDef, Transform, Tween, TweenKey, VectorShape,
    ViewPiece,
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

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn assert_point(actual: [f32; 2], expected: [f32; 2], label: &str) {
    assert!(
        close(actual[0], expected[0]) && close(actual[1], expected[1]),
        "{label}: expected {:?} got {:?}",
        expected,
        actual
    );
}

fn apply(matrix: [f32; 6], point: [f32; 2]) -> [f32; 2] {
    [
        matrix[0] * point[0] + matrix[2] * point[1] + matrix[4],
        matrix[1] * point[0] + matrix[3] * point[1] + matrix[5],
    ]
}

fn head_component(id: &str, fps: u32, duration: u32, missing_three_quarter: bool) -> ComponentDef {
    let none_frames: Vec<Option<&str>> = vec![None; duration as usize];
    let base_frames: Vec<Option<&str>> = vec![Some("head.shape"); duration as usize];
    let pupil_frames: Vec<Option<&str>> = vec![Some("pupil.shape"); duration as usize];
    let eyes_layer = ParametricLayerDef {
        layer: "eyes".to_owned(),
        views: if missing_three_quarter { vec!["front".to_owned()] } else { Vec::new() },
        elements: vec![
            ParametricElementKey { parameter: "blink".to_owned(), value: 0.0, element: "eye.open".to_owned(), view: None },
            ParametricElementKey { parameter: "blink".to_owned(), value: 0.5, element: "eye.half".to_owned(), view: None },
            ParametricElementKey { parameter: "blink".to_owned(), value: 1.0, element: "eye.closed".to_owned(), view: None },
        ],
        nodes: Vec::new(),
        grid: None,
        grid_keys: Vec::new(),
    };
    let mouth_layer = ParametricLayerDef {
        layer: "mouth".to_owned(),
        views: Vec::new(),
        elements: vec![
            ParametricElementKey { parameter: "talk".to_owned(), value: 0.0, element: "mouth.closed".to_owned(), view: None },
            ParametricElementKey { parameter: "talk".to_owned(), value: 0.5, element: "mouth.mid".to_owned(), view: None },
            ParametricElementKey { parameter: "talk".to_owned(), value: 1.0, element: "mouth.open".to_owned(), view: None },
        ],
        nodes: Vec::new(),
        grid: None,
        grid_keys: Vec::new(),
    };
    let zero_offsets = vec![[0.0, 0.0]; 4];
    let breath_key_one = vec![[0.0, -2.0], [0.0, -2.0], [0.0, 0.0], [0.0, 0.0]];
    let base_layer = ParametricLayerDef {
        layer: "head-base".to_owned(),
        views: Vec::new(),
        elements: Vec::new(),
        nodes: Vec::new(),
        grid: Some(ParametricGridDef { rest: vec![[0.0, 0.0], [20.0, 0.0], [0.0, 20.0], [20.0, 20.0]] }),
        grid_keys: vec![
            ParametricGridKey { parameter: "breath".to_owned(), value: 0.0, offsets: zero_offsets.clone(), view: None },
            ParametricGridKey { parameter: "breath".to_owned(), value: 1.0, offsets: breath_key_one, view: None },
        ],
    };
    let pupil_layer = ParametricLayerDef {
        layer: "pupil".to_owned(),
        views: Vec::new(),
        elements: Vec::new(),
        nodes: vec![
            ParametricRotationNode {
                id: "move".to_owned(),
                pivot: [0.0, 0.0],
                keys: vec![
                    ParametricNodeKey { parameter: "yaw".to_owned(), value: -1.0, rotation: 0.0, offset: [3.0, 0.0], view: None },
                    ParametricNodeKey { parameter: "yaw".to_owned(), value: 0.0, rotation: 0.0, offset: [0.0, 0.0], view: None },
                    ParametricNodeKey { parameter: "yaw".to_owned(), value: 1.0, rotation: 0.0, offset: [-3.0, 0.0], view: None },
                    ParametricNodeKey { parameter: "pitch".to_owned(), value: -1.0, rotation: 0.0, offset: [0.0, 2.0], view: None },
                    ParametricNodeKey { parameter: "pitch".to_owned(), value: 0.0, rotation: 0.0, offset: [0.0, 0.0], view: None },
                    ParametricNodeKey { parameter: "pitch".to_owned(), value: 1.0, rotation: 0.0, offset: [0.0, -2.0], view: None },
                ],
            },
            ParametricRotationNode {
                id: "tilt".to_owned(),
                pivot: [1.0, 0.0],
                keys: vec![
                    ParametricNodeKey { parameter: "yaw".to_owned(), value: -1.0, rotation: 0.0, offset: [0.0, 0.0], view: None },
                    ParametricNodeKey { parameter: "yaw".to_owned(), value: 0.0, rotation: 0.0, offset: [0.0, 0.0], view: None },
                    ParametricNodeKey { parameter: "yaw".to_owned(), value: 1.0, rotation: -10.0, offset: [0.0, 0.0], view: None },
                ],
            },
        ],
        grid: None,
        grid_keys: Vec::new(),
    };
    let mut eyes_layer_value = layer(
        "eyes",
        20,
        none_frames.clone(),
        Transform { x: 30.0, y: 12.0, rotation: 0.0, scale: 1.0 },
    );
    eyes_layer_value.mask = Some(Mask::Rect { x: 0.0, y: 0.0, width: 10.0, height: 8.0 });
    let three_quarter_required = if missing_three_quarter {
        vec![
            ViewPiece { layer: "eyes".to_owned(), element: "eye.far".to_owned(), parameter: "blink".to_owned() },
            ViewPiece { layer: "mouth".to_owned(), element: "mouth.closed".to_owned(), parameter: "talk".to_owned() },
        ]
    }
    else {
        vec![
            ViewPiece { layer: "eyes".to_owned(), element: "eye.open".to_owned(), parameter: "blink".to_owned() },
            ViewPiece { layer: "mouth".to_owned(), element: "mouth.closed".to_owned(), parameter: "talk".to_owned() },
        ]
    };
    ComponentDef {
        secondary: Vec::new(),
        id: id.to_owned(),
        name: "Parametric Head".to_owned(),
        fps,
        duration_frames: duration,
        loops: false,
        layers: vec![
            layer(
                "head-base",
                10,
                base_frames,
                Transform { x: 10.0, y: 10.0, rotation: 0.0, scale: 1.0 },
            ),
            layer(
                "pupil",
                15,
                pupil_frames,
                Transform { x: 30.0, y: 20.0, rotation: 0.0, scale: 1.0 },
            ),
            eyes_layer_value,
            layer(
                "mouth",
                25,
                none_frames,
                Transform { x: 30.0, y: 25.0, rotation: 0.0, scale: 1.0 },
            ),
        ],
        elements: vec![
            rect("head.shape", 0.0, 0.0, 20.0, 20.0, [240, 220, 200, 255]),
            rect("pupil.shape", 0.0, 0.0, 2.0, 2.0, [20, 20, 60, 255]),
            rect("eye.open", 2.0, 8.0, 4.0, 2.0, [30, 30, 30, 255]),
            rect("eye.half", 2.0, 9.0, 4.0, 1.0, [30, 30, 30, 255]),
            rect("eye.closed", 2.0, 10.0, 4.0, 1.0, [30, 30, 30, 255]),
            rect("eye.far", 2.0, 8.0, 3.0, 2.0, [30, 30, 30, 255]),
            rect("mouth.closed", 8.0, 14.0, 4.0, 1.0, [160, 40, 40, 255]),
            rect("mouth.mid", 8.0, 13.0, 4.0, 2.0, [160, 40, 40, 255]),
            rect("mouth.open", 8.0, 12.0, 4.0, 3.0, [160, 40, 40, 255]),
        ],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: Vec::new(),
        default_outfit: BTreeMap::new(),
        skeleton: None,
        draw_slots: vec![
            DrawSlotDef { id: "head-base".to_owned(), order: 10, required: true },
            DrawSlotDef { id: "pupil".to_owned(), order: 15, required: true },
            DrawSlotDef { id: "eyes".to_owned(), order: 20, required: true },
            DrawSlotDef { id: "mouth".to_owned(), order: 25, required: true },
        ],
        draw_order: vec![DrawOrderConstraint {
            id: "pupil-behind-eyes".to_owned(),
            before: "pupil".to_owned(),
            after: "eyes".to_owned(),
            start: 0,
            end: duration,
        }],
        parametric: Some(ParametricDef {
            parameters: vec![
                ParameterDef { id: "yaw".to_owned(), min: -1.0, max: 1.0, neutral: 0.0 },
                ParameterDef { id: "pitch".to_owned(), min: -1.0, max: 1.0, neutral: 0.0 },
                ParameterDef { id: "blink".to_owned(), min: 0.0, max: 1.0, neutral: 0.0 },
                ParameterDef { id: "talk".to_owned(), min: 0.0, max: 1.0, neutral: 0.0 },
                ParameterDef { id: "breath".to_owned(), min: 0.0, max: 1.0, neutral: 0.0 },
            ],
            views: vec![
                ParametricViewDef {
                    id: "front".to_owned(),
                    parameter: "yaw".to_owned(),
                    min: -1.0,
                    max: 0.5,
                    frames: None,
                    required: vec![
                        ViewPiece { layer: "eyes".to_owned(), element: "eye.open".to_owned(), parameter: "blink".to_owned() },
                        ViewPiece { layer: "mouth".to_owned(), element: "mouth.closed".to_owned(), parameter: "talk".to_owned() },
                    ],
                },
                ParametricViewDef {
                    id: "three-quarter".to_owned(),
                    parameter: "yaw".to_owned(),
                    min: 0.5,
                    max: 1.0,
                    frames: None,
                    required: three_quarter_required,
                },
            ],
            layers: vec![base_layer, pupil_layer, eyes_layer, mouth_layer],
            corrections: vec![
                ParametricCorrection {
                    id: "yaw-blink-closed".to_owned(),
                    at: BTreeMap::from([("yaw".to_owned(), 1.0), ("blink".to_owned(), 1.0)]),
                    layer: "pupil".to_owned(),
                    element: None,
                    nodes: vec![ParametricNodeCorrection { node: "tilt".to_owned(), rotation: 5.0, offset: [1.0, 0.0] }],
                    grid_offsets: Vec::new(),
                    view: None,
                    ..Default::default()
                },
                ParametricCorrection {
                    id: "yaw-blink-half-foreshorten".to_owned(),
                    at: BTreeMap::from([("yaw".to_owned(), 1.0), ("blink".to_owned(), 0.5)]),
                    layer: "eyes".to_owned(),
                    element: Some("eye.closed".to_owned()),
                    nodes: Vec::new(),
                    grid_offsets: Vec::new(),
                    view: None,
                    ..Default::default()
                },
            ],
            tracks: Vec::new(),
        }),
        hand_fixes: Vec::new(),
    }
}

fn standalone_head(missing_three_quarter: bool) -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Head".to_owned(),
        width: 80,
        height: 60,
        fps: 24,
        duration_frames: 4,
        loops: false,
    })
    .expect("project");
    let head = head_component("stage", 24, 4, missing_three_quarter);
    *project.component_mut("stage").expect("stage") = head;
    validate_stage(&project).expect("valid parametric head");
    project
}

fn evaluate_params(project: &Project, params: &[(&str, f32)]) -> Result<FrameTable, open2d::Open2dError> {
    let overrides = EvalOverrides {
        secondary_checkpoints: Default::default(),
        parameters: params.iter().map(|(name, value)| ((*name).to_owned(), *value)).collect(),
        ..Default::default()
    };
    open2d::evaluate_with(project, 0, &overrides)
}

fn find_layer<'a>(table: &'a FrameTable, key: &str) -> &'a open2d::DrawLayer {
    table.layers.iter().find(|layer| layer.key == key).expect("layer present")
}

#[test]
fn parametric_head_turn_blink_talk_breath_and_combined_corrections() {
    let project = standalone_head(false);

    // Neutral input resolves default element ids, identity node matrices and the neutral breath grid.
    let neutral = evaluate_params(&project, &[]).expect("neutral head");
    assert_eq!(
        neutral.layers.iter().map(|layer| layer.key.as_str()).collect::<Vec<_>>(),
        vec!["head-base", "pupil", "eyes", "mouth"]
    );
    assert_eq!(find_layer(&neutral, "eyes").element, "eye.open");
    assert_eq!(find_layer(&neutral, "mouth").element, "mouth.closed");
    assert_eq!(
        neutral.parameters.get("stage").expect("parameters"),
        &BTreeMap::from([
            ("yaw".to_owned(), 0.0),
            ("pitch".to_owned(), 0.0),
            ("blink".to_owned(), 0.0),
            ("talk".to_owned(), 0.0),
            ("breath".to_owned(), 0.0),
        ])
    );
    assert_eq!(neutral.views.get("stage").map(String::as_str), Some("front"));
    assert!(neutral.diagnostics.is_empty());
    let pupil = find_layer(&neutral, "pupil");
    let move_node = pupil.nodes.iter().find(|node| node.id == "move").expect("move node");
    assert_eq!(move_node.offset, [0.0, 0.0]);
    assert_eq!(move_node.local_matrix, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    assert_eq!(move_node.matrix, [1.0, 0.0, 0.0, 1.0, 30.0, 20.0]);
    let tilt_node = pupil.nodes.iter().find(|node| node.id == "tilt").expect("tilt node");
    assert_eq!(tilt_node.rotation, 0.0);
    assert_eq!(
        find_layer(&neutral, "head-base").mesh.clone().expect("neutral grid"),
        vec![[10.0, 10.0], [30.0, 10.0], [10.0, 30.0], [30.0, 30.0]]
    );
    assert_eq!(
        find_layer(&neutral, "eyes").mask,
        Some(Mask::Rect { x: 0.0, y: 0.0, width: 10.0, height: 8.0 }),
        "parametric layers keep their masks"
    );
    assert_eq!(neutral.layers[0].key, "head-base");
    assert_eq!(neutral.layers[2].key, "eyes");

    // Turn to the three-quarter view at the boundary yaw = 0.5.
    let turned = evaluate_params(&project, &[("yaw", 0.5)]).expect("turned head");
    assert_eq!(turned.views.get("stage").map(String::as_str), Some("three-quarter"), "boundary belongs to the new view");
    let move_node = find_layer(&turned, "pupil").nodes.iter().find(|node| node.id == "move").expect("move");
    assert_point(move_node.offset, [-1.5, 0.0], "yaw 0.5 interpolates pupil offset");
    assert_point([move_node.local_matrix[4], move_node.local_matrix[5]], [-1.5, 0.0], "move local matrix translation");
    assert_point([move_node.matrix[4], move_node.matrix[5]], [28.5, 20.0], "move stage translation");
    let tilt_node = find_layer(&turned, "pupil").nodes.iter().find(|node| node.id == "tilt").expect("tilt");
    assert!(close(tilt_node.rotation, -5.0), "yaw 0.5 interpolates tilt rotation to -5, got {}", tilt_node.rotation);
    assert_point(apply(tilt_node.matrix, [1.0, 0.0]), [31.0, 20.0], "tilt pivot maps to layer pivot");
    // yaw just below the boundary stays in the front view.
    let near = evaluate_params(&project, &[("yaw", 0.25)]).expect("front quarter");
    assert_eq!(near.views.get("stage").map(String::as_str), Some("front"));
    let near_move = find_layer(&near, "pupil").nodes.iter().find(|node| node.id == "move").expect("move");
    assert_point(near_move.offset, [-0.75, 0.0], "yaw 0.25 offset");
    let negative = evaluate_params(&project, &[("yaw", -1.0)]).expect("negative yaw");
    assert_point(
        find_layer(&negative, "pupil").nodes.iter().find(|node| node.id == "move").unwrap().offset,
        [3.0, 0.0],
        "yaw -1 mirrors the pupil offset",
    );

    // Pitch shifts vertically only.
    let up = evaluate_params(&project, &[("pitch", 1.0)]).expect("pitch up");
    assert_point(
        find_layer(&up, "pupil").nodes.iter().find(|node| node.id == "move").unwrap().offset,
        [0.0, -2.0],
        "pitch 1 moves the pupil up two pixels",
    );
    let down = evaluate_params(&project, &[("pitch", -1.0)]).expect("pitch down");
    assert_point(
        find_layer(&down, "pupil").nodes.iter().find(|node| node.id == "move").unwrap().offset,
        [0.0, 2.0],
        "pitch -1 moves the pupil down two pixels",
    );

    // Half and fully closed eyes, plus talking mouth shapes.
    let half = evaluate_params(&project, &[("blink", 0.5)]).expect("half blink");
    assert_eq!(find_layer(&half, "eyes").element, "eye.half");
    assert_eq!(find_layer(&half, "eyes").nodes.len(), 0);
    let closed = evaluate_params(&project, &[("blink", 1.0)]).expect("closed blink");
    assert_eq!(find_layer(&closed, "eyes").element, "eye.closed");
    assert_eq!(find_layer(&evaluate_params(&project, &[("talk", 0.5)]).unwrap(), "mouth").element, "mouth.mid");
    assert_eq!(find_layer(&evaluate_params(&project, &[("talk", 1.0)]).unwrap(), "mouth").element, "mouth.open");

    // Local mesh deformation by breath: top grid row shifts up by one at breath 0.5.
    let breathing = evaluate_params(&project, &[("breath", 0.5)]).expect("breath");
    let mesh = find_layer(&breathing, "head-base").mesh.clone().expect("mesh");
    assert_eq!(mesh.len(), 4);
    assert_point(mesh[0], [10.0, 9.0], "breath grid vertex 0");
    assert_point(mesh[1], [30.0, 9.0], "breath grid vertex 1");
    assert_point(mesh[2], [10.0, 30.0], "breath grid vertex 2");
    assert_point(mesh[3], [30.0, 30.0], "breath grid vertex 3");

    // Combined yaw + blink corrections only fire when both exact values match.
    let combined = evaluate_params(&project, &[("yaw", 1.0), ("blink", 1.0)]).expect("combined");
    assert_eq!(combined.views.get("stage").map(String::as_str), Some("three-quarter"));
    let tilt = find_layer(&combined, "pupil").nodes.iter().find(|node| node.id == "tilt").expect("tilt");
    assert!(close(tilt.rotation, -5.0), "tilt rotation -10 plus correction +5 = -5, got {}", tilt.rotation);
    assert_point(tilt.offset, [1.0, 0.0], "tilt correction offset");
    assert_point(apply(tilt.matrix, [1.0, 0.0]), [32.0, 20.0], "corrected tilt maps the pivot to layer pivot plus offset");
    let without_correction = evaluate_params(&project, &[("yaw", 1.0), ("blink", 0.0)]).expect("yaw only");
    let tilt_plain = find_layer(&without_correction, "pupil").nodes.iter().find(|node| node.id == "tilt").expect("tilt");
    assert!(close(tilt_plain.rotation, -10.0));
    assert_point(tilt_plain.offset, [0.0, 0.0], "uncorrected tilt offset");
    assert_point(apply(tilt_plain.matrix, [1.0, 0.0]), [31.0, 20.0], "uncorrected tilt pivot mapping");
    let half_turn = evaluate_params(&project, &[("yaw", 1.0), ("blink", 0.5)]).expect("half turn");
    assert_eq!(
        find_layer(&half_turn, "eyes").element,
        "eye.closed",
        "extreme yaw plus half blink snaps the eye shape through a combined correction"
    );
    let half_front = evaluate_params(&project, &[("blink", 0.5)]).expect("half front");
    assert_eq!(find_layer(&half_front, "eyes").element, "eye.half");
    assert_eq!(find_layer(&combined, "eyes").element, "eye.closed");

    // Out-of-range inputs clamp and emit explicit diagnostics.
    let clamped = evaluate_params(&project, &[("blink", 1.5), ("yaw", -2.0)]).expect("clamped head");
    assert_eq!(find_layer(&clamped, "eyes").element, "eye.closed");
    let stage_params = clamped.parameters.get("stage").expect("parameters");
    assert_eq!(stage_params.get("blink"), Some(&1.0));
    assert_eq!(stage_params.get("yaw"), Some(&-1.0));
    assert_point(
        find_layer(&clamped, "pupil").nodes.iter().find(|node| node.id == "move").unwrap().offset,
        [3.0, 0.0],
        "clamped yaw uses the -1 endpoint",
    );
    assert_eq!(clamped.diagnostics.len(), 2);
    let blink_diag = clamped.diagnostics.iter().find(|entry| entry.parameter.as_deref() == Some("blink")).expect("blink diag");
    assert_eq!(blink_diag.kind, "parameter_clamped");
    assert_eq!(blink_diag.requested, Some(1.5));
    assert_eq!(blink_diag.clamped, Some(1.0));
    assert_eq!(blink_diag.instance, "stage");
    let yaw_diag = clamped.diagnostics.iter().find(|entry| entry.parameter.as_deref() == Some("yaw")).expect("yaw diag");
    assert_eq!(yaw_diag.requested, Some(-2.0));
    assert_eq!(yaw_diag.clamped, Some(-1.0));

    // Non-finite and unknown inputs never evaluate.
    assert_eq!(evaluate_params(&project, &[("yaw", f32::NAN)]).expect_err("nan").code(), "invalid_input");
    assert_eq!(evaluate_params(&project, &[("sparkle", 1.0)]).expect_err("unknown").code(), "invalid_input");
}

#[test]
fn parametric_view_missing_piece_blocks_that_view_with_exact_identity() {
    let project = standalone_head(true);
    let front = evaluate_params(&project, &[("yaw", 0.0), ("blink", 0.5)]).expect("front view still resolves");
    assert_eq!(front.views.get("stage").map(String::as_str), Some("front"));
    assert_eq!(find_layer(&front, "eyes").element, "eye.half");

    let error = evaluate_params(&project, &[("yaw", 0.75), ("blink", 0.25)]).expect_err("three-quarter view missing piece");
    assert_eq!(error.code(), "missing_piece");
    let message = error.message();
    assert!(message.contains("eye.far"), "message names the element: {message}");
    assert!(message.contains("three-quarter"), "message names the view: {message}");
    assert!(message.contains("blink"), "message names the parameter: {message}");
    assert!(message.contains("eyes"), "message names the layer: {message}");

    // The view boundary belongs to the new view, so 0.5 hits the same missing piece.
    let boundary = evaluate_params(&project, &[("yaw", 0.5), ("blink", 0.25)]).expect_err("boundary is three-quarter");
    assert_eq!(boundary.code(), "missing_piece");
    let below = evaluate_params(&project, &[("yaw", 0.49), ("blink", 0.25)]).expect("below boundary stays front");
    assert_eq!(below.views.get("stage").map(String::as_str), Some("front"));
}

fn attachment_project(attachment: InstanceAttachment) -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Attached Head".to_owned(),
        width: 100,
        height: 80,
        fps: 24,
        duration_frames: 4,
        loops: false,
    })
    .expect("project");
    let head = ComponentDef {
        secondary: Vec::new(),
        id: "head".to_owned(),
        name: "Head".to_owned(),
        fps: 24,
        duration_frames: 4,
        loops: false,
        layers: vec![layer(
            "head-base",
            10,
            vec![Some("head-shape"); 4],
            Transform { x: 1.0, y: 2.0, rotation: 0.0, scale: 1.0 },
        )],
        elements: vec![rect("head-shape", 0.0, 0.0, 10.0, 10.0, [240, 220, 200, 255])],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: Vec::new(),
        default_outfit: BTreeMap::new(),
        skeleton: None,
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: Some(ParametricDef {
            parameters: vec![ParameterDef { id: "yaw".to_owned(), min: -1.0, max: 1.0, neutral: 0.0 }],
            views: Vec::new(),
            layers: Vec::new(),
            corrections: Vec::new(),
            tracks: Vec::new(),
        }),
        hand_fixes: Vec::new(),
    };
    let body = ComponentDef {
        secondary: Vec::new(),
        id: "body".to_owned(),
        name: "Body".to_owned(),
        fps: 24,
        duration_frames: 4,
        loops: false,
        layers: vec![layer("head-slot", 10, vec![Some("head-inst"); 4], Transform::default())],
        elements: vec![Element::Instance {
            id: "head-inst".to_owned(),
            component: "head".to_owned(),
            time_offset: 0,
            transform: Transform { x: 2.0, y: 3.0, rotation: 0.0, scale: 1.0 },
            overrides: Vec::new(),
            wardrobe: None,
            slot_transforms: BTreeMap::new(),
            parameters: BTreeMap::from([("yaw".to_owned(), 0.5)]),
            attachment: Some(attachment),
        }],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: Vec::new(),
        default_outfit: BTreeMap::new(),
        skeleton: Some(SkeletonDef {
            bones: vec![
                BoneDef { id: "torso".to_owned(), parent: None, rest: Transform::default(), pivot: [0.0, 0.0] },
                BoneDef {
                    id: "neck".to_owned(),
                    parent: Some("torso".to_owned()),
                    rest: Transform { x: 20.0, y: 10.0, rotation: 0.0, scale: 1.0 },
                    pivot: [0.0, 0.0],
                },
            ],
            attach_points: vec![AttachPointDef { id: "neck.top".to_owned(), bone: "neck".to_owned(), local: [0.0, 0.0] }],
            pose_keys: Vec::new(),
            weights: None,
        }),
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: None,
        hand_fixes: Vec::new(),
    };
    project.components.push(head);
    project.components.push(body);
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(Element::Instance {
        id: "body-inst".to_owned(),
        component: "body".to_owned(),
        time_offset: 0,
        transform: Transform { x: 5.0, y: 6.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.layers.push(layer("body-layer", 10, vec![Some("body-inst"); 4], Transform::default()));
    validate_stage(&project).expect("valid attached head fixture");
    project
}

#[test]
fn head_attached_to_neck_applies_the_neck_transform_exactly_once() {
    for (label, attachment, expected) in [
        (
            "bone",
            InstanceAttachment { bone: Some("neck".to_owned()), point: None, offset: [0.0, 0.0] },
            [28.0, 21.0],
        ),
        (
            "point",
            InstanceAttachment { bone: None, point: Some("neck.top".to_owned()), offset: [0.0, 0.0] },
            [28.0, 21.0],
        ),
        (
            "bone-offset",
            InstanceAttachment { bone: Some("neck".to_owned()), point: None, offset: [3.0, 4.0] },
            [31.0, 25.0],
        ),
        (
            "point-offset",
            InstanceAttachment { bone: None, point: Some("neck.top".to_owned()), offset: [3.0, 4.0] },
            [31.0, 25.0],
        ),
    ] {
        let project = attachment_project(attachment);
        let table = open2d::evaluate(&project, 0).expect("attached table");
        assert_eq!(table.layers.len(), 1);
        let layer = &table.layers[0];
        assert_eq!(layer.path, "stage/body-inst/head-inst/head-base");
        assert_eq!(layer.key, "head-base");
        // stage T(5,6) * neck T(20,10) * offset * instance T(2,3) * head layer T(1,2).
        assert_point([layer.matrix[4], layer.matrix[5]], expected, label);
        assert_point(apply(layer.matrix, [0.0, 0.0]), expected, label);
        assert_eq!(
            table.parameters.get("stage/body-inst/head-inst").and_then(|params| params.get("yaw")),
            Some(&0.5),
            "instance parameters reach the attached head"
        );
        let pose = table.poses.iter().find(|pose| pose.instance == "stage/body-inst").expect("body pose");
        let neck = pose.bones.iter().find(|bone| bone.id == "neck").expect("neck bone");
        assert_eq!(neck.world, [1.0, 0.0, 0.0, 1.0, 20.0, 10.0], "neck world transform");
        assert!(table.poses.iter().all(|pose| pose.component != "head"), "head stays boneless");
    }
}

#[test]
fn nested_instance_follows_containing_layer_motion() {
    let attachment = InstanceAttachment { bone: Some("neck".to_owned()), point: None, offset: [0.0, 0.0] };
    let mut project = attachment_project(attachment);
    {
        let body = project.component_mut("body").expect("body");
        body.layers[0].transform = Transform { x: 4.0, y: 5.0, rotation: 0.0, scale: 1.0 };
    }
    let table = open2d::evaluate(&project, 0).expect("static layer transform");
    let head = table.layers.iter().find(|layer| layer.key == "head-base").expect("head layer");
    assert_eq!([head.matrix[4], head.matrix[5]], [32.0, 26.0], "static layer transform moves nested instance");

    {
        let body = project.component_mut("body").expect("body");
        body.layers[0].transform = Transform::default();
        body.layers[0].tween = Some(Tween {
            keys: vec![
                TweenKey { frame: 0, transform: Transform::default() },
                TweenKey { frame: 3, transform: Transform { x: 9.0, y: 0.0, rotation: 0.0, scale: 1.0 } },
            ],
        });
    }
    let moved = open2d::evaluate(&project, 3).expect("tweened layer transform");
    let head = moved.layers.iter().find(|layer| layer.key == "head-base").expect("head layer");
    assert_eq!([head.matrix[4], head.matrix[5]], [37.0, 21.0], "layer tween moves nested instance");
}

#[test]
fn invalid_parametric_definitions_fail_validation_before_publish() {
    let valid = standalone_head(false);
    validate_stage(&valid).expect("valid head");

    // Parameter range inversion.
    let mut project = standalone_head(false);
    {
        let parametric = project.component_mut("stage").unwrap().parametric.as_mut().unwrap();
        parametric.parameters[0].neutral = 5.0;
    }
    let error = validate_stage(&project).expect_err("neutral outside range");
    assert!(error.message().contains("neutral"), "{}", error.message());

    // Duplicate parameter id.
    let mut project = standalone_head(false);
    {
        let parametric = project.component_mut("stage").unwrap().parametric.as_mut().unwrap();
        parametric.parameters[1].id = "yaw".to_owned();
    }
    assert!(validate_stage(&project).is_err());

    // View gap.
    let mut project = standalone_head(false);
    {
        let parametric = project.component_mut("stage").unwrap().parametric.as_mut().unwrap();
        parametric.views[1].min = 0.6;
    }
    let error = validate_stage(&project).expect_err("view gap");
    assert!(error.message().contains("touch"), "{}", error.message());

    // Correction referencing an unknown node.
    let mut project = standalone_head(false);
    {
        let parametric = project.component_mut("stage").unwrap().parametric.as_mut().unwrap();
        parametric.corrections[0].nodes[0].node = "ghost".to_owned();
    }
    assert!(validate_stage(&project).is_err());

    // Instance parameter not declared by the target component.
    let mut project = attachment_project(InstanceAttachment {
        bone: Some("neck".to_owned()),
        point: None,
        offset: [0.0, 0.0],
    });
    {
        let body = project.components.iter_mut().find(|component| component.id == "body").unwrap();
        for element in &mut body.elements {
            if let Element::Instance { parameters, .. } = element {
                parameters.insert("sparkle".to_owned(), 1.0);
            }
        }
    }
    let error = validate_stage(&project).expect_err("unknown instance parameter");
    assert_eq!(error.code(), "invalid_input");
    assert!(error.message().contains("sparkle"), "{}", error.message());
}
