//! D1 acceptance: clip spaces, clip-following mesh mattes and the shared
//! vertex/triangle inverse mapping.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::render::inverse_uv_point;
use open2d::{ResolvedUvMesh,
    BitmapAsset, ComponentDef, Element, Layer, LayerDeformer, MeshDef, MeshVertex, Project, ProjectCreateOptions,
    Transform,
};

const RED: [u8; 4] = [255, 0, 0, 255];

fn red_asset() -> BitmapAsset {
    BitmapAsset { id: "red".to_owned(), width: 8, height: 8, rgba: RED.repeat(64) }
}

fn quad_mesh(rest: [[f32; 2]; 4]) -> MeshDef {
    let uvs = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
    MeshDef {
        vertices: rest
            .iter()
            .zip(uvs.iter())
            .map(|(rest, uv)| MeshVertex { rest: *rest, uv: *uv })
            .collect(),
        triangles: vec![[0, 1, 2], [2, 1, 3]],
    }
}

fn mesh_deformer(mesh: MeshDef) -> LayerDeformer {
    LayerDeformer::Mesh { mesh }
}

fn transform_deformer(x: f32, y: f32) -> LayerDeformer {
    LayerDeformer::Transform { transform: Transform { x, y, rotation: 0.0, scale: 1.0 }, pivot: [0.0, 0.0] }
}

fn fixture(
    stage_width: u32,
    stage_height: u32,
    layer_transform: Transform,
    deformers: Vec<LayerDeformer>,
    mask: Option<open2d::Mask>,
) -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "D1".to_owned(),
        width: stage_width,
        height: stage_height,
        fps: 24,
        duration_frames: 2,
        loops: false,
    })
    .expect("project");
    project.assets.push(red_asset());
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(Element::Bitmap {
        id: "cel".to_owned(),
        asset: "red".to_owned(),
        x: 0.0,
        y: 0.0,
        width: 8.0,
        height: 8.0,
    });
    stage.layers.push(Layer {
        id: "cel".to_owned(),
        order: 10,
        frames: vec![Some("cel".to_owned()); 2],
        transform: layer_transform,
        deformers,
        mask,
        ..Layer::default()
    });
    validate_stage(&project).expect("fixture is valid");
    project
}

fn opaque_count(frame: &media_image::Frame) -> usize {
    frame.pixels.chunks_exact(4).filter(|pixel| pixel[3] > 0).count()
}

fn pixel(frame: &media_image::Frame, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * frame.width + x) * 4) as usize;
    frame.pixels[offset..offset + 4].try_into().expect("pixel")
}

fn point_in(point: [f32; 2], expected: [f32; 2], label: &str) {
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
    assert!(close(point[0], expected[0]) && close(point[1], expected[1]), "{label}: expected {expected:?} got {point:?}");
}

/// §2 probe: no mask, the full deformed quad covers 64 pixels in Project and
/// Runtime.
#[test]
fn unmasked_mesh_covers_full_quad_in_project_and_runtime() {
    let project = fixture(
        32,
        16,
        Transform { x: 0.0, y: 2.0, rotation: 0.0, scale: 1.0 },
        vec![mesh_deformer(quad_mesh([[0.0, 0.0], [8.0, 0.0], [0.0, 8.0], [8.0, 8.0]])), transform_deformer(12.0, 0.0)],
        None,
    );
    let table = open2d::evaluate(&project, 0).expect("evaluate");
    let mesh = table.layers[0].uv_mesh.as_ref().expect("uv mesh");
    let expected = [[12.0, 2.0], [20.0, 2.0], [12.0, 10.0], [20.0, 10.0]];
    for (index, point) in expected.iter().enumerate() {
        point_in(mesh.vertices[index], *point, "final vertex");
    }

    let frame = open2d::render_frame(&project, 0).expect("render");
    assert_eq!(opaque_count(&frame), 64, "unmasked quad covers all 64 pixels");

    let package = project.publish();
    let runtime_frame = open2d::render_frame(&package, 0).expect("runtime render");
    assert_eq!(runtime_frame.pixels, frame.pixels, "project and runtime agree");
}

