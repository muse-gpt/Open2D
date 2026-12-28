//! Frame table evaluation, nested time mapping, skeletons, garment bindings,
//! draw-order resolution and hit testing.

use std::collections::BTreeMap;

use geometry::Affine2;
use serde::{Deserialize, Serialize};

use crate::Open2dError;
use crate::deform::{MeshEvaluation, resolve_layer_mesh};
use crate::draworder::{DrawNode, resolve_draw_order};
use crate::fixes::effective_fix_target;
use crate::model::{
    ComponentDef, Element, HitAction, InstanceAttachment, InstanceOverride, Layer, LayerBinding, Mask, Rect2,
    SecondaryCheckpoint, Stage, Transform, WardrobeSlot, WardrobeState, validate_stage,
};
use crate::parametric::resolve_parametric;
use crate::secondary::{ResolvedSecondary, apply_secondary};
use crate::skeleton::{
    AttachPointDef, EvaluatedSkeleton, WeightedVertex, evaluate_skeleton, evaluate_skeleton_at, skin_vertex_evaluated,
};
use crate::wardrobe::{
    LocalBoneWorld, PieceBinding, evaluate_local_bones, item_affine, resolve_outfit_at, slot_transform,
};

/// Caller-supplied inputs layered over the authored project during evaluation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EvalOverrides {
    /// Parameter values applied to the root component.
    #[serde(default)]
    pub parameters: BTreeMap<String, f32>,
    /// Parameter values per instance path, e.g. `stage/inst-a`.
    #[serde(default)]
    pub instance_parameters: BTreeMap<String, BTreeMap<String, f32>>,
    /// Runtime outfit assignments per instance path, layered over authored assignments.
    #[serde(default)]
    pub outfits: BTreeMap<String, BTreeMap<WardrobeSlot, Option<String>>>,
    /// Optional trusted secondary-motion checkpoints keyed by instance path.
    #[serde(default)]
    pub secondary_checkpoints: BTreeMap<String, SecondaryCheckpoint>,
    /// Active named skin per instance path; untagged layers always draw.
    #[serde(default)]
    pub skins: BTreeMap<String, String>,
}

/// One deform node resolved for a parametric layer, in layer-local coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedNode {
    /// Node id declared on the layer.
    pub id: String,
    /// Pivot in layer-local coordinates.
    pub pivot: [f32; 2],
    /// Resolved rotation in degrees.
    pub rotation: f32,
    /// Resolved translation offset in layer-local coordinates.
    pub offset: [f32; 2],
    /// Node matrix `T(pivot + offset) * R(rotation) * T(-pivot)` in layer-local coordinates.
    pub local_matrix: [f32; 6],
    /// Node matrix mapped into stage coordinates.
    pub matrix: [f32; 6],
}

/// Resolved bitmap UV mesh in stage coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedUvMesh {
    /// Deformed vertices in stage pixels.
    pub vertices: Vec<[f32; 2]>,
    /// Normalized source coordinates matching `vertices`.
    pub uvs: Vec<[f32; 2]>,
    /// Triangles of vertex indices.
    pub triangles: Vec<[u32; 3]>,
}

/// One resolved drawable layer in stage coordinates, ordered back to front.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawLayer {
    /// Stable path through instances, e.g. `stage/inst-a/pose`.
    pub path: String,
    /// Draw key used by draw-order constraints: layer id, garment piece slot or rigid slot key.
    pub key: String,
    /// Component that owns the layer or wardrobe slot.
    pub component: String,
    /// Layer id or wardrobe slot descriptor.
    pub layer: String,
    /// Display name.
    pub layer_name: String,
    /// Element id that supplies the drawing.
    pub element: String,
    /// `vector` or `bitmap`.
    pub kind: String,
    /// Component-local frame sampled for this drawable.
    pub source_frame: u32,
    /// Affine matrix `[a, b, c, d, tx, ty]` mapping element-local points to stage pixels.
    pub matrix: [f32; 6],
    /// Translation x derived from the matrix.
    pub x: f32,
    /// Translation y derived from the matrix.
    pub y: f32,
    /// Rotation in degrees derived from the matrix.
    pub rotation: f32,
    /// Uniform scale derived from the matrix.
    pub scale: f32,
    /// Layer opacity in `0..=1`.
    pub opacity: f32,
    /// Layer blend mode (`normal`, `add`, `multiply`, `screen`).
    #[serde(default = "default_blend")]
    pub blend: String,
    /// Multiplicative RGB tint (`1.0` leaves colors unchanged).
    #[serde(default = "default_tint")]
    pub tint: [f32; 3],
    /// Two-color dark endpoint RGB (`0.0` leaves the light multiply unchanged).
    #[serde(default = "default_dark")]
    pub dark: [f32; 3],
    /// Effective layer or piece mask, if any.
    pub mask: Option<Mask>,
    /// Coordinate space of `mask`: `layer` or `stage`.
    #[serde(default = "default_mask_space")]
    pub mask_space: String,
    /// Wardrobe slot when the drawable comes from an outfit item.
    pub slot: Option<WardrobeSlot>,
    /// Wardrobe item id when the drawable comes from an outfit item.
    pub item: Option<String>,
    /// Instance path that owns this drawable, if nested.
    pub instance_path: Option<String>,
    /// Effective vector fill; `None` for bitmap drawables.
    pub fill: Option<[u8; 4]>,
    /// Resolved parametric rotation nodes, if any.
    #[serde(default)]
    pub nodes: Vec<ResolvedNode>,
    /// Deformed mesh or grid points in stage coordinates, if any.
    #[serde(default)]
    pub mesh: Option<Vec<[f32; 2]>>,
    /// Deformed UV mesh sampled by bitmap deformer layers, if any.
    #[serde(default)]
    pub uv_mesh: Option<ResolvedUvMesh>,
}

/// Evaluated skeleton pose exposed in the frame table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPose {
    /// Instance path of the component, e.g. `stage/inst-a`.
    pub instance: String,
    /// Component that owns the skeleton.
    pub component: String,
    /// Component-local frame sampled.
    pub frame: u32,
    /// Pose key name when named.
    #[serde(default)]
    pub pose: Option<String>,
    /// Component-local start frame of the active pose key.
    #[serde(default)]
    pub pose_frame: Option<u32>,
    /// Evaluated bones in declaration order.
    pub bones: Vec<crate::skeleton::EvaluatedBone>,
}

/// Resolved attach point in stage coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedAttachPoint {
    /// Attach point id.
    pub id: String,
    /// Instance path that owns the point.
    pub instance: String,
    /// Garment item id when declared by an equipped garment.
    #[serde(default)]
    pub item: Option<String>,
    /// Bone that owns the point.
    pub bone: String,
    /// Point origin in stage coordinates.
    pub position: [f32; 2],
    /// Point frame affine `[a, b, c, d, tx, ty]` in stage coordinates.
    pub matrix: [f32; 6],
}

