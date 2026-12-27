//! A3 acceptance (49A §5): interval-aware draw-order cycles and the boneless
//! path-driven registration point.
//!
//! Constraints:
//! * A after B over [4, 9)  -> edge B -> A
//! * B after C over [6, 12) -> edge C -> B
//! * C after A over [8, 10) -> edge A -> C
//!
//! The three overlap only on [8, 9), which is the sole cyclic range. Only the
//! three declared edges and their intervals are reported. Cancelling the third
//! edge resolves every frame. The path-driven "text" element introduces no
//! wardrobe slot.
//!
//! All inputs are numeric: draw keys, integer frame intervals, a polyline and
//! a schedule. No artwork or golden reference is read.

use open2d::model::validate_stage;
use open2d::{
    analyze_draw_order, DrawNode, DrawOrderConstraint, Element, Layer, ParameterTrack,
    ParameterTrackKey, PathMotion, PathPosition, Project, ProjectCreateOptions, Transform,
    VectorShape,
};

const DURATION: u32 = 12;

fn node(key: &str, base_order: i32, seq: usize) -> DrawNode {
    DrawNode { key: key.to_owned(), base_order, seq }
}

fn nodes() -> Vec<DrawNode> {
    vec![node("A", 1, 0), node("B", 2, 1), node("C", 3, 2)]
}

fn constraints() -> Vec<DrawOrderConstraint> {
    vec![
        DrawOrderConstraint {
            id: "a-after-b".to_owned(),
            before: "B".to_owned(),
            after: "A".to_owned(),
            start: 4,
            end: 9,
        },
        DrawOrderConstraint {
            id: "b-after-c".to_owned(),
            before: "C".to_owned(),
            after: "B".to_owned(),
            start: 6,
            end: 12,
        },
        DrawOrderConstraint {
            id: "c-after-a".to_owned(),
            before: "A".to_owned(),
            after: "C".to_owned(),
            start: 8,
            end: 10,
        },
    ]
}

// ---------------------------------------------------------------------------
// The three declared edges are reported with their intervals; the cycle forms
// only on [8, 9).
// ---------------------------------------------------------------------------

#[test]
fn cycle_forms_only_on_overlap_range_and_reports_declared_edges() {
    let analysis = analyze_draw_order(&nodes(), &constraints(), DURATION);

    assert_eq!(analysis.edges.len(), 3, "only declared edges are reported");
    assert_eq!(analysis.edges[0].id, "a-after-b");
    assert_eq!(analysis.edges[0].before, "B");
    assert_eq!(analysis.edges[0].after, "A");
    assert_eq!(analysis.edges[0].start, 4);
    assert_eq!(analysis.edges[0].end, 9);
    assert_eq!(analysis.edges[1].id, "b-after-c");
    assert_eq!(analysis.edges[1].before, "C");
    assert_eq!(analysis.edges[1].after, "B");
    assert_eq!(analysis.edges[1].start, 6);
    assert_eq!(analysis.edges[1].end, 12);
    assert_eq!(analysis.edges[2].id, "c-after-a");
    assert_eq!(analysis.edges[2].before, "A");
    assert_eq!(analysis.edges[2].after, "C");
    assert_eq!(analysis.edges[2].start, 8);
    assert_eq!(analysis.edges[2].end, 10);

    assert_eq!(analysis.cyclic_ranges, vec![[8, 9]], "cycle only on [8,9)");
    // Every other frame resolves.
    assert!(analysis.resolved_ranges.contains(&[0, 8]));
    assert!(analysis.resolved_ranges.contains(&[9, 12]));

    // Per-frame truth: frame 8 cycles; every other frame resolves.
    for frame in 0..DURATION {
        let resolved = open2d::resolve_draw_order(&nodes(), &constraints(), frame).is_ok();
        if frame == 8 {
            assert!(!resolved, "frame {frame} must cycle");
        } else {
            assert!(resolved, "frame {frame} must resolve");
        }
    }
}

// ---------------------------------------------------------------------------
// Cancelling the third edge (C after A) removes the cycle; every frame
// resolves and there is no cyclic range.
// ---------------------------------------------------------------------------

