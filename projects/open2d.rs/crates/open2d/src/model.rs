//! Project, component and runtime package model for Open2D.

use std::collections::{BTreeMap, BTreeSet};

use geometry::Affine2;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Open2dError;
use crate::draworder::validate_constraints;
pub use crate::draworder::{DrawOrderConstraint, DrawSlotDef};
use crate::deform::validate_layer_deformers;
use crate::parametric::validate_parametric;
use crate::secondary::validate_secondary;
use crate::skeleton::{AttachPointDef, BoneWeight, SkeletonDef, validate_skeleton};
use crate::wardrobe::{GarmentPiece, LocalBoneDef, validate_item_against_skeleton, validate_item_pieces};

/// Contract namespace for saved editor projects.
pub const PROJECT_SCHEMA: &str = "open-2d.contract/v0";
/// Contract namespace for published runtime packages.
pub const PACKAGE_SCHEMA: &str = "open-2d.runtime/v0";

fn default_one() -> f32 {
    1.0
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

/// Mask spaces supported for layer clipping windows; `stage` keeps points in final stage pixels.
pub fn is_supported_mask_space(space: &str) -> bool {
    matches!(space, "layer" | "stage")
}

/// Blend modes supported for layer compositing; `add` maps to additive light accumulation.
pub fn is_supported_layer_blend(blend: &str) -> bool {
    matches!(blend, "normal" | "add" | "multiply" | "screen")
}

fn default_true() -> bool {
    true
}

fn default_fps() -> u32 {
    24
}

fn default_root() -> String {
    "stage".to_owned()
}

/// One 2D affine placement: scale, then rotate, then translate.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transform {
    /// Horizontal translation.
    #[serde(default)]
    pub x: f32,
    /// Vertical translation.
    #[serde(default)]
    pub y: f32,
    /// Rotation in degrees, positive clockwise on a y-down stage.
    #[serde(default)]
    pub rotation: f32,
    /// Uniform scale.
    #[serde(default = "default_one")]
    pub scale: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, rotation: 0.0, scale: 1.0 }
    }
}

impl Transform {
    /// Builds the equivalent affine matrix `T(x, y) * R(rotation) * S(scale)`.
    pub fn to_affine(&self) -> Affine2 {
        Affine2::translate(self.x, self.y)
            .then(&Affine2::rotate(self.rotation))
            .then(&Affine2::scale(self.scale, self.scale))
    }
}

/// One linear tween key at a component-local frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TweenKey {
    /// Component-local timeline frame.
    pub frame: u32,
    /// Transform sampled at the key.
    #[serde(default)]
    pub transform: Transform,
}

/// Keyed transform tween evaluated in component-local frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Tween {
    /// Keys, sorted by frame during evaluation.
    #[serde(default)]
    pub keys: Vec<TweenKey>,
}

impl Tween {
    /// Samples the tween at one component-local frame.
    pub fn sample(&self, frame: f32) -> Transform {
        if self.keys.is_empty() {
            return Transform::default();
        }
        let mut keys: Vec<&TweenKey> = self.keys.iter().collect();
        keys.sort_by_key(|key| key.frame);
        if frame <= keys[0].frame as f32 {
            return keys[0].transform;
        }
        for pair in keys.windows(2) {
            let a = pair[0];
            let b = pair[1];
            if frame <= b.frame as f32 {
                let span = (b.frame as f32 - a.frame as f32).max(1e-6);
                let t = ((frame - a.frame as f32) / span).clamp(0.0, 1.0);
                return lerp_transform(a.transform, b.transform, t);
            }
        }
        keys[keys.len() - 1].transform
    }
}

/// Linear blend of two transforms.
pub fn lerp_transform(a: Transform, b: Transform, t: f32) -> Transform {
    Transform {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
        rotation: a.rotation + (b.rotation - a.rotation) * t,
        scale: a.scale + (b.scale - a.scale) * t,
    }
}

/// Clip region in layer-local coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum Mask {
    /// Axis-aligned rectangle.
    Rect {
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Width.
        width: f32,
        /// Height.
        height: f32,
    },
    /// Ellipse.
    Ellipse {
        /// Center x.
        cx: f32,
        /// Center y.
        cy: f32,
        /// Horizontal radius.
        radius_x: f32,
        /// Vertical radius.
        radius_y: f32,
    },
    /// Closed polygon.
    Polygon {
        /// Polygon vertices.
        points: Vec<[f32; 2]>,
    },
}

/// Vector outline in element-local coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum VectorShape {
    /// Rectangle.
    Rect {
        /// Left edge.
        #[serde(default)]
        x: f32,
        /// Top edge.
        #[serde(default)]
        y: f32,
        /// Width.
        width: f32,
        /// Height.
        height: f32,
    },
    /// Circle.
    Circle {
        /// Center x.
        cx: f32,
        /// Center y.
        cy: f32,
        /// Radius.
        radius: f32,
    },
    /// Polygon.
    Polygon {
        /// Polygon vertices.
        points: Vec<[f32; 2]>,
    },
}

/// Optional vector stroke.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stroke {
    /// RGBA stroke color.
    pub color: [u8; 4],
    /// Stroke width in pixels.
    pub width: f32,
}

/// One vertex of a UV deformation mesh in layer-local coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshVertex {
    /// Rest position in layer-local coordinates.
    pub rest: [f32; 2],
    /// Normalized source coordinate in `0..=1` (bitmap space, `u` right, `v` down).
    pub uv: [f32; 2],
}

/// Triangle topology over UV mesh vertices.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshDef {
    /// Mesh vertices in declaration order.
    pub vertices: Vec<MeshVertex>,
    /// Non-degenerate triangles of vertex indices in declaration order.
    #[serde(default)]
    pub triangles: Vec<[u32; 3]>,
}

/// One sampled vertex-offset key of a `deform` deformer step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshDeformKey {
    /// Component-local start frame; holds until the next key.
    pub frame: u32,
    /// One `[dx, dy]` offset per mesh vertex in the mesh's working local coordinates.
    pub offsets: Vec<[f32; 2]>,
}

/// One ordered step of a layer deformer stack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum LayerDeformer {
    /// Local UV mesh source in layer-local coordinates; must be the first deformer.
    Mesh {
        /// UV mesh vertices and triangles.
        mesh: MeshDef,
    },
    /// Keyed per-vertex offsets (vertex deformation / FFD) applied after the mesh source
    /// and before skinning; offsets live in the mesh's current working coordinates.
    Deform {
        /// Keys sorted by frame; the last key with `frame <= local frame` applies.
        #[serde(default)]
        keys: Vec<MeshDeformKey>,
    },
    /// Linear blend skinning for every current mesh vertex against the component skeleton.
    Skin {
        /// One weight list per current mesh vertex; an empty list keeps the vertex unweighted.
        #[serde(default)]
        weights: Vec<Vec<BoneWeight>>,
    },
    /// Applies the resolved component parametric grid offsets and named rotation nodes.
    Parametric {
        /// Adds the resolved parametric grid offsets to the current mesh vertices.
        #[serde(default)]
        grid: bool,
        /// Parametric rotation node ids applied in declaration order.
        #[serde(default)]
        nodes: Vec<String>,
    },
    /// Local affine step around a pivot: scale, rotate, then translate around `pivot`.
    Transform {
        /// Translation, rotation and uniform scale applied around `pivot`.
        #[serde(default)]
        transform: Transform,
        /// Pivot in the current working coordinates.
        #[serde(default)]
        pivot: [f32; 2],
    },
}

/// One override applied to the direct child layers of an instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceOverride {
    /// Child layer id this override targets.
    pub layer: String,
    /// Hide or show the layer.
    #[serde(default)]
    pub visible: Option<bool>,
    /// Replaces the layer opacity when present.
    #[serde(default)]
    pub opacity: Option<f32>,
    /// Replaces the fill color of vector elements in the layer.
    #[serde(default)]
    pub fill: Option<[u8; 4]>,
}

/// One bitmap asset stored as inline RGBA8 rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BitmapAsset {
    /// Stable asset id.
    pub id: String,
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Row-major RGBA8 bytes.
    pub rgba: Vec<u8>,
}

/// Wardrobe slot categories shared by role components and outfit items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WardrobeSlot {
    /// Hair behind the body.
    BackHair,
    /// Hair in front of the body.
    FrontHair,
    /// Hat or headwear.
    Hat,
    /// Rigid held item following its slot transform.
    HeldItem,
    /// Top garment or complete outfit.
    Top,
    /// Bottom garment.
    Bottom,
    /// Gloves or hand coverings.
    Gloves,
    /// Shoes or footwear.
    Shoes,
}

