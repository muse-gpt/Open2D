//! P0 acceptance: bitmap UV mesh warping and composable layer deformer stacks.

use std::collections::BTreeMap;

use open2d::model::validate_stage;
use open2d::{
    BitmapAsset, BoneDef, BoneWeight, ComponentDef, Element, Layer, LayerDeformer, MeshDef, MeshVertex, ParametricDef,
    ParametricGridDef, ParametricGridKey, ParametricLayerDef, ParametricNodeKey, ParametricRotationNode, ParameterDef,
    Project, ProjectCreateOptions, SkeletonDef, SkeletonPoseKey, Transform, VectorShape, render_frame,
};

fn quadrant_asset() -> BitmapAsset {
    let mut rgba = Vec::new();
    for y in 0..5u32 {
        for x in 0..5u32 {
            let color = if y <= 1 {
                if x <= 1 { [255, 0, 0, 255] } else { [0, 255, 0, 255] }
            }
            else if y >= 3 {
                if x <= 1 { [0, 0, 255, 255] } else { [255, 255, 255, 255] }
            }
            else {
                [128, 128, 128, 255]
            };
            rgba.extend_from_slice(&color);
        }
    }
    BitmapAsset { id: "quadrants".to_owned(), width: 5, height: 5, rgba }
}

fn alpha_asset() -> BitmapAsset {
    BitmapAsset {
        id: "alpha".to_owned(),
        width: 2,
        height: 2,
        rgba: vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    }
}

fn solid_asset() -> BitmapAsset {
    BitmapAsset { id: "solid".to_owned(), width: 2, height: 2, rgba: [255, 0, 0, 255].repeat(4) }
}

fn quad_mesh(rest: [[f32; 2]; 4]) -> MeshDef {
    MeshDef {
        vertices: vec![
            MeshVertex { rest: rest[0], uv: [0.0, 0.0] },
            MeshVertex { rest: rest[1], uv: [1.0, 0.0] },
            MeshVertex { rest: rest[2], uv: [0.0, 1.0] },
            MeshVertex { rest: rest[3], uv: [1.0, 1.0] },
        ],
        triangles: vec![[0, 1, 2], [2, 1, 3]],
    }
}

fn bitmap_element(id: &str, asset: &str) -> Element {
    Element::Bitmap { id: id.to_owned(), asset: asset.to_owned(), x: 0.0, y: 0.0, width: 5.0, height: 5.0 }
}

fn bitmap_project(asset: BitmapAsset, mesh: MeshDef, layer_transform: Transform) -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Mesh".to_owned(),
        width: 32,
        height: 32,
        fps: 24,
        duration_frames: 2,
        loops: false,
    })
    .expect("project");
    let asset_id = asset.id.clone();
    project.assets.push(asset);
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(bitmap_element("cel.bitmap", &asset_id));
    stage.layers.push(Layer {
        id: "cel".to_owned(),
        order: 10,
        frames: vec![Some("cel.bitmap".to_owned()); 2],
        transform: layer_transform,
        deformers: vec![LayerDeformer::Mesh { mesh }],
        ..Layer::default()
    });
    project
}

fn pixel(frame: &media_image::Frame, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * frame.width + x) * 4) as usize;
    frame.pixels[offset..offset + 4].try_into().expect("pixel")
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn assert_point(actual: [f32; 2], expected: [f32; 2], label: &str) {
    assert!(
        close(actual[0], expected[0]) && close(actual[1], expected[1]),
        "{label}: expected {expected:?} got {actual:?}"
    );
}

