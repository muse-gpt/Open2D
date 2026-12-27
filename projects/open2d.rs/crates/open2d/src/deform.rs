//! Ordered layer deformer stacks: bitmap UV mesh validation and evaluation.

use geometry::Affine2;

use crate::Open2dError;
use crate::eval::ResolvedUvMesh;
use crate::model::{ComponentDef, Element, Layer, LayerDeformer, MeshDef, Transform};
use crate::parametric::ResolvedParametricLayer;
use crate::skeleton::{EvaluatedSkeleton, WeightedVertex, skin_vertex_evaluated, validate_weight_vertices};

const EPSILON: f32 = 1e-6;

fn finite(value: f32, label: &str) -> Result<(), Open2dError> {
    if value.is_finite() {
        Ok(())
    }
    else {
        Err(Open2dError::invalid_scene(format!("{label} must be finite, got {value}")))
    }
}

fn finite_pair(value: [f32; 2], label: &str) -> Result<(), Open2dError> {
    finite(value[0], &format!("{label} x"))?;
    finite(value[1], &format!("{label} y"))
}

fn validate_transform(transform: &Transform, label: &str) -> Result<(), Open2dError> {
    finite(transform.x, &format!("{label} x"))?;
    finite(transform.y, &format!("{label} y"))?;
    finite(transform.rotation, &format!("{label} rotation"))?;
    finite(transform.scale, &format!("{label} scale"))?;
    if transform.scale.abs() < EPSILON {
        return Err(Open2dError::invalid_scene(format!("{label} scale must be non-zero")));
    }
    Ok(())
}

/// Validates mesh vertices, normalized UVs and triangle topology.
pub fn validate_mesh(mesh: &MeshDef, label: &str) -> Result<(), Open2dError> {
    if mesh.vertices.is_empty() {
        return Err(Open2dError::invalid_scene(format!("{label} must have at least one vertex")));
    }
    for (index, vertex) in mesh.vertices.iter().enumerate() {
        finite_pair(vertex.rest, &format!("{label} vertex {index} rest"))?;
        finite_pair(vertex.uv, &format!("{label} vertex {index} uv"))?;
        if vertex.uv[0] < -EPSILON || vertex.uv[0] > 1.0 + EPSILON || vertex.uv[1] < -EPSILON || vertex.uv[1] > 1.0 + EPSILON {
            return Err(Open2dError::invalid_scene(format!(
                "{label} vertex {index} uv [{}, {}] is outside 0..=1",
                vertex.uv[0], vertex.uv[1]
            )));
        }
    }
    if mesh.triangles.is_empty() {
        return Err(Open2dError::invalid_scene(format!("{label} must have at least one triangle")));
    }
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        for &vertex in triangle {
            if vertex as usize >= mesh.vertices.len() {
                return Err(Open2dError::invalid_scene(format!(
                    "{label} triangle {index} references vertex {vertex} but the mesh has {} vertices",
                    mesh.vertices.len()
                )));
            }
        }
        let a = mesh.vertices[triangle[0] as usize].rest;
        let b = mesh.vertices[triangle[1] as usize].rest;
        let c = mesh.vertices[triangle[2] as usize].rest;
        let cross = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if cross.abs() <= EPSILON {
            return Err(Open2dError::invalid_scene(format!("{label} triangle {index} is degenerate")));
        }
    }
    Ok(())
}

