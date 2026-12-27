//! Parametric views selected by explicit local frame segments.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::{
    ComponentDef, DrawSlotDef, Element, Layer, ParametricDef, ParametricElementKey, ParametricLayerDef,
    ParametricViewDef, ParameterDef, Project, ProjectCreateOptions, Transform, VectorShape, ViewPiece,
};

fn rect(id: &str, width: f32, height: f32) -> Element {
    Element::Vector {
        id: id.to_owned(),
        shape: VectorShape::Rect { x: 0.0, y: 0.0, width, height },
        fill: [30, 30, 30, 255],
        stroke: None,
    }
}

fn layer(id: &str, frames: Vec<Option<&str>>) -> Layer {
    Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        order: 10,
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

fn view(id: &str, frames: Option<[u32; 2]>, element: &str) -> ParametricViewDef {
    ParametricViewDef {
        id: id.to_owned(),
        parameter: String::new(),
        min: 0.0,
        max: 0.0,
        frames,
        required: vec![ViewPiece { layer: "eyes".to_owned(), element: element.to_owned(), parameter: "yaw".to_owned() }],
    }
}

fn project(views: Vec<ParametricViewDef>, side_key: bool) -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Frame views".to_owned(),
        width: 64,
        height: 64,
        fps: 24,
        duration_frames: 6,
        loops: false,
    })
    .expect("project");
    let mut elements = vec![
        ParametricElementKey { parameter: "yaw".to_owned(), value: 0.0, element: "eye.open".to_owned(), view: Some("front".to_owned()) },
    ];
    if side_key {
        elements.push(ParametricElementKey {
            parameter: "yaw".to_owned(),
            value: 0.0,
            element: "eye.side".to_owned(),
            view: Some("side".to_owned()),
        });
    }
    let head = ComponentDef {
        secondary: Vec::new(),
        id: "head".to_owned(),
        name: "Head".to_owned(),
        fps: 24,
        duration_frames: 6,
        loops: false,
        layers: vec![layer("eyes", vec![None; 6])],
        elements: vec![rect("eye.open", 4.0, 2.0), rect("eye.side", 3.0, 2.0)],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: Vec::new(),
        default_outfit: BTreeMap::new(),
        skeleton: None,
        draw_slots: vec![DrawSlotDef { id: "eyes".to_owned(), order: 10, required: true }],
        draw_order: Vec::new(),
        parametric: Some(ParametricDef {
            parameters: vec![ParameterDef { id: "yaw".to_owned(), min: -1.0, max: 1.0, neutral: 0.0 }],
            views,
            layers: vec![ParametricLayerDef {
                layer: "eyes".to_owned(),
                views: Vec::new(),
                elements,
                nodes: Vec::new(),
                grid: None,
                grid_keys: Vec::new(),
            }],
            corrections: Vec::new(),
            tracks: Vec::new(),
        }),
        hand_fixes: Vec::new(),
    };
    project.components.push(head);
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(Element::Instance {
        id: "head-1".to_owned(),
        component: "head".to_owned(),
        time_offset: 0,
        transform: Transform::default(),
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.layers.push(layer("head-layer", vec![Some("head-1"); 6]));
    project
}

#[test]
fn local_frame_segments_switch_views_exactly_at_the_boundary() {
    let views = vec![view("front", Some([0, 3]), "eye.open"), view("side", Some([3, 6]), "eye.side")];
    let project = project(views, true);
    validate_stage(&project).expect("valid frame views");
    let two = open2d::evaluate(&project, 2).expect("frame 2");
    assert_eq!(two.views.get("stage/head-1").map(String::as_str), Some("front"));
    assert_eq!(two.layers[0].element, "eye.open");
    let three = open2d::evaluate(&project, 3).expect("boundary belongs to the next view");
    assert_eq!(three.views.get("stage/head-1").map(String::as_str), Some("side"));
    assert_eq!(three.layers[0].element, "eye.side");
    let five = open2d::evaluate(&project, 5).expect("frame 5");
    assert_eq!(five.views.get("stage/head-1").map(String::as_str), Some("side"));
    assert_eq!(five.layers[0].element, "eye.side");
}

#[test]
fn missing_piece_in_a_frame_view_names_view_element_layer_and_parameter() {
    let views = vec![view("front", Some([0, 3]), "eye.open"), view("side", Some([3, 6]), "eye.side")];
    let project = project(views, false);
    let front = open2d::evaluate(&project, 2).expect("front still works");
    assert_eq!(front.views.get("stage/head-1").map(String::as_str), Some("front"));
    assert_eq!(front.layers[0].element, "eye.open");
    let error = open2d::evaluate(&project, 3).expect_err("side missing eye.side");
    assert_eq!(error.code(), "missing_piece");
    assert!(error.message().contains("eye.side"), "{}", error);
    assert!(error.message().contains("view `side`"), "{}", error);
    assert!(error.message().contains("layer `eyes`"), "{}", error);
    assert!(error.message().contains("`yaw`"), "{}", error);
}

#[test]
fn parameter_tracks_animate_below_explicit_runtime_inputs() {
    let views = vec![view("front", Some([0, 3]), "eye.open"), view("side", Some([3, 6]), "eye.side")];
    let mut project = project(views, true);
    {
        let parametric = project.component_mut("head").unwrap().parametric.as_mut().unwrap();
        parametric.parameters.push(ParameterDef {
            id: "pitch".to_owned(),
            min: -1.0,
            max: 1.0,
            neutral: 0.0,
        });
        parametric.tracks.push(open2d::ParameterTrack {
            parameter: "yaw".to_owned(),
            interpolation: open2d::TrackInterpolation::Linear,
            keys: vec![
                open2d::ParameterTrackKey { frame: 0, value: 0.0 },
                open2d::ParameterTrackKey { frame: 4, value: 1.0 },
            ],
        });
        parametric.tracks.push(open2d::ParameterTrack {
            parameter: "pitch".to_owned(),
            interpolation: open2d::TrackInterpolation::Step,
            keys: vec![
                open2d::ParameterTrackKey { frame: 0, value: 0.0 },
                open2d::ParameterTrackKey { frame: 2, value: 1.0 },
                open2d::ParameterTrackKey { frame: 4, value: 0.5 },
            ],
        });
    }
    validate_stage(&project).expect("valid track");
    let frame2 = open2d::evaluate(&project, 2).expect("frame 2");
    assert!((frame2.parameters["stage/head-1"]["yaw"] - 0.5).abs() < 1e-5, "linear track at frame 2");
    let frame1 = open2d::evaluate(&project, 1).expect("frame 1");
    assert!(frame1.parameters["stage/head-1"]["pitch"].abs() < 1e-5, "step holds previous key before boundary");
    let frame2 = open2d::evaluate(&project, 2).expect("frame 2");
    assert!((frame2.parameters["stage/head-1"]["pitch"] - 1.0).abs() < 1e-5, "step reaches new key exactly at its frame");
    let frame5 = open2d::evaluate(&project, 5).expect("frame 5");
    assert!((frame5.parameters["stage/head-1"]["yaw"] - 1.0).abs() < 1e-5, "holds last key");
    assert!((frame5.parameters["stage/head-1"]["pitch"] - 0.5).abs() < 1e-5, "step holds last key");
    let mut overrides = open2d::EvalOverrides::default();
    overrides.instance_parameters.insert("stage/head-1".to_owned(), BTreeMap::from([("yaw".to_owned(), -0.25)]));
    let driven = open2d::evaluate_with(&project, 2, &overrides).expect("override wins");
    assert!((driven.parameters["stage/head-1"]["yaw"] + 0.25).abs() < 1e-5);
}

#[test]
fn broken_frame_view_ranges_are_rejected() {
    let gap = project(vec![view("front", Some([0, 2]), "eye.open"), view("side", Some([3, 6]), "eye.side")], true);
    let error = validate_stage(&gap).expect_err("gap rejected");
    assert!(error.message().contains("must touch"), "{}", error);
    let overlap = project(vec![view("front", Some([0, 4]), "eye.open"), view("side", Some([3, 6]), "eye.side")], true);
    let error = validate_stage(&overlap).expect_err("overlap rejected");
    assert!(error.message().contains("must touch"), "{}", error);
    let incomplete = project(vec![view("front", Some([0, 3]), "eye.open")], true);
    let error = validate_stage(&incomplete).expect_err("incomplete coverage rejected");
    assert!(error.message().contains("component duration"), "{}", error);
    let mixed = project(
        vec![
            ParametricViewDef {
                id: "front".to_owned(),
                parameter: "yaw".to_owned(),
                min: -1.0,
                max: 1.0,
                frames: None,
                required: Vec::new(),
            },
            view("side", Some([0, 6]), "eye.side"),
        ],
        true,
    );
    let error = validate_stage(&mixed).expect_err("mixed selectors rejected");
    assert!(error.message().contains("all by `frames`"), "{}", error);
}
