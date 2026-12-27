//! P0 acceptance: simultaneous parametric head controls and combined correction
//! surfaces (exact triple, inclusive region and multilinearly interpolated poses).

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::{
    ComponentDef, DrawLayer, Element, EvalOverrides, FrameTable, Layer, ParametricCorrection, ParametricCorrectionPose,
    ParametricDef, ParametricElementKey, ParametricGridDef, ParametricLayerDef, ParametricNodeCorrection,
    ParametricNodeKey, ParametricRotationNode, ParameterDef, Project, ProjectCreateOptions, RuntimeState, VectorShape,
};

fn vertex(id: &str, x: f32, y: f32, width: f32, height: f32, fill: [u8; 4]) -> Element {
    Element::Vector {
        id: id.to_owned(),
        shape: VectorShape::Rect { x, y, width, height },
        fill,
        stroke: None,
    }
}

fn correction(id: &str, settle: impl FnOnce(&mut ParametricCorrection)) -> ParametricCorrection {
    let mut value = ParametricCorrection { id: id.to_owned(), layer: "head".to_owned(), ..Default::default() };
    settle(&mut value);
    value
}

fn pose(yaw: f32, blink: f32, rotation: f32, offset: [f32; 2], grid_top: [f32; 2]) -> ParametricCorrectionPose {
    ParametricCorrectionPose {
        at: BTreeMap::from([("yaw".to_owned(), yaw), ("blink".to_owned(), blink)]),
        nodes: vec![ParametricNodeCorrection { node: "sway".to_owned(), rotation, offset }],
        grid_offsets: vec![grid_top, grid_top, [0.0, 0.0], [0.0, 0.0]],
    }
}

