//! 2D skeleton binding: bones, FK, linear blend skinning, mirroring, weight
//! locks and analytic two-bone IK.

use std::collections::{BTreeMap, BTreeSet};

use geometry::Affine2;
use serde::{Deserialize, Serialize};

use crate::Open2dError;
use crate::model::Transform;

/// Tolerance for weight summation and reachability checks.
pub const EPSILON: f32 = 1e-6;

/// Converts an affine matrix into `[a, b, c, d, tx, ty]`.
pub fn affine_matrix(affine: &Affine2) -> [f32; 6] {
    [affine.a, affine.b, affine.c, affine.d, affine.tx, affine.ty]
}

/// Rebuilds an affine matrix from `[a, b, c, d, tx, ty]`.
pub fn matrix_affine(matrix: [f32; 6]) -> Affine2 {
    Affine2 { a: matrix[0], b: matrix[1], c: matrix[2], d: matrix[3], tx: matrix[4], ty: matrix[5] }
}

fn finite(value: f32, label: &str) -> Result<f32, Open2dError> {
    if value.is_finite() {
        Ok(value)
    }
    else {
        Err(Open2dError::invalid_scene(format!("{label} must be finite, got {value}")))
    }
}

fn validate_transform(transform: &Transform, label: &str) -> Result<(), Open2dError> {
    finite(transform.x, &format!("{label} x"))?;
    finite(transform.y, &format!("{label} y"))?;
    finite(transform.rotation, &format!("{label} rotation"))?;
    let scale = finite(transform.scale, &format!("{label} scale"))?;
    if scale.abs() < EPSILON {
        return Err(Open2dError::invalid_scene(format!(
            "{label} matrix is not invertible: scale {scale} is zero"
        )));
    }
    let affine = transform.to_affine();
    let determinant = affine.a * affine.d - affine.b * affine.c;
    if !determinant.is_finite() || determinant.abs() < EPSILON * EPSILON {
        return Err(Open2dError::invalid_scene(format!(
            "{label} matrix is not invertible: determinant {determinant}"
        )));
    }
    Ok(())
}

fn validate_affine(matrix: [f32; 6], label: &str) -> Result<(), Open2dError> {
    for (index, value) in matrix.iter().enumerate() {
        finite(*value, &format!("{label} affine[{index}]"))?;
    }
    let determinant = matrix[0] * matrix[3] - matrix[1] * matrix[2];
    if !determinant.is_finite() || determinant.abs() < EPSILON * EPSILON {
        return Err(Open2dError::invalid_scene(format!(
            "{label} matrix is not invertible: determinant {determinant}"
        )));
    }
    Ok(())
}

/// One bone in a 2D skeleton: stable id, parent, rest local transform and
/// pivot in bone-art coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoneDef {
    /// Stable bone id.
    pub id: String,
    /// Parent bone id; `None` for a root bone.
    #[serde(default)]
    pub parent: Option<String>,
    /// Rest local transform relative to the parent bone.
    #[serde(default)]
    pub rest: Transform,
    /// Joint pivot in bone-art coordinates.
    #[serde(default)]
    pub pivot: [f32; 2],
    /// Exact rest local affine `[a, b, c, d, tx, ty]` used when the rest placement needs
    /// per-axis scale, shear or reflection that `rest` cannot express; takes precedence over `rest`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_affine: Option<[f32; 6]>,
}

/// Rigid attach point defined on one bone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachPointDef {
    /// Stable attach point id.
    pub id: String,
    /// Bone that owns the point.
    pub bone: String,
    /// Point position in bone-art coordinates.
    #[serde(default)]
    pub local: [f32; 2],
}

/// Local bone pose: bone id to local transform overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SkeletonPose {
    /// Local transform overrides; unspecified bones use their rest transform.
    #[serde(default)]
    pub locals: BTreeMap<String, Transform>,
    /// Exact local affine `[a, b, c, d, tx, ty]` overrides (per-axis scale, shear, reflection);
    /// when a bone has an entry here it takes precedence over `locals` and the rest transform.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub local_affines: BTreeMap<String, [f32; 6]>,
}

/// One discrete pose key sampled in component-local frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkeletonPoseKey {
    /// Component-local start frame of the key; it holds until the next key.
    pub frame: u32,
    /// Optional pose name exposed in the frame table.
    #[serde(default)]
    pub name: Option<String>,
    /// Local bone transform overrides for the pose.
    #[serde(default)]
    pub locals: BTreeMap<String, Transform>,
    /// Exact local affine overrides for bones whose pose cannot be expressed by `locals`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub local_affines: BTreeMap<String, [f32; 6]>,
}

/// One bone contribution of a weighted vertex.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoneWeight {
    /// Bone id.
    pub bone: String,
    /// Non-negative weight.
    pub weight: f32,
}