/// §2 probe: left-half mask follows the layer transform; 32 pixels remain.
#[test]
fn layer_mask_follows_layer_transform() {
    let project = fixture(
        32,
        16,
        Transform { x: 12.0, y: 2.0, rotation: 0.0, scale: 1.0 },
        vec![mesh_deformer(quad_mesh([[0.0, 0.0], [8.0, 0.0], [0.0, 8.0], [8.0, 8.0]]))],
        Some(open2d::Mask::Rect { x: 0.0, y: 0.0, width: 4.0, height: 8.0 }),
    );
    let frame = open2d::render_frame(&project, 0).expect("render");
    assert_eq!(opaque_count(&frame), 32, "left-half mask keeps 32 pixels");
    assert_eq!(pixel(&frame, 13, 5), RED, "inside the layer-following mask");
    assert_eq!(pixel(&frame, 18, 5), [0, 0, 0, 0], "right of the layer-following mask");

    let package = project.publish();
    assert_eq!(open2d::render_frame(&package, 0).expect("runtime").pixels, frame.pixels);
}

/// §2 probe: the same translation lives in the deformer stack. The mask must
/// clip-follow the final mesh: 32 pixels in [12,16)×[2,10), (13,5) red and
/// (18,5) transparent.
#[test]
fn clip_following_mask_follows_deformer_stack() {
    let project = fixture(
        32,
        16,
        Transform { x: 0.0, y: 2.0, rotation: 0.0, scale: 1.0 },
        vec![mesh_deformer(quad_mesh([[0.0, 0.0], [8.0, 0.0], [0.0, 8.0], [8.0, 8.0]])), transform_deformer(12.0, 0.0)],
        Some(open2d::Mask::Rect { x: 0.0, y: 0.0, width: 4.0, height: 8.0 }),
    );
    let table = open2d::evaluate(&project, 0).expect("evaluate");
    let mesh = table.layers[0].uv_mesh.as_ref().expect("uv mesh");
    let expected = [[12.0, 2.0], [20.0, 2.0], [12.0, 10.0], [20.0, 10.0]];
    for (index, point) in expected.iter().enumerate() {
        point_in(mesh.vertices[index], *point, "final vertex");
    }

    let frame = open2d::render_frame(&project, 0).expect("render");
    assert_eq!(opaque_count(&frame), 32, "clip-following mask keeps 32 pixels");
    for y in 2..10 {
        for x in 12..16 {
            assert_eq!(pixel(&frame, x, y), RED, "matte covers [{x},16)×[2,10)");
        }
    }
    assert_eq!(pixel(&frame, 13, 5), RED, "(13,5) stays red");
    assert_eq!(pixel(&frame, 18, 5), [0, 0, 0, 0], "(18,5) stays transparent");

    let package = project.publish();
    let runtime_frame = open2d::render_frame(&package, 0).expect("runtime");
    assert_eq!(runtime_frame.pixels, frame.pixels, "project and runtime agree");
}

/// A fixed window far from the art keeps the old zero-coverage behaviour.
#[test]
fn fixed_window_outside_the_art_covers_nothing() {
    let project = fixture(
        32,
        16,
        Transform::default(),
        Vec::new(),
        Some(open2d::Mask::Rect { x: 20.0, y: 0.0, width: 4.0, height: 4.0 }),
    );
    let frame = open2d::render_frame(&project, 0).expect("render");
    assert_eq!(opaque_count(&frame), 0, "stage-far window clips the art to nothing");
}

