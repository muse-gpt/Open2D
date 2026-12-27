//! Hand-fix stroke rendering, disposition strategies and invalidation reports.

use std::collections::BTreeMap;

use open2d::{
    ComponentDef, Element, EvalOverrides, FixDisposition, HandFix, Layer, Project, ProjectCreateOptions, Transform,
    VectorShape, WardrobeItem, WardrobeSlot, WardrobeSlotDef, WardrobeState, effective_fix_target, hand_fix_report,
    render_frame_with,
};

const YELLOW: [u8; 4] = [255, 255, 0, 255];

fn vector_rect(id: &str, width: f32, height: f32, fill: [u8; 4]) -> Element {
    Element::Vector {
        id: id.to_owned(),
        shape: VectorShape::Rect { x: 0.0, y: 0.0, width, height },
        fill,
        stroke: None,
    }
}

fn layer(id: &str, order: i32, frame: &str, duration: u32) -> Layer {
    Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        order,
        frames: vec![Some(frame.to_owned()); duration as usize],
        transform: Transform::default(),
        opacity: 1.0,
        tween: None,
        mask: None,
        binding: None,
        visible: true,
        ..Layer::default()
    }
}

fn fix(disposition: FixDisposition) -> HandFix {
    HandFix {
        id: "cuff-fix".to_owned(),
        name: "Cuff retouch".to_owned(),
        item: "coat.short".to_owned(),
        disposition,
        piece: None,
        start: 1,
        end: 6,
        points: vec![[8.0, 2.0], [18.0, 2.0]],
        color: YELLOW,
        width: 2.0,
    }
}

fn project(disposition: FixDisposition) -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Fixes".to_owned(),
        width: 64,
        height: 64,
        fps: 24,
        duration_frames: 8,
        loops: false,
    })
    .expect("project");
    let role = ComponentDef {
        secondary: Vec::new(),
        id: "role".to_owned(),
        name: "Role".to_owned(),
        fps: 24,
        duration_frames: 8,
        loops: false,
        layers: vec![layer("body-layer", 20, "body", 8)],
        elements: vec![vector_rect("body", 10.0, 20.0, [200, 200, 200, 255])],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: vec![WardrobeSlotDef {
            slot: WardrobeSlot::Top,
            order: 10,
            transform: Transform { x: 4.0, y: 6.0, rotation: 0.0, scale: 1.0 },
        }],
        default_outfit: BTreeMap::from([(WardrobeSlot::Top, Some("coat.short".to_owned()))]),
        skeleton: None,
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: None,
        hand_fixes: vec![fix(disposition)],
    };
    project.components.push(role);
    let item = |id: &str, element: Element| WardrobeItem {
        id: id.to_owned(),
        slot: WardrobeSlot::Top,
        element: Some(element),
        pieces: Vec::new(),
        local_bones: Vec::new(),
        attach_points: Vec::new(),
        pivot: [0.0, 0.0],
        revision: "1".to_owned(),
    };
    project.wardrobe.items = vec![
        item("coat.short", vector_rect("short", 20.0, 20.0, [180, 90, 90, 255])),
        item("coat.wide", vector_rect("wide", 24.0, 24.0, [90, 90, 180, 255])),
    ];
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
    stage.layers.push(layer("layer-a", 10, "inst-a", 8));
    project
}

fn overrides_with_top(item: &str) -> EvalOverrides {
    let mut slots = BTreeMap::new();
    slots.insert(WardrobeSlot::Top, Some(item.to_owned()));
    let mut outfits = BTreeMap::new();
    outfits.insert("stage/inst-a".to_owned(), slots);
    EvalOverrides {
        secondary_checkpoints: Default::default(),
        parameters: BTreeMap::new(),
        instance_parameters: BTreeMap::new(),
        outfits,
    }
}

fn yellow_pixels(project: &Project, frame: u32, overrides: &EvalOverrides) -> usize {
    let rendered = render_frame_with(project, frame, overrides).expect("render");
    rendered.pixels.chunks_exact(4).filter(|pixel| pixel[0] == YELLOW[0] && pixel[1] == YELLOW[1] && pixel[2] == YELLOW[2] && pixel[3] == 255).count()
}

fn yellow_at(project: &Project, frame: u32, overrides: &EvalOverrides, x: u32, y: u32) -> [u8; 4] {
    let rendered = render_frame_with(project, frame, overrides).expect("render");
    let offset = ((y * rendered.width + x) * 4) as usize;
    rendered.pixels[offset..offset + 4].try_into().unwrap()
}

#[test]
fn active_fix_strokes_render_in_the_target_piece_layer() {
    let project = project(FixDisposition::Pending);
    let default = EvalOverrides::default();
    // 槽位变换 (4, 6) + 实例变换 (10, 10) + 点 (8, 2) = (22, 18)。
    assert_eq!(yellow_at(&project, 2, &default, 22, 18), YELLOW, "active stroke draws at piece-local point");
    assert!(yellow_pixels(&project, 2, &default) >= 10, "stroke spans from (22,18) to (32,18)");
    assert_eq!(yellow_pixels(&project, 0, &default), 0, "outside [start, end) no stroke");
    assert_eq!(yellow_pixels(&project, 6, &default), 0, "half-open end excludes frame 6");
    // 描边随目标件矩阵移动：换到宽袖但未重绑时笔迹不出现。
    let wide = overrides_with_top("coat.wide");
    assert_eq!(yellow_pixels(&project, 2, &wide), 0, "pending stroke never silently sticks to the new coat");
    let table = open2d::evaluate_with(&project, 2, &wide).expect("evaluate");
    let drawn = table.fixes.iter().find(|entry| entry.id == "cuff-fix").expect("fix entry");
    assert!(!drawn.valid);
    assert!(drawn.pending);
    assert_eq!(drawn.disposition, "pending");
    assert_eq!(drawn.target_item, "coat.short");
    assert!(drawn.matrix.is_none());
    assert!(drawn.reason.as_deref().unwrap_or("").contains("coat.short"));
}