impl WardrobeSlot {
    /// Stable wire name of the slot.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BackHair => "back-hair",
            Self::FrontHair => "front-hair",
            Self::Hat => "hat",
            Self::HeldItem => "held-item",
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Gloves => "gloves",
            Self::Shoes => "shoes",
        }
    }

    /// Parses one wire slot name.
    pub fn parse(value: &str) -> Result<Self, Open2dError> {
        match value {
            "back-hair" => Ok(Self::BackHair),
            "front-hair" => Ok(Self::FrontHair),
            "hat" => Ok(Self::Hat),
            "held-item" => Ok(Self::HeldItem),
            "top" => Ok(Self::Top),
            "bottom" => Ok(Self::Bottom),
            "gloves" => Ok(Self::Gloves),
            "shoes" => Ok(Self::Shoes),
            other => Err(Open2dError::invalid_input(format!(
                "unknown wardrobe slot `{other}`; expected `back-hair`, `front-hair`, `hat`, `held-item`, `top`, `bottom`, `gloves` or `shoes`"
            ))),
        }
    }
}

/// One discrete outfit switch key active over `[frame, end)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutfitKey {
    /// Inclusive start frame of the switch.
    pub frame: u32,
    /// Exclusive end frame; `None` holds until the next key or the end of the timeline.
    #[serde(default)]
    pub end: Option<u32>,
    /// Per-slot assignments applied while the key is active.
    #[serde(default)]
    pub assignments: BTreeMap<WardrobeSlot, Option<String>>,
}

/// Explicit per-slot outfit assignments on a role instance.
///
/// A missing key inherits the role component default outfit; a key mapped to
/// `null` explicitly unequips the slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WardrobeState {
    /// Explicit slot assignments.
    #[serde(default)]
    pub assignments: BTreeMap<WardrobeSlot, Option<String>>,
    /// Discrete outfit switch keys resolved as half-open steps by frame.
    #[serde(default)]
    pub keys: Vec<OutfitKey>,
}

impl WardrobeState {
    /// Sets one slot to an item id.
    pub fn equip(&mut self, slot: WardrobeSlot, item: impl Into<String>) {
        self.assignments.insert(slot, Some(item.into()));
    }

    /// Explicitly unequips one slot, distinct from an unspecified slot.
    pub fn unequip(&mut self, slot: WardrobeSlot) {
        self.assignments.insert(slot, None);
    }

    /// Sets one slot at a discrete start frame, creating or patching that key.
    pub fn equip_at(&mut self, frame: u32, end: Option<u32>, slot: WardrobeSlot, item: Option<String>) {
        let key = match self.keys.iter_mut().find(|key| key.frame == frame) {
            Some(key) => key,
            None => {
                self.keys.push(OutfitKey { frame, end, assignments: BTreeMap::new() });
                self.keys.sort_by_key(|key| key.frame);
                self.keys.iter_mut().find(|key| key.frame == frame).expect("inserted key exists")
            }
        };
        if end.is_some() {
            key.end = end;
        }
        key.assignments.insert(slot, item);
    }
}

/// How a hand-fix stroke behaves when its bound garment is not the one worn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum FixDisposition {
    /// Keep the stroke pending: never silently move it onto a different garment.
    #[default]
    Pending,
    /// Show the stroke only on the original garment; hide it without a pending flag elsewhere.
    OriginalOnly,
    /// Mark the stroke as needing a redraw on the replacement garment; never draw the old stroke.
    Redraw,
    /// Explicitly cancel the stroke; never draw it and report no pending work.
    Cancel,
    /// Rebind the stroke to another garment item/piece explicitly.
    Rebind {
        /// Replacement wardrobe item id.
        item: String,
        /// Replacement garment piece slot; omitted means the item's primary element.
        #[serde(default)]
        piece: Option<String>,
    },
}

impl FixDisposition {
    /// Stable label for reports and frame tables.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::OriginalOnly => "original-only",
            Self::Redraw => "redraw",
            Self::Cancel => "cancel",
            Self::Rebind { .. } => "rebind",
        }
    }
}

/// Hand-drawn fix stroke bound to one wardrobe item and frame range `[start, end)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandFix {
    /// Stable fix id.
    pub id: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// Wardrobe item the stroke is bound to.
    pub item: String,
    /// Explicit behavior when the bound item is swapped; omitted keeps it pending.
    #[serde(default)]
    pub disposition: FixDisposition,
    /// Optional garment piece slot within the item.
    #[serde(default)]
    pub piece: Option<String>,
    /// Inclusive start frame.
    pub start: u32,
    /// Exclusive end frame.
    pub end: u32,
    /// Stroke points in piece-local coordinates.
    #[serde(default)]
    pub points: Vec<[f32; 2]>,
    /// Stroke color.
    #[serde(default = "default_fix_color")]
    pub color: [u8; 4],
    /// Stroke width in pixels.
    #[serde(default = "default_one")]
    pub width: f32,
}

fn default_fix_color() -> [u8; 4] {
    [0, 0, 0, 255]
}

fn default_half() -> f32 {
    0.5
}

/// Driver signal measured on a parent bone for a secondary track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SecondaryDriver {
    /// World rotation delta in degrees.
    #[default]
    ParentRotation,
    /// World origin x delta in component pixels.
    ParentX,
    /// World origin y delta in component pixels.
    ParentY,
}

/// Deterministic follow-through track driving one skeleton bone.
///
/// The driver signal is sampled per component-local frame relative to frame 0,
/// delayed by `delay` frames (fractional frames interpolate linearly), scaled by
/// `gain`, then followed through `x_t = damping * x_{t-1} + (1 - damping) * target_t`.
/// Simulating from frame 0 is pure and side-effect free; a trusted checkpoint
/// resumes from a stored frame and angle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecondaryTrack {
    /// Stable track id.
    pub id: String,
    /// Bone whose local rotation receives the simulated angle.
    pub bone: String,
    /// Signal sampled from the driver bone.
    #[serde(default)]
    pub driver: SecondaryDriver,
    /// Driver bone id; defaults to the controlled bone's parent.
    #[serde(default)]
    pub driver_bone: Option<String>,
    /// Delay in component-local frames; fractional frames interpolate linearly.
    #[serde(default)]
    pub delay: f32,
    /// Follower damping in `0..=1`; `0` snaps to the target and `1` never moves.
    #[serde(default = "default_half")]
    pub damping: f32,
    /// Scale applied to the driver delta.
    #[serde(default = "default_one")]
    pub gain: f32,
    /// Constant offset added to the target angle in degrees.
    #[serde(default)]
    pub offset: f32,
    /// Optional inclusive angle limits `[min, max]` in degrees clamped every frame.
    #[serde(default)]
    pub limits: Option<[f32; 2]>,
    /// Per-bone switch; disabled tracks contribute zero.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Trusted checkpoint of secondary angles at one component-local frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecondaryCheckpoint {
    /// Component-local frame the angles were sampled at.
    pub frame: u32,
    /// Simulated angle per track id at `frame`.
    #[serde(default)]
    pub angles: BTreeMap<String, f32>,
}

/// Role component slot declaration: draw order and rigid attachment transform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WardrobeSlotDef {
    /// Slot category.
    pub slot: WardrobeSlot,
    /// Draw order in the role component; lower numbers draw first.
    pub order: i32,
    /// Rigid attach transform in role-local coordinates.
    #[serde(default)]
    pub transform: Transform,
}

/// One wearable item in the project wardrobe catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WardrobeItem {
    /// Stable item id.
    pub id: String,
    /// Slot the item can occupy.
    pub slot: WardrobeSlot,
    /// Single vector or bitmap drawing for rigid items.
    #[serde(default)]
    pub element: Option<Element>,
    /// Multi-piece garment mapping pieces to draw slots and skeleton bindings.
    #[serde(default)]
    pub pieces: Vec<GarmentPiece>,
    /// Extra local bones owned by the garment, e.g. a cuff chain.
    #[serde(default)]
    pub local_bones: Vec<LocalBoneDef>,
    /// Attach points owned by the garment.
    #[serde(default)]
    pub attach_points: Vec<AttachPointDef>,
    /// Pivot in item-local coordinates that lands on the slot attach point.
    #[serde(default)]
    pub pivot: [f32; 2],
    /// Asset revision string kept for save/reopen identity.
    #[serde(default)]
    pub revision: String,
}