/// Vertex bound to one or more bones by a small weight table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeightedVertex {
    /// Stable vertex id.
    pub id: String,
    /// Rest position in figure coordinates.
    pub rest: [f32; 2],
    /// Bone weights; the sum must be positive.
    #[serde(default)]
    pub weights: Vec<BoneWeight>,
    /// Locked vertices reject weight edits and normalization.
    #[serde(default)]
    pub locked: bool,
}

/// Small weight table attached to a skeleton or garment piece.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WeightTable {
    /// Vertices with rest positions and weights.
    #[serde(default)]
    pub vertices: Vec<WeightedVertex>,
}

/// Skeleton definition owned by a component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkeletonDef {
    /// Bones in stable declaration order.
    pub bones: Vec<BoneDef>,
    /// Rigid attach points.
    #[serde(default)]
    pub attach_points: Vec<AttachPointDef>,
    /// Discrete pose keys sampled in component-local frames.
    #[serde(default)]
    pub pose_keys: Vec<SkeletonPoseKey>,
    /// Optional default weight table.
    #[serde(default)]
    pub weights: Option<WeightTable>,
}

/// Evaluated world transform of one bone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluatedBone {
    /// Bone id.
    pub id: String,
    /// Parent id.
    pub parent: Option<String>,
    /// Effective local transform.
    pub local: Transform,
    /// Bone-space matrix `[a, b, c, d, tx, ty]`.
    pub world: [f32; 6],
    /// Bone-art matrix `[a, b, c, d, tx, ty]`, pivot already removed.
    pub art: [f32; 6],
    /// Pivot in bone-art coordinates.
    pub pivot: [f32; 2],
}

impl EvaluatedBone {
    /// Bone-space world affine.
    pub fn world_affine(&self) -> Affine2 {
        matrix_affine(self.world)
    }

    /// Bone-art world affine where local art coordinates map through the pivot.
    pub fn art_affine(&self) -> Affine2 {
        matrix_affine(self.art)
    }

    /// Maps one art-space point to component coordinates.
    pub fn art_point(&self, point: [f32; 2]) -> [f32; 2] {
        self.art_affine().apply(point)
    }

    /// Maps one bone-space joint point to component coordinates.
    pub fn joint_point(&self, point: [f32; 2]) -> [f32; 2] {
        self.world_affine().apply(point)
    }
}

/// Fully evaluated skeleton at one pose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluatedSkeleton {
    /// Evaluated bones in declaration order.
    pub bones: Vec<EvaluatedBone>,
    /// Pose name of the active pose key, when named.
    #[serde(default)]
    pub pose: Option<String>,
    /// Component-local frame of the active pose key.
    #[serde(default)]
    pub pose_frame: Option<u32>,
}

impl EvaluatedSkeleton {
    /// Finds one evaluated bone by id.
    pub fn bone(&self, id: &str) -> Option<&EvaluatedBone> {
        self.bones.iter().find(|bone| bone.id == id)
    }

    /// Bone-art affine of one bone.
    pub fn bone_art(&self, id: &str) -> Option<Affine2> {
        self.bone(id).map(EvaluatedBone::art_affine)
    }

    /// Bone-space affine of one bone.
    pub fn bone_world(&self, id: &str) -> Option<Affine2> {
        self.bone(id).map(EvaluatedBone::world_affine)
    }
}

/// Result of skinning one weighted vertex.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeformedVertex {
    /// Stable vertex id.
    pub id: String,
    /// Deformed position in figure coordinates.
    pub position: [f32; 2],
    /// Normalized weight sum used for the blend.
    pub weight_sum: f32,
}

/// Two-bone IK request in component coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwoBoneIkInput {
    /// Upper bone id.
    pub upper: String,
    /// Lower bone id; its parent must be `upper`.
    pub lower: String,
    /// End effector offset in lower bone space.
    #[serde(default)]
    pub end: [f32; 2],
    /// Target position in component coordinates.
    pub target: [f32; 2],
    /// Bend side: `1` or `-1`.
    #[serde(default = "default_bend")]
    pub bend: f32,
    /// Optional local rotation limits `[min, max]` in degrees.
    #[serde(default)]
    pub upper_limits: Option<[f32; 2]>,
    /// Optional local rotation limits `[min, max]` in degrees.
    #[serde(default)]
    pub lower_limits: Option<[f32; 2]>,
}

fn default_bend() -> f32 {
    -1.0
}

/// Two-bone IK solution with residual and limit reporting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwoBoneIkSolution {
    /// Pose containing the solved upper and lower local rotations.
    pub pose: SkeletonPose,
    /// Solved or clamped upper local rotation in degrees.
    pub upper_rotation: f32,
    /// Solved or clamped lower local rotation in degrees.
    pub lower_rotation: f32,
    /// Elbow position in component coordinates.
    pub elbow: [f32; 2],
    /// Achieved end effector position in component coordinates.
    pub end: [f32; 2],
    /// Distance between achieved end and requested target.
    pub residual: f32,
    /// Whether the requested target was inside the reachable annulus.
    pub reachable: bool,
    /// Bone ids whose joint limits were applied.
    pub limited: Vec<String>,
    /// Number of solver iterations (analytic solve reports one).
    pub iterations: u32,
}

