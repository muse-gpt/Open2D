//! Open2D domain engine.
#![warn(missing_docs)]

use std::fmt;

/// Stable machine-readable error code and message for every Open2D failure.
#[derive(Debug, Clone, PartialEq)]
pub struct Open2dError {
    code: &'static str,
    message: String,
    /// Resolvable alternative paths or targets the caller may use instead.
    candidates: Vec<String>,
}

impl Open2dError {
    /// Input shape or value is invalid.
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self { code: "invalid_input", message: message.into(), candidates: Vec::new() }
    }

    /// Input shape or value is invalid, with resolvable alternative candidates.
    pub fn invalid_input_candidates(message: impl Into<String>, candidates: Vec<String>) -> Self {
        Self { code: "invalid_input", message: message.into(), candidates }
    }

    /// A project, component or runtime package failed validation.
    pub fn invalid_scene(message: impl Into<String>) -> Self {
        Self { code: "invalid_scene", message: message.into(), candidates: Vec::new() }
    }

    /// A referenced object does not exist.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self { code: "not_found", message: message.into(), candidates: Vec::new() }
    }

    /// A referenced object does not exist, with resolvable alternative candidates.
    pub fn not_found_candidates(message: impl Into<String>, candidates: Vec<String>) -> Self {
        Self { code: "not_found", message: message.into(), candidates }
    }

    /// An edit was based on a revision the project has already left.
    pub fn stale(message: impl Into<String>) -> Self {
        Self { code: "stale_revision", message: message.into(), candidates: Vec::new() }
    }

    /// An internal conversion or host step failed.
    pub fn internal(message: impl Into<String>) -> Self {
        Self { code: "internal", message: message.into(), candidates: Vec::new() }
    }

    /// A weighted vertex is locked and rejected an edit.
    pub fn weight_locked(message: impl Into<String>) -> Self {
        Self { code: "weight_locked", message: message.into(), candidates: Vec::new() }
    }

    /// Active draw-order constraints form a cycle.
    pub fn draw_order_cycle(message: impl Into<String>) -> Self {
        Self { code: "draw_order_cycle", message: message.into(), candidates: Vec::new() }
    }

    /// A required piece is missing for a view, expression or target combination.
    pub fn missing_piece(message: impl Into<String>) -> Self {
        Self { code: "missing_piece", message: message.into(), candidates: Vec::new() }
    }

    /// A runtime package dependency is missing.
    pub fn missing_dependency(message: impl Into<String>) -> Self {
        Self { code: "missing_dependency", message: message.into(), candidates: Vec::new() }
    }

    /// A runtime package requires an incompatible revision or capability.
    pub fn incompatible(message: impl Into<String>) -> Self {
        Self { code: "incompatible", message: message.into(), candidates: Vec::new() }
    }

    /// A runtime instance has been destroyed.
    pub fn destroyed(message: impl Into<String>) -> Self {
        Self { code: "destroyed", message: message.into(), candidates: Vec::new() }
    }

    /// Stable code exposed to hosts.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// Human-readable detail.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Resolvable alternative paths or targets for the caller.
    pub fn candidates(&self) -> &[String] {
        &self.candidates
    }
}

impl fmt::Display for Open2dError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Open2dError {}

impl From<serde_json::Error> for Open2dError {
    fn from(error: serde_json::Error) -> Self {
        Self::internal(format!("json: {error}"))
    }
}

pub mod command;
pub mod correspondence;
pub mod deform;
pub mod draworder;
pub mod eval;
pub mod fixes;
pub mod import;
pub mod model;
pub mod parametric;
pub mod patch;
pub mod pathmotion;
pub mod publish;
pub mod render;
pub mod runtime;
pub mod secondary;
pub mod session;
pub mod skeleton;
mod spine_bake;
/// Spine Editor `.spine` author-project envelope inspection.
pub mod spine_project;
pub mod wardrobe;