/// Resolved extra local bone owned by an equipped garment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedLocalBone {
    /// Instance path that owns the garment.
    pub instance: String,
    /// Garment item id.
    pub item: String,
    /// Local bone id.
    pub id: String,
    /// Parent bone id, local or main.
    pub parent: String,
    /// World affine in stage coordinates.
    pub world: [f32; 6],
    /// Bone-art affine in stage coordinates.
    pub art: [f32; 6],
}

/// Explicit diagnostic emitted while evaluating one frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameDiagnostic {
    /// Stable diagnostic kind, e.g. `parameter_clamped`.
    pub kind: String,
    /// Instance path where the diagnostic happened.
    pub instance: String,
    /// Parameter id when the diagnostic concerns one parameter.
    #[serde(default)]
    pub parameter: Option<String>,
    /// Requested value before clamping.
    #[serde(default)]
    pub requested: Option<f32>,
    /// Effective value after clamping.
    #[serde(default)]
    pub clamped: Option<f32>,
    /// Human-readable detail.
    pub message: String,
}

/// Timeline event reached at the sampled frame, including nested instances.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameEvent {
    /// Stable event id declared on the owning component.
    pub id: String,
    /// Event name exposed to hosts.
    pub name: String,
    /// Component that declares the event.
    pub component: String,
    /// Instance path when the event comes from a nested instance.
    #[serde(default)]
    pub instance: Option<String>,
    /// Component-local frame of the event.
    pub frame: u32,
    /// Optional host payload.
    #[serde(default)]
    pub payload: Option<serde_json::Value>,
}

/// Hand-fix stroke state resolved for one frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedFix {
    /// Fix stroke id.
    pub id: String,
    /// Instance path that owns the stroke.
    pub instance: String,
    /// Wardrobe item the stroke was authored on.
    pub item: String,
    /// Effective wardrobe item after applying the disposition strategy.
    #[serde(default)]
    pub target_item: String,
    /// Effective garment piece slot, if any.
    #[serde(default)]
    pub target_piece: Option<String>,
    /// Disposition label (`pending`, `original-only`, `redraw`, `cancel`, `rebind`).
    #[serde(default)]
    pub disposition: String,
    /// Whether the stroke is drawn at this frame.
    pub valid: bool,
    /// Whether this unequipped or redraw stroke still needs author action.
    #[serde(default)]
    pub pending: bool,
    /// Component-local frame sampled.
    pub frame: u32,
    /// Invalidation reason when invalid.
    #[serde(default)]
    pub reason: Option<String>,
    /// Stroke points in piece-local coordinates.
    #[serde(default)]
    pub points: Vec<[f32; 2]>,
    /// Stroke colour.
    #[serde(default)]
    pub color: [u8; 4],
    /// Stroke width in piece-local pixels.
    #[serde(default)]
    pub width: f32,
    /// Stage matrix of the matching target piece when valid.
    #[serde(default)]
    pub matrix: Option<[f32; 6]>,
    /// Stable draw path of the matched target piece.
    #[serde(default)]
    pub draw_path: Option<String>,
}

impl ResolvedFix {
    /// Whether this active stroke draws on the given resolved draw layer.
    #[must_use]
    pub fn affects_draw(&self, item: Option<&str>, key: &str, path: &str) -> bool {
        if !self.valid || item != Some(self.target_item.as_str()) {
            return false;
        }
        if let Some(draw_path) = &self.draw_path {
            return draw_path == path;
        }
        match &self.target_piece {
            None => true,
            Some(piece) => key == piece || key == format!("slot:{piece}"),
        }
    }
}

/// Fully resolved frame table at one root frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameTable {
    /// Root-local frame.
    pub frame: u32,
    /// Root-local frame start time in seconds.
    pub seconds: f64,
    /// Loop cycle index.
    pub cycle: i64,
    /// Stage width.
    pub width: u32,
    /// Stage height.
    pub height: u32,
    /// Drawables ordered back to front.
    pub layers: Vec<DrawLayer>,
    /// Root labels matching this frame.
    pub labels: Vec<String>,
    /// Evaluated skeleton poses exposed by this frame.
    #[serde(default)]
    pub poses: Vec<ResolvedPose>,
    /// Attach points resolved from skeletons and equipped garments.
    #[serde(default)]
    pub attach_points: Vec<ResolvedAttachPoint>,
    /// Extra local bones owned by equipped garments.
    #[serde(default)]
    pub local_bones: Vec<ResolvedLocalBone>,
    /// Evaluation diagnostics, e.g. clamped parameter inputs.
    #[serde(default)]
    pub diagnostics: Vec<FrameDiagnostic>,
    /// Effective parameter values keyed by instance path.
    #[serde(default)]
    pub parameters: BTreeMap<String, BTreeMap<String, f32>>,
    /// Hand-fix strokes active at this frame.
    #[serde(default)]
    pub fixes: Vec<ResolvedFix>,
    /// Timeline events reached at this frame, including nested instances.
    #[serde(default)]
    pub events: Vec<FrameEvent>,
    /// Active parametric view id keyed by instance path.
    #[serde(default)]
    pub views: BTreeMap<String, String>,
    /// Simulated secondary-motion track state at this frame.
    #[serde(default)]
    pub secondary: Vec<ResolvedSecondary>,
}

/// Resolved hit region returned by hit tests and clicks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HitResult {
    /// Region id.
    pub id: String,
    /// Region display name.
    pub name: String,
    /// Region rectangle in component-local coordinates.
    pub rect: Rect2,
    /// Component owning the region.
    pub component: String,
    /// Path of the component instance that owns the region.
    pub path: String,
    /// Action configured on the region.
    pub action: HitAction,
    /// Resolved root frame target, when the action is a jump.
    pub target_frame: Option<u32>,
    /// Resolved label name, when the action jumps by label.
    pub label: Option<String>,
}

pub(crate) struct ResolvedDraw {
    pub info: DrawLayer,
    pub element: Element,
}

struct HitEntry {
    info: HitResult,
    affine: Affine2,
}

struct EvalContext<'a, S: Stage + ?Sized> {
    stage: &'a S,
    overrides: &'a EvalOverrides,
    hits: Vec<HitEntry>,
    poses: Vec<ResolvedPose>,
    attach_points: Vec<ResolvedAttachPoint>,
    local_bones: Vec<ResolvedLocalBone>,
    diagnostics: Vec<FrameDiagnostic>,
    parameters: BTreeMap<String, BTreeMap<String, f32>>,
    fixes: Vec<ResolvedFix>,
    events: Vec<FrameEvent>,
    views: BTreeMap<String, String>,
    secondary: Vec<ResolvedSecondary>,
}