/// Project wardrobe catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WardrobeCatalog {
    /// Available items.
    #[serde(default)]
    pub items: Vec<WardrobeItem>,
}

/// Attachment of a nested instance to a bone or attach point of the parent skeleton.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceAttachment {
    /// Parent skeleton bone id; exactly one of `bone` or `point` is used.
    #[serde(default)]
    pub bone: Option<String>,
    /// Parent skeleton attach point id.
    #[serde(default)]
    pub point: Option<String>,
    /// Local offset applied in the attached bone or point frame.
    #[serde(default)]
    pub offset: [f32; 2],
}

/// One semantic parameter of a boneless parametric component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParameterDef {
    /// Stable parameter id, e.g. `yaw`, `blink`, `talk`.
    pub id: String,
    /// Minimum accepted value.
    pub min: f32,
    /// Maximum accepted value.
    pub max: f32,
    /// Neutral value used when no input is supplied.
    pub neutral: f32,
}

/// One piece a view requires to be deliverable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewPiece {
    /// Layer id expected to supply the piece.
    pub layer: String,
    /// Element id that must be available in the view.
    pub element: String,
    /// Parameter whose keys drive the piece.
    pub parameter: String,
}

/// Discrete view selected by a parameter domain `[min, max)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricViewDef {
    /// Stable view id, e.g. `front` or `three-quarter`.
    pub id: String,
    /// Parameter that selects the view; empty when `frames` selects the view.
    #[serde(default)]
    pub parameter: String,
    /// Inclusive lower bound.
    #[serde(default)]
    pub min: f32,
    /// Exclusive upper bound, except the final view which includes the parameter maximum.
    #[serde(default)]
    pub max: f32,
    /// Optional local frame range `[start, end)` selecting this view instead of a parameter domain.
    #[serde(default)]
    pub frames: Option<[u32; 2]>,
    /// Pieces that must be deliverable in this view.
    #[serde(default)]
    pub required: Vec<ViewPiece>,
}

/// Element selected by one parameter value (step key).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricElementKey {
    /// Driving parameter id.
    pub parameter: String,
    /// Parameter value at which the element is selected; the greatest value not exceeding the input wins.
    pub value: f32,
    /// Element id to draw.
    pub element: String,
    /// Optional view restriction; absent applies to every view.
    #[serde(default)]
    pub view: Option<String>,
}

/// Rotation node key at one parameter value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricNodeKey {
    /// Driving parameter id.
    pub parameter: String,
    /// Parameter value of the key.
    pub value: f32,
    /// Rotation in degrees around the node pivot.
    pub rotation: f32,
    /// Translation offset in layer-local coordinates.
    #[serde(default)]
    pub offset: [f32; 2],
    /// Optional view restriction; absent applies to every view.
    #[serde(default)]
    pub view: Option<String>,
}

/// Rotation node driven by interpolation over parameter keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricRotationNode {
    /// Stable node id within the layer.
    pub id: String,
    /// Pivot in layer-local coordinates.
    pub pivot: [f32; 2],
    /// Parameter keys interpolated piecewise-linearly.
    #[serde(default)]
    pub keys: Vec<ParametricNodeKey>,
}

/// Rest grid for a local mesh deformation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricGridDef {
    /// Rest vertices in layer-local coordinates, row-major.
    pub rest: Vec<[f32; 2]>,
}

/// Grid deformation key at one parameter value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricGridKey {
    /// Driving parameter id.
    pub parameter: String,
    /// Parameter value of the key.
    pub value: f32,
    /// Per-vertex offsets matching the rest grid.
    pub offsets: Vec<[f32; 2]>,
    /// Optional view restriction; absent applies to every view.
    #[serde(default)]
    pub view: Option<String>,
}

/// Parametric resolution rules for one layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricLayerDef {
    /// Layer id this definition drives.
    pub layer: String,
    /// Views this layer covers; empty means every view.
    #[serde(default)]
    pub views: Vec<String>,
    /// Element step keys.
    #[serde(default)]
    pub elements: Vec<ParametricElementKey>,
    /// Rotation nodes.
    #[serde(default)]
    pub nodes: Vec<ParametricRotationNode>,
    /// Optional local mesh grid.
    #[serde(default)]
    pub grid: Option<ParametricGridDef>,
    /// Grid deformation keys.
    #[serde(default)]
    pub grid_keys: Vec<ParametricGridKey>,
}

/// Additive node correction applied when exact parameter values combine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricNodeCorrection {
    /// Node id declared on the layer.
    pub node: String,
    /// Added rotation in degrees.
    #[serde(default)]
    pub rotation: f32,
    /// Added translation offset in layer-local coordinates.
    #[serde(default)]
    pub offset: [f32; 2],
}

/// One authored correction pose at a combined parameter point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricCorrectionPose {
    /// Combined parameter values of this pose.
    #[serde(default)]
    pub at: BTreeMap<String, f32>,
    /// Additive node corrections.
    #[serde(default)]
    pub nodes: Vec<ParametricNodeCorrection>,
    /// Additive grid vertex offsets.
    #[serde(default)]
    pub grid_offsets: Vec<[f32; 2]>,
}

/// Combined-parameter correction: exact trigger, region gate and interpolated poses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ParametricCorrection {
    /// Stable correction id.
    pub id: String,
    /// Exact clamped parameter values that trigger the correction.
    #[serde(default)]
    pub at: BTreeMap<String, f32>,
    /// Layer the correction applies to.
    pub layer: String,
    /// Optional replacement element id.
    #[serde(default)]
    pub element: Option<String>,
    /// Additive node corrections.
    #[serde(default)]
    pub nodes: Vec<ParametricNodeCorrection>,
    /// Additive grid vertex offsets.
    #[serde(default)]
    pub grid_offsets: Vec<[f32; 2]>,
    /// Optional view restriction; absent applies to every view.
    #[serde(default)]
    pub view: Option<String>,
    /// Optional inclusive parameter regions that must contain every listed value.
    #[serde(default)]
    pub region: BTreeMap<String, [f32; 2]>,
    /// Optional authored poses forming a full parameter grid interpolated multilinearly.
    #[serde(default)]
    pub poses: Vec<ParametricCorrectionPose>,
}

/// How a parameter track interpolates between adjacent keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TrackInterpolation {
    /// Piecewise-linear interpolation between frames.
    #[default]
    Linear,
    /// Hold the previous key until the next key's frame.
    Step,
}

/// One recorded parameter key on the component timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParameterTrackKey {
    /// Local component frame.
    pub frame: u32,
    /// Recorded parameter value.
    pub value: f32,
}

/// Recorded parameter animation layered under explicit runtime inputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParameterTrack {
    /// Parameter id driven by this track.
    pub parameter: String,
    /// Interpolation between keys; absent means linear.
    #[serde(default)]
    pub interpolation: TrackInterpolation,
    /// Keys in ascending frame order.
    #[serde(default)]
    pub keys: Vec<ParameterTrackKey>,
}

/// Boneless parametric rig: parameters, view domains, key shapes and corrections.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ParametricDef {
    /// Semantic parameters with ranges and neutral values.
    #[serde(default)]
    pub parameters: Vec<ParameterDef>,
    /// View domains with required piece coverage.
    #[serde(default)]
    pub views: Vec<ParametricViewDef>,
    /// Per-layer key shape rules.
    #[serde(default)]
    pub layers: Vec<ParametricLayerDef>,
    /// Combined-angle corrections.
    #[serde(default)]
    pub corrections: Vec<ParametricCorrection>,
    /// Recorded parameter tracks sampled per local frame; explicit runtime inputs override them.
    #[serde(default)]
    pub tracks: Vec<ParameterTrack>,
}

/// Binding of a component layer to the component skeleton.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum LayerBinding {
    /// Layer art follows one skeleton bone in bone-art coordinates.
    Bone {
        /// Bone id.
        bone: String,
    },
    /// Layer art follows one skeleton attach point.
    Attach {
        /// Attach point id.
        point: String,
    },
}