fn head_component() -> ComponentDef {
    ComponentDef {
        secondary: Vec::new(),
        id: "stage".to_owned(),
        name: "Correction Surface".to_owned(),
        fps: 24,
        duration_frames: 2,
        elements: vec![
            vertex("head.shape", 0.0, 0.0, 10.0, 10.0, [240, 220, 200, 255]),
            vertex("eye.open", 1.0, 3.0, 3.0, 1.5, [20, 20, 20, 255]),
            vertex("eye.closed", 1.0, 4.0, 3.0, 0.5, [20, 20, 20, 255]),
            vertex("mouth.closed", 3.0, 7.0, 4.0, 1.0, [160, 40, 40, 255]),
            vertex("mouth.open", 3.0, 6.0, 4.0, 2.0, [160, 40, 40, 255]),
        ],
        layers: vec![
            Layer {
                id: "head".to_owned(),
                order: 10,
                frames: vec![Some("head.shape".to_owned()); 2],
                ..Layer::default()
            },
            Layer {
                id: "eyes".to_owned(),
                order: 20,
                frames: vec![None; 2],
                transform: open2d::Transform { x: 0.0, y: 0.0, rotation: 0.0, scale: 1.0 },
                ..Layer::default()
            },
            Layer {
                id: "mouth".to_owned(),
                order: 30,
                frames: vec![None; 2],
                transform: open2d::Transform { x: 0.0, y: 0.0, rotation: 0.0, scale: 1.0 },
                ..Layer::default()
            },
        ],
        parametric: Some(ParametricDef {
            parameters: vec![
                ParameterDef { id: "yaw".to_owned(), min: -1.0, max: 1.0, neutral: 0.0 },
                ParameterDef { id: "blink".to_owned(), min: 0.0, max: 1.0, neutral: 0.0 },
                ParameterDef { id: "talk".to_owned(), min: 0.0, max: 1.0, neutral: 0.0 },
            ],
            layers: vec![
                ParametricLayerDef {
                    layer: "head".to_owned(),
                    views: Vec::new(),
                    elements: Vec::new(),
                    nodes: vec![
                        ParametricRotationNode {
                            id: "tilt".to_owned(),
                            pivot: [5.0, 0.0],
                            keys: vec![
                                ParametricNodeKey {
                                    parameter: "yaw".to_owned(),
                                    value: -1.0,
                                    rotation: 0.0,
                                    offset: [0.0, 0.0],
                                    view: None,
                                },
                                ParametricNodeKey {
                                    parameter: "yaw".to_owned(),
                                    value: 0.0,
                                    rotation: 0.0,
                                    offset: [0.0, 0.0],
                                    view: None,
                                },
                                ParametricNodeKey {
                                    parameter: "yaw".to_owned(),
                                    value: 1.0,
                                    rotation: -10.0,
                                    offset: [0.0, 0.0],
                                    view: None,
                                },
                            ],
                        },
                        ParametricRotationNode { id: "sway".to_owned(), pivot: [0.0, 0.0], keys: Vec::new() },
                    ],
                    grid: Some(ParametricGridDef {
                        rest: vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]],
                    }),
                    grid_keys: Vec::new(),
                },
                ParametricLayerDef {
                    layer: "eyes".to_owned(),
                    views: Vec::new(),
                    elements: vec![
                        ParametricElementKey {
                            parameter: "blink".to_owned(),
                            value: 0.0,
                            element: "eye.open".to_owned(),
                            view: None,
                        },
                        ParametricElementKey {
                            parameter: "blink".to_owned(),
                            value: 1.0,
                            element: "eye.closed".to_owned(),
                            view: None,
                        },
                    ],
                    nodes: Vec::new(),
                    grid: None,
                    grid_keys: Vec::new(),
                },
                ParametricLayerDef {
                    layer: "mouth".to_owned(),
                    views: Vec::new(),
                    elements: vec![
                        ParametricElementKey {
                            parameter: "talk".to_owned(),
                            value: 0.0,
                            element: "mouth.closed".to_owned(),
                            view: None,
                        },
                        ParametricElementKey {
                            parameter: "talk".to_owned(),
                            value: 1.0,
                            element: "mouth.open".to_owned(),
                            view: None,
                        },
                    ],
                    nodes: Vec::new(),
                    grid: None,
                    grid_keys: Vec::new(),
                },
            ],
            corrections: vec![
                correction("combo-exact", |value| {
                    value.at = BTreeMap::from([("yaw".to_owned(), 1.0), ("blink".to_owned(), 1.0), ("talk".to_owned(), 1.0)]);
                    value.nodes = vec![ParametricNodeCorrection { node: "tilt".to_owned(), rotation: 2.0, offset: [1.0, 0.0] }];
                    value.grid_offsets = vec![[0.0, -1.0], [0.0, -1.0], [0.0, 0.0], [0.0, 0.0]];
                }),
                correction("combo-region", |value| {
                    value.region = BTreeMap::from([
                        ("yaw".to_owned(), [0.5, 1.0]),
                        ("blink".to_owned(), [0.5, 1.0]),
                        ("talk".to_owned(), [0.5, 1.0]),
                    ]);
                    value.nodes = vec![ParametricNodeCorrection { node: "tilt".to_owned(), rotation: 1.5, offset: [0.0, 0.0] }];
                }),
                correction("combo-poses", |value| {
                    value.poses = vec![
                        pose(0.5, 0.5, 0.0, [0.0, 0.0], [0.0, 0.0]),
                        pose(0.5, 1.0, 0.0, [0.0, 0.0], [0.0, 0.0]),
                        pose(1.0, 0.5, 8.0, [1.0, 0.0], [0.0, -2.0]),
                        pose(1.0, 1.0, 4.0, [0.0, 2.0], [-2.0, 0.0]),
                    ];
                }),
            ],
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn project() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Corrections".to_owned(),
        width: 40,
        height: 40,
        fps: 24,
        duration_frames: 2,
        loops: false,
    })
    .expect("project");
    *project.component_mut("stage").expect("stage") = head_component();
    project
}

fn evaluate(project: &Project, params: &[(&str, f32)]) -> FrameTable {
    let overrides = EvalOverrides {
        secondary_checkpoints: Default::default(),
        parameters: params.iter().map(|(name, value)| ((*name).to_owned(), *value)).collect(),
        ..Default::default()
    };
    open2d::evaluate_with(project, 0, &overrides).expect("evaluate")
}

fn layer<'a>(table: &'a FrameTable, key: &str) -> &'a DrawLayer {
    table.layers.iter().find(|entry| entry.key == key).expect("layer present")
}

fn node<'a>(table: &'a FrameTable, layer_key: &str, node_id: &str) -> &'a open2d::ResolvedNode {
    layer(table, layer_key).nodes.iter().find(|entry| entry.id == node_id).expect("node present")
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn assert_mesh(table: &FrameTable, expected: [[f32; 2]; 4]) {
    let mesh = layer(table, "head").mesh.as_ref().expect("grid mesh");
    assert_eq!(mesh.len(), 4);
    for (index, point) in expected.iter().enumerate() {
        assert!(
            close(mesh[index][0], point[0]) && close(mesh[index][1], point[1]),
            "mesh vertex {index}: expected {point:?} got {:?}",
            mesh[index]
        );
    }
}