#[test]
fn uv_mesh_maps_texels_and_project_runtime_render_agree() {
    let project = bitmap_project(
        quadrant_asset(),
        quad_mesh([[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]]),
        Transform { x: 5.0, y: 5.0, rotation: 0.0, scale: 1.0 },
    );
    let table = open2d::evaluate(&project, 0).expect("evaluate");
    let layer = &table.layers[0];
    let mesh = layer.uv_mesh.as_ref().expect("uv mesh");
    // 图层变换 (5,5) 平移网格顶点；UV 保持归一化。
    let expected = [[5.0, 5.0], [7.0, 5.0], [5.0, 7.0], [7.0, 7.0]];
    for (index, point) in expected.iter().enumerate() {
        assert_point(mesh.vertices[index], *point, "warped vertex");
    }
    assert_eq!(mesh.uvs, vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]);
    assert_eq!(mesh.triangles, vec![[0, 1, 2], [2, 1, 3]]);

    let frame = render_frame(&project, 0).expect("render");
    // 2x2 输出像素中心落在 5x5 贴图的整数纹素 (1,1)、(3,1)、(1,3)、(3,3) 上。
    assert_eq!(pixel(&frame, 5, 5), [255, 0, 0, 255], "top-left texel is red");
    assert_eq!(pixel(&frame, 6, 5), [0, 255, 0, 255], "top-right texel is green");
    assert_eq!(pixel(&frame, 5, 6), [0, 0, 255, 255], "bottom-left texel is blue");
    assert_eq!(pixel(&frame, 6, 6), [255, 255, 255, 255], "bottom-right texel is white");
    assert_eq!(pixel(&frame, 4, 5), [0, 0, 0, 0], "outside the mesh stays transparent");
    assert_eq!(pixel(&frame, 7, 6), [0, 0, 0, 0], "outside the mesh stays transparent");

    // 保存重开保留变形器，工程与运行包渲染逐像素一致。
    let reopened = Project::open(&project.save().expect("save")).expect("open");
    assert_eq!(render_frame(&reopened, 0).expect("reopen render").pixels, frame.pixels);
    let package = project.publish();
    assert!(package.required_capabilities.contains(&"mesh".to_owned()));
    let runtime_frame = open2d::render_frame(&package, 0).expect("package render");
    assert_eq!(runtime_frame.pixels, frame.pixels, "runtime package renders the same pixels as the project");
    assert_eq!(
        package.component("stage").expect("stage").layers[0].deformers,
        project.component("stage").expect("stage").layers[0].deformers
    );
}

#[test]
fn uv_mesh_preserves_straight_alpha_without_dark_edges_or_cracks() {
    let project = bitmap_project(
        alpha_asset(),
        quad_mesh([[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]]),
        Transform::default(),
    );
    let frame = render_frame(&project, 0).expect("render");
    // 只有 (0,0) 为不透明红；双线性权重 0.75*0.75=0.5625 → alpha 143，颜色保持纯红。
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 143]);
    assert_eq!(pixel(&frame, 1, 0), [255, 0, 0, 48]);
    assert_eq!(pixel(&frame, 0, 1), [255, 0, 0, 48]);
    assert_eq!(pixel(&frame, 1, 1), [255, 0, 0, 16]);
    // 透明邻点没有把红色边缘压暗，也没有共享对角线的裂缝。
    for y in 0..2 {
        for x in 0..2 {
            let color = pixel(&frame, x, y);
            assert_eq!(color[0], 255, "edge pixel ({x},{y}) keeps straight red");
            assert_eq!(color[1], 0);
            assert_eq!(color[2], 0);
            assert!(color[3] > 0, "mesh interior pixel ({x},{y}) is covered");
        }
    }
    assert_eq!(pixel(&frame, 2, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&frame, 0, 2), [0, 0, 0, 0]);
}