#[test]
fn cancelling_third_edge_resolves_every_frame() {
    let mut without_third = constraints();
    without_third.retain(|edge| edge.id != "c-after-a");

    let analysis = analyze_draw_order(&nodes(), &without_third, DURATION);
    assert_eq!(analysis.cyclic_ranges, Vec::<[u32; 2]>::new());
    assert_eq!(analysis.edges.len(), 2);
    for frame in 0..DURATION {
        assert!(
            open2d::resolve_draw_order(&nodes(), &without_third, frame).is_ok(),
            "frame {frame} resolves after cancelling the third edge"
        );
    }
}

// ---------------------------------------------------------------------------
// Boneless path motion: a registration point travels the polyline by arc
// length; a zero-length path reports Degenerate.
// ---------------------------------------------------------------------------

#[test]
fn path_driven_point_travels_polyline_by_arc_length() {
    let path = PathMotion::new(vec![[0.0, 0.0], [10.0, 0.0]]);

    let start = path.evaluate(0.0);
    assert_eq!(start, PathPosition::At { position: [0.0, 0.0] });
    let mid = path.evaluate(0.5);
    assert_eq!(mid, PathPosition::At { position: [5.0, 0.0] });
    let end = path.evaluate(1.0);
    assert_eq!(end, PathPosition::At { position: [10.0, 0.0] });

    // Zero-length / coincident path cannot supply a position or orientation.
    let flat = PathMotion::new(vec![[3.0, 3.0], [3.0, 3.0]]);
    assert_eq!(flat.evaluate(0.5), PathPosition::Degenerate);
    let single = PathMotion::new(vec![[3.0, 3.0]]);
    assert_eq!(single.evaluate(0.5), PathPosition::Degenerate);
}

// ---------------------------------------------------------------------------
// A pure path-driven text element is a boneless component: it validates with
// zero wardrobe slots and introduces no garment/held-item slot.
// ---------------------------------------------------------------------------

#[test]
fn path_driven_text_introduces_no_wardrobe_slot() {
    let mut project = Project::create(ProjectCreateOptions {
        name: "PathText".to_owned(),
        width: 320,
        height: 180,
        fps: 24,
        duration_frames: 12,
        loops: false,
    })
    .expect("project create");

    let text = open2d::ComponentDef {
        secondary: Vec::new(),
        id: "text".to_owned(),
        name: "Text".to_owned(),
        fps: 24,
        duration_frames: 12,
        loops: false,
        layers: vec![Layer {
            id: "text-layer".to_owned(),
            name: "text-layer".to_owned(),
            order: 10,
            frames: vec![Some("glyph".to_owned()); 12],
            transform: Transform::default(),
            ..Layer::default()
        }],
        elements: vec![Element::Vector {
            id: "glyph".to_owned(),
            shape: VectorShape::Rect { x: 0.0, y: 0.0, width: 20.0, height: 8.0 },
            fill: [40, 90, 220, 255],
            stroke: None,
        }],
        labels: Vec::new(),
        events: Vec::new(),
        hit_regions: Vec::new(),
        wardrobe_slots: Vec::new(),
        default_outfit: Default::default(),
        skeleton: None,
        draw_slots: Vec::new(),
        draw_order: Vec::new(),
        parametric: Some(open2d::ParametricDef {
            parameters: vec![open2d::ParameterDef { id: "travel".to_owned(), min: 0.0, max: 1.0, neutral: 0.0 }],
            views: Vec::new(),
            layers: Vec::new(),
            corrections: Vec::new(),
            tracks: vec![ParameterTrack {
                parameter: "travel".to_owned(),
                interpolation: open2d::TrackInterpolation::Linear,
                keys: vec![
                    ParameterTrackKey { frame: 0, value: 0.0 },
                    ParameterTrackKey { frame: 11, value: 1.0 },
                ],
            }],
        }),
        hand_fixes: Vec::new(),
    };
    project.components.push(text);

    let component = project.components.iter().find(|entry| entry.id == "text").expect("text component");
    assert!(component.wardrobe_slots.is_empty(), "path-driven text declares no wardrobe slot");
    validate_stage(&project).expect("boneless path-text fixture is valid");
}