#[test]
fn disposition_strategies_decide_draw_and_pending_state() {
    let cases = [
        (FixDisposition::Pending, true, false, true, "pending"),
        (FixDisposition::OriginalOnly, true, false, false, "original-only"),
        (FixDisposition::Rebind { item: "coat.wide".to_owned(), piece: None }, false, true, false, "rebind"),
        (FixDisposition::Redraw, false, false, true, "redraw"),
        (FixDisposition::Cancel, false, false, false, "cancel"),
    ];
    for (disposition, short_draws, wide_draws, wide_pending, label) in cases {
        let project = project(disposition.clone());
        let short = EvalOverrides::default();
        let wide = overrides_with_top("coat.wide");
        assert_eq!(yellow_pixels(&project, 2, &short) > 0, short_draws, "{label} on short");
        assert_eq!(yellow_pixels(&project, 2, &wide) > 0, wide_draws, "{label} on wide");
        let wide_table = open2d::evaluate_with(&project, 2, &wide).expect("wide table");
        let entry = wide_table.fixes.iter().find(|entry| entry.id == "cuff-fix").expect("fix entry");
        assert_eq!(entry.disposition, label);
        assert_eq!(entry.pending, wide_pending, "{label} pending on wide");
        assert_eq!(entry.valid, wide_draws, "{label} valid on wide");
        if label == "rebind" {
            assert_eq!(entry.target_item, "coat.wide");
            assert_eq!(yellow_at(&project, 2, &wide, 22, 18), YELLOW, "rebound stroke uses target transform");
        }
        if label == "redraw" || label == "cancel" {
            assert_eq!(yellow_pixels(&project, 2, &short), 0, "{label} never draws the old stroke");
        }
        assert_eq!(effective_fix_target(&fix(disposition)).disposition, label);
    }
}

#[test]
fn fix_reports_list_valid_invalid_and_pending_ranges_per_strategy() {
    let base = project(FixDisposition::Pending);
    let component = base.component("role").expect("role").clone();
    let mut state = WardrobeState::default();
    state.equip_at(3, None, WardrobeSlot::Top, Some("coat.wide".to_owned()));

    let pending = hand_fix_report(&component, Some(&state), "stage/inst-a", &fix(FixDisposition::Pending));
    assert_eq!(pending.valid_ranges, vec![[1, 3]]);
    assert_eq!(pending.invalid_ranges, vec![[3, 6]]);
    assert_eq!(pending.pending_ranges, vec![[3, 6]]);
    assert!(pending.pending);
    assert_eq!(pending.disposition, "pending");
    assert_eq!(pending.target_item, "coat.short");

    let original = hand_fix_report(&component, Some(&state), "stage/inst-a", &fix(FixDisposition::OriginalOnly));
    assert_eq!(original.valid_ranges, vec![[1, 3]]);
    assert_eq!(original.invalid_ranges, vec![[3, 6]]);
    assert!(original.pending_ranges.is_empty());
    assert!(!original.pending);

    let rebind = hand_fix_report(
        &component,
        Some(&state),
        "stage/inst-a",
        &fix(FixDisposition::Rebind { item: "coat.wide".to_owned(), piece: None }),
    );
    assert_eq!(rebind.target_item, "coat.wide");
    assert_eq!(rebind.disposition, "rebind");
    assert_eq!(rebind.valid_ranges, vec![[3, 6]]);
    assert_eq!(rebind.invalid_ranges, vec![[1, 3]]);
    assert_eq!(rebind.pending_ranges, vec![[1, 3]]);
    assert!(rebind.pending);

    let redraw = hand_fix_report(&component, Some(&state), "stage/inst-a", &fix(FixDisposition::Redraw));
    assert!(redraw.valid_ranges.is_empty());
    assert_eq!(redraw.invalid_ranges, vec![[1, 6]]);
    assert_eq!(redraw.pending_ranges, vec![[1, 6]]);
    assert!(redraw.pending);

    let cancel = hand_fix_report(&component, Some(&state), "stage/inst-a", &fix(FixDisposition::Cancel));
    assert!(cancel.valid_ranges.is_empty());
    assert_eq!(cancel.invalid_ranges, vec![[1, 6]]);
    assert!(cancel.pending_ranges.is_empty());
    assert!(!cancel.pending);
}

#[test]
fn png_rendering_honors_caller_overrides() {
    use media_image::{DecodeLimits, decode_png};

    let project = project(FixDisposition::Pending);
    let default = EvalOverrides::default();
    let wide = overrides_with_top("coat.wide");
    let plain = open2d::render_png_with(&project, 2, &default).expect("short png");
    let swapped = open2d::render_png_with(&project, 2, &wide).expect("wide png");
    assert_ne!(plain, swapped, "outfit override changes rendered PNG bytes");
    let decoded = decode_png(&swapped, DecodeLimits::unbounded()).expect("decode wide").bitmap;
    let offset = ((30u32 * decoded.width + 36) * 4) as usize;
    assert_eq!(&decoded.rgba[offset..offset + 4], &[90, 90, 180, 255], "wide coat fills (36, 30)");
    let small = decode_png(&plain, DecodeLimits::unbounded()).expect("decode short").bitmap;
    let offset = ((30u32 * small.width + 36) * 4) as usize;
    assert_eq!(&small.rgba[offset..offset + 4], &[0, 0, 0, 0], "short coat does not reach (36, 30)");
}