fn normalized_angle(degrees: f32) -> f32 {
    let mut value = degrees % 360.0;
    if value > 180.0 {
        value -= 360.0;
    }
    if value <= -180.0 {
        value += 360.0;
    }
    value
}

/// Validates weighted vertex invariants without binding them to a skeleton.
pub fn validate_weight_vertices(vertices: &[WeightedVertex], label: &str) -> Result<(), Open2dError> {
    let mut vertex_ids = BTreeSet::new();
    for vertex in vertices {
        if vertex.id.is_empty() {
            return Err(Open2dError::invalid_scene(format!("{label}: weighted vertex id must not be empty")));
        }
        if !vertex_ids.insert(vertex.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "{label}: duplicate weighted vertex id `{}`",
                vertex.id
            )));
        }
        if !vertex.rest[0].is_finite() || !vertex.rest[1].is_finite() {
            return Err(Open2dError::invalid_scene(format!(
                "{label}: vertex `{}` rest position must be finite",
                vertex.id
            )));
        }
        if vertex.weights.is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "{label}: vertex `{}` has no bone weights and a zero weight sum",
                vertex.id
            )));
        }
        let mut seen = BTreeSet::new();
        let mut sum = 0.0_f32;
        for weight in &vertex.weights {
            if weight.bone.is_empty() {
                return Err(Open2dError::invalid_scene(format!(
                    "{label}: vertex `{}` has an empty bone reference",
                    vertex.id
                )));
            }
            if !seen.insert(weight.bone.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "{label}: vertex `{}` references bone `{}` more than once",
                    vertex.id, weight.bone
                )));
            }
            if weight.weight.is_nan() {
                return Err(Open2dError::invalid_scene(format!(
                    "{label}: vertex `{}` has a NaN weight on bone `{}`",
                    vertex.id, weight.bone
                )));
            }
            if !weight.weight.is_finite() {
                return Err(Open2dError::invalid_scene(format!(
                    "{label}: vertex `{}` has a non-finite weight on bone `{}`",
                    vertex.id, weight.bone
                )));
            }
            if weight.weight < 0.0 {
                return Err(Open2dError::invalid_scene(format!(
                    "{label}: vertex `{}` has negative weight {} on bone `{}`",
                    vertex.id, weight.weight, weight.bone
                )));
            }
            sum += weight.weight;
        }
        if !sum.is_finite() || sum <= EPSILON {
            return Err(Open2dError::invalid_scene(format!(
                "{label}: vertex `{}` has a zero weight sum",
                vertex.id
            )));
        }
    }
    Ok(())
}

fn validate_weights(skeleton: &SkeletonDef, table: &WeightTable) -> Result<(), Open2dError> {
    let bone_ids: BTreeSet<&str> = skeleton.bones.iter().map(|bone| bone.id.as_str()).collect();
    let label = format!("skeleton `{}`", skeleton_label(skeleton));
    validate_weight_vertices(&table.vertices, &label)?;
    for vertex in &table.vertices {
        for weight in &vertex.weights {
            if !bone_ids.contains(weight.bone.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "vertex `{}` references unknown bone `{}`",
                    vertex.id, weight.bone
                )));
            }
        }
    }
    Ok(())
}

fn skeleton_label(skeleton: &SkeletonDef) -> String {
    skeleton.bones.first().map(|bone| bone.id.clone()).unwrap_or_else(|| "skeleton".to_owned())
}

fn validate_bone_graph(skeleton: &SkeletonDef) -> Result<Vec<String>, Open2dError> {
    if skeleton.bones.is_empty() {
        return Err(Open2dError::invalid_scene("skeleton needs at least one bone"));
    }
    let mut index = BTreeMap::new();
    for (position, bone) in skeleton.bones.iter().enumerate() {
        if bone.id.is_empty() {
            return Err(Open2dError::invalid_scene("bone id must not be empty"));
        }
        if index.insert(bone.id.as_str(), position).is_some() {
            return Err(Open2dError::invalid_scene(format!("duplicate bone id `{}`", bone.id)));
        }
        validate_transform(&bone.rest, &format!("bone `{}` rest", bone.id))?;
        if let Some(matrix) = bone.rest_affine {
            validate_affine(matrix, &format!("bone `{}` rest", bone.id))?;
        }
        finite(bone.pivot[0], &format!("bone `{}` pivot x", bone.id))?;
        finite(bone.pivot[1], &format!("bone `{}` pivot y", bone.id))?;
    }
    for bone in &skeleton.bones {
        if let Some(parent) = &bone.parent {
            if parent == &bone.id {
                return Err(Open2dError::invalid_scene(format!(
                    "skeleton bone `{}` cannot be its own parent",
                    bone.id
                )));
            }
            if !index.contains_key(parent.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "skeleton bone `{}` references missing parent `{parent}`",
                    bone.id
                )));
            }
        }
    }
    let mut order = Vec::with_capacity(skeleton.bones.len());
    let mut state: BTreeMap<&str, u8> = BTreeMap::new();
    fn visit<'a>(
        id: &'a str,
        index: &BTreeMap<&'a str, usize>,
        bones: &'a [BoneDef],
        state: &mut BTreeMap<&'a str, u8>,
        trail: &mut Vec<&'a str>,
        order: &mut Vec<String>,
    ) -> Result<(), Open2dError> {
        match state.get(id).copied().unwrap_or(0) {
            2 => return Ok(()),
            1 => {
                trail.push(id);
                return Err(Open2dError::invalid_scene(format!(
                    "skeleton bone cycle: {}",
                    trail.join(" -> ")
                )));
            }
            _ => {}
        }
        state.insert(id, 1);
        trail.push(id);
        if let Some(parent) = &bones[index[id]].parent {
            visit(parent.as_str(), index, bones, state, trail, order)?;
        }
        trail.pop();
        state.insert(id, 2);
        order.push(id.to_owned());
        Ok(())
    }
    for bone in &skeleton.bones {
        let mut trail = Vec::new();
        visit(bone.id.as_str(), &index, &skeleton.bones, &mut state, &mut trail, &mut order)?;
    }
    Ok(order)
}