#[test]
fn simultaneous_turn_blink_talk_and_combined_correction_poses_blend_deterministically() {
    let project = project();
    validate_stage(&project).expect("valid correction surface");

    let neutral = evaluate(&project, &[]);
    assert_eq!(layer(&neutral, "eyes").element, "eye.open");
    assert_eq!(layer(&neutral, "mouth").element, "mouth.closed");
    assert_eq!(node(&neutral, "head", "tilt").rotation, 0.0);
    assert_eq!(node(&neutral, "head", "sway").rotation, 0.0);
    assert_mesh(&neutral, [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]]);

    // 转头 + 眨眼 + 张嘴同时生效：精确三参数修正、区域修正和姿态曲面同时叠加。
    let combined = evaluate(&project, &[("yaw", 1.0), ("blink", 1.0), ("talk", 1.0)]);
    assert_eq!(layer(&combined, "eyes").element, "eye.closed");
    assert_eq!(layer(&combined, "mouth").element, "mouth.open");
    let tilt = node(&combined, "head", "tilt");
    assert!(close(tilt.rotation, -6.5), "tilt = -10 (yaw key) + 2 (exact) + 1.5 (region) = -6.5, got {}", tilt.rotation);
    assert_eq!(tilt.offset, [1.0, 0.0], "exact correction offset");
    let sway = node(&combined, "head", "sway");
    assert!(close(sway.rotation, 4.0));
    assert_eq!(sway.offset, [0.0, 2.0]);
    assert_mesh(&combined, [[-2.0, -1.0], [8.0, -1.0], [0.0, 10.0], [10.0, 10.0]]);

    // 0.75/0.75/0.25：四姿态双线性权重各 0.25；talk 越出区域不触发区域修正也不触发精确修正。
    let blended = evaluate(&project, &[("yaw", 0.75), ("blink", 0.75), ("talk", 0.25)]);
    let tilt = node(&blended, "head", "tilt");
    assert!(close(tilt.rotation, -7.5), "yaw 0.75 alone yields -7.5, got {}", tilt.rotation);
    assert_eq!(tilt.offset, [0.0, 0.0]);
    assert_eq!(layer(&blended, "mouth").element, "mouth.closed");
    let sway = node(&blended, "head", "sway");
    // 0.25*A + 0.25*C + 0.25*B + 0.25*D：
    assert!(close(sway.rotation, 3.0), "sway rotation 3.0, got {}", sway.rotation);
    assert!(close(sway.offset[0], 0.25) && close(sway.offset[1], 0.5), "sway offset {:?}", sway.offset);
    assert_mesh(&blended, [[-0.5, -0.5], [9.5, -0.5], [0.0, 10.0], [10.0, 10.0]]);

    // 区域边界包含 talk = 0.5，与 yaw/blink 一起触发区域修正。
    let boundary = evaluate(&project, &[("yaw", 0.75), ("blink", 0.75), ("talk", 0.5)]);
    assert!(close(node(&boundary, "head", "tilt").rotation, -6.0));
    assert_eq!(layer(&boundary, "mouth").element, "mouth.closed", "talk 0.5 selects the greatest key at or below 0.5");

    // talk 不在区域且不等于精确触发值时，只有姿态曲面生效。
    let without_region = evaluate(&project, &[("yaw", 1.0), ("blink", 1.0), ("talk", 0.0)]);
    let tilt = node(&without_region, "head", "tilt");
    assert!(close(tilt.rotation, -10.0), "tilt -10, got {}", tilt.rotation);
    assert_eq!(tilt.offset, [0.0, 0.0]);
    assert!(close(node(&without_region, "head", "sway").rotation, 4.0));
    assert_eq!(node(&without_region, "head", "sway").offset, [0.0, 2.0]);
    assert_mesh(&without_region, [[-2.0, 0.0], [8.0, 0.0], [0.0, 10.0], [10.0, 10.0]]);

    // 轴端点之外钳制到最近姿态（yaw 0.0 相当于 0.5 行），结果可手算。
    let clamped = evaluate(&project, &[("yaw", 0.0), ("blink", 1.0), ("talk", 0.0)]);
    assert!(close(node(&clamped, "head", "sway").rotation, 0.0));
    assert_eq!(node(&clamped, "head", "sway").offset, [0.0, 0.0]);
    assert_mesh(&clamped, [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]]);
}