/// One element placed on a component layer or inside a wardrobe item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum Element {
    /// Vector shape drawing.
    Vector {
        /// Stable element id within the component.
        id: String,
        /// Outline geometry.
        shape: VectorShape,
        /// RGBA fill.
        fill: [u8; 4],
        /// Optional stroke.
        #[serde(default)]
        stroke: Option<Stroke>,
    },
    /// Bitmap drawing placed at a local box.
    Bitmap {
        /// Stable element id within the component.
        id: String,
        /// Asset id in the project assets.
        asset: String,
        /// Local left edge.
        #[serde(default)]
        x: f32,
        /// Local top edge.
        #[serde(default)]
        y: f32,
        /// Local width.
        width: f32,
        /// Local height.
        height: f32,
    },
    /// Nested component instance.
    Instance {
        /// Stable element id within the parent component.
        id: String,
        /// Referenced component definition id.
        component: String,
        /// Independent local time offset in child timeline frames.
        #[serde(default)]
        time_offset: i32,
        /// Placement transform in the parent component.
        #[serde(default)]
        transform: Transform,
        /// Overrides applied to the direct child layers.
        #[serde(default)]
        overrides: Vec<InstanceOverride>,
        /// Outfit state for role instances.
        #[serde(default)]
        wardrobe: Option<WardrobeState>,
        /// Per-instance rigid slot transform overrides.
        #[serde(default)]
        slot_transforms: BTreeMap<WardrobeSlot, Transform>,
        /// Per-instance parametric input values.
        #[serde(default)]
        parameters: BTreeMap<String, f32>,
        /// Optional parent skeleton attachment; applied once before the instance transform.
        #[serde(default)]
        attachment: Option<InstanceAttachment>,
    },
}

impl Element {
    /// Stable element id.
    pub fn id(&self) -> &str {
        match self {
            Self::Vector { id, .. } | Self::Bitmap { id, .. } | Self::Instance { id, .. } => id,
        }
    }
}

/// One sampled layer opacity key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpacityKey {
    /// Component-local start frame; holds until the next key.
    pub frame: u32,
    /// Layer opacity in `0..=1` from this frame on.
    pub opacity: f32,
}

/// One sampled layer draw-order key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderKey {
    /// Component-local start frame; holds until the next key.
    pub frame: u32,
    /// Layer base draw order from this frame on; lower numbers draw first.
    pub order: i32,
}

/// One sampled layer RGB multiply-tint key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TintKey {
    /// Component-local start frame; holds until the next key.
    pub frame: u32,
    /// Multiplicative RGB channels (`1.0` leaves the layer unchanged).
    pub tint: [f32; 3],
}

/// One sampled two-color dark tint key; holds until the next key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DarkKey {
    /// Component-local start frame; holds until the next key.
    pub frame: u32,
    /// Dark endpoint RGB channels (`0.0` leaves the light multiply unchanged).
    pub dark: [f32; 3],
}

/// One sampled stage-space polygon mask key; holds until the next key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskKey {
    /// Component-local start frame; holds until the next key.
    pub frame: u32,
    /// Closed polygon vertices in stage pixels (used when `maskSpace` is `stage`).
    pub points: Vec<[f32; 2]>,
}

/// One layer of a component timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    /// Stable layer id within the component.
    pub id: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// Draw order within the component; lower numbers draw first.
    #[serde(default)]
    pub order: i32,
    /// Element id shown at each component-local frame; `None` is an empty frame.
    #[serde(default)]
    pub frames: Vec<Option<String>>,
    /// Static transform when no tween keys exist.
    #[serde(default)]
    pub transform: Transform,
    /// Layer opacity.
    #[serde(default = "default_one")]
    pub opacity: f32,
    /// Sampled opacity overrides; the last key with `frame <= local frame` wins, otherwise `opacity` applies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opacity_keys: Vec<OpacityKey>,
    /// Layer blend mode: `normal`, `add`, `multiply` or `screen`.
    #[serde(default = "default_blend")]
    pub blend: String,
    /// Sampled draw-order overrides; the last key with `frame <= local frame` wins, otherwise `order`/draw slots apply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order_keys: Vec<OrderKey>,
    /// Static RGB multiply tint (`1.0` leaves colors unchanged).
    #[serde(default = "default_tint")]
    pub tint: [f32; 3],
    /// Sampled RGB tint overrides; the last key with `frame <= local frame` wins, otherwise `tint` applies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tint_keys: Vec<TintKey>,
    /// Static two-color dark endpoint RGB (`0.0` leaves the light multiply unchanged).
    #[serde(default = "default_dark")]
    pub dark: [f32; 3],
    /// Sampled dark tint overrides; the last key with `frame <= local frame` wins, otherwise `dark` applies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dark_keys: Vec<DarkKey>,
    /// Optional keyed transform tween.
    #[serde(default)]
    pub tween: Option<Tween>,
    /// Optional layer mask in layer-local coordinates, or in stage pixels when `mask_space` is `stage`.
    #[serde(default)]
    pub mask: Option<Mask>,
    /// Coordinate space of `mask`: `layer` (default) or `stage` (final stage pixels).
    #[serde(default = "default_mask_space")]
    pub mask_space: String,
    /// Sampled stage-space polygon mask overrides; the last key with `frame <= local frame` wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_keys: Vec<MaskKey>,
    /// Optional skeleton binding; the layer transform is applied inside the binding frame.
    #[serde(default)]
    pub binding: Option<LayerBinding>,
    /// Optional named skin variant; tagged layers draw only while the active skin matches.
    /// Without an explicit override, the first tagged skin in layer order is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<String>,
    /// Layer visibility.
    #[serde(default = "default_true")]
    pub visible: bool,
    /// Ordered deformer stack; when non-empty the layer must expose bitmap elements and start with a mesh.
    #[serde(default)]
    pub deformers: Vec<LayerDeformer>,
    /// Whether this layer's bone binding and skinned mesh see simulated secondary angles.
    #[serde(default = "default_true")]
    pub secondary: bool,
}

impl Default for Layer {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            order: 0,
            frames: Vec::new(),
            transform: Transform::default(),
            opacity: 1.0,
            opacity_keys: Vec::new(),
            blend: default_blend(),
            order_keys: Vec::new(),
            tint: default_tint(),
            tint_keys: Vec::new(),
            dark: default_dark(),
            dark_keys: Vec::new(),
            tween: None,
            mask: None,
            mask_space: default_mask_space(),
            mask_keys: Vec::new(),
            binding: None,
            skin: None,
            visible: true,
            deformers: Vec::new(),
            secondary: true,
        }
    }
}

/// Frame comment label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameLabel {
    /// Label name.
    pub name: String,
    /// Component-local frame.
    pub frame: u32,
}

/// Timeline event definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEvent {
    /// Stable event id used for cycle de-duplication.
    pub id: String,
    /// Event name emitted to hosts.
    pub name: String,
    /// Component-local frame where the event occurs.
    pub frame: u32,
    /// Optional host payload.
    #[serde(default)]
    pub payload: Option<Value>,
}

/// Rectangle in component-local coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rect2 {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

/// Action performed when a hit region is clicked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum HitAction {
    /// Jumps the runtime playhead to a root frame or label.
    Jump {
        /// Target root frame.
        #[serde(default)]
        frame: Option<u32>,
        /// Target label resolved in the region component or root component.
        #[serde(default)]
        label: Option<String>,
    },
}

/// Interactive hit region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HitRegion {
    /// Stable region id.
    pub id: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// Rectangle in component-local coordinates.
    pub rect: Rect2,
    /// Action when clicked.
    pub action: HitAction,
}

/// Reusable component definition: layers, exposures, events, labels and role slots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentDef {
    /// Stable component id.
    pub id: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// Component-local frame rate.
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// Component-local timeline duration in frames.
    pub duration_frames: u32,
    /// Whether nested instances of this component loop.
    #[serde(default)]
    pub loops: bool,
    /// Ordered layer definitions, also sorted by layer order during evaluation.
    #[serde(default)]
    pub layers: Vec<Layer>,
    /// Drawable elements referenced by layer exposure frames.
    #[serde(default)]
    pub elements: Vec<Element>,
    /// Frame labels.
    #[serde(default)]
    pub labels: Vec<FrameLabel>,
    /// Timeline events emitted by the root component during forward playback.
    #[serde(default)]
    pub events: Vec<TimelineEvent>,
    /// Interactive hit regions.
    #[serde(default)]
    pub hit_regions: Vec<HitRegion>,
    /// Role template wardrobe slots.
    #[serde(default)]
    pub wardrobe_slots: Vec<WardrobeSlotDef>,
    /// Default outfit inherited by unspecified slots.
    #[serde(default)]
    pub default_outfit: BTreeMap<WardrobeSlot, Option<String>>,
    /// Optional 2D skeleton.
    #[serde(default)]
    pub skeleton: Option<SkeletonDef>,
    /// Stable draw slots declared by a role template.
    #[serde(default)]
    pub draw_slots: Vec<DrawSlotDef>,
    /// Discrete draw-order constraints active over frame intervals.
    #[serde(default)]
    pub draw_order: Vec<DrawOrderConstraint>,
    /// Optional boneless parametric rig.
    #[serde(default)]
    pub parametric: Option<ParametricDef>,
    /// Hand-fix strokes bound to wardrobe items over frame intervals.
    #[serde(default)]
    pub hand_fixes: Vec<HandFix>,
    /// Deterministic secondary motion tracks driving skeleton bones.
    #[serde(default)]
    pub secondary: Vec<SecondaryTrack>,
}