enum NodePayload {
    Draw(ResolvedDraw),
    Group(Vec<ResolvedDraw>),
}

struct LocalNode {
    key: String,
    base_order: i32,
    seq: usize,
    payload: NodePayload,
}

/// Converts an affine matrix to its six stored components.
pub fn matrix_parts(affine: &Affine2) -> [f32; 6] {
    [affine.a, affine.b, affine.c, affine.d, affine.tx, affine.ty]
}

/// Decomposes a conformal affine matrix into translation, rotation and uniform scale.
pub fn decompose(affine: &Affine2) -> (f32, f32, f32, f32) {
    let scale = (affine.a * affine.a + affine.b * affine.b).sqrt();
    let rotation = if scale <= 1e-9 { 0.0 } else { affine.b.atan2(affine.a).to_degrees() };
    (affine.tx, affine.ty, rotation, scale)
}

/// Maps a parent component-local frame into a child component-local frame.
///
/// Time advances at the child frame rate without sliding: the parent frame is
/// scaled by `child_fps / parent_fps`, floored to an integer child frame, and
/// shifted by the instance's local offset. Looping children wrap the result,
/// otherwise the child holds its last frame.
pub fn child_frame(parent_frame: u32, parent_fps: u32, child: &ComponentDef, offset: i32) -> u32 {
    let raw = (parent_frame as i64 * child.fps as i64).div_euclid(parent_fps.max(1) as i64) + offset as i64;
    if child.loops {
        raw.rem_euclid(child.duration_frames.max(1) as i64) as u32
    }
    else {
        raw.clamp(0, child.duration_frames.saturating_sub(1) as i64) as u32
    }
}

fn normalized_root_frame<S: Stage + ?Sized>(stage: &S, frame: u32) -> u32 {
    let duration = stage.stage_duration_frames().max(1);
    if stage.stage_loops() { frame % duration } else { frame.min(duration - 1) }
}

fn sampled_layer_transform(layer: &Layer, local_frame: u32) -> Transform {
    match &layer.tween {
        Some(tween) if !tween.keys.is_empty() => tween.sample(local_frame as f32),
        _ => layer.transform,
    }
}

fn sampled_layer_opacity(layer: &Layer, local_frame: u32) -> f32 {
    layer
        .opacity_keys
        .iter()
        .rev()
        .find(|key| key.frame <= local_frame)
        .map(|key| key.opacity)
        .unwrap_or(layer.opacity)
}

fn default_tint() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn default_dark() -> [f32; 3] {
    [0.0, 0.0, 0.0]
}

fn default_blend() -> String {
    "normal".to_owned()
}

fn default_mask_space() -> String {
    "layer".to_owned()
}

fn sampled_layer_tint(layer: &Layer, local_frame: u32) -> [f32; 3] {
    layer
        .tint_keys
        .iter()
        .rev()
        .find(|key| key.frame <= local_frame)
        .map(|key| key.tint)
        .unwrap_or(layer.tint)
}

fn sampled_layer_dark(layer: &Layer, local_frame: u32) -> [f32; 3] {
    layer
        .dark_keys
        .iter()
        .rev()
        .find(|key| key.frame <= local_frame)
        .map(|key| key.dark)
        .unwrap_or(layer.dark)
}

fn sampled_layer_mask(layer: &Layer, local_frame: u32) -> Option<Mask> {
    if let Some(key) = layer.mask_keys.iter().rev().find(|key| key.frame <= local_frame) {
        return Some(Mask::Polygon { points: key.points.clone() });
    }
    layer.mask.clone()
}

fn sampled_layer_order(component: &ComponentDef, layer: &Layer, local_frame: u32) -> i32 {
    layer
        .order_keys
        .iter()
        .rev()
        .find(|key| key.frame <= local_frame)
        .map(|key| key.order)
        .unwrap_or_else(|| draw_slot_order(component, &layer.id, layer.order))
}

fn find_label(region_component: &ComponentDef, root: &ComponentDef, name: &str) -> Option<u32> {
    region_component
        .labels
        .iter()
        .find(|label| label.name == name)
        .map(|label| label.frame)
        .or_else(|| root.labels.iter().find(|label| label.name == name).map(|label| label.frame))
}

fn collect_hit_regions(
    region_component: &ComponentDef,
    root: &ComponentDef,
    stage_affine: &Affine2,
    path_prefix: &str,
    hits: &mut Vec<HitEntry>,
) {
    for region in &region_component.hit_regions {
        let (target_frame, label) = match &region.action {
            HitAction::Jump { frame, label } => match (frame, label) {
                (Some(frame), label) => (Some(*frame), label.clone()),
                (None, Some(name)) => (find_label(region_component, root, name), Some(name.clone())),
                (None, None) => (None, None),
            },
        };
        hits.push(HitEntry {
            info: HitResult {
                id: region.id.clone(),
                name: region.name.clone(),
                rect: region.rect.clone(),
                component: region_component.id.clone(),
                path: format!("{path_prefix}/hit/{}", region.id),
                action: region.action.clone(),
                target_frame,
                label,
            },
            affine: *stage_affine,
        });
    }
}

fn merge_outfit_state(
    base: Option<&WardrobeState>,
    runtime: Option<&BTreeMap<WardrobeSlot, Option<String>>>,
) -> Option<WardrobeState> {
    match (base, runtime) {
        (None, None) => None,
        (base, runtime) => {
            let mut state = base.cloned().unwrap_or_default();
            if let Some(runtime) = runtime {
                for (slot, item) in runtime {
                    state.assignments.insert(*slot, item.clone());
                }
            }
            Some(state)
        }
    }
}

fn draw_slot_order(component: &ComponentDef, key: &str, fallback: i32) -> i32 {
    component
        .draw_slots
        .iter()
        .find(|def| def.id == key)
        .map(|def| def.order)
        .unwrap_or(fallback)
}

fn stage_draw(
    info: DrawLayer,
    element: Element,
    base_order: i32,
    seq: usize,
    nodes: &mut Vec<LocalNode>,
) {
    nodes.push(LocalNode {
        key: info.key.clone(),
        base_order,
        seq,
        payload: NodePayload::Draw(ResolvedDraw { info, element }),
    });
}