/// Shared inverse: a stage point maps back to the same element-local source
/// point the texture samples.
#[test]
fn inverse_uv_point_recovers_source_coordinates() {
    let project = fixture(
        32,
        16,
        Transform { x: 0.0, y: 2.0, rotation: 0.0, scale: 1.0 },
        vec![mesh_deformer(quad_mesh([[0.0, 0.0], [8.0, 0.0], [0.0, 8.0], [8.0, 8.0]])), transform_deformer(12.0, 0.0)],
        None,
    );
    let table = open2d::evaluate(&project, 0).expect("evaluate");
    let mesh = table.layers[0].uv_mesh.as_ref().expect("uv mesh");
    let source = inverse_uv_point(mesh, [0.0, 0.0, 8.0, 8.0], [13.5, 5.5]).expect("inside mesh");
    point_in(source, [1.5, 3.5], "inverted source point");
    let outside = inverse_uv_point(mesh, [0.0, 0.0, 8.0, 8.0], [25.0, 5.5]);
    assert!(outside.is_none(), "outside the mesh has no source point");
}

/// Local corner pull: one deformed vertex moves; the matte follows the bent
/// piece and Project/Runtime still agree.
#[test]
fn pulled_corner_matte_follows_bent_mesh() {
    let pulled = [[0.0, 0.0], [5.0, 2.0], [0.0, 8.0], [5.0, 8.0]];
    let project = fixture(
        32,
        16,
        Transform { x: 10.0, y: 2.0, rotation: 0.0, scale: 1.0 },
        vec![mesh_deformer(quad_mesh(pulled))],
        Some(open2d::Mask::Rect { x: 0.0, y: 0.0, width: 4.0, height: 8.0 }),
    );
    let table = open2d::evaluate(&project, 0).expect("evaluate");
    let mesh = table.layers[0].uv_mesh.as_ref().expect("uv mesh");
    point_in(mesh.vertices[1], [15.0, 4.0], "pulled top-right vertex");

    let frame = open2d::render_frame(&project, 0).expect("render");
    assert!(opaque_count(&frame) > 0, "bent piece still paints");
    let package = project.publish();
    assert_eq!(open2d::render_frame(&package, 0).expect("runtime").pixels, frame.pixels);
}

/// Rotated parent instance: the child mesh is placed once through the parent
/// affine, and Project/Runtime render the same pixels.
#[test]
fn rotated_parent_instance_places_child_mesh_once() {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Nested".to_owned(),
        width: 64,
        height: 48,
        fps: 24,
        duration_frames: 2,
        loops: false,
    })
    .expect("project");
    project.assets.push(red_asset());
    let child = ComponentDef {
        secondary: Vec::new(),
        id: "rig".to_owned(),
        name: "Rig".to_owned(),
        fps: 24,
        duration_frames: 2,
        layers: vec![Layer {
            id: "cel".to_owned(),
            order: 10,
            frames: vec![Some("cel".to_owned()); 2],
            deformers: vec![mesh_deformer(quad_mesh([[0.0, 0.0], [4.0, 0.0], [0.0, 4.0], [4.0, 4.0]]))],
            ..Layer::default()
        }],
        elements: vec![Element::Bitmap {
            id: "cel".to_owned(),
            asset: "red".to_owned(),
            x: 0.0,
            y: 0.0,
            width: 4.0,
            height: 4.0,
        }],
        ..ComponentDef::default()
    };
    project.components.push(child);
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(Element::Instance {
        id: "inst".to_owned(),
        component: "rig".to_owned(),
        time_offset: 0,
        transform: Transform { x: 30.0, y: 10.0, rotation: 90.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::new(),
        attachment: None,
    });
    stage.layers.push(Layer {
        id: "layer-inst".to_owned(),
        order: 10,
        frames: vec![Some("inst".to_owned()); 2],
        ..Layer::default()
    });
    validate_stage(&project).expect("nested fixture is valid");

    let table = open2d::evaluate(&project, 0).expect("evaluate");
    assert_eq!(table.layers.len(), 1);
    assert!(table.layers[0].uv_mesh.is_some(), "child mesh resolves through the parent");

    let frame = open2d::render_frame(&project, 0).expect("render");
    let package = project.publish();
    let runtime_frame = open2d::render_frame(&package, 0).expect("runtime");
    assert_eq!(runtime_frame.pixels, frame.pixels, "nested project and runtime agree");
}

