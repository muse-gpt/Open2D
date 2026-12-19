//! Open2D domain engine.
#![warn(missing_docs)]

use std::fmt;

/// Stable machine-readable error code and message for every Open2D failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open2dError {
    code: &'static str,
    message: String,
}

impl Open2dError {
    /// Input shape or value is invalid.
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self { code: "invalid_input", message: message.into() }
    }

    /// A project, component or runtime package failed validation.
    pub fn invalid_scene(message: impl Into<String>) -> Self {
        Self { code: "invalid_scene", message: message.into() }
    }

    /// A referenced object does not exist.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self { code: "not_found", message: message.into() }
    }

    /// An edit was based on a revision the project has already left.
    pub fn stale(message: impl Into<String>) -> Self {
        Self { code: "stale_revision", message: message.into() }
    }

    /// An internal conversion or host step failed.
    pub fn internal(message: impl Into<String>) -> Self {
        Self { code: "internal", message: message.into() }
    }

    /// Stable code exposed to hosts.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// Human-readable detail.
    pub fn message(&self) -> &str {
        &self.message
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
pub mod eval;
pub mod model;
pub mod render;
pub mod runtime;
pub mod session;
pub mod wardrobe;

pub use command::execute;
pub use eval::{FrameTable, HitResult, evaluate, hit_test};
pub use model::{
    BitmapAsset, ComponentDef, Element, FrameLabel, HitAction, HitRegion, InstanceOverride, Layer, Mask, PACKAGE_SCHEMA,
    PROJECT_SCHEMA, Project, ProjectCreateOptions, Rect2, RuntimePackage, Stage, TimelineEvent, Transform, Tween, TweenKey,
    VectorShape, WardrobeCatalog, WardrobeItem, WardrobeSlot, WardrobeSlotDef, WardrobeState,
};
pub use render::{render_frame, render_png};
pub use runtime::{ClickResult, EmittedEvent, RuntimeState};
pub use session::{OutfitView, Session, WardrobeTransaction};
pub use wardrobe::{ResolvedOutfit, resolve_outfit};

/// Library version used by `@wae/open-2d`.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