#[test]
fn uv_mesh_validation_rejects_invalid_topology_uv_and_element_kinds() {
    let base = bitmap_project(
        solid_asset(),
        quad_mesh([[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]]),
        Transform::default(),
    );
    validate_stage(&base).expect("base project is valid");

    let mut bad_topology = base.clone();
    bad_topology.component_mut("stage").unwrap().layers[0].deformers = vec![LayerDeformer::Mesh {
        mesh: MeshDef {
            vertices: quad_mesh([[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]]).vertices,
            triangles: vec![[0, 1, 9]],
        },
    }];
    let error = validate_stage(&bad_topology).expect_err("out-of-range triangle");
    assert!(error.message().contains("references vertex 9"), "{}", error.message());

    let mut degenerate = base.clone();
    degenerate.component_mut("stage").unwrap().layers[0].deformers = vec![LayerDeformer::Mesh {
        mesh: MeshDef {
            vertices: vec![
                MeshVertex { rest: [0.0, 0.0], uv: [0.0, 0.0] },
                MeshVertex { rest: [1.0, 0.0], uv: [1.0, 0.0] },
                MeshVertex { rest: [2.0, 0.0], uv: [1.0, 1.0] },
            ],
            triangles: vec![[0, 1, 2]],
        },
    }];
    let error = validate_stage(&degenerate).expect_err("degenerate triangle");
    assert!(error.message().contains("degenerate"), "{}", error.message());

    let mut bad_uv = base.clone();
    bad_uv.component_mut("stage").unwrap().layers[0].deformers = vec![LayerDeformer::Mesh {
        mesh: quad_mesh([[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]]),
    }];
    if let LayerDeformer::Mesh { mesh } = &mut bad_uv.component_mut("stage").unwrap().layers[0].deformers[0] {
        mesh.vertices[1].uv = [1.5, 0.0];
    }
    let error = validate_stage(&bad_uv).expect_err("uv outside unit square");
    assert!(error.message().contains("outside 0..=1"), "{}", error.message());

    let mut not_first = base.clone();
    not_first.component_mut("stage").unwrap().layers[0].deformers =
        vec![LayerDeformer::Transform { transform: Transform { x: 1.0, y: 0.0, rotation: 0.0, scale: 1.0 }, pivot: [0.0, 0.0] }];
    let error = validate_stage(&not_first).expect_err("stack without mesh");
    assert!(error.message().contains("must start with a `mesh` deformer"), "{}", error.message());

    let mut vector_layer = Project::create(ProjectCreateOptions {
        name: "Vector".to_owned(),
        width: 32,
        height: 32,
        fps: 24,
        duration_frames: 2,
        loops: false,
    })
    .expect("project");
    let stage = vector_layer.component_mut("stage").unwrap();
    stage.elements.push(Element::Vector {
        id: "box".to_owned(),
        shape: VectorShape::Rect { x: 0.0, y: 0.0, width: 2.0, height: 2.0 },
        fill: [1, 2, 3, 255],
        stroke: None,
    });
    stage.layers.push(Layer {
        id: "cel".to_owned(),
        frames: vec![Some("box".to_owned()); 2],
        deformers: vec![LayerDeformer::Mesh {
            mesh: quad_mesh([[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]]),
        }],
        ..Layer::default()
    });
    let error = validate_stage(&vector_layer).expect_err("vector element with deformers");
    assert!(error.message().contains("not a bitmap element"), "{}", error.message());

    validate_stage(&base).expect("base stays valid");
}