#[test]
fn correction_surface_matches_between_project_and_runtime_parameters() {
    let project = project();
    let package = project.publish();
    let mut state = RuntimeState::from_package(&package).expect("runtime state");
    state.set_parameter(&package, "stage", "yaw", 0.75).expect("yaw");
    state.set_parameter(&package, "stage", "blink", 0.75).expect("blink");
    state.set_parameter(&package, "stage", "talk", 0.5).expect("talk");
    let runtime_table = state.evaluate(&package, 0).expect("runtime evaluate");
    let project_table = evaluate(&project, &[("yaw", 0.75), ("blink", 0.75), ("talk", 0.5)]);
    assert_eq!(runtime_table.layers, project_table.layers);
    assert_eq!(runtime_table.parameters, project_table.parameters);
    assert_eq!(layer(&runtime_table, "mouth").element, "mouth.closed");
    assert_mesh(&runtime_table, [[-0.5, -0.5], [9.5, -0.5], [0.0, 10.0], [10.0, 10.0]]);
}

#[test]
fn correction_surface_validation_rejects_incomplete_grids_bad_regions_and_bad_offsets() {
    let base = project();
    validate_stage(&base).expect("base valid");

    let mut incomplete = base.clone();
    let parametric = incomplete.component_mut("stage").unwrap().parametric.as_mut().unwrap();
    parametric.corrections[2].poses.pop();
    let error = validate_stage(&incomplete).expect_err("incomplete grid");
    assert!(error.message().contains("parameter grid needs 4 combinations"), "{}", error.message());

    let mut duplicate = base.clone();
    let parametric = duplicate.component_mut("stage").unwrap().parametric.as_mut().unwrap();
    let first = parametric.corrections[2].poses[0].clone();
    parametric.corrections[2].poses[3] = first;
    let error = validate_stage(&duplicate).expect_err("duplicate grid combination");
    assert!(error.message().contains("duplicates a parameter combination"), "{}", error.message());

    let mut mixed_axes = base.clone();
    let parametric = mixed_axes.component_mut("stage").unwrap().parametric.as_mut().unwrap();
    parametric.corrections[2].poses[1].at.insert("talk".to_owned(), 0.5);
    let error = validate_stage(&mixed_axes).expect_err("mixed parameters");
    assert!(error.message().contains("must use the same parameters"), "{}", error.message());

    let mut region_range = base.clone();
    let parametric = region_range.component_mut("stage").unwrap().parametric.as_mut().unwrap();
    parametric.corrections[1].region.insert("yaw".to_owned(), [0.5, 2.0]);
    let error = validate_stage(&region_range).expect_err("region outside parameter range");
    assert!(error.message().contains("exceeds parameter range"), "{}", error.message());

    let mut empty_condition = base.clone();
    let parametric = empty_condition.component_mut("stage").unwrap().parametric.as_mut().unwrap();
    parametric.corrections.push(ParametricCorrection { id: "empty".to_owned(), layer: "head".to_owned(), ..Default::default() });
    let error = validate_stage(&empty_condition).expect_err("no condition");
    assert!(error.message().contains("needs at least one exact value, region or pose"), "{}", error.message());

    let mut short_offsets = base.clone();
    let parametric = short_offsets.component_mut("stage").unwrap().parametric.as_mut().unwrap();
    parametric.corrections[2].poses[0].grid_offsets.pop();
    let error = validate_stage(&short_offsets).expect_err("short grid offsets");
    assert!(error.message().contains("grid offsets"), "{}", error.message());

    let mut unknown_node = base.clone();
    let parametric = unknown_node.component_mut("stage").unwrap().parametric.as_mut().unwrap();
    parametric.corrections[2].poses[0].nodes[0].node = "ghost".to_owned();
    let error = validate_stage(&unknown_node).expect_err("unknown pose node");
    assert!(error.message().contains("unknown node `ghost`"), "{}", error.message());

    let mut inconsistent_offsets = base.clone();
    let parametric = inconsistent_offsets.component_mut("stage").unwrap().parametric.as_mut().unwrap();
    parametric.corrections[2].poses[1].grid_offsets.clear();
    let error = validate_stage(&inconsistent_offsets).expect_err("inconsistent pose offsets");
    assert!(error.message().contains("all declare grid offsets"), "{}", error.message());
}