pub use command::execute;
pub use correspondence::{BindingMode, CorrespondenceProbe, CorrespondenceStatus, ProbeResult};
pub use deform::{validate_layer_deformers, validate_mesh};
pub use draworder::{
    analyze_draw_order, DrawNode, DrawOrderConstraint, OrderAnalysis, OrderEdge, resolve_draw_order,
    DrawSlotDef,
};
pub use pathmotion::{PathMotion, PathPosition};
pub use eval::{
    DrawLayer, EvalOverrides, FrameDiagnostic, FrameEvent, FrameTable, HitResult, ResolvedAttachPoint, ResolvedFix,
    ResolvedLocalBone, ResolvedNode, ResolvedPose, ResolvedUvMesh, evaluate, evaluate_with, hit_test, hit_test_with,
};
pub use fixes::{FixReport, FixTarget, effective_fix_target, hand_fix_report};
pub use import::{
    ImportAssetRequest, ImportAssetResult, ImportLoss, ImportReport, LevelReport,
    DependencyStatus, AnimationInfo, ProbeReport, encode_base64, import_asset, probe_asset,
};
pub use model::{
    BitmapAsset, ComponentDef, DrawOrderConstraint as ComponentDrawOrderConstraint, Element, FixDisposition, FrameLabel,
    HandFix, HitAction,
    HitRegion, InstanceAttachment, InstanceOverride, Layer, LayerBinding, LayerDeformer, Mask, MeshDef, MeshVertex, OutfitKey,
    PACKAGE_SCHEMA, PROJECT_SCHEMA,
    ParameterDef, ParameterTrack, ParameterTrackKey, TrackInterpolation,
    ParametricCorrection, ParametricCorrectionPose, ParametricDef, ParametricElementKey, ParametricGridDef, ParametricGridKey,
    ParametricLayerDef,
    ParametricNodeCorrection, ParametricNodeKey, ParametricRotationNode, ParametricViewDef, Project, ProjectCreateOptions,
    Rect2, RuntimePackage, SecondaryCheckpoint, SecondaryDriver, SecondaryTrack, Stage, TimelineEvent, Transform, Tween,
    TweenKey, VectorShape, ViewPiece, WardrobeCatalog,
    WardrobeItem, WardrobeSlot, WardrobeSlotDef, WardrobeState,
};
pub use secondary::{ResolvedSecondary, validate_secondary};
pub use patch::{
    AudioTrack, duration_samples, ExposurePatch, frame_sample_position, PatchChange, PatchExplain,
    PatchMarker, PatchPlan, PatchScope, TrackEvent,
};
pub use publish::{
    PublishLoss, PublishOptions, PublishReport, SUPPORTED_CAPABILITIES, derive_capabilities,
};
pub use render::{render_frame, render_frame_with, render_png, render_png_with};
pub use runtime::{ClickResult, EmittedEvent, RuntimeState};
pub use session::{
    ExplainSource, FrameOutfitView, ObservationTicket, OutfitSlotSource, OutfitView, PlanReport,
    PlanSlotChange, ReadScope, SelectionEntry, SelectionSlotEntry, Session, SessionStore,
    WardrobePreview, WardrobePreviewChange, WardrobePreviewIssue, WardrobeTransaction,
};
pub use skeleton::{
    AttachPointDef, BoneDef, BoneWeight, DeformedVertex, EvaluatedBone, EvaluatedSkeleton, SkeletonDef, SkeletonPose,
    SkeletonPoseKey, TwoBoneIkInput, TwoBoneIkSolution, WeightTable, WeightedVertex, assign_weight, evaluate_skeleton,
    evaluate_skeleton_at, mirror_skeleton, mirror_weights, normalize_weights, skin_vertices, solve_two_bone_ik,
};
pub use wardrobe::{
    GarmentPiece, LocalBoneDef, PieceBinding, ResolvedOutfit, item_affine, resolve_outfit, resolve_outfit_at,
    validate_assignment, validate_item_against_skeleton, validate_item_pieces,
};

/// Library version used by `@wae/open-2d`.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