/// Validates skeleton structure, weights, attach points and pose keys.
pub fn validate_skeleton(skeleton: &SkeletonDef, duration_frames: u32) -> Result<(), Open2dError> {
    let _ = validate_bone_graph(skeleton)?;
    let bone_ids: BTreeSet<&str> = skeleton.bones.iter().map(|bone| bone.id.as_str()).collect();
    let mut point_ids = BTreeSet::new();
    for point in &skeleton.attach_points {
        if point.id.is_empty() {
            return Err(Open2dError::invalid_scene("attach point id must not be empty"));
        }
        if !point_ids.insert(point.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!("duplicate attach point id `{}`", point.id)));
        }
        if !bone_ids.contains(point.bone.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "attach point `{}` references unknown bone `{}`",
                point.id, point.bone
            )));
        }
        finite(point.local[0], &format!("attach point `{}` local x", point.id))?;
        finite(point.local[1], &format!("attach point `{}` local y", point.id))?;
    }
    if let Some(weights) = &skeleton.weights {
        validate_weights(skeleton, weights)?;
    }
    let mut frames = BTreeSet::new();
    for key in &skeleton.pose_keys {
        if key.frame >= duration_frames {
            return Err(Open2dError::invalid_scene(format!(
                "skeleton pose key frame {} is outside duration {duration_frames}",
                key.frame
            )));
        }
        if !frames.insert(key.frame) {
            return Err(Open2dError::invalid_scene(format!(
                "skeleton has duplicate pose key at frame {}",
                key.frame
            )));
        }
        for (bone_id, transform) in &key.locals {
            if !bone_ids.contains(bone_id.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "skeleton pose key at frame {} references unknown bone `{bone_id}`",
                    key.frame
                )));
            }
            validate_transform(transform, &format!("pose bone `{bone_id}`"))?;
        }
        for (bone_id, matrix) in &key.local_affines {
            if !bone_ids.contains(bone_id.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "skeleton pose key at frame {} references unknown bone `{bone_id}`",
                    key.frame
                )));
            }
            validate_affine(*matrix, &format!("pose bone `{bone_id}`"))?;
        }
    }
    Ok(())
}

fn validate_pose(skeleton: &SkeletonDef, pose: &SkeletonPose) -> Result<(), Open2dError> {
    let bone_ids: BTreeSet<&str> = skeleton.bones.iter().map(|bone| bone.id.as_str()).collect();
    for (bone_id, transform) in &pose.locals {
        if !bone_ids.contains(bone_id.as_str()) {
            return Err(Open2dError::invalid_scene(format!("pose references unknown bone `{bone_id}`")));
        }
        validate_transform(transform, &format!("pose bone `{bone_id}`"))?;
    }
    for (bone_id, matrix) in &pose.local_affines {
        if !bone_ids.contains(bone_id.as_str()) {
            return Err(Open2dError::invalid_scene(format!("pose references unknown bone `{bone_id}`")));
        }
        validate_affine(*matrix, &format!("pose bone `{bone_id}`"))?;
    }
    Ok(())
}

fn validate_structure(skeleton: &SkeletonDef) -> Result<Vec<String>, Open2dError> {
    let order = validate_bone_graph(skeleton)?;
    let bone_ids: BTreeSet<&str> = skeleton.bones.iter().map(|bone| bone.id.as_str()).collect();
    for point in &skeleton.attach_points {
        if point.id.is_empty() || !bone_ids.contains(point.bone.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "attach point `{}` references unknown bone `{}`",
                point.id, point.bone
            )));
        }
        finite(point.local[0], &format!("attach point `{}` local x", point.id))?;
        finite(point.local[1], &format!("attach point `{}` local y", point.id))?;
    }
    if let Some(weights) = &skeleton.weights {
        validate_weights(skeleton, weights)?;
    }
    Ok(order)
}