fn direct_draw_info(
    component: &ComponentDef,
    layer: &Layer,
    element_id: &str,
    kind: &str,
    fill: Option<[u8; 4]>,
    path_prefix: &str,
    instance_path: Option<&str>,
    local_frame: u32,
    entry_affine: &Affine2,
    opacity: f32,
    tint: [f32; 3],
    dark: [f32; 3],
    mask: Option<Mask>,
) -> DrawLayer {
    let (x, y, rotation, scale) = decompose(entry_affine);
    DrawLayer {
        path: format!("{path_prefix}/{}", layer.id),
        key: layer.id.clone(),
        component: component.id.clone(),
        layer: layer.id.clone(),
        layer_name: layer.name.clone(),
        element: element_id.to_owned(),
        kind: kind.to_owned(),
        source_frame: local_frame,
        matrix: matrix_parts(entry_affine),
        x,
        y,
        rotation,
        scale,
        opacity,
        blend: layer.blend.clone(),
        tint,
        dark,
        mask,
        mask_space: layer.mask_space.clone(),
        slot: None,
        item: None,
        instance_path: instance_path.map(str::to_owned),
        fill,
        nodes: Vec::new(),
        mesh: None,
        uv_mesh: None,
    }
}

fn resolve_attach_affine(
    skeleton: &EvaluatedSkeleton,
    points: &[AttachPointDef],
    point_id: &str,
) -> Result<Affine2, Open2dError> {
    let point = points
        .iter()
        .find(|entry| entry.id == point_id)
        .ok_or_else(|| Open2dError::invalid_scene(format!("attach point `{point_id}` does not exist")))?;
    let bone = skeleton
        .bone(&point.bone)
        .ok_or_else(|| Open2dError::invalid_scene(format!("attach point `{point_id}` references unknown bone `{}`", point.bone)))?;
    Ok(bone.art_affine().then(&Affine2::translate(point.local[0], point.local[1])))
}

fn resolve_item_point_affine(
    item: &crate::model::WardrobeItem,
    point_id: &str,
    skeleton: &EvaluatedSkeleton,
    local_bones: &BTreeMap<String, LocalBoneWorld>,
) -> Result<Affine2, Open2dError> {
    let point = item
        .attach_points
        .iter()
        .find(|entry| entry.id == point_id)
        .ok_or_else(|| Open2dError::invalid_scene(format!("attach point `{point_id}` does not exist on `{}`", item.id)))?;
    let bone_art = if let Some(local) = local_bones.get(&point.bone) {
        local.art
    }
    else if let Some(bone) = skeleton.bone(&point.bone) {
        bone.art_affine()
    }
    else {
        return Err(Open2dError::invalid_scene(format!(
            "attach point `{point_id}` on `{}` references unknown bone `{}`",
            item.id, point.bone
        )));
    };
    Ok(bone_art.then(&Affine2::translate(point.local[0], point.local[1])))
}