/// Validates a deformer stack against the owning component, skeleton and parametric rig.
pub fn validate_layer_deformers(component: &ComponentDef, layer: &Layer) -> Result<(), Open2dError> {
    if layer.deformers.is_empty() {
        return Ok(());
    }
    let Some(LayerDeformer::Mesh { mesh }) = layer.deformers.first() else {
        return Err(Open2dError::invalid_scene("deformer stack must start with a `mesh` deformer"));
    };
    for (frame, slot) in layer.frames.iter().enumerate() {
        let Some(element_id) = slot else {
            continue;
        };
        if let Some(element) = component.element(element_id)
            && !matches!(element, Element::Bitmap { .. })
        {
            return Err(Open2dError::invalid_scene(format!(
                "frame {frame} exposes `{element_id}` which is not a bitmap element"
            )));
        }
    }
    validate_mesh(mesh, "mesh deformer")?;
    let mut skin_seen = false;
    for (index, deformer) in layer.deformers.iter().enumerate() {
        match deformer {
            LayerDeformer::Mesh { .. } => {
                if index != 0 {
                    return Err(Open2dError::invalid_scene(
                        "deformer stack may declare only one `mesh` deformer and it must be first",
                    ));
                }
            }
            LayerDeformer::Skin { weights } => {
                if skin_seen {
                    return Err(Open2dError::invalid_scene("deformer stack may declare only one `skin` deformer"));
                }
                skin_seen = true;
                if weights.len() != mesh.vertices.len() {
                    return Err(Open2dError::invalid_scene(format!(
                        "skin deformer has {} weight lists but the mesh has {} vertices",
                        weights.len(),
                        mesh.vertices.len()
                    )));
                }
                let Some(skeleton) = &component.skeleton else {
                    return Err(Open2dError::invalid_scene(
                        "skin deformer requires the component to declare a skeleton",
                    ));
                };
                let mut weighted = Vec::new();
                for (vertex_index, entry) in weights.iter().enumerate() {
                    if entry.is_empty() {
                        continue;
                    }
                    weighted.push(WeightedVertex {
                        id: format!("vertex-{vertex_index}"),
                        rest: mesh.vertices[vertex_index].rest,
                        weights: entry.clone(),
                        locked: false,
                    });
                }
                validate_weight_vertices(&weighted, "skin deformer")?;
                for vertex in &weighted {
                    for weight in &vertex.weights {
                        if !skeleton.bones.iter().any(|bone| bone.id == weight.bone) {
                            return Err(Open2dError::invalid_scene(format!(
                                "skin deformer vertex `{}` references unknown bone `{}`",
                                vertex.id, weight.bone
                            )));
                        }
                    }
                }
            }
            LayerDeformer::Parametric { grid, nodes } => {
                if !*grid && nodes.is_empty() {
                    return Err(Open2dError::invalid_scene(
                        "parametric deformer must enable `grid` or name at least one node",
                    ));
                }
                let Some(parametric) = &component.parametric else {
                    return Err(Open2dError::invalid_scene(
                        "parametric deformer requires the component to declare a parametric rig",
                    ));
                };
                let Some(layer_def) = parametric.layers.iter().find(|entry| entry.layer == layer.id) else {
                    return Err(Open2dError::invalid_scene(format!(
                        "parametric deformer requires a parametric layer definition for `{}`",
                        layer.id
                    )));
                };
                if *grid {
                    let Some(grid_def) = &layer_def.grid else {
                        return Err(Open2dError::invalid_scene(format!(
                            "parametric deformer enables `grid` but layer `{}` has no rest grid",
                            layer.id
                        )));
                    };
                    if grid_def.rest.len() != mesh.vertices.len() {
                        return Err(Open2dError::invalid_scene(format!(
                            "parametric grid has {} vertices but the mesh has {} vertices",
                            grid_def.rest.len(),
                            mesh.vertices.len()
                        )));
                    }
                }
                for node in nodes {
                    if !layer_def.nodes.iter().any(|entry| &entry.id == node) {
                        return Err(Open2dError::invalid_scene(format!(
                            "parametric deformer references unknown node `{node}` on layer `{}`",
                            layer.id
                        )));
                    }
                }
            }
            LayerDeformer::Transform { transform, pivot } => {
                validate_transform(transform, "transform deformer")?;
                finite_pair(*pivot, "transform deformer pivot")?;
            }
            LayerDeformer::Deform { keys } => {
                for window in keys.windows(2) {
                    if window[0].frame >= window[1].frame {
                        return Err(Open2dError::invalid_scene(
                            "deform deformer keys must be ordered by strictly increasing frame",
                        ));
                    }
                }
                for key in keys {
                    if key.frame >= component.duration_frames {
                        return Err(Open2dError::invalid_scene(format!(
                            "deform deformer key frame {} is outside duration {}",
                            key.frame, component.duration_frames
                        )));
                    }
                    if key.offsets.len() != mesh.vertices.len() {
                        return Err(Open2dError::invalid_scene(format!(
                            "deform deformer key at frame {} has {} offsets but the mesh has {} vertices",
                            key.frame,
                            key.offsets.len(),
                            mesh.vertices.len()
                        )));
                    }
                    for (vertex_index, offset) in key.offsets.iter().enumerate() {
                        finite_pair(*offset, &format!("deform deformer key {} vertex {vertex_index} offset", key.frame))?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn deformer_affine(transform: Transform, pivot: [f32; 2]) -> Affine2 {
    Affine2::translate(pivot[0] + transform.x, pivot[1] + transform.y)
        .then(&Affine2::rotate(transform.rotation))
        .then(&Affine2::scale(transform.scale, transform.scale))
        .then(&Affine2::translate(-pivot[0], -pivot[1]))
}

/// Inputs needed to evaluate one layer's deformer stack at a frame.
pub(crate) struct MeshEvaluation<'a> {
    pub component: &'a ComponentDef,
    pub layer: &'a Layer,
    pub layer_transform: Transform,
    pub parametric_layer: Option<&'a ResolvedParametricLayer>,
    pub rest_skeleton: Option<&'a EvaluatedSkeleton>,
    pub posed_skeleton: Option<&'a EvaluatedSkeleton>,
    pub rest_bound: Affine2,
    pub posed_bound: Affine2,
    pub stage_affine: &'a Affine2,
    /// Component-local frame used to sample the `deform` deformer keys.
    pub local_frame: u32,
}

/// Evaluates the ordered deformer stack into stage-space vertices with UVs.
///
/// Without a `skin` step the working points stay layer-local and receive the
/// layer placement (`bound * layer transform`) once, then the parent stage
/// affine. A `skin` step promotes the points into component space using the
/// rest binding, so the parent stage affine applies exactly once afterwards.
pub(crate) fn resolve_layer_mesh(input: &MeshEvaluation<'_>) -> Result<ResolvedUvMesh, Open2dError> {
    let mut points: Vec<[f32; 2]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    let mut component_space = false;
    let rest_placement = input.rest_bound.then(&input.layer_transform.to_affine());
    for deformer in &input.layer.deformers {
        match deformer {
            LayerDeformer::Mesh { mesh } => {
                points = mesh.vertices.iter().map(|vertex| vertex.rest).collect();
                uvs = mesh.vertices.iter().map(|vertex| vertex.uv).collect();
                triangles = mesh.triangles.clone();
            }
            LayerDeformer::Transform { transform, pivot } => {
                let affine = deformer_affine(*transform, *pivot);
                for point in &mut points {
                    *point = affine.apply(*point);
                }
            }
            LayerDeformer::Deform { keys } => {
                if let Some(key) = keys.iter().rev().find(|key| key.frame <= input.local_frame) {
                    if key.offsets.len() != points.len() {
                        return Err(Open2dError::invalid_scene(format!(
                            "deform deformer has {} offsets but the mesh has {} vertices",
                            key.offsets.len(),
                            points.len()
                        )));
                    }
                    for (point, offset) in points.iter_mut().zip(key.offsets.iter()) {
                        point[0] += offset[0];
                        point[1] += offset[1];
                    }
                }
            }
            LayerDeformer::Skin { weights } => {
                let rest_skeleton = input.rest_skeleton.ok_or_else(|| {
                    Open2dError::invalid_scene("skin deformer requires a component skeleton")
                })?;
                let posed_skeleton = input.posed_skeleton.ok_or_else(|| {
                    Open2dError::invalid_scene("skin deformer requires a posed component skeleton")
                })?;
                for (index, point) in points.iter_mut().enumerate() {
                    let rest_comp = rest_placement.apply(*point);
                    let entry = weights.get(index).ok_or_else(|| {
                        Open2dError::invalid_scene(format!("skin deformer is missing weights for vertex {index}"))
                    })?;
                    if entry.is_empty() {
                        *point = rest_comp;
                    }
                    else {
                        let vertex = WeightedVertex {
                            id: format!("vertex-{index}"),
                            rest: rest_comp,
                            weights: entry.clone(),
                            locked: false,
                        };
                        *point = skin_vertex_evaluated(&vertex, rest_skeleton, posed_skeleton)?.position;
                    }
                }
                component_space = true;
            }
            LayerDeformer::Parametric { grid, nodes } => {
                let resolved = input.parametric_layer.ok_or_else(|| {
                    Open2dError::invalid_scene(format!(
                        "parametric deformer requires a resolved parametric layer for `{}`",
                        input.layer.id
                    ))
                })?;
                if *grid {
                    let rest = input
                        .component
                        .parametric
                        .as_ref()
                        .and_then(|def| def.layers.iter().find(|entry| entry.layer == input.layer.id))
                        .and_then(|entry| entry.grid.as_ref())
                        .map(|grid_def| grid_def.rest.clone())
                        .ok_or_else(|| {
                            Open2dError::invalid_scene(format!(
                                "layer `{}` has no parametric rest grid",
                                input.layer.id
                            ))
                        })?;
                    let resolved_grid = resolved.grid.as_ref().ok_or_else(|| {
                        Open2dError::invalid_scene(format!(
                            "layer `{}` resolved no parametric grid",
                            input.layer.id
                        ))
                    })?;
                    if rest.len() != points.len() || resolved_grid.len() != points.len() {
                        return Err(Open2dError::invalid_scene(format!(
                            "parametric grid has {} vertices but the mesh has {}",
                            rest.len(),
                            points.len()
                        )));
                    }
                    for (index, point) in points.iter_mut().enumerate() {
                        point[0] += resolved_grid[index][0] - rest[index][0];
                        point[1] += resolved_grid[index][1] - rest[index][1];
                    }
                }
                for node_id in nodes {
                    let node = resolved.nodes.iter().find(|node| &node.id == node_id).ok_or_else(|| {
                        Open2dError::invalid_scene(format!(
                            "parametric deformer node `{node_id}` is missing on layer `{}`",
                            input.layer.id
                        ))
                    })?;
                    for point in &mut points {
                        *point = node.local_matrix.apply(*point);
                    }
                }
            }
        }
    }
    if triangles.is_empty() {
        return Err(Open2dError::invalid_scene(format!(
            "layer `{}` deformer stack did not produce a mesh",
            input.layer.id
        )));
    }
    let final_affine = if component_space {
        *input.stage_affine
    }
    else {
        input.stage_affine.then(&input.posed_bound).then(&input.layer_transform.to_affine())
    };
    Ok(ResolvedUvMesh {
        vertices: points.iter().map(|point| final_affine.apply(*point)).collect(),
        uvs,
        triangles,
    })
}