impl ComponentDef {
    /// Finds an element by id.
    pub fn element(&self, id: &str) -> Option<&Element> {
        self.elements.iter().find(|element| element.id() == id)
    }

    /// Finds a layer by id.
    pub fn layer(&self, id: &str) -> Option<&Layer> {
        self.layers.iter().find(|layer| layer.id == id)
    }
    /// Distinct skin names tagged on this component's layers, in first-appearance order.
    pub fn skin_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for layer in &self.layers {
            if let Some(skin) = layer.skin.as_deref() && !names.iter().any(|name| name == skin) {
                names.push(skin.to_owned());
            }
        }
        names
    }
    /// Default active skin: the first tagged skin in layer order.
    pub fn default_skin(&self) -> Option<&str> {
        self.layers.iter().find_map(|layer| layer.skin.as_deref())
    }
}

impl Default for ComponentDef {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            fps: 24,
            duration_frames: 1,
            loops: false,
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
            secondary: Vec::new(),
        }
    }
}

/// Options for creating a fresh project.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateOptions {
    /// Project display name.
    #[serde(default)]
    pub name: String,
    /// Stage width in pixels.
    pub width: u32,
    /// Stage height in pixels.
    pub height: u32,
    /// Root frame rate.
    pub fps: u32,
    /// Root duration in frames.
    pub duration_frames: u32,
    /// Whether root playback loops.
    #[serde(default)]
    pub loops: bool,
}

/// Editable editor project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    /// Contract namespace, always [`PROJECT_SCHEMA`].
    pub schema: String,
    /// Revision incremented by every accepted edit.
    pub revision: u32,
    /// Project name.
    #[serde(default)]
    pub name: String,
    /// Stage width in pixels.
    pub width: u32,
    /// Stage height in pixels.
    pub height: u32,
    /// Root frame rate.
    pub fps: u32,
    /// Root duration in frames.
    pub duration_frames: u32,
    /// Whether root playback loops.
    #[serde(default)]
    pub loops: bool,
    /// Root component id.
    #[serde(default = "default_root")]
    pub root: String,
    /// Root and reusable component definitions.
    pub components: Vec<ComponentDef>,
    /// Bitmap assets.
    #[serde(default)]
    pub assets: Vec<BitmapAsset>,
    /// Wardrobe catalog.
    #[serde(default)]
    pub wardrobe: WardrobeCatalog,
}

/// Self-contained runtime package published from a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimePackage {
    /// Contract namespace, always [`PACKAGE_SCHEMA`].
    pub schema: String,
    /// Project name.
    #[serde(default)]
    pub name: String,
    /// Stage width in pixels.
    pub width: u32,
    /// Stage height in pixels.
    pub height: u32,
    /// Root frame rate.
    pub fps: u32,
    /// Root duration in frames.
    pub duration_frames: u32,
    /// Whether root playback loops.
    #[serde(default)]
    pub loops: bool,
    /// Root component id.
    #[serde(default = "default_root")]
    pub root: String,
    /// Root and reusable component definitions.
    pub components: Vec<ComponentDef>,
    /// Bitmap assets.
    #[serde(default)]
    pub assets: Vec<BitmapAsset>,
    /// Wardrobe catalog.
    #[serde(default)]
    pub wardrobe: WardrobeCatalog,
    /// Declared half-open action range `[start, end)` packed from the project.
    #[serde(default)]
    pub action_range: Option<[u32; 2]>,
    /// Capabilities a host must provide to play this package.
    #[serde(default)]
    pub required_capabilities: Vec<String>,
}

/// Read-only stage view shared by editor projects and runtime packages.
pub trait Stage {
    /// Stage width in pixels.
    fn stage_width(&self) -> u32;
    /// Stage height in pixels.
    fn stage_height(&self) -> u32;
    /// Root frame rate.
    fn stage_fps(&self) -> u32;
    /// Root duration in frames.
    fn stage_duration_frames(&self) -> u32;
    /// Whether root playback loops.
    fn stage_loops(&self) -> bool;
    /// Root component id.
    fn stage_root(&self) -> &str;
    /// Component definitions.
    fn stage_components(&self) -> &[ComponentDef];
    /// Bitmap assets.
    fn stage_assets(&self) -> &[BitmapAsset];
    /// Wardrobe catalog.
    fn stage_wardrobe(&self) -> &WardrobeCatalog;

    /// Finds one component by id.
    fn component(&self, id: &str) -> Option<&ComponentDef> {
        self.stage_components().iter().find(|component| component.id == id)
    }

    /// Finds one asset by id.
    fn asset(&self, id: &str) -> Option<&BitmapAsset> {
        self.stage_assets().iter().find(|asset| asset.id == id)
    }

    /// Finds one wardrobe item by id.
    fn wardrobe_item(&self, id: &str) -> Option<&WardrobeItem> {
        self.stage_wardrobe().items.iter().find(|item| item.id == id)
    }
}

macro_rules! impl_stage {
    ($type:ty) => {
        impl Stage for $type {
            fn stage_width(&self) -> u32 {
                self.width
            }
            fn stage_height(&self) -> u32 {
                self.height
            }
            fn stage_fps(&self) -> u32 {
                self.fps
            }
            fn stage_duration_frames(&self) -> u32 {
                self.duration_frames
            }
            fn stage_loops(&self) -> bool {
                self.loops
            }
            fn stage_root(&self) -> &str {
                &self.root
            }
            fn stage_components(&self) -> &[ComponentDef] {
                &self.components
            }
            fn stage_assets(&self) -> &[BitmapAsset] {
                &self.assets
            }
            fn stage_wardrobe(&self) -> &WardrobeCatalog {
                &self.wardrobe
            }
        }
    };
}

impl_stage!(Project);
impl_stage!(RuntimePackage);

impl Project {
    /// Creates a fresh project with an empty root component.
    pub fn create(options: ProjectCreateOptions) -> Result<Self, Open2dError> {
        if options.width == 0 || options.height == 0 {
            return Err(Open2dError::invalid_input("project width and height must be positive"));
        }
        if options.fps == 0 {
            return Err(Open2dError::invalid_input("project fps must be positive"));
        }
        if options.duration_frames == 0 {
            return Err(Open2dError::invalid_input("project durationFrames must be positive"));
        }
        let root = ComponentDef {
            id: "stage".to_owned(),
            name: "Stage".to_owned(),
            fps: options.fps,
            duration_frames: options.duration_frames,
            loops: options.loops,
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
            secondary: Vec::new(),
        };
        let project = Self {
            schema: PROJECT_SCHEMA.to_owned(),
            revision: 0,
            name: if options.name.is_empty() { "Untitled".to_owned() } else { options.name },
            width: options.width,
            height: options.height,
            fps: options.fps,
            duration_frames: options.duration_frames,
            loops: options.loops,
            root: "stage".to_owned(),
            components: vec![root],
            assets: Vec::new(),
            wardrobe: WardrobeCatalog::default(),
        };
        validate_stage(&project)?;
        Ok(project)
    }

    /// Parses and validates a saved project JSON document.
    pub fn open(json: &str) -> Result<Self, Open2dError> {
        let project: Self = serde_json::from_str(json).map_err(|error| Open2dError::invalid_scene(format!("project json: {error}")))?;
        if project.schema != PROJECT_SCHEMA {
            return Err(Open2dError::invalid_scene(format!(
                "unsupported project schema `{}`; expected `{PROJECT_SCHEMA}`",
                project.schema
            )));
        }
        validate_stage(&project)?;
        Ok(project)
    }

    /// Serializes the project as canonical JSON text.
    pub fn save(&self) -> Result<String, Open2dError> {
        serde_json::to_string(self).map_err(Open2dError::from)
    }

    /// Publishes a self-contained runtime package without editor revision state.
    pub fn publish(&self) -> RuntimePackage {
        self.build_package(Some([0, self.duration_frames]))
    }