#[allow(clippy::too_many_arguments)]
fn collect_component<S: Stage + ?Sized>(
    ctx: &mut EvalContext<'_, S>,
    component_id: &str,
    local_frame: u32,
    stage_affine: Affine2,
    path_prefix: &str,
    instance_path: Option<&str>,
    overrides: &[InstanceOverride],
    outfit_state: Option<&WardrobeState>,
    slot_overrides: Option<&BTreeMap<WardrobeSlot, Transform>>,
    parameter_inputs: &BTreeMap<String, f32>,
    depth: usize,
) -> Result<Vec<ResolvedDraw>, Open2dError> {
    if depth > 32 {
        return Err(Open2dError::invalid_scene("component nesting exceeds 32 levels"));
    }
    let stage = ctx.stage;
    let component = stage
        .component(component_id)
        .ok_or_else(|| Open2dError::missing_dependency(format!("component `{component_id}` does not exist")))?;
    let root = stage
        .component(stage.stage_root())
        .ok_or_else(|| Open2dError::invalid_scene("root component missing"))?;
    for event in &component.events {
        if event.frame == local_frame {
            ctx.events.push(FrameEvent {
                id: event.id.clone(),
                name: event.name.clone(),
                component: component.id.clone(),
                instance: instance_path.map(str::to_owned),
                frame: event.frame,
                payload: event.payload.clone(),
            });
        }
    }

    let mut pose_skeleton: Option<EvaluatedSkeleton> = None;
    let mut base_skeleton: Option<EvaluatedSkeleton> = None;
    let mut rest_skeleton: Option<EvaluatedSkeleton> = None;
    if let Some(skeleton) = &component.skeleton {
        let (base_pose, base_evaluated, key) = evaluate_skeleton_at(skeleton, local_frame)?;
        let checkpoint = ctx.overrides.secondary_checkpoints.get(path_prefix);
        let (posed_pose, resolved_secondary) =
            apply_secondary(component, skeleton, &base_pose, local_frame, checkpoint, path_prefix)?;
        let evaluated = if resolved_secondary.iter().any(|entry| entry.enabled && entry.angle != 0.0) {
            let mut posed = evaluate_skeleton(skeleton, Some(&posed_pose))?;
            posed.pose = base_evaluated.pose.clone();
            posed.pose_frame = base_evaluated.pose_frame;
            posed
        }
        else {
            base_evaluated.clone()
        };
        ctx.secondary.extend(resolved_secondary);
        ctx.poses.push(ResolvedPose {
            instance: path_prefix.to_owned(),
            component: component.id.clone(),
            frame: local_frame,
            pose: key.as_ref().and_then(|entry| entry.name.clone()),
            pose_frame: key.as_ref().map(|entry| entry.frame),
            bones: evaluated.bones.clone(),
        });
        rest_skeleton = Some(evaluate_skeleton(skeleton, None)?);
        for point in &skeleton.attach_points {
            let bone = evaluated.bone(&point.bone).ok_or_else(|| {
                Open2dError::invalid_scene(format!("attach point `{}` references unknown bone `{}`", point.id, point.bone))
            })?;
            let local_affine = bone.art_affine().then(&Affine2::translate(point.local[0], point.local[1]));
            let matrix = stage_affine.then(&local_affine);
            ctx.attach_points.push(ResolvedAttachPoint {
                id: point.id.clone(),
                instance: path_prefix.to_owned(),
                item: None,
                bone: point.bone.clone(),
                position: matrix.apply([0.0, 0.0]),
                matrix: matrix_parts(&matrix),
            });
        }
        base_skeleton = Some(base_evaluated);
        pose_skeleton = Some(evaluated);
    }

    let parametric_resolution = if let Some(def) = &component.parametric {
        let resolution = resolve_parametric(component, def, path_prefix, parameter_inputs, local_frame)?;
        ctx.diagnostics.extend(resolution.diagnostics.iter().cloned());
        ctx.parameters.insert(path_prefix.to_owned(), resolution.parameters.clone());
        if let Some(view) = &resolution.view {
            ctx.views.insert(path_prefix.to_owned(), view.clone());
        }
        Some(resolution)
    }
    else {
        None
    };

    let mut nodes: Vec<LocalNode> = Vec::new();
    let mut layer_indices: Vec<usize> = (0..component.layers.len()).collect();
    layer_indices.sort_by_key(|&index| (component.layers[index].order, index));
    let active_skin: Option<&str> = ctx
        .overrides
        .skins
        .get(path_prefix)
        .map(String::as_str)
        .or_else(|| component.default_skin());
    for &index in &layer_indices {
        let layer = &component.layers[index];
        if let Some(layer_skin) = layer.skin.as_deref()
            && let Some(active) = active_skin
            && active != layer_skin
        {
            continue;
        }
        if !layer.visible {
            continue;
        }
        let override_entry = overrides.iter().find(|entry| entry.layer == layer.id);
        if override_entry.and_then(|entry| entry.visible) == Some(false) {
            continue;
        }
        let parametric_layer = parametric_resolution.as_ref().and_then(|resolution| resolution.layers.get(&layer.id));
        let element_id = parametric_layer
            .and_then(|entry| entry.element.clone())
            .or_else(|| layer.frames.get(local_frame as usize).and_then(|slot| slot.clone()));
        let Some(element_id) = element_id else {
            continue;
        };
        let Some(element) = component.element(&element_id) else {
            return Err(Open2dError::missing_piece(format!(
                "layer `{}` in `{}` resolves missing element `{element_id}`",
                layer.id, component.id
            )));
        };
        let transform = sampled_layer_transform(layer, local_frame);
        let layer_posed_skeleton = if layer.secondary { pose_skeleton.as_ref() } else { base_skeleton.as_ref() };
        let bound_affine = if let Some(binding) = &layer.binding {
            let skeleton = layer_posed_skeleton.ok_or_else(|| {
                Open2dError::invalid_scene(format!(
                    "layer `{}` in `{}` binds to a skeleton but the component declares none",
                    layer.id, component.id
                ))
            })?;
            match binding {
                LayerBinding::Bone { bone } => skeleton
                    .bone_art(bone)
                    .ok_or_else(|| Open2dError::invalid_scene(format!("layer `{}` references unknown bone `{bone}`", layer.id)))?,
                LayerBinding::Attach { point } => {
                    let points = &component.skeleton.as_ref().expect("skeleton exists when bound").attach_points;
                    resolve_attach_affine(skeleton, points, point)?
                }
            }
        }
        else {
            Affine2::IDENTITY
        };
        let rest_bound_affine = if let Some(binding) = &layer.binding {
            let skeleton = rest_skeleton.as_ref().ok_or_else(|| {
                Open2dError::invalid_scene(format!(
                    "layer `{}` in `{}` binds to a skeleton but the component declares none",
                    layer.id, component.id
                ))
            })?;
            match binding {
                LayerBinding::Bone { bone } => skeleton
                    .bone_art(bone)
                    .ok_or_else(|| Open2dError::invalid_scene(format!("layer `{}` references unknown bone `{bone}`", layer.id)))?,
                LayerBinding::Attach { point } => {
                    let points = &component.skeleton.as_ref().expect("skeleton exists when bound").attach_points;
                    resolve_attach_affine(skeleton, points, point)?
                }
            }
        }
        else {
            Affine2::IDENTITY
        };
        let entry_affine = stage_affine.then(&bound_affine).then(&transform.to_affine());
        let opacity = override_entry
            .and_then(|entry| entry.opacity)
            .unwrap_or_else(|| sampled_layer_opacity(layer, local_frame));
        let tint = sampled_layer_tint(layer, local_frame);
        let dark = sampled_layer_dark(layer, local_frame);
        let base_order = sampled_layer_order(component, layer, local_frame);
        let resolved_nodes: Vec<ResolvedNode> = parametric_layer
            .map(|entry| {
                entry
                    .nodes
                    .iter()
                    .map(|node| ResolvedNode {
                        id: node.id.clone(),
                        pivot: node.pivot,
                        rotation: node.rotation,
                        offset: node.offset,
                        local_matrix: matrix_parts(&node.local_matrix),
                        matrix: matrix_parts(&entry_affine.then(&node.local_matrix)),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let resolved_mesh: Option<Vec<[f32; 2]>> = parametric_layer
            .and_then(|entry| entry.grid.as_ref())
            .map(|points| points.iter().map(|point| entry_affine.apply(*point)).collect());
        let resolved_uv_mesh = if !layer.deformers.is_empty() {
            if !matches!(element, Element::Bitmap { .. }) {
                return Err(Open2dError::invalid_scene(format!(
                    "layer `{}` in `{}` has deformers but exposes non-bitmap element `{element_id}`",
                    layer.id, component.id
                )));
            }
            let evaluation = MeshEvaluation {
                component,
                layer,
                layer_transform: transform,
                parametric_layer,
                rest_skeleton: rest_skeleton.as_ref(),
                posed_skeleton: layer_posed_skeleton,
                rest_bound: rest_bound_affine,
                posed_bound: bound_affine,
                stage_affine: &stage_affine,
                local_frame,
            };
            Some(resolve_layer_mesh(&evaluation)?)
        }
        else {
            None
        };
        match element {
            Element::Vector { id, fill, .. } => {
                let effective_fill = override_entry.and_then(|entry| entry.fill).unwrap_or(*fill);
                let mut info = direct_draw_info(
                    component,
                    layer,
                    id,
                    "vector",
                    Some(effective_fill),
                    path_prefix,
                    instance_path,
                    local_frame,
                    &entry_affine,
                    opacity,
                    tint,
                    dark,
                    sampled_layer_mask(layer, local_frame),
                );
                info.nodes = resolved_nodes;
                info.mesh = resolved_mesh;
                stage_draw(info, element.clone(), base_order, index, &mut nodes);
            }
            Element::Bitmap { id, .. } => {
                let mut info = direct_draw_info(
                    component,
                    layer,
                    id,
                    "bitmap",
                    None,
                    path_prefix,
                    instance_path,
                    local_frame,
                    &entry_affine,
                    opacity,
                    tint,
                    dark,
                    sampled_layer_mask(layer, local_frame),
                );
                info.nodes = resolved_nodes;
                info.mesh = resolved_mesh;
                info.uv_mesh = resolved_uv_mesh;
                stage_draw(info, element.clone(), base_order, index, &mut nodes);
            }
            Element::Instance {
                id,
                component: child_id,
                time_offset,
                transform: instance_transform,
                overrides: child_overrides,
                wardrobe,
                slot_transforms,
                parameters,
                attachment,
            } => {
                let child = stage
                    .component(child_id)
                    .ok_or_else(|| Open2dError::missing_dependency(format!("missing component `{child_id}`")))?;
                let mapped = child_frame(local_frame, component.fps, child, *time_offset);
                let attached_base = if let Some(attachment) = attachment {
                    let skeleton = pose_skeleton.as_ref().ok_or_else(|| {
                        Open2dError::invalid_scene(format!(
                            "instance `{id}` in `{}` attaches to a skeleton but the parent declares none",
                            component.id
                        ))
                    })?;
                    let attach_affine = resolve_instance_attachment(component, skeleton, attachment).map_err(|error| {
                        Open2dError::invalid_scene(format!("instance `{id}` in `{}`: {}", component.id, error.message()))
                    })?;
                    stage_affine.then(&bound_affine).then(&attach_affine)
                }
                else {
                    stage_affine.then(&bound_affine)
                };
                // Sample the containing layer just as for vector and bitmap cels.
                // The child's own placement remains local to that animated layer.
                let child_affine = attached_base.then(&transform.to_affine()).then(&instance_transform.to_affine());
                let child_path = format!("{path_prefix}/{id}");
                let mut child_parameters = parameters.clone();
                if let Some(extra) = ctx.overrides.instance_parameters.get(&child_path) {
                    for (name, value) in extra {
                        child_parameters.insert(name.clone(), *value);
                    }
                }
                let child_draws = collect_component(
                    ctx,
                    child_id,
                    mapped,
                    child_affine,
                    &child_path,
                    Some(&child_path),
                    child_overrides,
                    wardrobe.as_ref(),
                    Some(slot_transforms),
                    &child_parameters,
                    depth + 1,
                )?;
                if !child_draws.is_empty() {
                    nodes.push(LocalNode {
                        key: layer.id.clone(),
                        base_order,
                        seq: index,
                        payload: NodePayload::Group(child_draws),
                    });
                }
            }
        }
    }

    if !component.wardrobe_slots.is_empty() {
        let runtime_outfit = ctx.overrides.outfits.get(path_prefix);
        let merged = merge_outfit_state(outfit_state, runtime_outfit);
        let resolved = resolve_outfit_at(component, merged.as_ref(), local_frame);
        for (slot_index, def) in component.wardrobe_slots.iter().enumerate() {
            let Some(Some(item_id)) = resolved.slots.get(&def.slot) else {
                continue;
            };
            let item = stage.wardrobe_item(item_id).ok_or_else(|| {
                Open2dError::missing_dependency(format!(
                    "outfit in component `{}` references missing wardrobe item `{item_id}`",
                    component.id
                ))
            })?;
            if item.slot != def.slot {
                return Err(Open2dError::invalid_scene(format!(
                    "wardrobe item `{item_id}` occupies `{}` but slot `{}` selected it",
                    item.slot.as_str(),
                    def.slot.as_str()
                )));
            }
            let slot_tf = slot_transform(def, slot_overrides);
            let seq_base = 10_000 + slot_index * 100;
            if !item.pieces.is_empty() {
                let skeleton = pose_skeleton.as_ref().ok_or_else(|| {
                    Open2dError::invalid_scene(format!(
                        "garment `{item_id}` has skeleton-bound pieces but component `{}` declares no skeleton",
                        component.id
                    ))
                })?;
                let rest = rest_skeleton.as_ref().ok_or_else(|| Open2dError::internal("missing rest skeleton"))?;
                let local_bones = evaluate_local_bones(item, skeleton, &component.id)?;
                for bone in &item.local_bones {
                    if let Some(world) = local_bones.get(&bone.id) {
                        ctx.local_bones.push(ResolvedLocalBone {
                            instance: path_prefix.to_owned(),
                            item: item_id.clone(),
                            id: bone.id.clone(),
                            parent: bone.parent.clone(),
                            world: matrix_parts(&stage_affine.then(&world.world)),
                            art: matrix_parts(&stage_affine.then(&world.art)),
                        });
                    }
                }
                for point in &item.attach_points {
                    let point_affine = resolve_item_point_affine(item, &point.id, skeleton, &local_bones)?;
                    let matrix = stage_affine.then(&point_affine);
                    ctx.attach_points.push(ResolvedAttachPoint {
                        id: point.id.clone(),
                        instance: path_prefix.to_owned(),
                        item: Some(item_id.clone()),
                        bone: point.bone.clone(),
                        position: matrix.apply([0.0, 0.0]),
                        matrix: matrix_parts(&matrix),
                    });
                }
                for (piece_index, piece) in item.pieces.iter().enumerate() {
                    let (kind, fill) = match &piece.element {
                        Element::Vector { fill, .. } => ("vector", Some(*fill)),
                        Element::Bitmap { .. } => ("bitmap", None),
                        Element::Instance { .. } => {
                            return Err(Open2dError::invalid_scene(format!(
                                "wardrobe item `{item_id}` piece `{}` cannot be an instance",
                                piece.slot
                            )));
                        }
                    };
                    let piece_tf = piece.transform.to_affine();
                    let mut mesh: Option<Vec<[f32; 2]>> = None;
                    let entry_affine = match &piece.binding {
                        PieceBinding::Rigid { bone } => {
                            let bone_art = skeleton.bone_art(bone).ok_or_else(|| {
                                Open2dError::invalid_scene(format!(
                                    "wardrobe item `{item_id}` piece `{}` references unknown bone `{bone}`",
                                    piece.slot
                                ))
                            })?;
                            stage_affine.then(&bone_art).then(&piece_tf)
                        }
                        PieceBinding::Attach { point } => {
                            let point_affine = if let Some(skeleton_point) =
                                component.skeleton.as_ref().expect("skeleton exists").attach_points.iter().find(|entry| &entry.id == point)
                            {
                                let bone = skeleton.bone(&skeleton_point.bone).ok_or_else(|| {
                                    Open2dError::invalid_scene(format!(
                                        "attach point `{point}` references unknown bone `{}`",
                                        skeleton_point.bone
                                    ))
                                })?;
                                bone.art_affine().then(&Affine2::translate(skeleton_point.local[0], skeleton_point.local[1]))
                            }
                            else {
                                resolve_item_point_affine(item, point, skeleton, &local_bones)?
                            };
                            stage_affine.then(&point_affine).then(&piece_tf)
                        }
                        PieceBinding::LocalBone { bone } => {
                            let local = local_bones.get(bone).ok_or_else(|| {
                                Open2dError::invalid_scene(format!(
                                    "wardrobe item `{item_id}` piece `{}` references unknown local bone `{bone}`",
                                    piece.slot
                                ))
                            })?;
                            stage_affine.then(&local.art).then(&piece_tf)
                        }
                        PieceBinding::Weighted { vertices } => {
                            let points = deform_vertices(vertices, rest, skeleton, &stage_affine.then(&piece_tf))?;
                            mesh = Some(points);
                            stage_affine.then(&piece_tf)
                        }
                    };
                    let (x, y, rotation, scale) = decompose(&entry_affine);
                    let order = draw_slot_order(component, &piece.slot, piece.order.unwrap_or(def.order));
                    let info = DrawLayer {
                        path: format!("{path_prefix}/piece/{}", piece.slot),
                        key: piece.slot.clone(),
                        component: component.id.clone(),
                        layer: format!("piece:{}", piece.slot),
                        layer_name: format!("{item_id} ({})", piece.slot),
                        element: piece.element.id().to_owned(),
                        kind: kind.to_owned(),
                        source_frame: local_frame,
                        matrix: matrix_parts(&entry_affine),
                        x,
                        y,
                        rotation,
                        scale,
                        opacity: 1.0,
                        blend: "normal".to_owned(),
                        tint: [1.0, 1.0, 1.0],
                        dark: [0.0, 0.0, 0.0],
                        mask: piece.mask.clone(),
                        mask_space: "layer".to_owned(),
                        slot: Some(def.slot),
                        item: Some(item_id.clone()),
                        instance_path: instance_path.map(str::to_owned),
                        fill,
                        nodes: Vec::new(),
                        mesh,
                        uv_mesh: None,
                    };
                    let node_seq = seq_base + piece_index;
                    nodes.push(LocalNode {
                        key: info.key.clone(),
                        base_order: order,
                        seq: node_seq,
                        payload: NodePayload::Draw(ResolvedDraw { info, element: piece.element.clone() }),
                    });
                }
                continue;
            }
            let Some(element) = &item.element else {
                continue;
            };
            let entry_affine = stage_affine.then(&item_affine(slot_tf, item.pivot));
            let (x, y, rotation, scale) = decompose(&entry_affine);
            let (kind, fill) = match element {
                Element::Vector { fill, .. } => ("vector", Some(*fill)),
                Element::Bitmap { .. } => ("bitmap", None),
                Element::Instance { .. } => {
                    return Err(Open2dError::invalid_scene(format!(
                        "wardrobe item `{item_id}` cannot be an instance"
                    )));
                }
            };
            let key = format!("slot:{}", def.slot.as_str());
            let order = draw_slot_order(component, &key, def.order);
            let info = DrawLayer {
                path: format!("{path_prefix}/slot/{}", def.slot.as_str()),
                key,
                component: component.id.clone(),
                layer: format!("slot:{}", def.slot.as_str()),
                layer_name: format!("{item_id} ({})", def.slot.as_str()),
                element: element.id().to_owned(),
                kind: kind.to_owned(),
                source_frame: local_frame,
                matrix: matrix_parts(&entry_affine),
                x,
                y,
                rotation,
                scale,
                opacity: 1.0,
                blend: "normal".to_owned(),
                tint: [1.0, 1.0, 1.0],
                dark: [0.0, 0.0, 0.0],
                mask: None,
                mask_space: "layer".to_owned(),
                slot: Some(def.slot),
                item: Some(item_id.clone()),
                instance_path: instance_path.map(str::to_owned),
                fill,
                nodes: Vec::new(),
                mesh: None,
                uv_mesh: None,
            };
            nodes.push(LocalNode {
                key: info.key.clone(),
                base_order: order,
                seq: seq_base,
                payload: NodePayload::Draw(ResolvedDraw { info, element: element.clone() }),
            });
        }
    }

    let _ = parameter_inputs;

    let draw_nodes: Vec<DrawNode> = nodes
        .iter()
        .map(|node| DrawNode { key: node.key.clone(), base_order: node.base_order, seq: node.seq })
        .collect();
    let resolved = resolve_draw_order(&draw_nodes, &component.draw_order, local_frame)?;
    let mut ordered_nodes: Vec<Option<LocalNode>> = nodes.into_iter().map(Some).collect();
    let mut draws: Vec<ResolvedDraw> = Vec::new();
    for index in resolved {
        if let Some(node) = ordered_nodes[index].take() {
            match node.payload {
                NodePayload::Draw(draw) => draws.push(draw),
                NodePayload::Group(group) => draws.extend(group),
            }
        }
    }

    if !component.hand_fixes.is_empty() {
        let merged = merge_outfit_state(outfit_state, ctx.overrides.outfits.get(path_prefix));
        let resolved_outfit = resolve_outfit_at(component, merged.as_ref(), local_frame);
        for fix in &component.hand_fixes {
            if local_frame < fix.start || local_frame >= fix.end {
                continue;
            }
            let target = effective_fix_target(fix);
            let equipped = resolved_outfit.slots.values().any(|value| value.as_deref() == Some(target.item.as_str()));
            let draw = draws.iter().find(|draw| {
                draw.info.item.as_deref() == Some(target.item.as_str())
                    && match &target.piece {
                        None => true,
                        Some(piece) => draw.info.key == *piece || draw.info.key == format!("slot:{piece}"),
                    }
            });
            let drawn = equipped && target.drawable && draw.is_some();
            let pending = if drawn {
                false
            }
            else if equipped {
                matches!(fix.disposition, crate::model::FixDisposition::Redraw)
            }
            else {
                target.pending_when_missing
            };
            let reason = if drawn {
                None
            }
            else if matches!(fix.disposition, crate::model::FixDisposition::Cancel) {
                Some("stroke cancelled".to_owned())
            }
            else if matches!(fix.disposition, crate::model::FixDisposition::Redraw) {
                Some("stroke requires redraw on the replacement garment".to_owned())
            }
            else if equipped && !target.drawable {
                Some(format!("stroke is hidden by `{}` strategy", target.disposition))
            }
            else if !equipped {
                Some(format!("item `{}` is not equipped", target.item))
            }
            else {
                Some(match &target.piece {
                    Some(piece) => format!("target piece `{piece}` of item `{}` is not drawn", target.item),
                    None => format!("target item `{}` is not drawn", target.item),
                })
            };
            ctx.fixes.push(ResolvedFix {
                id: fix.id.clone(),
                instance: path_prefix.to_owned(),
                item: fix.item.clone(),
                target_item: target.item,
                target_piece: target.piece,
                disposition: target.disposition.to_owned(),
                valid: drawn,
                pending,
                frame: local_frame,
                reason,
                points: fix.points.clone(),
                color: fix.color,
                width: fix.width,
                matrix: if drawn { draw.map(|draw| draw.info.matrix) } else { None },
                draw_path: if drawn { draw.map(|draw| draw.info.path.clone()) } else { None },
            });
        }
    }

    collect_hit_regions(component, root, &stage_affine, path_prefix, &mut ctx.hits);
    Ok(draws)
}

fn resolve_instance_attachment(
    component: &ComponentDef,
    skeleton: &EvaluatedSkeleton,
    attachment: &InstanceAttachment,
) -> Result<Affine2, Open2dError> {
    let base = match (&attachment.bone, &attachment.point) {
        (Some(bone), None) => skeleton
            .bone_art(bone)
            .ok_or_else(|| Open2dError::invalid_scene(format!("attachment references unknown bone `{bone}`")))?,
        (None, Some(point)) => {
            let points = &component.skeleton.as_ref().ok_or_else(|| Open2dError::invalid_scene("missing parent skeleton"))?.attach_points;
            resolve_attach_affine(skeleton, points, point)?
        }
        _ => {
            return Err(Open2dError::invalid_scene("attachment must declare exactly one of `bone` or `point`"));
        }
    };
    Ok(base.then(&Affine2::translate(attachment.offset[0], attachment.offset[1])))
}

fn deform_vertices(
    vertices: &[WeightedVertex],
    rest: &EvaluatedSkeleton,
    posed: &EvaluatedSkeleton,
    affine: &Affine2,
) -> Result<Vec<[f32; 2]>, Open2dError> {
    let mut points = Vec::with_capacity(vertices.len());
    for vertex in vertices {
        let deformed = skin_vertex_evaluated(vertex, rest, posed)?;
        points.push(affine.apply(deformed.position));
    }
    Ok(points)
}

pub(crate) fn collect_frame<S: Stage + ?Sized>(
    stage: &S,
    frame: u32,
    overrides: &EvalOverrides,
) -> Result<(FrameTable, Vec<ResolvedDraw>), Open2dError> {
    validate_stage(stage)?;
    let root_id = stage.stage_root();
    let root_frame = normalized_root_frame(stage, frame);
    let duration = stage.stage_duration_frames();
    let cycle = if stage.stage_loops() { (frame / duration) as i64 } else { 0 };
    let root = stage
        .component(root_id)
        .ok_or_else(|| Open2dError::invalid_scene(format!("root component `{root_id}` does not exist")))?;
    let mut ctx = EvalContext {
        stage,
        overrides,
        hits: Vec::new(),
        poses: Vec::new(),
        attach_points: Vec::new(),
        local_bones: Vec::new(),
        diagnostics: Vec::new(),
        parameters: BTreeMap::new(),
        fixes: Vec::new(),
        events: Vec::new(),
        views: BTreeMap::new(),
        secondary: Vec::new(),
    };
    let mut root_parameters = overrides.parameters.clone();
    if let Some(extra) = overrides.instance_parameters.get(root_id) {
        for (name, value) in extra {
            root_parameters.insert(name.clone(), *value);
        }
    }
    let draws = collect_component(
        &mut ctx,
        root_id,
        root_frame,
        Affine2::IDENTITY,
        root_id,
        None,
        &[],
        None,
        None,
        &root_parameters,
        0,
    )?;
    let labels = root
        .labels
        .iter()
        .filter(|label| label.frame == root_frame)
        .map(|label| label.name.clone())
        .collect();
    let table = FrameTable {
        frame: root_frame,
        seconds: root_frame as f64 / stage.stage_fps() as f64,
        cycle,
        width: stage.stage_width(),
        height: stage.stage_height(),
        layers: draws.iter().map(|draw| draw.info.clone()).collect(),
        labels,
        poses: ctx.poses,
        attach_points: ctx.attach_points,
        local_bones: ctx.local_bones,
        diagnostics: ctx.diagnostics,
        parameters: ctx.parameters,
        fixes: ctx.fixes,
        events: ctx.events,
        views: ctx.views,
        secondary: ctx.secondary,
    };
    Ok((table, draws))
}

/// Evaluates the frame table at one root frame without mutating any state.
pub fn evaluate<S: Stage + ?Sized>(stage: &S, frame: u32) -> Result<FrameTable, Open2dError> {
    collect_frame(stage, frame, &EvalOverrides::default()).map(|(table, _)| table)
}

/// Evaluates the frame table with caller-supplied parameter and outfit inputs.
pub fn evaluate_with<S: Stage + ?Sized>(
    stage: &S,
    frame: u32,
    overrides: &EvalOverrides,
) -> Result<FrameTable, Open2dError> {
    collect_frame(stage, frame, overrides).map(|(table, _)| table)
}

/// Hit tests one stage point at one root frame. Topmost region wins.
pub fn hit_test<S: Stage + ?Sized>(stage: &S, frame: u32, x: f32, y: f32) -> Result<Option<HitResult>, Open2dError> {
    evaluate_hit(stage, frame, &EvalOverrides::default(), x, y)
}

/// Hit tests one stage point with caller-supplied overrides.
pub fn hit_test_with<S: Stage + ?Sized>(
    stage: &S,
    frame: u32,
    overrides: &EvalOverrides,
    x: f32,
    y: f32,
) -> Result<Option<HitResult>, Open2dError> {
    evaluate_hit(stage, frame, overrides, x, y)
}

fn evaluate_hit<S: Stage + ?Sized>(
    stage: &S,
    frame: u32,
    overrides: &EvalOverrides,
    x: f32,
    y: f32,
) -> Result<Option<HitResult>, Open2dError> {
    let root_id = stage.stage_root();
    let root_frame = normalized_root_frame(stage, frame);
    let mut ctx = EvalContext {
        stage,
        overrides,
        hits: Vec::new(),
        poses: Vec::new(),
        attach_points: Vec::new(),
        local_bones: Vec::new(),
        diagnostics: Vec::new(),
        parameters: BTreeMap::new(),
        fixes: Vec::new(),
        events: Vec::new(),
        views: BTreeMap::new(),
        secondary: Vec::new(),
    };
    let mut root_parameters = overrides.parameters.clone();
    if let Some(extra) = overrides.instance_parameters.get(root_id) {
        for (name, value) in extra {
            root_parameters.insert(name.clone(), *value);
        }
    }
    let _ = collect_component(
        &mut ctx,
        root_id,
        root_frame,
        Affine2::IDENTITY,
        root_id,
        None,
        &[],
        None,
        None,
        &root_parameters,
        0,
    )?;
    for entry in ctx.hits.iter().rev() {
        let Some(inverse) = entry.affine.inverse() else {
            continue;
        };
        let local = inverse.apply([x, y]);
        let rect = &entry.info.rect;
        if local[0] >= rect.x && local[0] < rect.x + rect.width && local[1] >= rect.y && local[1] < rect.y + rect.height {
            return Ok(Some(entry.info.clone()));
        }
    }
    Ok(None)
}