/// Evaluates FK for a skeleton at an optional pose. Rest transforms are used
/// for bones absent from the pose.
pub fn evaluate_skeleton(
    skeleton: &SkeletonDef,
    pose: Option<&SkeletonPose>,
) -> Result<EvaluatedSkeleton, Open2dError> {
    let order = validate_structure(skeleton)?;
    if let Some(pose) = pose {
        validate_pose(skeleton, pose)?;
    }
    let defs: BTreeMap<&str, &BoneDef> = skeleton.bones.iter().map(|bone| (bone.id.as_str(), bone)).collect();
    let mut worlds: BTreeMap<&str, Affine2> = BTreeMap::new();
    for id in &order {
        let def = defs[id.as_str()];
        let local_affine = match pose {
            Some(pose) => {
                if let Some(matrix) = pose.local_affines.get(&def.id) {
                    matrix_affine(*matrix)
                }
                else if let Some(transform) = pose.locals.get(&def.id) {
                    transform.to_affine()
                }
                else if let Some(matrix) = def.rest_affine {
                    matrix_affine(matrix)
                }
                else {
                    def.rest.to_affine()
                }
            }
            None => def.rest_affine.map(matrix_affine).unwrap_or_else(|| def.rest.to_affine()),
        };
        let parent_world = match &def.parent {
            Some(parent) => *worlds
                .get(parent.as_str())
                .ok_or_else(|| Open2dError::internal(format!("bone `{id}` evaluated before parent `{parent}`")))?,
            None => Affine2::IDENTITY,
        };
        let world = parent_world.then(&local_affine);
        worlds.insert(id.as_str(), world);
    }
    let mut bones = Vec::with_capacity(skeleton.bones.len());
    for def in &skeleton.bones {
        let world = *worlds
            .get(def.id.as_str())
            .ok_or_else(|| Open2dError::internal(format!("bone `{}` missing from evaluation", def.id)))?;
        let local = pose.and_then(|pose| pose.locals.get(&def.id)).copied().unwrap_or(def.rest);
        let art = world.then(&Affine2::translate(-def.pivot[0], -def.pivot[1]));
        bones.push(EvaluatedBone {
            id: def.id.clone(),
            parent: def.parent.clone(),
            local,
            world: affine_matrix(&world),
            art: affine_matrix(&art),
            pivot: def.pivot,
        });
    }
    Ok(EvaluatedSkeleton { bones, pose: None, pose_frame: None })
}

/// Selects the active pose key for a component-local frame and evaluates it.
///
/// The key with the greatest frame less than or equal to `frame` holds until
/// the next key. Before the first key the skeleton stays in its rest pose.
pub fn evaluate_skeleton_at(
    skeleton: &SkeletonDef,
    frame: u32,
) -> Result<(SkeletonPose, EvaluatedSkeleton, Option<SkeletonPoseKey>), Open2dError> {
    let key = skeleton
        .pose_keys
        .iter()
        .filter(|key| key.frame <= frame)
        .max_by_key(|key| key.frame)
        .cloned();
    let pose = SkeletonPose {
        locals: key.as_ref().map(|key| key.locals.clone()).unwrap_or_default(),
        local_affines: key.as_ref().map(|key| key.local_affines.clone()).unwrap_or_default(),
    };
    let mut evaluated = evaluate_skeleton(skeleton, Some(&pose))?;
    evaluated.pose = key.as_ref().and_then(|key| key.name.clone());
    evaluated.pose_frame = key.as_ref().map(|key| key.frame);
    Ok((pose, evaluated, key))
}

fn blend_vertex(vertex: &WeightedVertex, rest: &EvaluatedSkeleton, posed: &EvaluatedSkeleton) -> Result<DeformedVertex, Open2dError> {
    let mut sum = 0.0_f32;
    for weight in &vertex.weights {
        sum += weight.weight;
    }
    if !sum.is_finite() || sum <= EPSILON {
        return Err(Open2dError::invalid_scene(format!("vertex `{}` has a zero weight sum", vertex.id)));
    }
    let mut x = 0.0_f32;
    let mut y = 0.0_f32;
    for weight in &vertex.weights {
        let rest_bone = rest
            .bone(&weight.bone)
            .ok_or_else(|| Open2dError::invalid_scene(format!("unknown bone `{}`", weight.bone)))?;
        let pose_bone = posed
            .bone(&weight.bone)
            .ok_or_else(|| Open2dError::invalid_scene(format!("unknown bone `{}`", weight.bone)))?;
        let rest_inverse = rest_bone
            .art_affine()
            .inverse()
            .ok_or_else(|| Open2dError::invalid_scene(format!("bone `{}` rest matrix is not invertible", weight.bone)))?;
        let posed_point = pose_bone.art_affine().apply(rest_inverse.apply(vertex.rest));
        let factor = weight.weight / sum;
        x += posed_point[0] * factor;
        y += posed_point[1] * factor;
    }
    Ok(DeformedVertex { id: vertex.id.clone(), position: [x, y], weight_sum: sum })
}

