//! A1 acceptance: independent 2D stage, nested time mapping, runtime package and events.

use open2d::eval::child_frame;
use open2d::model::validate_stage;
use open2d::runtime::RuntimeState;
use open2d::{
    BitmapAsset, ComponentDef, Element, FrameLabel, HitAction, HitRegion, InstanceOverride, Layer, Mask, Open2dError, Project,
    ProjectCreateOptions, Rect2, RuntimePackage, TimelineEvent, Transform, Tween, TweenKey, VectorShape,
};
use std::collections::BTreeMap;

fn rect_element(id: &str, x: f32, y: f32, width: f32, height: f32, fill: [u8; 4]) -> Element {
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

fn component(id: &str, fps: u32, duration_frames: u32, loops: bool) -> ComponentDef {
    ComponentDef {
        secondary: Vec::new(),
        id: id.to_owned(),
        name: id.to_owned(),
        fps,
        duration_frames,
        loops,
        layers: Vec::new(),
        elements: Vec::new(),
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: Vec::new(),
        default_outfit: BTreeMap::new(),
        skeleton: None,
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: None,
        hand_fixes: Vec::new(),
    }
}

fn project(width: u32, height: u32, fps: u32, duration_frames: u32, loops: bool) -> Project {
    Project::create(ProjectCreateOptions {
        name: "A1".to_owned(),
        width,
        height,
        fps,
        duration_frames,
        loops,
    })
    .expect("project create")
}

fn stage_mut(project: &mut Project) -> &mut ComponentDef {
    project.component_mut("stage").expect("stage component")
}

fn package_of(project: &Project) -> RuntimePackage {
    project.publish()
}

fn solid_pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) * 4) as usize;
    [pixels[offset], pixels[offset + 1], pixels[offset + 2], pixels[offset + 3]]
}

#[test]
fn vector_bitmap_render_and_png_round_trip() {
    let mut project = project(8, 8, 24, 2, false);
    let stage = stage_mut(&mut project);
    stage.elements.push(rect_element("card", 1.0, 1.0, 3.0, 2.0, [255, 0, 0, 255]));
    stage.elements.push(Element::Bitmap {
        id: "tile".to_owned(),
        asset: "dot".to_owned(),
        x: 5.0,
        y: 4.0,
        width: 2.0,
        height: 2.0,
    });
    stage.layers.push(layer("card-layer", 10, vec![Some("card"), Some("card")]));
    stage.layers.push(layer("tile-layer", 20, vec![Some("tile"), Some("tile")]));
    project.assets.push(BitmapAsset {
        id: "dot".to_owned(),
        width: 2,
        height: 2,
        rgba: [0, 255, 0, 255].repeat(4),
    });
    validate_stage(&project).expect("valid fixture");

    let frame = open2d::render_frame(&project, 0).expect("render frame");
    assert_eq!((frame.width, frame.height), (8, 8));
    assert_eq!(solid_pixel(&frame.pixels, 8, 0, 0), [0, 0, 0, 0], "empty area stays transparent");
    assert_eq!(solid_pixel(&frame.pixels, 8, 1, 1), [255, 0, 0, 255], "vector rectangle interior");
    assert_eq!(solid_pixel(&frame.pixels, 8, 3, 2), [255, 0, 0, 255], "vector rectangle far corner");
    assert_eq!(solid_pixel(&frame.pixels, 8, 4, 1), [0, 0, 0, 0], "outside rectangle is empty");
    assert_eq!(solid_pixel(&frame.pixels, 8, 5, 4), [0, 255, 0, 255], "bitmap element interior");
    assert_eq!(solid_pixel(&frame.pixels, 8, 6, 5), [0, 255, 0, 255], "bitmap element far corner");
    assert_eq!(solid_pixel(&frame.pixels, 8, 7, 7), [0, 0, 0, 0], "outside bitmap is empty");

    let png = open2d::render_png(&project, 0).expect("render png");
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
    let decoded = media_image::decode_png(&png, media_image::DecodeLimits::default()).expect("decode PNG");
    assert_eq!(decoded.bitmap.width, 8);
    assert_eq!(decoded.bitmap.height, 8);
    assert_eq!(decoded.bitmap.rgba, frame.pixels, "PNG pixels match the CPU frame");
}

