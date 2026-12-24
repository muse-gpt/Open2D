//! Node-API surface for Open2D.
//!
//! This is a thin transport layer: every project, frame, event and wardrobe
//! rule lives in the `open2d` domain crate. The surface forwards one JSON
//! command envelope and encodes rendered frames as base64 PNG text, which every
//! supported Node-API binding version can carry.
#![deny(missing_docs)]

use open2d::{Open2dError, RuntimePackage, model::Stage};
use serde_json::{Value, json};
use wae::{Error, Result, function, object, register_module};

fn map_error(error: Open2dError) -> Error {
    let mut mapped = Error::new(error.to_string()).code(error.code());
    let candidates = error.candidates();
    if !candidates.is_empty() {
        mapped = mapped.detail(json!({ "candidates": candidates }));
    }
    mapped
}

fn parse_value(text: &str) -> Result<Value> {
    serde_json::from_str(text).map_err(|error| Error::invalid_input(format!("json: {error}")))
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        }
        else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        }
        else {
            out.push('=');
        }
    }
    out
}

enum RenderStage {
    Project(Box<open2d::Project>),
    Package(Box<RuntimePackage>),
}

impl RenderStage {
    fn render_png_with(&self, frame: u32, overrides: &open2d::EvalOverrides) -> std::result::Result<Vec<u8>, Open2dError> {
        match self {
            Self::Project(project) => open2d::render_png_with(project.as_ref(), frame, overrides),
            Self::Package(package) => open2d::render_png_with(package.as_ref(), frame, overrides),
        }
    }

    fn size(&self) -> (u32, u32) {
        match self {
            Self::Project(project) => (Stage::stage_width(project.as_ref()), Stage::stage_height(project.as_ref())),
            Self::Package(package) => (Stage::stage_width(package.as_ref()), Stage::stage_height(package.as_ref())),
        }
    }
}

fn stage_from_request(request: &Value) -> Result<RenderStage> {
    if let Some(project) = request.get("project") {
        let project = if let Some(text) = project.as_str() {
            open2d::Project::open(text).map_err(map_error)?
        }
        else {
            let parsed: open2d::Project = serde_json::from_value(project.clone())
                .map_err(|error| Error::invalid_input(format!("project: {error}")))?;
            if parsed.schema != open2d::PROJECT_SCHEMA {
                return Err(Error::invalid_input(format!(
                    "unsupported project schema `{}`",
                    parsed.schema
                )));
            }
            open2d::model::validate_stage(&parsed).map_err(map_error)?;
            parsed
        };
        return Ok(RenderStage::Project(Box::new(project)));
    }
    if let Some(package) = request.get("package") {
        let package = if let Some(text) = package.as_str() {
            RuntimePackage::open(text).map_err(map_error)?
        }
        else {
            let parsed: RuntimePackage = serde_json::from_value(package.clone())
                .map_err(|error| Error::invalid_input(format!("package: {error}")))?;
            if parsed.schema != open2d::PACKAGE_SCHEMA {
                return Err(Error::invalid_input(format!(
                    "unsupported runtime package schema `{}`",
                    parsed.schema
                )));
            }
            open2d::model::validate_stage(&parsed).map_err(map_error)?;
            parsed
        };
        return Ok(RenderStage::Package(Box::new(package)));
    }
    Err(Error::invalid_input("render request needs `project` or `package`"))
}

/// Library version used by `@wae/open-2d`.
#[function]
fn version() -> Result<String> {
    Ok(env!("CARGO_PKG_VERSION").to_owned())
}

/// Build provenance of this binary.
#[object]
struct BuildInfo {
    version: String,
    source_rev: String,
    dirty: bool,
    profile: String,
}

/// Build provenance of this binary: crate version and source revision.
#[function(js_name = "build")]
fn build() -> Result<BuildInfo> {
    Ok(BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        source_rev: env!("OPEN2D_SOURCE_REV").to_owned(),
        dirty: env!("OPEN2D_SOURCE_DIRTY") == "true",
        profile: if cfg!(debug_assertions) { "debug" } else { "release" }.to_owned(),
    })
}

/// Executes one JSON command envelope and returns JSON result text.
#[function]
fn command(request: String) -> Result<String> {
    open2d::execute(&request).map_err(map_error)
}

/// Renders one root frame and answers `{ width, height, pngBase64 }`.
#[function(js_name = "renderPng")]
fn render_png(request: String) -> Result<String> {
    let parsed = parse_value(&request)?;
    let stage = stage_from_request(&parsed)?;
    let frame = parsed
        .get("frame")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::invalid_input("render request needs integer `frame`"))?;
    let frame = u32::try_from(frame).map_err(|_| Error::invalid_input("frame is outside the u32 range"))?;
    let overrides: open2d::EvalOverrides = match parsed.get("overrides") {
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| Error::invalid_input(format!("overrides: {error}")))?,
        None => open2d::EvalOverrides::default(),
    };
    let png = stage.render_png_with(frame, &overrides).map_err(map_error)?;
    let (width, height) = stage.size();
    let answer = json!({ "width": width, "height": height, "pngBase64": encode_base64(&png) });
    Ok(answer.to_string())
}

register_module![version, build, command, render_png];