/// Linear blend skinning for one weight table against a skeleton pose.
pub fn skin_vertices(
    skeleton: &SkeletonDef,
    table: &WeightTable,
    pose: Option<&SkeletonPose>,
) -> Result<Vec<DeformedVertex>, Open2dError> {
    validate_structure(skeleton)?;
    validate_weights(skeleton, table)?;
    let rest = evaluate_skeleton(skeleton, None)?;
    let posed = evaluate_skeleton(skeleton, pose)?;
    table.vertices.iter().map(|vertex| blend_vertex(vertex, &rest, &posed)).collect()
}

/// Skins one weighted vertex against already evaluated rest and posed skeletons.
pub(crate) fn skin_vertex_evaluated(
    vertex: &WeightedVertex,
    rest: &EvaluatedSkeleton,
    posed: &EvaluatedSkeleton,
) -> Result<DeformedVertex, Open2dError> {
    blend_vertex(vertex, rest, posed)
}

/// Maps a left/right suffixed identifier to its mirrored counterpart.
pub fn mirror_id(id: &str) -> String {
    if let Some(stem) = id.strip_suffix(".L") {
        format!("{stem}.R")
    }
    else if let Some(stem) = id.strip_suffix(".R") {
        format!("{stem}.L")
    }
    else if let Some(stem) = id.strip_suffix(".left") {
        format!("{stem}.right")
    }
    else if let Some(stem) = id.strip_suffix(".right") {
        format!("{stem}.left")
    }
    else {
        id.to_owned()
    }
}

/// Mirrors a local transform across the vertical axis.
pub fn mirror_transform(transform: Transform) -> Transform {
    Transform {
        x: -transform.x,
        y: transform.y,
        rotation: -transform.rotation,
        scale: transform.scale,
    }
}

/// Mirrors a local affine `[a, b, c, d, tx, ty]` across the vertical axis.
pub fn mirror_affine(matrix: [f32; 6]) -> [f32; 6] {
    [matrix[0], -matrix[1], -matrix[2], matrix[3], -matrix[4], matrix[5]]
}

/// Mirrors a pose across the vertical axis, swapping left/right bone ids.
pub fn mirror_pose(pose: &SkeletonPose) -> SkeletonPose {
    SkeletonPose {
        locals: pose
            .locals
            .iter()
            .map(|(bone, transform)| (mirror_id(bone), mirror_transform(*transform)))
            .collect(),
        local_affines: pose
            .local_affines
            .iter()
            .map(|(bone, matrix)| (mirror_id(bone), mirror_affine(*matrix)))
            .collect(),
    }
}

/// Mirrors a weight table across the vertical axis.
pub fn mirror_weights(table: &WeightTable) -> WeightTable {
    WeightTable {
        vertices: table
            .vertices
            .iter()
            .map(|vertex| WeightedVertex {
                id: mirror_id(&vertex.id),
                rest: [-vertex.rest[0], vertex.rest[1]],
                weights: vertex
                    .weights
                    .iter()
                    .map(|weight| BoneWeight { bone: mirror_id(&weight.bone), weight: weight.weight })
                    .collect(),
                locked: vertex.locked,
            })
            .collect(),
    }
}

/// Mirrors a skeleton across the vertical axis, swapping left/right ids.
pub fn mirror_skeleton(skeleton: &SkeletonDef) -> Result<SkeletonDef, Open2dError> {
    validate_structure(skeleton)?;
    let mirrored = SkeletonDef {
        bones: skeleton
            .bones
            .iter()
            .map(|bone| BoneDef {
                id: mirror_id(&bone.id),
                parent: bone.parent.as_deref().map(mirror_id),
                rest: mirror_transform(bone.rest),
                pivot: [-bone.pivot[0], bone.pivot[1]],
                rest_affine: bone.rest_affine.map(mirror_affine),
            })
            .collect(),
        attach_points: skeleton
            .attach_points
            .iter()
            .map(|point| AttachPointDef {
                id: mirror_id(&point.id),
                bone: mirror_id(&point.bone),
                local: [-point.local[0], point.local[1]],
            })
            .collect(),
        pose_keys: skeleton
            .pose_keys
            .iter()
            .map(|key| SkeletonPoseKey {
                frame: key.frame,
                name: key.name.clone(),
                locals: mirror_pose(&SkeletonPose { locals: key.locals.clone(), local_affines: BTreeMap::new() }).locals,
                local_affines: key
                    .local_affines
                    .iter()
                    .map(|(bone, matrix)| (mirror_id(bone), mirror_affine(*matrix)))
                    .collect(),
            })
            .collect(),
        weights: skeleton.weights.as_ref().map(mirror_weights),
    };
    validate_structure(&mirrored)?;
    Ok(mirrored)
}

