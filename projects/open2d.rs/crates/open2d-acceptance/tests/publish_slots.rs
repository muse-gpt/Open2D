//! Publish validation treats instance layers as covering their required slots.

use std::collections::BTreeMap;

use open2d::{
    ComponentDef, DrawSlotDef, Element, Layer, Project, ProjectCreateOptions, PublishOptions, Transform, VectorShape,
};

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

fn component(id: &str, layers: Vec<Layer>, elements: Vec<Element>, draw_slots: Vec<DrawSlotDef>) -> ComponentDef {
    ComponentDef {
        secondary: Vec::new(),
        id: id.to_owned(),
        name: id.to_owned(),
        fps: 24,
        duration_frames: 4,
        loops: false,
        layers,
        elements,
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: Vec::new(),
        default_outfit: BTreeMap::new(),
        skeleton: None,
        draw_slots,
        draw_order: Vec::new(),
        parametric: None,
        hand_fixes: Vec::new(),
    }
}

fn project_with_child_frames(child_frames: Vec<Option<&str>>) -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Nested slots".to_owned(),
        width: 64,
        height: 64,
        fps: 24,
        duration_frames: 4,
        loops: false,
    })
    .expect("project");
    let rect = Element::Vector {
        id: "shape".to_owned(),
        shape: VectorShape::Rect { x: 0.0, y: 0.0, width: 10.0, height: 10.0 },
        fill: [200, 180, 160, 255],
        stroke: None,
    };
    let part = component(
        "part",
        vec![layer("part-draw", 10, child_frames)],
        vec![rect],
        vec![DrawSlotDef { id: "part-draw".to_owned(), order: 10, required: false }],
    );
    let wrapper = component(
        "wrapper",
        vec![layer("nested", 10, vec![Some("inner"); 4])],
        vec![Element::Instance {
            id: "inner".to_owned(),
            component: "part".to_owned(),
            time_offset: 0,
            transform: Transform::default(),
            overrides: Vec::new(),
            wardrobe: None,
            slot_transforms: BTreeMap::new(),
            parameters: BTreeMap::new(),
            attachment: None,
        }],
        vec![DrawSlotDef { id: "nested".to_owned(), order: 10, required: true }],
    );
    project.components.push(part);
    project.components.push(wrapper);
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(Element::Instance {
        id: "wrap-inst".to_owned(),
        component: "wrapper".to_owned(),
        time_offset: 0,
        transform: Transform::default(),
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.layers.push(layer("wrapper-layer", 10, vec![Some("wrap-inst"); 4]));
    stage.draw_slots.push(DrawSlotDef { id: "wrapper-layer".to_owned(), order: 10, required: true });
    project
}

#[test]
fn nested_instance_layer_covers_required_draw_slots_recursively() {
    let project = project_with_child_frames(vec![Some("shape"), Some("shape"), Some("shape"), Some("shape")]);
    let report = project
        .validate_publish(&PublishOptions { start_frame: 0, end_frame: 4 })
        .expect("nested draws cover parent and stage required slots");
    assert_eq!(report.frames_checked, 4);
    assert!(report.package.required_capabilities.is_empty());
}

#[test]
fn nested_instance_layer_missing_child_draw_still_fails_at_that_frame() {
    let project = project_with_child_frames(vec![Some("shape"), None, None, None]);
    project
        .validate_publish(&PublishOptions { start_frame: 0, end_frame: 1 })
        .expect("frame 0 covers the nested slot");
    let error = project
        .validate_publish(&PublishOptions { start_frame: 0, end_frame: 4 })
        .expect_err("frame 1 has no child draw");
    assert_eq!(error.code(), "missing_piece");
    assert!(error.message().contains("missing at frame 1"), "{}", error.message());
}
