//! A2 acceptance (49A §3 / 45-B2): extracted-contribution correspondence and
//! the stage-fixed / clip-following inverse probes.
//!
//! Fixture: one deformed 8×8 piece translated to stage x∈[12,20), y∈[2,10).
//! The authored clip keeps the left source half x∈[0,4). All inputs are
//! numeric: solid source box, integer/half-integer points, a frame schedule.
//! No artwork, example project or golden reference is read.

use open2d::{CorrespondenceProbe, CorrespondenceStatus, ResolvedUvMesh};

/// Final stage mesh matching the D1 fixture: rest quad 0..8, layer y=2,
/// deformer x=12.
fn deformed_mesh() -> ResolvedUvMesh {
    ResolvedUvMesh {
        vertices: vec![[12.0, 2.0], [20.0, 2.0], [12.0, 10.0], [20.0, 10.0]],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
        triangles: vec![[0, 1, 2], [2, 1, 3]],
    }
}

fn close(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
}

// ---------------------------------------------------------------------------
// Stage-fixed probe: the authored box lives in stage coordinates; a point
// inside hits at its own stage coordinates, an outside point misses.
// ---------------------------------------------------------------------------

#[test]
fn fixed_probe_hits_stage_point_and_misses_outside() {
    let probe = CorrespondenceProbe::fixed([0.0, 0.0, 8.0, 8.0]);

    let hit = probe.probe([1.5, 5.5], 0);
    assert_eq!(hit.status, CorrespondenceStatus::Hit);
    assert!(close(hit.source.expect("source"), [1.5, 5.5]), "fixed source point");

    let miss = probe.probe([20.0, 5.5], 0);
    assert_eq!(miss.status, CorrespondenceStatus::Miss);
    assert!(miss.source.is_none());
}

// ---------------------------------------------------------------------------
// Clip-following probe: (13.5, 5.5) inverts to source (1.5, 3.5). The old
// pre-rebind screen point and (18.5, 5.5) fall outside the authored left-half
// source box and miss.
// ---------------------------------------------------------------------------

#[test]
fn clip_following_probe_inverts_to_source_and_misses_old_and_right_points() {
    let mesh = deformed_mesh();
    let probe = CorrespondenceProbe::clip_following(&mesh, [0.0, 0.0, 8.0, 8.0], Some([0.0, 0.0, 4.0, 8.0]));

    let hit = probe.probe([13.5, 5.5], 0);
    assert_eq!(hit.status, CorrespondenceStatus::Hit, "clip-following hit");
    let source = hit.source.expect("source");
    assert!(close(source, [1.5, 3.5]), "inverted source {source:?}");
    assert!(hit.triangle.is_some());

    // Right-half stage point: source x=6.5, outside the authored [0,4) box.
    let right = probe.probe([18.5, 5.5], 0);
    assert_eq!(right.status, CorrespondenceStatus::Miss);
    assert!(right.source.is_none());

    // Old pre-rebind screen point: outside the deformed piece entirely.
    let old = probe.probe([1.5, 5.5], 0);
    assert_eq!(old.status, CorrespondenceStatus::Miss, "old point no longer hits");
    assert!(old.source.is_none());
}

// ---------------------------------------------------------------------------
// Missing mapping: a clip-following contribution with no resolved mesh reports
// MissingMapping instead of falling back to a screen-coordinate guess.
// ---------------------------------------------------------------------------

#[test]
fn missing_mapping_is_reported_without_source_guess() {
    let probe = CorrespondenceProbe::missing_mapping([0.0, 0.0, 8.0, 8.0]);
    let result = probe.probe([13.5, 5.5], 0);
    assert_eq!(result.status, CorrespondenceStatus::MissingMapping);
    assert!(result.source.is_none());
}

// ---------------------------------------------------------------------------
// Degenerate triangle: a collinear triangle is skipped and reported as
// Degenerate; it never attributes a source coordinate. The valid triangle
// still locates its interior.
// ---------------------------------------------------------------------------

#[test]
fn degenerate_triangle_is_located_separately_and_not_misattributed() {
    let mesh = ResolvedUvMesh {
        vertices: vec![[0.0, 0.0], [4.0, 0.0], [0.0, 4.0], [6.0, 0.0]],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [0.75, 0.0]],
        triangles: vec![[0, 1, 2], [1, 3, 0]],
    };
    let probe = CorrespondenceProbe::clip_following(&mesh, [0.0, 0.0, 8.0, 4.0], None);

    // Interior of the valid triangle.
    let inside = probe.probe([1.0, 1.0], 0);
    assert_eq!(inside.status, CorrespondenceStatus::Hit);

    // Point on the degenerate (collinear) strip but outside the valid triangle.
    let degenerate = probe.probe([5.0, 0.0], 0);
    assert_eq!(degenerate.status, CorrespondenceStatus::Degenerate);
    assert!(degenerate.source.is_none());
}

// ---------------------------------------------------------------------------
// Old sleeve pending over [150,154): probes inside the range report Pending and
// do not consult the current source mapping; outside the range the mapping is
// read normally. The authored source is never mutated by the probe.
// ---------------------------------------------------------------------------

#[test]
fn pending_old_sleeve_is_located_without_polluting_source() {
    let mesh = deformed_mesh();
    let probe = CorrespondenceProbe::clip_following(&mesh, [0.0, 0.0, 8.0, 8.0], Some([0.0, 0.0, 4.0, 8.0]))
        .with_pending_range([150, 154]);

    for frame in 150..=153 {
        let pending = probe.probe([13.5, 5.5], frame);
        assert_eq!(pending.status, CorrespondenceStatus::Pending, "frame {frame} pending");
        assert!(pending.source.is_none());
    }

    // Outside the pending range the clip-following mapping still resolves.
    let before = probe.probe([13.5, 5.5], 149);
    assert_eq!(before.status, CorrespondenceStatus::Hit);
    let after = probe.probe([13.5, 5.5], 154);
    assert_eq!(after.status, CorrespondenceStatus::Hit);
}