/// Assigns or replaces one weight on a vertex. Locked vertices are rejected.
pub fn assign_weight(
    table: &mut WeightTable,
    vertex_id: &str,
    bone: &str,
    weight: f32,
) -> Result<(), Open2dError> {
    if weight.is_nan() || !weight.is_finite() {
        return Err(Open2dError::invalid_input(format!("weight for vertex `{vertex_id}` must be finite")));
    }
    if weight < 0.0 {
        return Err(Open2dError::invalid_input(format!(
            "weight for vertex `{vertex_id}` must not be negative"
        )));
    }
    let vertex = table
        .vertices
        .iter_mut()
        .find(|vertex| vertex.id == vertex_id)
        .ok_or_else(|| Open2dError::not_found(format!("weighted vertex `{vertex_id}` does not exist")))?;
    if vertex.locked {
        return Err(Open2dError::weight_locked(format!(
            "weighted vertex `{vertex_id}` is locked and rejects weight edits"
        )));
    }
    if let Some(existing) = vertex.weights.iter_mut().find(|entry| entry.bone == bone) {
        existing.weight = weight;
    }
    else {
        vertex.weights.push(BoneWeight { bone: bone.to_owned(), weight });
    }
    let sum: f32 = vertex.weights.iter().map(|entry| entry.weight).sum();
    if sum <= EPSILON {
        return Err(Open2dError::invalid_input(format!(
            "weight for vertex `{vertex_id}` would leave a zero weight sum"
        )));
    }
    Ok(())
}

/// Normalizes every unlocked vertex to a unit weight sum.
pub fn normalize_weights(table: &mut WeightTable) -> Result<(), Open2dError> {
    for vertex in &mut table.vertices {
        if vertex.locked {
            continue;
        }
        let sum: f32 = vertex.weights.iter().map(|entry| entry.weight).sum();
        if !sum.is_finite() || sum <= EPSILON {
            return Err(Open2dError::invalid_scene(format!(
                "vertex `{}` has a zero weight sum",
                vertex.id
            )));
        }
        for entry in &mut vertex.weights {
            entry.weight /= sum;
        }
    }
    Ok(())
}

fn parse_limits(limits: Option<[f32; 2]>, label: &str) -> Result<Option<[f32; 2]>, Open2dError> {
    let Some(limits) = limits else {
        return Ok(None);
    };
    if !limits[0].is_finite() || !limits[1].is_finite() {
        return Err(Open2dError::invalid_input(format!("{label} limits must be finite")));
    }
    if limits[0] > limits[1] {
        return Err(Open2dError::invalid_input(format!(
            "{label} limits min {} exceeds max {}",
            limits[0], limits[1]
        )));
    }
    Ok(Some(limits))
}