    pub(crate) fn build_package(&self, action_range: Option<[u32; 2]>) -> RuntimePackage {
        let mut package = RuntimePackage {
            schema: PACKAGE_SCHEMA.to_owned(),
            name: self.name.clone(),
            width: self.width,
            height: self.height,
            fps: self.fps,
            duration_frames: self.duration_frames,
            loops: self.loops,
            root: self.root.clone(),
            components: self.components.clone(),
            assets: self.assets.clone(),
            wardrobe: self.wardrobe.clone(),
            action_range,
            required_capabilities: Vec::new(),
        };
        package.required_capabilities = crate::publish::derive_capabilities(&package);
        package
    }

    /// Finds a component by id.
    pub fn component(&self, id: &str) -> Option<&ComponentDef> {
        Stage::component(self, id)
    }

    /// Finds a mutable component by id.
    pub fn component_mut(&mut self, id: &str) -> Result<&mut ComponentDef, Open2dError> {
        self.components
            .iter_mut()
            .find(|component| component.id == id)
            .ok_or_else(|| Open2dError::not_found(format!("component `{id}` does not exist")))
    }
}

impl RuntimePackage {
    /// Parses and validates a published runtime package.
    pub fn open(json: &str) -> Result<Self, Open2dError> {
        let package: Self = serde_json::from_str(json).map_err(|error| Open2dError::invalid_scene(format!("runtime package json: {error}")))?;
        crate::runtime::validate_package(&package)?;
        Ok(package)
    }

    /// Finds a component by id.
    pub fn component(&self, id: &str) -> Option<&ComponentDef> {
        Stage::component(self, id)
    }
}