fn rig_component() -> ComponentDef {
    let arm_weight = vec![BoneWeight { bone: "arm".to_owned(), weight: 1.0 }];
    ComponentDef {
        secondary: Vec::new(),
        id: "rig".to_owned(),
        name: "Rig".to_owned(),
        fps: 24,
        duration_frames: 4,
        elements: vec![bitmap_element("cape.bitmap", "solid")],
        layers: vec![Layer {
            id: "cape".to_owned(),
            order: 10,
            frames: vec![Some("cape.bitmap".to_owned()); 4],
            transform: Transform { x: 10.0, y: 0.0, rotation: 0.0, scale: 1.0 },
            deformers: vec![
                LayerDeformer::Mesh { mesh: quad_mesh([[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]]) },
                LayerDeformer::Skin { weights: vec![arm_weight.clone(), arm_weight.clone(), arm_weight.clone(), arm_weight] },
                LayerDeformer::Parametric { grid: true, nodes: vec!["sway".to_owned()] },
                LayerDeformer::Transform {
                    transform: Transform { x: 1.0, y: 0.0, rotation: 0.0, scale: 1.0 },
                    pivot: [0.0, 0.0],
                },
            ],
            ..Layer::default()
        }],
        skeleton: Some(SkeletonDef {
            bones: vec![
                BoneDef { id: "root".to_owned(), parent: None, rest: Transform::default(), pivot: [0.0, 0.0] },
                BoneDef {
                    id: "arm".to_owned(),
                    parent: Some("root".to_owned()),
                    rest: Transform { x: 10.0, y: 0.0, rotation: 0.0, scale: 1.0 },
                    pivot: [0.0, 0.0],
                },
            ],
            attach_points: Vec::new(),
            pose_keys: vec![SkeletonPoseKey {
                frame: 0,
                name: Some("arm-up".to_owned()),
                locals: BTreeMap::from([(
                    "arm".to_owned(),
                    Transform { x: 10.0, y: 0.0, rotation: 90.0, scale: 1.0 },
                )]),
            }],
            weights: None,
        }),
        parametric: Some(ParametricDef {
            parameters: vec![ParameterDef { id: "wave".to_owned(), min: 0.0, max: 1.0, neutral: 0.0 }],
            layers: vec![ParametricLayerDef {
                layer: "cape".to_owned(),
                views: Vec::new(),
                elements: Vec::new(),
                nodes: vec![ParametricRotationNode {
                    id: "sway".to_owned(),
                    pivot: [0.0, 0.0],
                    keys: vec![
                        ParametricNodeKey { parameter: "wave".to_owned(), value: 0.0, rotation: 0.0, offset: [0.0, 0.0], view: None },
                        ParametricNodeKey { parameter: "wave".to_owned(), value: 1.0, rotation: 0.0, offset: [1.0, 0.0], view: None },
                    ],
                }],
                grid: Some(ParametricGridDef { rest: vec![[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]] }),
                grid_keys: vec![
                    ParametricGridKey { parameter: "wave".to_owned(), value: 0.0, offsets: vec![[0.0, 0.0]; 4], view: None },
                    ParametricGridKey {
                        parameter: "wave".to_owned(),
                        value: 1.0,
                        offsets: vec![[0.0, -2.0], [0.0, -2.0], [0.0, 0.0], [0.0, 0.0]],
                        view: None,
                    },
                ],
            }],
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn nested_project() -> Project {
    let mut project = Project::create(ProjectCreateOptions {
        name: "Nested Deformers".to_owned(),
        width: 64,
        height: 48,
        fps: 24,
        duration_frames: 4,
        loops: false,
    })
    .expect("project");
    project.assets.push(solid_asset());
    project.components.push(rig_component());
    let instance = Element::Instance {
        id: "inst".to_owned(),
        component: "rig".to_owned(),
        time_offset: 0,
        transform: Transform { x: 40.0, y: 10.0, rotation: 90.0, scale: 1.0 },
        overrides: Vec::new(),
        wardrobe: None,
        slot_transforms: BTreeMap::new(),
        parameters: BTreeMap::from([("wave".to_owned(), 0.5)]),
        attachment: None,
    };
    let stage = project.component_mut("stage").expect("stage");
    stage.elements.push(instance);
    stage.layers.push(Layer {
        id: "layer-inst".to_owned(),
        order: 10,
        frames: vec![Some("inst".to_owned()); 4],
        ..Layer::default()
    });
    project
}

#[test]
fn deformer_stack_composes_mesh_skin_parametric_and_parent_transform_once() {
    let project = nested_project();
    let table = open2d::evaluate(&project, 0).expect("evaluate");
    assert_eq!(table.layers.len(), 1);
    let layer = &table.layers[0];
    assert_eq!(layer.path, "stage/inst/cape");
    let mesh = layer.uv_mesh.as_ref().expect("uv mesh");
    // Mesh→Skin(arm 绕 (10,0) 旋转 90°)→Parametric(网格上排 -1y、节点 +0.5x)→Transform(+1x)→父实例 R90 + (40,10)，只作用一次。
    let expected = [[41.0, 21.5], [39.0, 21.5], [40.0, 19.5], [38.0, 19.5]];
    for (index, point) in expected.iter().enumerate() {
        assert_point(mesh.vertices[index], *point, "composed vertex");
    }
    assert_eq!(mesh.triangles, vec![[0, 1, 2], [2, 1, 3]]);

    let frame = render_frame(&project, 0).expect("render");
    // 平行四边形的内部像素 (39,20) 中心 (39.5,20.5) 覆盖；外部像素透明。
    assert_eq!(pixel(&frame, 39, 20), [255, 0, 0, 255], "warped bitmap covers hand-computed pixel");
    assert_eq!(pixel(&frame, 41, 20), [0, 0, 0, 0], "right of the warped quad");
    assert_eq!(pixel(&frame, 37, 20), [0, 0, 0, 0], "left of the warped quad");
    assert_eq!(pixel(&frame, 39, 22), [0, 0, 0, 0], "above the warped quad");

    // 工程与运行包同一几何、同一像素。
    let package = project.publish();
    let runtime_table = open2d::evaluate(&package, 0).expect("runtime evaluate");
    assert_eq!(runtime_table.layers[0].uv_mesh, layer.uv_mesh);
    assert_eq!(render_frame(&package, 0).expect("runtime render").pixels, frame.pixels);
}

#[test]
fn deformer_stack_validation_rejects_invalid_weights_parametric_refs_and_order() {
    let base = nested_project();
    validate_stage(&base).expect("base stack is valid");

    let mut weight_count = base.clone();
    let rig = weight_count.component_mut("rig").unwrap();
    if let LayerDeformer::Skin { weights } = &mut rig.layers[0].deformers[1] {
        weights.pop();
    }
    let error = validate_stage(&weight_count).expect_err("weight count");
    assert!(error.message().contains("weight lists"), "{}", error.message());

    let mut unknown_bone = base.clone();
    let rig = unknown_bone.component_mut("rig").unwrap();
    if let LayerDeformer::Skin { weights } = &mut rig.layers[0].deformers[1] {
        weights[0][0].bone = "ghost".to_owned();
    }
    let error = validate_stage(&unknown_bone).expect_err("unknown bone");
    assert!(error.message().contains("unknown bone `ghost`"), "{}", error.message());

    let mut zero_weight = base.clone();
    let rig = zero_weight.component_mut("rig").unwrap();
    if let LayerDeformer::Skin { weights } = &mut rig.layers[0].deformers[1] {
        weights[0][0].weight = 0.0;
    }
    let error = validate_stage(&zero_weight).expect_err("zero weight sum");
    assert!(error.message().contains("zero weight sum"), "{}", error.message());

    let mut unknown_node = base.clone();
    let rig = unknown_node.component_mut("rig").unwrap();
    if let LayerDeformer::Parametric { nodes, .. } = &mut rig.layers[0].deformers[2] {
        *nodes = vec!["missing".to_owned()];
    }
    let error = validate_stage(&unknown_node).expect_err("unknown parametric node");
    assert!(error.message().contains("unknown node `missing`"), "{}", error.message());

    let mut grid_count = base.clone();
    let rig = grid_count.component_mut("rig").unwrap();
    let parametric = rig.parametric.as_mut().unwrap();
    parametric.layers[0].grid = Some(ParametricGridDef { rest: vec![[0.0, 0.0], [2.0, 0.0], [0.0, 2.0]] });
    parametric.layers[0].grid_keys = vec![ParametricGridKey {
        parameter: "wave".to_owned(),
        value: 0.0,
        offsets: vec![[0.0, 0.0]; 3],
        view: None,
    }];
    let error = validate_stage(&grid_count).expect_err("grid vertex mismatch");
    assert!(error.message().contains("parametric grid has 3 vertices"), "{}", error.message());

    let mut second_mesh = base.clone();
    let rig = second_mesh.component_mut("rig").unwrap();
    rig.layers[0].deformers.push(LayerDeformer::Mesh {
        mesh: quad_mesh([[0.0, 0.0], [2.0, 0.0], [0.0, 2.0], [2.0, 2.0]]),
    });
    let error = validate_stage(&second_mesh).expect_err("second mesh");
    assert!(error.message().contains("only one `mesh` deformer"), "{}", error.message());

    let mut zero_scale = base.clone();
    let rig = zero_scale.component_mut("rig").unwrap();
    if let LayerDeformer::Transform { transform, .. } = &mut rig.layers[0].deformers[3] {
        transform.scale = 0.0;
    }
    let error = validate_stage(&zero_scale).expect_err("zero scale");
    assert!(error.message().contains("non-zero"), "{}", error.message());
}