/// Solves a two-bone chain analytically toward a target in component space.
///
/// The upper bone keeps its local translation and unit scale; both local
/// rotations are solved and then clamped to optional limits. The solution
/// always reports residual error and which joints were limited.
pub fn solve_two_bone_ik(
    skeleton: &SkeletonDef,
    pose: &SkeletonPose,
    input: &TwoBoneIkInput,
) -> Result<TwoBoneIkSolution, Open2dError> {
    validate_structure(skeleton)?;
    validate_pose(skeleton, pose)?;
    if !input.target[0].is_finite() || !input.target[1].is_finite() {
        return Err(Open2dError::invalid_input("IK target must be finite"));
    }
    if !input.end[0].is_finite() || !input.end[1].is_finite() {
        return Err(Open2dError::invalid_input("IK end offset must be finite"));
    }
    if !input.bend.is_finite() || (input.bend - 1.0).abs() > EPSILON && (input.bend + 1.0).abs() > EPSILON {
        return Err(Open2dError::invalid_input("IK bend must be 1 or -1"));
    }
    let upper_def = skeleton
        .bones
        .iter()
        .find(|bone| bone.id == input.upper)
        .ok_or_else(|| Open2dError::not_found(format!("upper bone `{}` does not exist", input.upper)))?;
    let lower_def = skeleton
        .bones
        .iter()
        .find(|bone| bone.id == input.lower)
        .ok_or_else(|| Open2dError::not_found(format!("lower bone `{}` does not exist", input.lower)))?;
    if lower_def.parent.as_deref() != Some(upper_def.id.as_str()) {
        return Err(Open2dError::invalid_input(format!(
            "lower bone `{}` is not a child of upper bone `{}`",
            input.lower, input.upper
        )));
    }
    let upper_limits = parse_limits(input.upper_limits, "upper bone")?;
    let lower_limits = parse_limits(input.lower_limits, "lower bone")?;
    let upper_base = pose.locals.get(&upper_def.id).copied().unwrap_or(upper_def.rest);
    let lower_base = pose.locals.get(&lower_def.id).copied().unwrap_or(lower_def.rest);
    if (upper_base.scale.abs() - 1.0).abs() > 1e-4 || (lower_base.scale.abs() - 1.0).abs() > 1e-4 {
        return Err(Open2dError::invalid_input("IK requires unit scale on upper and lower bones"));
    }
    let l1 = (lower_base.x * lower_base.x + lower_base.y * lower_base.y).sqrt();
    let l2 = (input.end[0] * input.end[0] + input.end[1] * input.end[1]).sqrt();
    if l1 <= EPSILON || l2 <= EPSILON {
        return Err(Open2dError::invalid_input("IK bone lengths must be positive"));
    }
    let evaluated = evaluate_skeleton(skeleton, Some(pose))?;
    let parent_world = match &upper_def.parent {
        Some(parent) => evaluated
            .bone_world(parent)
            .ok_or_else(|| Open2dError::invalid_scene(format!("parent bone `{parent}` missing")))?,
        None => Affine2::IDENTITY,
    };
    let parent_inverse = parent_world
        .inverse()
        .ok_or_else(|| Open2dError::invalid_input("IK parent transform is not invertible"))?;
    let target_parent = parent_inverse.apply(input.target);
    let shoulder = [upper_base.x, upper_base.y];
    let vx = target_parent[0] - shoulder[0];
    let vy = target_parent[1] - shoulder[1];
    let requested_distance = (vx * vx + vy * vy).sqrt();
    let direction = if requested_distance > EPSILON { vy.atan2(vx) } else { 0.0 };
    let min_reach = (l1 - l2).abs();
    let max_reach = l1 + l2;
    let reachable = requested_distance >= min_reach - EPSILON && requested_distance <= max_reach + EPSILON;
    let distance = requested_distance.clamp(min_reach, max_reach);
    let goal = [shoulder[0] + distance * direction.cos(), shoulder[1] + distance * direction.sin()];
    let cos_shoulder = ((l1 * l1 + distance * distance - l2 * l2) / (2.0 * l1 * distance)).clamp(-1.0, 1.0);
    let gamma = cos_shoulder.acos();
    let elbow_direction = direction + input.bend.signum() * gamma;
    let alpha = lower_base.y.atan2(lower_base.x);
    let mut upper_rotation = normalized_angle((elbow_direction - alpha).to_degrees());
    let elbow = [shoulder[0] + l1 * elbow_direction.cos(), shoulder[1] + l1 * elbow_direction.sin()];
    let beta0 = input.end[1].atan2(input.end[0]);
    let to_goal = (goal[1] - elbow[1]).atan2(goal[0] - elbow[0]);
    let mut lower_rotation = normalized_angle((to_goal - beta0).to_degrees() - upper_rotation);
    let mut limited = Vec::new();
    if let Some([min, max]) = upper_limits {
        let clamped = upper_rotation.clamp(min, max);
        if (clamped - upper_rotation).abs() > 1e-5 {
            limited.push(upper_def.id.clone());
        }
        upper_rotation = clamped;
    }
    if let Some([min, max]) = lower_limits {
        let clamped = lower_rotation.clamp(min, max);
        if (clamped - lower_rotation).abs() > 1e-5 {
            limited.push(lower_def.id.clone());
        }
        lower_rotation = clamped;
    }
    let upper_world = Affine2::translate(shoulder[0], shoulder[1])
        .then(&Affine2::rotate(upper_rotation))
        .then(&Affine2::scale(upper_base.scale, upper_base.scale));
    let lower_world = upper_world
        .then(&Affine2::translate(lower_base.x, lower_base.y))
        .then(&Affine2::rotate(lower_rotation));
    let end_parent = lower_world.apply(input.end);
    let end_world = parent_world.apply(end_parent);
    let elbow_world = parent_world.apply(elbow);
    let dx = end_world[0] - input.target[0];
    let dy = end_world[1] - input.target[1];
    let residual = (dx * dx + dy * dy).sqrt();
    let mut solved = pose.clone();
    solved.locals.insert(
        upper_def.id.clone(),
        Transform { x: upper_base.x, y: upper_base.y, rotation: upper_rotation, scale: upper_base.scale },
    );
    solved.locals.insert(
        lower_def.id.clone(),
        Transform { x: lower_base.x, y: lower_base.y, rotation: lower_rotation, scale: lower_base.scale },
    );
    Ok(TwoBoneIkSolution {
        pose: solved,
        upper_rotation,
        lower_rotation,
        elbow: elbow_world,
        end: end_world,
        residual,
        reachable,
        limited,
        iterations: 1,
    })
}

/// Scans a draw or binding key against a skeleton pose for one attach point.
pub fn attach_point_world(evaluated: &EvaluatedSkeleton, point: &AttachPointDef) -> Result<[f32; 2], Open2dError> {
    let bone = evaluated
        .bone(&point.bone)
        .ok_or_else(|| Open2dError::invalid_scene(format!("attach point `{}` references unknown bone `{}`", point.id, point.bone)))?;
    Ok(bone.art_point(point.local))
}