#[test]
fn nested_instances_map_24fps_parent_to_12fps_child_with_phase() {
    let mut project = project(32, 24, 24, 8, false);
    let mut pose = component("pose", 12, 4, true);
    for (id, color) in [("a", 1u8), ("b", 2), ("c", 3), ("d", 4)] {
        pose.elements.push(rect_element(id, 0.0, 0.0, 2.0, 2.0, [color, 0, 0, 255]));
    }
    pose.layers.push(layer(
        "pose-layer",
        10,
        vec![Some("a"), Some("b"), Some("c"), Some("d")],
    ));
    project.components.push(pose);

    let stage = stage_mut(&mut project);
    stage.elements.push(Element::Instance {
        id: "inst-a".to_owned(),
        component: "pose".to_owned(),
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
        component: "pose".to_owned(),
        time_offset: 2,
        transform: Transform { x: 10.0, y: 20.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.layers.push(layer(
        "layer-a",
        10,
        vec![Some("inst-a"); 8],
    ));
    stage.layers.push(layer(
        "layer-b",
        20,
        vec![Some("inst-b"); 8],
    ));
    validate_stage(&project).expect("valid nested fixture");

    let expected = [(0u32, "a", "c"), (1, "a", "c"), (2, "b", "d"), (3, "b", "d")];
    for (frame, first, second) in expected {
        let table = open2d::evaluate(&project, frame).expect("evaluate frame");
        assert_eq!(table.layers.len(), 2, "two instances each draw one layer");
        assert_eq!(table.layers[0].path, "stage/inst-a/pose-layer");
        assert_eq!(table.layers[1].path, "stage/inst-b/pose-layer");
        assert_eq!(table.layers[0].element, first);
        assert_eq!(table.layers[1].element, second);
        assert_eq!(table.layers[0].source_frame, frame / 2, "parent 0,1,2,3 maps to child exposure 0,0,1,1");
        assert_eq!(table.layers[1].source_frame, (frame / 2 + 2) % 4, "second instance is two child frames out of phase");
        assert_eq!(table.layers[0].instance_path.as_deref(), Some("stage/inst-a"));
        assert_eq!(table.layers[1].instance_path.as_deref(), Some("stage/inst-b"));
    }
    let frame_two = open2d::evaluate(&project, 2).expect("frame two");
    assert_eq!(frame_two.layers[0].matrix, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    assert_eq!(frame_two.layers[1].matrix, [1.0, 0.0, 0.0, 1.0, 10.0, 20.0]);

    // Wrapping child loop: parent frame 4 maps to child frames 2 and (2 + 2) mod 4 = 0.
    let wrapped = open2d::evaluate(&project, 4).expect("frame four");
    assert_eq!(wrapped.layers[0].source_frame, 2);
    assert_eq!(wrapped.layers[1].source_frame, 0);
    assert_eq!(wrapped.layers[0].element, "c");
    assert_eq!(wrapped.layers[1].element, "a");

    // Equal-rate mapping has no slip over a long run.
    let mut long_child = component("long", 24, 5000, false);
    long_child.duration_frames = 5000;
    assert_eq!(child_frame(4800, 24, &long_child, 0), 4800);
    assert_eq!(child_frame(4800, 24, &long_child, 3), 4803);
}

#[test]
fn tween_and_per_instance_overrides_resolve_independently() {
    let mut project = project(32, 24, 24, 5, false);
    let mut badge = component("badge", 24, 5, false);
    badge.elements.push(rect_element("fill-me", 0.0, 0.0, 2.0, 2.0, [0, 0, 255, 255]));
    badge.layers.push(layer("badge-layer", 10, vec![Some("fill-me"); 5]));
    project.components.push(badge);

    let stage = stage_mut(&mut project);
    stage.elements.push(rect_element("box", 0.0, 0.0, 2.0, 2.0, [255, 0, 0, 255]));
    stage.elements.push(Element::Instance {
        id: "inst-a".to_owned(),
        component: "badge".to_owned(),
        time_offset: 0,
        transform: Transform { x: 5.0, y: 6.0, rotation: 0.0, scale: 1.0 },
        overrides: vec![InstanceOverride {
            layer: "badge-layer".to_owned(),
            visible: None,
            opacity: None,
            fill: Some([0, 255, 0, 255]),
        }],
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.elements.push(Element::Instance {
        id: "inst-b".to_owned(),
        component: "badge".to_owned(),
        time_offset: 0,
        transform: Transform::default(),
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    let mut mover = layer("mover", 10, vec![Some("box"); 5]);
    mover.tween = Some(Tween {
        keys: vec![
            TweenKey { frame: 0, transform: Transform::default() },
            TweenKey { frame: 4, transform: Transform { x: 40.0, y: 20.0, rotation: 0.0, scale: 1.0 } },
        ],
    });
    stage.layers.push(mover);
    stage.layers.push(layer("layer-a", 20, vec![Some("inst-a"); 5]));
    stage.layers.push(layer("layer-b", 30, vec![Some("inst-b"); 5]));
    validate_stage(&project).expect("valid tween fixture");

    let table = open2d::evaluate(&project, 2).expect("evaluate midpoint");
    assert_eq!(table.layers.len(), 3, "mover plus two badge instances");
    let mover = &table.layers[0];
    assert_eq!(mover.path, "stage/mover");
    assert_eq!((mover.x, mover.y), (20.0, 10.0), "tween midpoint is hand-computed");
    assert_eq!(mover.matrix, [1.0, 0.0, 0.0, 1.0, 20.0, 10.0]);

    let first = &table.layers[1];
    let second = &table.layers[2];
    assert_eq!(first.instance_path.as_deref(), Some("stage/inst-a"));
    assert_eq!(second.instance_path.as_deref(), Some("stage/inst-b"));
    assert_eq!(first.fill, Some([0, 255, 0, 255]), "instance A overrides its vector fill");
    assert_eq!(second.fill, Some([0, 0, 255, 255]), "instance B keeps the shared component fill");
    assert_eq!(first.matrix, [1.0, 0.0, 0.0, 1.0, 5.0, 6.0]);
    assert_eq!(second.matrix, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    let end = open2d::evaluate(&project, 4).expect("evaluate end");
    assert_eq!((end.layers[0].x, end.layers[0].y), (40.0, 20.0));
    let start = open2d::evaluate(&project, 0).expect("evaluate start");
    assert_eq!((start.layers[0].x, start.layers[0].y), (0.0, 0.0));
}

#[test]
fn mask_clips_rendering_and_is_recorded_in_the_frame_table() {
    let mut project = project(8, 8, 24, 1, false);
    let stage = stage_mut(&mut project);
    stage.elements.push(rect_element("block", 0.0, 0.0, 8.0, 8.0, [255, 0, 0, 255]));
    let mut masked = layer("masked", 10, vec![Some("block")]);
    masked.mask = Some(Mask::Rect { x: 0.0, y: 0.0, width: 4.0, height: 8.0 });
    stage.layers.push(masked);
    validate_stage(&project).expect("valid mask fixture");

    let table = open2d::evaluate(&project, 0).expect("evaluate");
    assert_eq!(table.layers[0].mask, Some(Mask::Rect { x: 0.0, y: 0.0, width: 4.0, height: 8.0 }));

    let frame = open2d::render_frame(&project, 0).expect("render masked frame");
    assert_eq!(solid_pixel(&frame.pixels, 8, 1, 4), [255, 0, 0, 255], "inside the mask is painted");
    assert_eq!(solid_pixel(&frame.pixels, 8, 4, 4), [0, 0, 0, 0], "outside the mask is clipped");
    assert_eq!(solid_pixel(&frame.pixels, 8, 7, 0), [0, 0, 0, 0], "mask edge clips the source rectangle");
}

#[test]
fn hit_region_click_jumps_to_label_without_emitting_events() {
    let mut project = project(32, 16, 24, 6, false);
    let stage = stage_mut(&mut project);
    stage.labels.push(FrameLabel { name: "after".to_owned(), frame: 4 });
    stage.events.push(TimelineEvent {
        id: "ev-late".to_owned(),
        name: "late".to_owned(),
        frame: 5,
        payload: None,
    });
    stage.hit_regions.push(HitRegion {
        id: "play".to_owned(),
        name: "Play".to_owned(),
        rect: Rect2 { x: 0.0, y: 0.0, width: 10.0, height: 10.0 },
        action: HitAction::Jump { frame: None, label: Some("after".to_owned()) },
    });
    validate_stage(&project).expect("valid hit fixture");

    let package = package_of(&project);
    assert_eq!(open2d::hit_test(&package, 0, 5.0, 5.0).expect("hit").map(|hit| hit.id), Some("play".to_owned()));
    assert_eq!(open2d::hit_test(&package, 0, 20.0, 5.0).expect("miss"), None);

    let mut runtime = RuntimeState::from_package(&package).expect("runtime");
    let click = runtime.click(&package, 5.0, 5.0).expect("click");
    assert!(click.jumped, "jump action moves the playhead");
    assert_eq!(click.position, 4.0);
    assert_eq!(click.frame, 4);
    assert_eq!(click.hit.as_ref().map(|hit| hit.id.as_str()), Some("play"));
    assert!(click.hit.as_ref().is_some_and(|hit| hit.target_frame == Some(4)));
    assert!(runtime.log.is_empty(), "the click itself emits no timeline event");

    let delivered = runtime.advance(&package, 5.0).expect("advance after click");
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].id, "ev-late");
    assert_eq!(delivered[0].at, 5.0);
}

#[test]
fn save_reopen_and_runtime_package_match_frame_tables_and_event_logs() {
    let mut project = project(40, 24, 24, 8, true);
    let mut child = component("child", 12, 4, true);
    child.elements.push(rect_element("draw-a", 0.0, 0.0, 4.0, 4.0, [10, 20, 30, 255]));
    child.elements.push(rect_element("draw-b", 0.0, 0.0, 4.0, 4.0, [40, 50, 60, 255]));
    child.layers.push(layer("child-layer", 10, vec![Some("draw-a"), Some("draw-a"), Some("draw-b"), Some("draw-b")]));
    project.components.push(child);
    let stage = stage_mut(&mut project);
    stage.elements.push(rect_element("hero", 0.0, 0.0, 6.0, 6.0, [200, 10, 10, 255]));
    stage.elements.push(Element::Instance {
        id: "inst-a".to_owned(),
        component: "child".to_owned(),
        time_offset: 0,
        transform: Transform { x: 8.0, y: 0.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.elements.push(Element::Instance {
        id: "inst-b".to_owned(),
        component: "child".to_owned(),
        time_offset: 2,
        transform: Transform { x: 18.0, y: 4.0, rotation: 0.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    let mut hero = layer("hero-layer", 10, vec![Some("hero"); 8]);
    hero.mask = Some(Mask::Rect { x: 0.0, y: 0.0, width: 4.0, height: 6.0 });
    stage.layers.push(hero);
    stage.layers.push(layer("a-layer", 20, vec![Some("inst-a"); 8]));
    stage.layers.push(layer("b-layer", 30, vec![Some("inst-b"); 8]));
    stage.labels.push(FrameLabel { name: "seam".to_owned(), frame: 0 });
    stage.events.push(TimelineEvent { id: "ev-mid".to_owned(), name: "mid".to_owned(), frame: 2, payload: None });
    stage.events.push(TimelineEvent { id: "ev-seam".to_owned(), name: "seam".to_owned(), frame: 0, payload: None });
    stage.hit_regions.push(HitRegion {
        id: "jump".to_owned(),
        name: "Jump".to_owned(),
        rect: Rect2 { x: 20.0, y: 0.0, width: 8.0, height: 8.0 },
        action: HitAction::Jump { frame: Some(6), label: None },
    });
    validate_stage(&project).expect("valid rich fixture");

    let saved = project.save().expect("save");
    let reopened = Project::open(&saved).expect("reopen");
    assert_eq!(reopened, project, "save/reopen preserves the project body");
    for frame in 0..8 {
        let before = open2d::evaluate(&project, frame).expect("table before");
        let after = open2d::evaluate(&reopened, frame).expect("table after");
        assert_eq!(before, after, "frame {frame} table matches after reopen");
    }
    let before_order: Vec<Vec<String>> = (0..8)
        .map(|frame| open2d::evaluate(&project, frame).unwrap().layers.into_iter().map(|layer| layer.path).collect())
        .collect();
    let after_order: Vec<Vec<String>> = (0..8)
        .map(|frame| open2d::evaluate(&reopened, frame).unwrap().layers.into_iter().map(|layer| layer.path).collect())
        .collect();
    assert_eq!(before_order, after_order, "layer order matches after reopen");

    let steps = [1.0, 2.0, 4.5, 8.0, 9.0, 16.0];
    let mut original_runtime = RuntimeState::from_package(&package_of(&project)).expect("runtime original");
    let mut reopened_runtime = RuntimeState::from_package(&package_of(&reopened)).expect("runtime reopened");
    for step in steps {
        let left = original_runtime.advance(&package_of(&project), step).expect("advance original");
        let right = reopened_runtime.advance(&package_of(&reopened), step).expect("advance reopened");
        assert_eq!(left, right, "event log matches after reopen at {step}");
    }
    assert_eq!(original_runtime.log, reopened_runtime.log, "complete event log matches");

    let package = package_of(&project);
    let package_text = serde_json::to_string(&package).expect("package json");
    assert!(!package_text.contains("\"revision\""), "runtime package carries no editor revision");
    let standalone = RuntimePackage::open(&package_text).expect("open package without project");
    for frame in 0..8 {
        let from_project = open2d::evaluate(&project, frame).expect("project table");
        let from_package = open2d::evaluate(&standalone, frame).expect("package table");
        assert_eq!(from_project, from_package, "package plays the same frame {frame} without the editor project");
    }
    let mut from_package_runtime = RuntimeState::from_package(&standalone).expect("standalone runtime");
    let mut from_project_runtime = RuntimeState::from_package(&package_of(&project)).expect("project runtime");
    for step in steps {
        let left = from_package_runtime.advance(&standalone, step).expect("advance standalone");
        let right = from_project_runtime.advance(&project.publish(), step).expect("advance project");
        assert_eq!(left, right);
    }
    assert_eq!(from_package_runtime.log, from_project_runtime.log);
}

#[test]
fn forward_advance_emits_once_per_interval_and_seek_scrub_rewind_are_silent() {
    let mut project = project(16, 16, 24, 6, false);
    let stage = stage_mut(&mut project);
    stage.events.push(TimelineEvent { id: "e0".to_owned(), name: "start".to_owned(), frame: 0, payload: None });
    stage.events.push(TimelineEvent { id: "e2".to_owned(), name: "mid".to_owned(), frame: 2, payload: None });
    stage.events.push(TimelineEvent { id: "e4".to_owned(), name: "late".to_owned(), frame: 4, payload: None });
    validate_stage(&project).expect("valid events fixture");
    let package = package_of(&project);
    let mut runtime = RuntimeState::from_package(&package).expect("runtime");

    // Scrubbing is pure: cursor, log and emitted identities do not change.
    let scrubbed = runtime.scrub(&package, 3.0).expect("scrub");
    assert_eq!(scrubbed.frame, 3);
    assert_eq!(runtime.position(), 0.0);
    assert_eq!(runtime.frame(&package), 0);
    assert!(runtime.log.is_empty());
    let _ = runtime.evaluate(&package, 5).expect("evaluate pure");
    assert_eq!(runtime.position(), 0.0);
    assert!(runtime.log.is_empty());

    // Seek crosses events 0 and 2 without emitting them.
    let table = runtime.seek(&package, 2.0).expect("seek");
    assert_eq!(table.frame, 2);
    assert_eq!(runtime.position(), 2.0);
    assert!(runtime.log.is_empty(), "seek emits nothing");

    // Half-open interval (2, 4] excludes the event exactly at 2 and includes 4.
    let delivered = runtime.advance(&package, 4.0).expect("advance to 4");
    assert_eq!(delivered.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e4"]);
    assert_eq!(runtime.advance(&package, 4.0).expect("same position"), Vec::new());
    assert_eq!(runtime.advance(&package, 5.0).expect("to 5"), Vec::new());
    assert_eq!(runtime.log.len(), 1);

    // Backward advance behaves like a seek and emits nothing.
    let silent = runtime.advance(&package, 1.0).expect("rewind");
    assert!(silent.is_empty());
    assert_eq!(runtime.position(), 1.0);
    assert_eq!(runtime.log.len(), 1);

    // Forward again delivers events in (1, 2].
    let replay = runtime.advance(&package, 2.0).expect("advance to 2");
    assert_eq!(replay.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e2"]);
    assert_eq!(runtime.log.len(), 2);

    // Event at frame 0 is never emitted from the initial zero position under (last, now].
    runtime.seek(&package, 0.0).expect("seek zero");
    let from_zero = runtime.advance(&package, 2.0).expect("advance from zero");
    assert_eq!(from_zero.iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), vec!["e2"]);
}

#[test]
fn loop_seam_events_are_deduplicated_by_cycle_identity() {
    let mut project = project(16, 16, 24, 4, true);
    let stage = stage_mut(&mut project);
    stage.events.push(TimelineEvent { id: "seam".to_owned(), name: "seam".to_owned(), frame: 0, payload: None });
    stage.events.push(TimelineEvent { id: "mid".to_owned(), name: "mid".to_owned(), frame: 2, payload: None });
    validate_stage(&project).expect("valid loop fixture");
    let package = package_of(&project);

    let mut runtime = RuntimeState::from_package(&package).expect("runtime");
    let mut collected = Vec::new();
    for target in [1.0, 2.0, 3.0, 4.0, 4.0, 5.0, 6.0, 8.0] {
        collected.extend(runtime.advance(&package, target).expect("advance"));
    }
    let shape: Vec<(&str, i64, f64)> = collected.iter().map(|event| (event.id.as_str(), event.cycle, event.at)).collect();
    assert_eq!(
        shape,
        vec![("mid", 0, 2.0), ("seam", 1, 4.0), ("mid", 1, 6.0), ("seam", 2, 8.0)],
        "events fire once per occurrence across loop seams"
    );
    let identities: std::collections::BTreeSet<(String, i64)> =
        collected.iter().map(|event| (event.id.clone(), event.cycle)).collect();
    assert_eq!(identities.len(), collected.len(), "no cycle/event identity repeats");
    assert_eq!(runtime.frame(&package), 0);
    assert_eq!(runtime.cycle(&package), 2);

    // One advance across multiple cycles emits each occurrence once in time order.
    let mut jumper = RuntimeState::from_package(&package).expect("jumper");
    let events = jumper.advance(&package, 9.0).expect("multi-cycle advance");
    let shape: Vec<(&str, i64, f64)> = events.iter().map(|event| (event.id.as_str(), event.cycle, event.at)).collect();
    assert_eq!(
        shape,
        vec![("mid", 0, 2.0), ("seam", 1, 4.0), ("mid", 1, 6.0), ("seam", 2, 8.0)]
    );
    assert_eq!(jumper.frame(&package), 1);
    assert_eq!(jumper.cycle(&package), 2);

    // Frame tables wrap by cycle and expose the cycle index.
    let table = open2d::evaluate(&package, 4).expect("wrap table");
    assert_eq!((table.frame, table.cycle), (0, 1));
    let table = open2d::evaluate(&package, 5).expect("wrap table");
    assert_eq!((table.frame, table.cycle), (1, 1));
}

#[test]
fn json_command_surface_and_schema_guards() {
    let created = open2d::execute(
        r#"{"cmd":"project.create","name":"Cmd","width":16,"height":8,"fps":24,"durationFrames":4}"#,
    )
    .expect("create via command");
    let value: serde_json::Value = serde_json::from_str(&created).expect("json");
    let project: Project = serde_json::from_value(value["project"].clone()).expect("project");

    let request = serde_json::json!({
        "cmd": "project.addElement",
        "project": project,
        "component": "stage",
        "element": {"kind":"vector","id":"dot","shape":{"kind":"rect","x":2,"y":2,"width":2,"height":2},"fill":[255,0,255,255]}
    });
    let updated: serde_json::Value =
        serde_json::from_str(&open2d::execute(&request.to_string()).expect("add element")).expect("json");
    let project: Project = serde_json::from_value(updated["project"].clone()).expect("project");
    assert_eq!(project.revision, 1);

    let request = serde_json::json!({
        "cmd": "project.addLayer",
        "project": project,
        "component": "stage",
        "layer": {"id":"ink","order":10,"frames":["dot", null, null, null]}
    });
    let updated: serde_json::Value =
        serde_json::from_str(&open2d::execute(&request.to_string()).expect("add layer")).expect("json");
    let project: Project = serde_json::from_value(updated["project"].clone()).expect("project");
    let table: serde_json::Value = serde_json::from_str(
        &open2d::execute(&serde_json::json!({"cmd":"project.evaluate","project":project,"frame":0}).to_string())
            .expect("evaluate command"),
    )
    .expect("json");
    assert_eq!(table["table"]["layers"][0]["element"], "dot");
    assert_eq!(table["table"]["layers"][0]["fill"], serde_json::json!([255, 0, 255, 255]));

    let saved: serde_json::Value = serde_json::from_str(
        &open2d::execute(&serde_json::json!({"cmd":"project.save","project":project}).to_string()).expect("save command"),
    )
    .expect("json");
    let saved_text = saved["json"].as_str().expect("saved text");
    let reopened: serde_json::Value = serde_json::from_str(
        &open2d::execute(&serde_json::json!({"cmd":"project.open","json":saved_text}).to_string()).expect("open command"),
    )
    .expect("json");
    assert_eq!(reopened["project"]["revision"], 2);

    let wrong_schema = saved_text.replace("open-2d.contract/v0", "open-2d.contract/v1");
    let error = Project::open(&wrong_schema).expect_err("unknown schema must be rejected");
    assert_eq!(error.code(), "invalid_scene");
    let error: Open2dError = open2d::execute(&serde_json::json!({"cmd":"project.open","json":wrong_schema}).to_string())
        .expect_err("command must reject unknown schema");
    assert_eq!(error.code(), "invalid_scene");

    let error = open2d::execute(r#"{"cmd":"project.nope"}"#).expect_err("unknown command");
    assert_eq!(error.code(), "invalid_input");
}