/// Transparent texel on a shared diagonal: the two triangles keep the straight
/// alpha and produce no dark crack along the shared edge.
#[test]
fn transparent_shared_edge_keeps_straight_alpha_without_crack() {
    let mut rgba = Vec::new();
    for y in 0..2u32 {
        for x in 0..2u32 {
            let color = if x == 0 && y == 0 { [255, 0, 0, 255] } else { [0, 0, 0, 0] };
            rgba.extend_from_slice(&color);
        }
    }
    let asset = BitmapAsset { id: "alpha".to_owned(), width: 2, height: 2, rgba };
    let mut project = Project::create(ProjectCreateOptions {
        name: "Edge".to_owned(),
        width: 4,
        height: 4,
        fps: 24,
        duration_frames: 2,
        loops: false,
    })
    .expect("project");
    project.assets.push(asset);
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(Element::Bitmap {
        id: "cel".to_owned(),
        asset: "alpha".to_owned(),
        x: 0.0,
        y: 0.0,
        width: 2.0,
        height: 2.0,
    });
    stage.layers.push(Layer {
        id: "cel".to_owned(),
        order: 10,
        frames: vec![Some("cel".to_owned()); 2],
        deformers: vec![mesh_deformer(quad_mesh([[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]]))],
        ..Layer::default()
    });
    validate_stage(&project).expect("edge fixture is valid");

    let frame = open2d::render_frame(&project, 0).expect("render");
    for y in 0..2 {
        for x in 0..2 {
            let color = pixel(&frame, x, y);
            assert!(color[3] > 0, "mesh interior ({x},{y}) is covered");
            assert_eq!(color[0], 255, "straight red keeps no dark fringe");
            assert_eq!(color[1], 0);
            assert_eq!(color[2], 0);
        }
    }
}

/// Determinism: two evaluations of the same input and a cold reopen produce
/// the same pixels.
#[test]
fn repeated_eval_reopen_and_runtime_render_are_deterministic() {
    let project = fixture(
        32,
        16,
        Transform { x: 0.0, y: 2.0, rotation: 0.0, scale: 1.0 },
        vec![mesh_deformer(quad_mesh([[0.0, 0.0], [8.0, 0.0], [0.0, 8.0], [8.0, 8.0]])), transform_deformer(12.0, 0.0)],
        Some(open2d::Mask::Rect { x: 0.0, y: 0.0, width: 4.0, height: 8.0 }),
    );
    let first = open2d::render_frame(&project, 0).expect("first");
    let again = open2d::render_frame(&project, 1).expect("second frame");
    assert_eq!(again.pixels, first.pixels, "jump frame is deterministic");
    let reopened = Project::open(&project.save().expect("save")).expect("reopen");
    assert_eq!(open2d::render_frame(&reopened, 0).expect("reopen").pixels, first.pixels);
    let package = project.publish();
    let runtime = open2d::render_frame(&package, 0).expect("runtime");
    assert_eq!(runtime.pixels, first.pixels);
}

/// A collinear degenerate triangle is skipped by the shared inverse mapping;
/// the valid triangle still locates its interior, and a point outside the
/// valid triangle is not misattributed to the degenerate one.
#[test]
fn degenerate_triangle_is_skipped_by_the_shared_mapping() {
    let mesh = ResolvedUvMesh {
        vertices: vec![[0.0, 0.0], [4.0, 0.0], [0.0, 4.0], [2.0, 0.0]],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [0.5, 0.0]],
        triangles: vec![[0, 1, 2], [1, 3, 0]],
    };
    let inside = inverse_uv_point(&mesh, [0.0, 0.0, 4.0, 4.0], [1.0, 1.0]).expect("inside the valid triangle");
    assert!(inside[0] >= 0.0 && inside[0] < 4.0 && inside[1] >= 0.0 && inside[1] < 4.0);
    assert!(
        inverse_uv_point(&mesh, [0.0, 0.0, 4.0, 4.0], [3.0, 3.0]).is_none(),
        "point outside the valid triangle is not attributed to the degenerate one"
    );
}