/// Validates invariants for both projects and runtime packages.
pub fn validate_stage<S: Stage + ?Sized>(stage: &S) -> Result<(), Open2dError> {
    if stage.stage_width() == 0 || stage.stage_height() == 0 {
        return Err(Open2dError::invalid_scene("stage width and height must be positive"));
    }
    if stage.stage_fps() == 0 {
        return Err(Open2dError::invalid_scene("stage fps must be positive"));
    }
    if stage.stage_duration_frames() == 0 {
        return Err(Open2dError::invalid_scene("stage durationFrames must be positive"));
    }
    if stage.stage_components().is_empty() {
        return Err(Open2dError::invalid_scene("stage needs at least one component"));
    }
    let mut component_ids = BTreeSet::new();
    for component in stage.stage_components() {
        if component.id.is_empty() {
            return Err(Open2dError::invalid_scene("component id must not be empty"));
        }
        if !component_ids.insert(component.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!("duplicate component id `{}`", component.id)));
        }
        if component.fps == 0 {
            return Err(Open2dError::invalid_scene(format!("component `{}` fps must be positive", component.id)));
        }
        if component.duration_frames == 0 {
            return Err(Open2dError::invalid_scene(format!("component `{}` durationFrames must be positive", component.id)));
        }
    }
    let root = stage
        .component(stage.stage_root())
        .ok_or_else(|| Open2dError::invalid_scene(format!("root component `{}` does not exist", stage.stage_root())))?;
    if root.fps != stage.stage_fps() {
        return Err(Open2dError::invalid_scene(format!(
            "root component fps {} differs from stage fps {}",
            root.fps,
            stage.stage_fps()
        )));
    }
    if root.duration_frames != stage.stage_duration_frames() {
        return Err(Open2dError::invalid_scene(format!(
            "root component durationFrames {} differs from stage durationFrames {}",
            root.duration_frames,
            stage.stage_duration_frames()
        )));
    }
    for component in stage.stage_components() {
        let mut element_ids = BTreeSet::new();
        for element in &component.elements {
            if element.id().is_empty() {
                return Err(Open2dError::invalid_scene(format!("component `{}` has an element with an empty id", component.id)));
            }
            if !element_ids.insert(element.id()) {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` has duplicate element id `{}`",
                    component.id,
                    element.id()
                )));
            }
            if let Element::Instance { component: target, .. } = element
                && stage.component(target).is_none()
            {
                return Err(Open2dError::missing_dependency(format!(
                    "instance `{}` in `{}` references missing component `{target}`",
                    element.id(),
                    component.id
                )));
            }
            if let Element::Instance { attachment: Some(attachment), .. } = element {
                let Some(skeleton) = &component.skeleton else {
                    return Err(Open2dError::invalid_scene(format!(
                        "instance `{}` in `{}` attaches to a skeleton but the parent component declares none",
                        element.id(),
                        component.id
                    )));
                };
                if attachment.bone.is_some() == attachment.point.is_some() {
                    return Err(Open2dError::invalid_scene(format!(
                        "instance `{}` in `{}` must declare exactly one of `bone` or `point`",
                        element.id(),
                        component.id
                    )));
                }
                if !attachment.offset[0].is_finite() || !attachment.offset[1].is_finite() {
                    return Err(Open2dError::invalid_scene(format!(
                        "instance `{}` in `{}` attachment offset must be finite",
                        element.id(),
                        component.id
                    )));
                }
                if let Some(bone) = &attachment.bone
                    && !skeleton.bones.iter().any(|entry| &entry.id == bone)
                {
                    return Err(Open2dError::invalid_scene(format!(
                        "instance `{}` in `{}` attaches to unknown bone `{bone}`",
                        element.id(),
                        component.id
                    )));
                }
                if let Some(point) = &attachment.point
                    && !skeleton.attach_points.iter().any(|entry| &entry.id == point)
                {
                    return Err(Open2dError::invalid_scene(format!(
                        "instance `{}` in `{}` attaches to unknown attach point `{point}`",
                        element.id(),
                        component.id
                    )));
                }
            }
        }
        if let Some(skeleton) = &component.skeleton {
            validate_skeleton(skeleton, component.duration_frames).map_err(|error| {
                Open2dError::invalid_scene(format!("component `{}` skeleton: {}", component.id, error.message()))
            })?;
        }
        for layer in &component.layers {
            if let Some(binding) = &layer.binding {
                let Some(skeleton) = &component.skeleton else {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` binds to a skeleton but the component declares none",
                        layer.id, component.id
                    )));
                };
                match binding {
                    LayerBinding::Bone { bone } => {
                        if !skeleton.bones.iter().any(|entry| &entry.id == bone) {
                            return Err(Open2dError::invalid_scene(format!(
                                "layer `{}` in `{}` binds to unknown bone `{bone}`",
                                layer.id, component.id
                            )));
                        }
                    }
                    LayerBinding::Attach { point } => {
                        if !skeleton.attach_points.iter().any(|entry| &entry.id == point) {
                            return Err(Open2dError::invalid_scene(format!(
                                "layer `{}` in `{}` binds to unknown attach point `{point}`",
                                layer.id, component.id
                            )));
                        }
                    }
                }
            }
        }
        let mut draw_slot_ids = BTreeSet::new();
        for def in &component.draw_slots {
            if def.id.is_empty() {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` has a draw slot with an empty id",
                    component.id
                )));
            }
            if !draw_slot_ids.insert(def.id.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` declares draw slot `{}` more than once",
                    component.id, def.id
                )));
            }
        }
        let mut known_draw_keys: BTreeSet<String> = draw_slot_ids.iter().map(|id| (*id).to_owned()).collect();
        for layer in &component.layers {
            known_draw_keys.insert(layer.id.clone());
        }
        for item in &stage.stage_wardrobe().items {
            for piece in &item.pieces {
                known_draw_keys.insert(piece.slot.clone());
            }
        }
        validate_constraints(&component.draw_order, &known_draw_keys, component.duration_frames).map_err(|error| {
            Open2dError::invalid_scene(format!("component `{}` draw order: {}", component.id, error.message()))
        })?;
        if let Some(parametric) = &component.parametric {
            validate_parametric(component, parametric).map_err(|error| {
                Open2dError::invalid_scene(format!("component `{}` parametric: {}", component.id, error.message()))
            })?;
        }
        validate_secondary(component).map_err(|error| {
            Open2dError::invalid_scene(format!("component `{}` secondary: {}", component.id, error.message()))
        })?;
        let mut fix_ids = BTreeSet::new();
        for fix in &component.hand_fixes {
            if fix.id.is_empty() {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` has a hand fix with an empty id",
                    component.id
                )));
            }
            if !fix_ids.insert(fix.id.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` has duplicate hand fix id `{}`",
                    component.id, fix.id
                )));
            }
            let Some(item) = stage.wardrobe_item(&fix.item) else {
                return Err(Open2dError::missing_dependency(format!(
                    "hand fix `{}` in `{}` references missing wardrobe item `{}`",
                    fix.id, component.id, fix.item
                )));
            };
            if !component.wardrobe_slots.iter().any(|def| def.slot == item.slot) {
                return Err(Open2dError::invalid_scene(format!(
                    "hand fix `{}` in `{}` targets item `{}` whose slot `{}` is not declared",
                    fix.id, component.id, fix.item, item.slot.as_str()
                )));
            }
            if let FixDisposition::Rebind { item: target, piece } = &fix.disposition {
                if target.is_empty() {
                    return Err(Open2dError::invalid_scene(format!(
                        "hand fix `{}` in `{}` rebinds to an empty item id",
                        fix.id, component.id
                    )));
                }
                let Some(target_item) = stage.wardrobe_item(target) else {
                    return Err(Open2dError::missing_dependency(format!(
                        "hand fix `{}` in `{}` rebinds to missing wardrobe item `{target}`",
                        fix.id, component.id
                    )));
                };
                if !component.wardrobe_slots.iter().any(|def| def.slot == target_item.slot) {
                    return Err(Open2dError::invalid_scene(format!(
                        "hand fix `{}` in `{}` rebinds to item `{target}` whose slot `{}` is not declared",
                        fix.id,
                        component.id,
                        target_item.slot.as_str()
                    )));
                }
                if let Some(piece) = piece {
                    let has_piece = if target_item.pieces.is_empty() {
                        target_item.element.is_some()
                    }
                    else {
                        target_item.pieces.iter().any(|entry| &entry.slot == piece)
                    };
                    if !has_piece {
                        return Err(Open2dError::invalid_scene(format!(
                            "hand fix `{}` in `{}` rebinds to missing piece `{piece}` of item `{target}`",
                            fix.id, component.id
                        )));
                    }
                }
            }
            if fix.start >= fix.end || fix.end > component.duration_frames {
                return Err(Open2dError::invalid_scene(format!(
                    "hand fix `{}` in `{}` has invalid frame range [{}, {}) for duration {}",
                    fix.id, component.id, fix.start, fix.end, component.duration_frames
                )));
            }
            if !fix.width.is_finite() || fix.width <= 0.0 {
                return Err(Open2dError::invalid_scene(format!(
                    "hand fix `{}` in `{}` width must be positive and finite",
                    fix.id, component.id
                )));
            }
            for point in &fix.points {
                if !point[0].is_finite() || !point[1].is_finite() {
                    return Err(Open2dError::invalid_scene(format!(
                        "hand fix `{}` in `{}` points must be finite",
                        fix.id, component.id
                    )));
                }
            }
        }
        let mut layer_ids = BTreeSet::new();
        for layer in &component.layers {
            if layer.id.is_empty() {
                return Err(Open2dError::invalid_scene(format!("component `{}` has a layer with an empty id", component.id)));
            }
            if !layer_ids.insert(layer.id.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` has duplicate layer id `{}`",
                    component.id,
                    layer.id
                )));
            }
            validate_layer_deformers(component, layer).map_err(|error| {
                Open2dError::invalid_scene(format!(
                    "component `{}` layer `{}` deformers: {}",
                    component.id, layer.id, error.message()
                ))
            })?;
            for window in layer.opacity_keys.windows(2) {
                if window[0].frame >= window[1].frame {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` opacity keys must be ordered by strictly increasing frame",
                        layer.id, component.id
                    )));
                }
            }
            for key in &layer.opacity_keys {
                if key.frame >= component.duration_frames {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` opacity key frame {} is outside duration {}",
                        layer.id, component.id, key.frame, component.duration_frames
                    )));
                }
                if !key.opacity.is_finite() || key.opacity < 0.0 || key.opacity > 1.0 {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` opacity key at frame {} must be within 0..=1",
                        layer.id, component.id, key.frame
                    )));
                }
            }
            for window in layer.order_keys.windows(2) {
                if window[0].frame >= window[1].frame {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` order keys must be ordered by strictly increasing frame",
                        layer.id, component.id
                    )));
                }
            }
            for key in &layer.order_keys {
                if key.frame >= component.duration_frames {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` order key frame {} is outside duration {}",
                        layer.id, component.id, key.frame, component.duration_frames
                    )));
                }
            }
            if !is_supported_layer_blend(&layer.blend) {
                return Err(Open2dError::invalid_scene(format!(
                    "layer `{}` in `{}` has unsupported blend mode `{}`",
                    layer.id, component.id, layer.blend
                )));
            }
            if layer.tint.iter().any(|channel| !channel.is_finite() || *channel < 0.0 || *channel > 1.0) {
                return Err(Open2dError::invalid_scene(format!(
                    "layer `{}` in `{}` tint must be within 0..=1",
                    layer.id, component.id
                )));
            }
            for window in layer.tint_keys.windows(2) {
                if window[0].frame >= window[1].frame {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` tint keys must be ordered by strictly increasing frame",
                        layer.id, component.id
                    )));
                }
            }
            for key in &layer.tint_keys {
                if key.frame >= component.duration_frames {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` tint key frame {} is outside duration {}",
                        layer.id, component.id, key.frame, component.duration_frames
                    )));
                }
                if key.tint.iter().any(|channel| !channel.is_finite() || *channel < 0.0 || *channel > 1.0) {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` tint at frame {} must be within 0..=1",
                        layer.id, component.id, key.frame
                    )));
                }
            }
            if layer.dark.iter().any(|channel| !channel.is_finite() || *channel < 0.0 || *channel > 1.0) {
                return Err(Open2dError::invalid_scene(format!(
                    "layer `{}` in `{}` dark tint must be within 0..=1",
                    layer.id, component.id
                )));
            }
            for window in layer.dark_keys.windows(2) {
                if window[0].frame >= window[1].frame {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` dark keys must be ordered by strictly increasing frame",
                        layer.id, component.id
                    )));
                }
            }
            for key in &layer.dark_keys {
                if key.frame >= component.duration_frames {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` dark key frame {} is outside duration {}",
                        layer.id, component.id, key.frame, component.duration_frames
                    )));
                }
                if key.dark.iter().any(|channel| !channel.is_finite() || *channel < 0.0 || *channel > 1.0) {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` dark tint at frame {} must be within 0..=1",
                        layer.id, component.id, key.frame
                    )));
                }
            }
            for (frame, slot) in layer.frames.iter().enumerate() {
                if let Some(element_id) = slot
                    && component.element(element_id).is_none()
                {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` frame {frame} references missing element `{element_id}` in `{}`",
                        layer.id, component.id
                    )));
                }
            }
            if layer.mask.is_some() {
                // Masks are supported on direct vector and bitmap layers; an
                // instance layer would need the mask applied after flattening.
                for slot in &layer.frames {
                    if let Some(element_id) = slot
                        && matches!(component.element(element_id), Some(Element::Instance { .. }))
                    {
                        return Err(Open2dError::invalid_scene(format!(
                            "layer `{}` in `{}` cannot mask an instance element",
                            layer.id, component.id
                        )));
                    }
                }
            }
            if !is_supported_mask_space(&layer.mask_space) {
                return Err(Open2dError::invalid_scene(format!(
                    "layer `{}` in `{}` has unsupported mask space `{}`",
                    layer.id, component.id, layer.mask_space
                )));
            }
            for window in layer.mask_keys.windows(2) {
                if window[0].frame >= window[1].frame {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` mask keys must be ordered by strictly increasing frame",
                        layer.id, component.id
                    )));
                }
            }
            for key in &layer.mask_keys {
                if key.frame >= component.duration_frames {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` mask key frame {} is outside duration {}",
                        layer.id, component.id, key.frame, component.duration_frames
                    )));
                }
                if key.points.len() < 3 || key.points.iter().flatten().any(|value| !value.is_finite()) {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` mask key at frame {} must hold at least 3 finite polygon vertices",
                        layer.id, component.id, key.frame
                    )));
                }
                if layer.mask_space != "stage" {
                    return Err(Open2dError::invalid_scene(format!(
                        "layer `{}` in `{}` mask keys require maskSpace `stage`",
                        layer.id, component.id
                    )));
                }
            }
        }
        let mut label_names = BTreeSet::new();
        for label in &component.labels {
            if !label_names.insert(label.name.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` has duplicate label `{}`",
                    component.id, label.name
                )));
            }
        }
        let mut event_ids = BTreeSet::new();
        for event in &component.events {
            if event.id.is_empty() {
                return Err(Open2dError::invalid_scene(format!("component `{}` has an event with an empty id", component.id)));
            }
            if !event_ids.insert(event.id.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` has duplicate event id `{}`",
                    component.id, event.id
                )));
            }
            if event.frame >= component.duration_frames {
                return Err(Open2dError::invalid_scene(format!(
                    "event `{}` frame {} is outside `{}` duration {}",
                    event.id, event.frame, component.id, component.duration_frames
                )));
            }
        }
        let mut region_ids = BTreeSet::new();
        for region in &component.hit_regions {
            if region.id.is_empty() {
                return Err(Open2dError::invalid_scene(format!("component `{}` has a hit region with an empty id", component.id)));
            }
            if !region_ids.insert(region.id.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` has duplicate hit region id `{}`",
                    component.id, region.id
                )));
            }
        }
        let mut slots = BTreeSet::new();
        for def in &component.wardrobe_slots {
            if !slots.insert(def.slot) {
                return Err(Open2dError::invalid_scene(format!(
                    "component `{}` declares slot `{}` more than once",
                    component.id,
                    def.slot.as_str()
                )));
            }
        }
        for (slot, item) in &component.default_outfit {
            let Some(item_id) = item else {
                continue;
            };
            // Editor projects may reference an item that is added later; publish
            // and package validation report the dangling reference.
            let Some(entry) = stage.wardrobe_item(item_id) else {
                continue;
            };
            if entry.slot != *slot {
                return Err(Open2dError::invalid_input(format!(
                    "wardrobe item `{item_id}` occupies slot `{}`, not `{}`",
                    entry.slot.as_str(),
                    slot.as_str()
                )));
            }
        }
    }
    // Reject instance reference cycles.
    fn visit<S: Stage + ?Sized>(
        stage: &S,
        component_id: &str,
        visiting: &mut BTreeSet<String>,
        trail: &mut Vec<String>,
    ) -> Result<(), Open2dError> {
        if !visiting.insert(component_id.to_owned()) {
            trail.push(component_id.to_owned());
            return Err(Open2dError::invalid_scene(format!(
                "component instance cycle: {}",
                trail.join(" -> ")
            )));
        }
        trail.push(component_id.to_owned());
        if let Some(component) = stage.component(component_id) {
            for element in &component.elements {
                if let Element::Instance { component: target, .. } = element {
                    visit(stage, target, visiting, trail)?;
                }
            }
        }
        trail.pop();
        visiting.remove(component_id);
        Ok(())
    }
    for component in stage.stage_components() {
        let mut visiting: BTreeSet<String> = BTreeSet::new();
        let mut trail = Vec::new();
        visit(stage, &component.id, &mut visiting, &mut trail)?;
    }
    let mut asset_ids = BTreeSet::new();
    for asset in stage.stage_assets() {
        if !asset_ids.insert(asset.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!("duplicate asset id `{}`", asset.id)));
        }
        let expected = (asset.width as usize)
            .checked_mul(asset.height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| Open2dError::invalid_scene(format!("asset `{}` dimensions overflow", asset.id)))?;
        if asset.width == 0 || asset.height == 0 || asset.rgba.len() != expected {
            return Err(Open2dError::invalid_scene(format!(
                "asset `{}` expects {expected} RGBA bytes for {}x{}, got {}",
                asset.id,
                asset.width,
                asset.height,
                asset.rgba.len()
            )));
        }
    }
    let mut item_ids = BTreeSet::new();
    for item in &stage.stage_wardrobe().items {
        if item.id.is_empty() {
            return Err(Open2dError::invalid_scene("wardrobe item id must not be empty"));
        }
        if !item_ids.insert(item.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!("duplicate wardrobe item id `{}`", item.id)));
        }
        validate_item_pieces(item)?;
        if let Some(element) = &item.element
            && matches!(element, Element::Instance { .. })
        {
            return Err(Open2dError::invalid_scene(format!(
                "wardrobe item `{}` must be a vector or bitmap element",
                item.id
            )));
        }
        for piece in &item.pieces {
            if matches!(piece.element, Element::Instance { .. }) {
                return Err(Open2dError::invalid_scene(format!(
                    "wardrobe item `{}` piece `{}` must be a vector or bitmap element",
                    item.id, piece.slot
                )));
            }
            if let Element::Bitmap { asset, id, .. } = &piece.element
                && stage.asset(asset).is_none()
            {
                return Err(Open2dError::missing_dependency(format!(
                    "wardrobe item `{}` piece `{}` bitmap `{id}` references missing asset `{asset}`",
                    item.id, piece.slot
                )));
            }
        }
    }
    // Bitmap layers must reference existing assets.
    for component in stage.stage_components() {
        for element in &component.elements {
            if let Element::Bitmap { asset, id, .. } = element
                && stage.asset(asset).is_none()
            {
                return Err(Open2dError::missing_dependency(format!(
                    "bitmap element `{id}` in `{}` references missing asset `{asset}`",
                    component.id
                )));
            }
        }
    }
    for item in &stage.stage_wardrobe().items {
        if let Some(Element::Bitmap { asset, id, .. }) = &item.element
            && stage.asset(asset).is_none()
        {
            return Err(Open2dError::missing_dependency(format!(
                "wardrobe item `{}` element `{id}` references missing asset `{asset}`",
                item.id
            )));
        }
    }
    // Component skeletons constrain equippable garment bindings and role slots.
    for component in stage.stage_components() {
        let Some(skeleton) = &component.skeleton else {
            continue;
        };
        for def in &component.wardrobe_slots {
            for item in &stage.stage_wardrobe().items {
                if item.slot == def.slot {
                    validate_item_against_skeleton(item, skeleton).map_err(|error| {
                        Open2dError::invalid_scene(format!("component `{}`: {}", component.id, error.message()))
                    })?;
                }
            }
        }
    }
    // Instance outfit assignments and discrete keys must name existing items of the right slot.
    for component in stage.stage_components() {
        for element in &component.elements {
            let Element::Instance { id, component: target_id, wardrobe, parameters, .. } = element else {
                continue;
            };
            let Some(target) = stage.component(target_id) else {
                continue;
            };
            for (name, value) in parameters {
                let declared = target
                    .parametric
                    .as_ref()
                    .and_then(|parametric| parametric.parameters.iter().find(|entry| &entry.id == name));
                if declared.is_none() {
                    return Err(Open2dError::invalid_input(format!(
                        "instance `{id}` in `{}` sets unknown parameter `{name}` on `{target_id}`",
                        component.id
                    )));
                }
                if !value.is_finite() {
                    return Err(Open2dError::invalid_input(format!(
                        "instance `{id}` in `{}` parameter `{name}` must be finite",
                        component.id
                    )));
                }
            }
            let check_assignment = |slot: WardrobeSlot, item: &Option<String>, context: &str| -> Result<(), Open2dError> {
                if !target.wardrobe_slots.iter().any(|def| def.slot == slot) {
                    return Err(Open2dError::invalid_input(format!(
                        "instance `{id}` in `{}` {context} targets slot `{}` not declared by `{target_id}`",
                        component.id,
                        slot.as_str()
                    )));
                }
                let found = item.as_deref();
                if let Some(item_id) = found {
                    let Some(entry) = stage.wardrobe_item(item_id) else {
                        return Err(Open2dError::missing_dependency(format!(
                            "instance `{id}` in `{}` {context} references missing wardrobe item `{item_id}`",
                            component.id
                        )));
                    };
                    if entry.slot != slot {
                        return Err(Open2dError::invalid_input(format!(
                            "wardrobe item `{item_id}` occupies slot `{}`, not `{}`",
                            entry.slot.as_str(),
                            slot.as_str()
                        )));
                    }
                }
                Ok(())
            };
            let Some(state) = wardrobe else {
                continue;
            };
            for (slot, item) in &state.assignments {
                check_assignment(*slot, item, "assignment")?;
            }
            for key in &state.keys {
                if key.frame >= target.duration_frames {
                    return Err(Open2dError::invalid_scene(format!(
                        "instance `{id}` in `{}` outfit key frame {} is outside `{target_id}` duration {}",
                        component.id, key.frame, target.duration_frames
                    )));
                }
                if let Some(end) = key.end
                    && end <= key.frame
                {
                    return Err(Open2dError::invalid_scene(format!(
                        "instance `{id}` in `{}` outfit key at frame {} has empty range [{}, {end})",
                        component.id, key.frame, key.frame
                    )));
                }
                for (slot, item) in &key.assignments {
                    check_assignment(*slot, item, &format!("outfit key at frame {}", key.frame))?;
                }
            }
        }
    }
    Ok(())
}
