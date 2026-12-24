//! JSON command surface shared by native hosts and tests.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::Open2dError;
use crate::correspondence::CorrespondenceProbe;
use crate::draworder::{analyze_draw_order, DrawNode, DrawOrderConstraint};
use crate::eval::{EvalOverrides, ResolvedUvMesh, evaluate, evaluate_with, hit_test_with};
use crate::pathmotion::PathMotion;
use crate::model::{
    BitmapAsset, ComponentDef, Element, FrameLabel, HitRegion, Layer, LayerDeformer, Mask, MeshDef, PACKAGE_SCHEMA,
    PROJECT_SCHEMA, Project, ProjectCreateOptions, RuntimePackage, TimelineEvent, Tween, WardrobeItem, WardrobeSlot,
    WardrobeSlotDef, validate_stage,
};
use crate::publish::PublishOptions;
use crate::runtime::{RuntimeCheckpoint, RuntimeState, validate_package};
use crate::session::{ReadScope, Session, SessionStore, instance_outfit, list_selection};

fn req_str<'a>(value: &'a Value, key: &str) -> Result<&'a str, Open2dError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Open2dError::invalid_input(format!("missing string field `{key}`")))
}

fn opt_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn req_u32(value: &Value, key: &str) -> Result<u32, Open2dError> {
    let number = value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| Open2dError::invalid_input(format!("missing integer field `{key}`")))?;
    u32::try_from(number).map_err(|_| Open2dError::invalid_input(format!("field `{key}` is outside the u32 range")))
}

fn opt_u32(value: &Value, key: &str) -> Result<Option<u32>, Open2dError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(entry) => {
            let number = entry
                .as_u64()
                .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` must be an integer")))?;
            u32::try_from(number).map(Some).map_err(|_| Open2dError::invalid_input(format!("field `{key}` is outside the u32 range")))
        }
    }
}

fn opt_u64(value: &Value, key: &str) -> Result<Option<u64>, Open2dError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(entry) => entry
            .as_u64()
            .map(Some)
            .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` must be an integer"))),
    }
}

fn req_u64(value: &Value, key: &str) -> Result<u64, Open2dError> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| Open2dError::invalid_input(format!("missing integer field `{key}`")))
}

fn req_f64(value: &Value, key: &str) -> Result<f64, Open2dError> {
    value
        .get(key)
        .and_then(Value::as_f64)
        .ok_or_else(|| Open2dError::invalid_input(format!("missing numeric field `{key}`")))
}

fn req_f32_array4(value: &Value, key: &str) -> Result<[f32; 4], Open2dError> {
    let array = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| Open2dError::invalid_input(format!("missing array field `{key}`")))?;
    if array.len() != 4 {
        return Err(Open2dError::invalid_input(format!("field `{key}` must have 4 elements")));
    }
    let mut out = [0.0_f32; 4];
    for (index, entry) in array.iter().enumerate() {
        out[index] = entry
            .as_f64()
            .map(|number| number as f32)
            .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` element {index} must be numeric")))?;
    }
    Ok(out)
}

fn req_f32_pair(value: &Value, key: &str) -> Result<[f32; 2], Open2dError> {
    let array = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| Open2dError::invalid_input(format!("missing array field `{key}`")))?;
    if array.len() != 2 {
        return Err(Open2dError::invalid_input(format!("field `{key}` must have 2 elements")));
    }
    let mut out = [0.0_f32; 2];
    for (index, entry) in array.iter().enumerate() {
        out[index] = entry
            .as_f64()
            .map(|number| number as f32)
            .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` element {index} must be numeric")))?;
    }
    Ok(out)
}

fn opt_f32_array4(value: &Value, key: &str) -> Result<Option<[f32; 4]>, Open2dError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(entry) => {
            let array = entry
                .as_array()
                .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` must be an array")))?;
            if array.len() != 4 {
                return Err(Open2dError::invalid_input(format!("field `{key}` must have 4 elements")));
            }
            let mut out = [0.0_f32; 4];
            for (index, item) in array.iter().enumerate() {
                out[index] = item
                    .as_f64()
                    .map(|number| number as f32)
                    .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` element {index} must be numeric")))?;
            }
            Ok(Some(out))
        }
    }
}

fn opt_u32_pair(value: &Value, key: &str) -> Result<Option<[u32; 2]>, Open2dError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(entry) => {
            let array = entry
                .as_array()
                .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` must be an array")))?;
            if array.len() != 2 {
                return Err(Open2dError::invalid_input(format!("field `{key}` must have 2 elements")));
            }
            let start = array[0]
                .as_u64()
                .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` start must be an integer")))?;
            let end = array[1]
                .as_u64()
                .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` end must be an integer")))?;
            Ok(Some([
                u32::try_from(start).map_err(|_| Open2dError::invalid_input(format!("field `{key}` start is outside the u32 range")))?,
                u32::try_from(end).map_err(|_| Open2dError::invalid_input(format!("field `{key}` end is outside the u32 range")))?,
            ]))
        }
    }
}

fn req_u8_array4(value: &Value, key: &str) -> Result<[u8; 4], Open2dError> {
    let array = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| Open2dError::invalid_input(format!("missing array field `{key}`")))?;
    if array.len() != 4 {
        return Err(Open2dError::invalid_input(format!("field `{key}` must have 4 elements")));
    }
    let mut out = [0_u8; 4];
    for (index, entry) in array.iter().enumerate() {
        out[index] = entry
            .as_u64()
            .and_then(|number| u8::try_from(number).ok())
            .ok_or_else(|| Open2dError::invalid_input(format!("field `{key}` element {index} must be a u8")))?;
    }
    Ok(out)
}

/// Minimal standard base64 encoder for PNG answer payloads.
fn base64_encode(bytes: &[u8]) -> String {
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
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn parse_field<T: DeserializeOwned>(value: &Value, key: &str) -> Result<T, Open2dError> {
    let entry = value
        .get(key)
        .ok_or_else(|| Open2dError::invalid_input(format!("missing field `{key}`")))?;
    serde_json::from_value(entry.clone()).map_err(|error| Open2dError::invalid_input(format!("field `{key}`: {error}")))
}

fn parse_optional_field<T: DeserializeOwned>(value: &Value, key: &str) -> Result<Option<T>, Open2dError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(entry) => serde_json::from_value(entry.clone())
            .map(Some)
            .map_err(|error| Open2dError::invalid_input(format!("field `{key}`: {error}"))),
    }
}

fn parse_project_value(value: &Value) -> Result<Project, Open2dError> {
    if let Some(text) = value.as_str() {
        return Project::open(text);
    }
    let project: Project = serde_json::from_value(value.clone())
        .map_err(|error| Open2dError::invalid_scene(format!("project json: {error}")))?;
    if project.schema != PROJECT_SCHEMA {
        return Err(Open2dError::invalid_scene(format!(
            "unsupported project schema `{}`; expected `{PROJECT_SCHEMA}`",
            project.schema
        )));
    }
    validate_stage(&project)?;
    Ok(project)
}

fn project_field(request: &Value) -> Result<Project, Open2dError> {
    let entry = request
        .get("project")
        .ok_or_else(|| Open2dError::invalid_input("missing field `project`"))?;
    parse_project_value(entry)
}

fn parse_package_value(value: &Value) -> Result<RuntimePackage, Open2dError> {
    if let Some(text) = value.as_str() {
        return RuntimePackage::open(text);
    }
    let package: RuntimePackage = serde_json::from_value(value.clone())
        .map_err(|error| Open2dError::invalid_scene(format!("runtime package json: {error}")))?;
    if package.schema != PACKAGE_SCHEMA {
        return Err(Open2dError::incompatible(format!(
            "unsupported runtime package schema `{}`; expected `{PACKAGE_SCHEMA}`",
            package.schema
        )));
    }
    validate_package(&package)?;
    Ok(package)
}

fn package_field(request: &Value) -> Result<RuntimePackage, Open2dError> {
    let entry = request
        .get("package")
        .ok_or_else(|| Open2dError::invalid_input("missing field `package`"))?;
    parse_package_value(entry)
}

fn state_field(request: &Value) -> Result<RuntimeState, Open2dError> {
    let entry = request
        .get("state")
        .ok_or_else(|| Open2dError::invalid_input("missing field `state`"))?;
    serde_json::from_value(entry.clone()).map_err(|error| Open2dError::invalid_input(format!("field `state`: {error}")))
}

fn session_field(request: &Value) -> Result<Session, Open2dError> {
    let entry = request
        .get("session")
        .ok_or_else(|| Open2dError::invalid_input("missing field `session`"))?;
    serde_json::from_value(entry.clone()).map_err(|error| Open2dError::invalid_input(format!("field `session`: {error}")))
}

/// Process-global resident session registry, the single authoritative owner
/// of sessions opened through the resident command surface.
fn resident_store() -> &'static Mutex<SessionStore> {
    static STORE: OnceLock<Mutex<SessionStore>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(SessionStore::default()))
}

fn resident_handle(request: &Value) -> Result<(u64, u64), Open2dError> {
    let handle = req_u64(request, "handle")?;
    let generation = req_u64(request, "generation")?;
    Ok((handle, generation))
}

fn ticket_field(request: &Value) -> Result<crate::session::ObservationTicket, Open2dError> {
    let entry = request
        .get("ticket")
        .ok_or_else(|| Open2dError::invalid_input("missing field `ticket`"))?;
    serde_json::from_value(entry.clone()).map_err(|error| Open2dError::invalid_input(format!("field `ticket`: {error}")))
}

fn summary(project: &Project) -> Value {
    let layers: usize = project.components.iter().map(|component| component.layers.len()).sum();
    let elements: usize = project.components.iter().map(|component| component.elements.len()).sum();
    let labels: usize = project.components.iter().map(|component| component.labels.len()).sum();
    let events: usize = project.components.iter().map(|component| component.events.len()).sum();
    let hit_regions: usize = project.components.iter().map(|component| component.hit_regions.len()).sum();
    json!({
        "name": project.name,
        "revision": project.revision,
        "width": project.width,
        "height": project.height,
        "fps": project.fps,
        "durationFrames": project.duration_frames,
        "loops": project.loops,
        "root": project.root,
        "components": project.components.len(),
        "assets": project.assets.len(),
        "layers": layers,
        "elements": elements,
        "labels": labels,
        "events": events,
        "hitRegions": hit_regions,
        "wardrobeItems": project.wardrobe.items.len(),
    })
}

fn apply_edit<F>(mut project: Project, base: Option<u32>, edit: F) -> Result<Value, Open2dError>
where
    F: FnOnce(&mut Project) -> Result<(), Open2dError>,
{
    if let Some(base) = base
        && base != project.revision
    {
        return Err(Open2dError::stale(format!(
            "project revision {} does not match base revision {base}",
            project.revision
        )));
    }
    let revision = project
        .revision
        .checked_add(1)
        .ok_or_else(|| Open2dError::internal("project revision overflow"))?;
    edit(&mut project)?;
    project.revision = revision;
    validate_stage(&project)?;
    Ok(json!({ "project": project, "revision": project.revision }))
}

/// Executes one JSON command and returns the JSON result text.
pub fn execute(request_json: &str) -> Result<String, Open2dError> {
    let request: Value =
        serde_json::from_str(request_json).map_err(|error| Open2dError::invalid_input(format!("request json: {error}")))?;
    let cmd = req_str(&request, "cmd")?;
    let result = match cmd {
        "version" => json!({ "version": crate::version() }),
        "project.create" => {
            let options = ProjectCreateOptions {
                name: opt_str(&request, "name").unwrap_or_default().to_owned(),
                width: req_u32(&request, "width")?,
                height: req_u32(&request, "height")?,
                fps: req_u32(&request, "fps")?,
                duration_frames: req_u32(&request, "durationFrames")?,
                loops: request.get("loops").and_then(Value::as_bool).unwrap_or(false),
            };
            let project = Project::create(options)?;
            json!({ "project": project })
        }
        "project.open" => {
            let text = req_str(&request, "json")?;
            let project = Project::open(text)?;
            let info = summary(&project);
            json!({ "project": project, "summary": info })
        }
        "project.save" => {
            let project = project_field(&request)?;
            json!({ "json": project.save()? })
        }
        "project.summary" => {
            let project = project_field(&request)?;
            json!({ "summary": summary(&project) })
        }
        "project.publish" => {
            let project = project_field(&request)?;
            json!({ "package": project.publish() })
        }
        "project.validatePublish" => {
            let project = project_field(&request)?;
            let options = PublishOptions {
                start_frame: opt_u32(&request, "startFrame")?.unwrap_or(0),
                end_frame: opt_u32(&request, "endFrame")?.unwrap_or(project.duration_frames),
            };
            json!({ "report": project.validate_publish(&options)? })
        }
        "project.evaluate" => {
            let project = project_field(&request)?;
            let frame = req_u32(&request, "frame")?;
            let overrides: EvalOverrides = parse_optional_field(&request, "overrides")?.unwrap_or_default();
            json!({ "table": evaluate_with(&project, frame, &overrides)? })
        }
        "project.hitTest" => {
            let project = project_field(&request)?;
            let frame = req_u32(&request, "frame")?;
            let overrides: EvalOverrides = parse_optional_field(&request, "overrides")?.unwrap_or_default();
            let x = req_f64(&request, "x")? as f32;
            let y = req_f64(&request, "y")? as f32;
            json!({ "hit": hit_test_with(&project, frame, &overrides, x, y)? })
        }
        "project.addComponent" => {
            let project = project_field(&request)?;
            let component: ComponentDef = parse_field(&request, "component")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                if project.components.iter().any(|entry| entry.id == component.id) {
                    return Err(Open2dError::invalid_input(format!("component `{}` already exists", component.id)));
                }
                project.components.push(component);
                Ok(())
            })?
        }
        "project.addAsset" => {
            let project = project_field(&request)?;
            let asset: BitmapAsset = parse_field(&request, "asset")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                if project.assets.iter().any(|entry| entry.id == asset.id) {
                    return Err(Open2dError::invalid_input(format!("asset `{}` already exists", asset.id)));
                }
                project.assets.push(asset);
                Ok(())
            })?
        }
        "project.addElement" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let element: Element = parse_field(&request, "element")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                if target.elements.iter().any(|entry| entry.id() == element.id()) {
                    return Err(Open2dError::invalid_input(format!("element `{}` already exists", element.id())));
                }
                target.elements.push(element);
                Ok(())
            })?
        }
        "project.addLayer" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let layer: Layer = parse_field(&request, "layer")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                if target.layers.iter().any(|entry| entry.id == layer.id) {
                    return Err(Open2dError::invalid_input(format!("layer `{}` already exists", layer.id)));
                }
                target.layers.push(layer);
                Ok(())
            })?
        }
        "project.setLayerFrame" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let layer_id = req_str(&request, "layer")?.to_owned();
            let frame = req_u32(&request, "frame")?;
            let element = match request.get("element") {
                None | Some(Value::Null) => None,
                Some(Value::String(id)) => Some(id.clone()),
                Some(_) => return Err(Open2dError::invalid_input("field `element` must be a string or null")),
            };
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                if frame >= target.duration_frames {
                    return Err(Open2dError::invalid_input(format!(
                        "frame {frame} is outside component `{component}` duration {}",
                        target.duration_frames
                    )));
                }
                if let Some(element_id) = &element
                    && target.element(element_id).is_none()
                {
                    return Err(Open2dError::not_found(format!(
                        "element `{element_id}` does not exist in component `{component}`"
                    )));
                }
                let layer = target
                    .layers
                    .iter_mut()
                    .find(|layer| layer.id == layer_id)
                    .ok_or_else(|| Open2dError::not_found(format!("layer `{layer_id}` does not exist in `{component}`")))?;
                let length = layer.frames.len().max(frame as usize + 1);
                layer.frames.resize(length, None);
                layer.frames[frame as usize] = element;
                Ok(())
            })?
        }
        "project.setLayerTween" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let layer_id = req_str(&request, "layer")?.to_owned();
            let tween: Option<Tween> = parse_optional_field(&request, "tween")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                let layer = target
                    .layers
                    .iter_mut()
                    .find(|layer| layer.id == layer_id)
                    .ok_or_else(|| Open2dError::not_found(format!("layer `{layer_id}` does not exist in `{component}`")))?;
                layer.tween = tween;
                Ok(())
            })?
        }
        "project.setLayerMask" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let layer_id = req_str(&request, "layer")?.to_owned();
            let mask: Option<Mask> = parse_optional_field(&request, "mask")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                let layer = target
                    .layers
                    .iter_mut()
                    .find(|layer| layer.id == layer_id)
                    .ok_or_else(|| Open2dError::not_found(format!("layer `{layer_id}` does not exist in `{component}`")))?;
                layer.mask = mask;
                Ok(())
            })?
        }
        "project.setLayerDeformers" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let layer_id = req_str(&request, "layer")?.to_owned();
            let deformers: Vec<LayerDeformer> = parse_field(&request, "deformers")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                let layer = target
                    .layers
                    .iter_mut()
                    .find(|layer| layer.id == layer_id)
                    .ok_or_else(|| Open2dError::not_found(format!("layer `{layer_id}` does not exist in `{component}`")))?;
                layer.deformers = deformers;
                Ok(())
            })?
        }
        "project.setLayerMesh" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let layer_id = req_str(&request, "layer")?.to_owned();
            let mesh: Option<MeshDef> = parse_optional_field(&request, "mesh")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                let layer = target
                    .layers
                    .iter_mut()
                    .find(|layer| layer.id == layer_id)
                    .ok_or_else(|| Open2dError::not_found(format!("layer `{layer_id}` does not exist in `{component}`")))?;
                layer.deformers = mesh.into_iter().map(|mesh| LayerDeformer::Mesh { mesh }).collect();
                Ok(())
            })?
        }
        "project.addLabel" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let label: FrameLabel = parse_field(&request, "label")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                if target.labels.iter().any(|entry| entry.name == label.name) {
                    return Err(Open2dError::invalid_input(format!("label `{}` already exists", label.name)));
                }
                target.labels.push(label);
                Ok(())
            })?
        }
        "project.addEvent" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let event: TimelineEvent = parse_field(&request, "event")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                if target.events.iter().any(|entry| entry.id == event.id) {
                    return Err(Open2dError::invalid_input(format!("event `{}` already exists", event.id)));
                }
                target.events.push(event);
                Ok(())
            })?
        }
        "project.addHitRegion" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let region: HitRegion = parse_field(&request, "region")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                if target.hit_regions.iter().any(|entry| entry.id == region.id) {
                    return Err(Open2dError::invalid_input(format!("hit region `{}` already exists", region.id)));
                }
                target.hit_regions.push(region);
                Ok(())
            })?
        }
        "project.addWardrobeItem" => {
            let project = project_field(&request)?;
            let item: WardrobeItem = parse_field(&request, "item")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                if project.wardrobe.items.iter().any(|entry| entry.id == item.id) {
                    return Err(Open2dError::invalid_input(format!("wardrobe item `{}` already exists", item.id)));
                }
                project.wardrobe.items.push(item);
                Ok(())
            })?
        }
        "project.setWardrobeSlots" => {
            let project = project_field(&request)?;
            let component = req_str(&request, "component")?.to_owned();
            let slots: Vec<WardrobeSlotDef> = parse_field(&request, "slots")?;
            let default_outfit: Option<BTreeMap<WardrobeSlot, Option<String>>> = parse_optional_field(&request, "defaultOutfit")?;
            let base = opt_u32(&request, "baseRevision")?;
            apply_edit(project, base, |project| {
                let target = project.component_mut(&component)?;
                target.wardrobe_slots = slots;
                if let Some(defaults) = default_outfit {
                    target.default_outfit = defaults;
                }
                Ok(())
            })?
        }
        "runtime.create" => {
            let package = package_field(&request)?;
            let state = RuntimeState::from_package(&package)?;
            json!({ "state": state })
        }
        "runtime.evaluate" => {
            let package = package_field(&request)?;
            let frame = req_u32(&request, "frame")?;
            let table = match request.get("state") {
                None | Some(Value::Null) => evaluate(&package, frame)?,
                Some(_) => state_field(&request)?.evaluate(&package, frame)?,
            };
            json!({ "table": table })
        }
        "runtime.equipOutfit" => {
            let package = package_field(&request)?;
            let mut state = state_field(&request)?;
            let instance = req_str(&request, "instance")?;
            let slot = WardrobeSlot::parse(req_str(&request, "slot")?)?;
            let item = opt_str(&request, "item");
            state.equip_outfit(&package, instance, slot, item)?;
            json!({ "state": state })
        }
        "runtime.unequipOutfit" => {
            let package = package_field(&request)?;
            let mut state = state_field(&request)?;
            let instance = req_str(&request, "instance")?;
            let slot = WardrobeSlot::parse(req_str(&request, "slot")?)?;
            state.unequip_outfit(&package, instance, slot)?;
            json!({ "state": state })
        }
        "runtime.setParameter" => {
            let package = package_field(&request)?;
            let mut state = state_field(&request)?;
            let instance = req_str(&request, "instance")?;
            let name = req_str(&request, "name")?;
            let value = req_f64(&request, "value")? as f32;
            state.set_parameter(&package, instance, name, value)?;
            json!({ "state": state })
        }
        "runtime.destroy" => {
            let mut state = state_field(&request)?;
            state.destroy()?;
            json!({ "state": state })
        }
        "runtime.advance" => {
            let package = package_field(&request)?;
            let mut state = state_field(&request)?;
            let to = req_f64(&request, "to")?;
            let events = state.advance(&package, to)?;
            json!({ "state": state, "events": events })
        }
        "runtime.seek" => {
            let package = package_field(&request)?;
            let mut state = state_field(&request)?;
            let frame = req_f64(&request, "frame")?;
            let table = state.seek(&package, frame)?;
            json!({ "state": state, "table": table, "frame": state.frame(&package), "cycle": state.cycle(&package) })
        }
        "runtime.scrub" => {
            let package = package_field(&request)?;
            let frame = req_f64(&request, "frame")?;
            let table = match request.get("state") {
                Some(Value::Null) | None => {
                    if !frame.is_finite() {
                        return Err(Open2dError::invalid_input("scrub frame must be finite"));
                    }
                    evaluate(&package, frame.max(0.0).floor() as u32)?
                }
                Some(_) => state_field(&request)?.scrub(&package, frame)?,
            };
            json!({ "table": table })
        }
        "runtime.hitTest" => {
            let package = package_field(&request)?;
            let state = state_field(&request)?;
            let x = req_f64(&request, "x")? as f32;
            let y = req_f64(&request, "y")? as f32;
            let hit = state.hit_test(&package, x, y)?;
            json!({ "hit": hit, "frame": state.frame(&package), "cycle": state.cycle(&package) })
        }
        "runtime.click" => {
            let package = package_field(&request)?;
            let mut state = state_field(&request)?;
            let x = req_f64(&request, "x")? as f32;
            let y = req_f64(&request, "y")? as f32;
            let result = state.click(&package, x, y)?;
            json!({ "state": state, "result": result })
        }
        "runtime.info" => {
            let package = package_field(&request)?;
            let state = state_field(&request)?;
            if state.destroyed {
                return Err(Open2dError::destroyed("runtime instance has been destroyed"));
            }
            json!({
                "position": state.position(),
                "frame": state.frame(&package),
                "cycle": state.cycle(&package),
                "log": state.log,
                "outfits": state.outfits,
                "parameters": state.parameters,
                "destroyed": state.destroyed,
                "disabled": state.disabled,
            })
        }
        "runtime.eventLog" => {
            let state = state_field(&request)?;
            json!({ "log": state.log })
        }
        "runtime.disable" => {
            let mut state = state_field(&request)?;
            state.disable()?;
            json!({ "state": state })
        }
        "runtime.enable" => {
            let mut state = state_field(&request)?;
            state.enable()?;
            json!({ "state": state })
        }
        "runtime.checkpoint" => {
            let state = state_field(&request)?;
            json!({ "checkpoint": state.checkpoint() })
        }
        "runtime.restore" => {
            let mut state = state_field(&request)?;
            let checkpoint = parse_field::<RuntimeCheckpoint>(&request, "checkpoint")?;
            state.restore(checkpoint)?;
            json!({ "state": state })
        }
        "session.create" => {
            let project = project_field(&request)?;
            let playhead = match request.get("playhead") {
                None | Some(Value::Null) => 0.0,
                Some(_) => req_f64(&request, "playhead")?,
            };
            let selection = opt_str(&request, "selection").map(str::to_owned);
            let session = Session::create(project, playhead, selection)?;
            json!({ "session": session })
        }
        "session.seek" => {
            let mut session = session_field(&request)?;
            let frame = req_f64(&request, "frame")?;
            session.seek(frame)?;
            json!({ "session": session })
        }
        "session.select" => {
            let mut session = session_field(&request)?;
            let requested = match request.get("instance") {
                None | Some(Value::Null) => None,
                Some(_) => Some(req_str(&request, "instance")?.to_owned()),
            };
            let entry = session.select(requested)?;
            json!({ "session": session, "entry": entry })
        }
        "session.listSelection" => {
            let session = session_field(&request)?;
            json!({ "entries": list_selection(&session.project) })
        }
        "session.frameOutfit" => {
            let session = session_field(&request)?;
            let instance = req_str(&request, "instance")?;
            let frame = opt_u32(&request, "frame")?.unwrap_or(session.playhead.max(0.0).floor() as u32);
            json!({ "outfit": session.frame_outfit_at(instance, frame)? })
        }
        "session.hitTest" => {
            let session = session_field(&request)?;
            let scope = ReadScope::from_option(opt_str(&request, "scope"))?;
            let frame = req_u32(&request, "frame")?;
            let x = req_f64(&request, "x")? as f32;
            let y = req_f64(&request, "y")? as f32;
            json!({ "hit": session.hit_test_scope(scope, frame, x, y)? })
        }
        "session.renderPng" => {
            let session = session_field(&request)?;
            let scope = ReadScope::from_option(opt_str(&request, "scope"))?;
            let frame = req_u32(&request, "frame")?;
            let png = session.render_png_scope(scope, frame)?;
            let base64 = base64_encode(&png);
            json!({ "pngBase64": base64 })
        }
        "session.setProject" => {
            let mut session = session_field(&request)?;
            let project = project_field(&request)?;
            session.set_project(project)?;
            json!({ "session": session })
        }
        "session.beginWardrobe" => {
            let mut session = session_field(&request)?;
            let instance = req_str(&request, "instance")?;
            let outfit = session.begin_wardrobe(instance)?;
            json!({ "session": session, "outfit": outfit })
        }
        "session.equip" => {
            let mut session = session_field(&request)?;
            let slot = WardrobeSlot::parse(req_str(&request, "slot")?)?;
            let item = req_str(&request, "item")?;
            let outfit = session.equip(slot, item)?;
            json!({ "session": session, "outfit": outfit })
        }
        "session.unequip" => {
            let mut session = session_field(&request)?;
            let slot = WardrobeSlot::parse(req_str(&request, "slot")?)?;
            let outfit = session.unequip(slot)?;
            json!({ "session": session, "outfit": outfit })
        }
        "session.equipAt" => {
            let mut session = session_field(&request)?;
            let slot = WardrobeSlot::parse(req_str(&request, "slot")?)?;
            let item = req_str(&request, "item")?;
            let frame = req_u32(&request, "frame")?;
            let end = opt_u32(&request, "end")?;
            let outfit = session.equip_at(frame, end, slot, item)?;
            json!({ "session": session, "outfit": outfit })
        }
        "session.unequipAt" => {
            let mut session = session_field(&request)?;
            let slot = WardrobeSlot::parse(req_str(&request, "slot")?)?;
            let frame = req_u32(&request, "frame")?;
            let end = opt_u32(&request, "end")?;
            let outfit = session.unequip_at(frame, end, slot)?;
            json!({ "session": session, "outfit": outfit })
        }
        "session.undo" => {
            let mut session = session_field(&request)?;
            session.undo()?;
            json!({ "session": session })
        }
        "session.redo" => {
            let mut session = session_field(&request)?;
            session.redo()?;
            json!({ "session": session })
        }
        "session.previewWardrobe" => {
            let session = session_field(&request)?;
            json!({ "preview": session.preview_wardrobe()? })
        }
        "session.handFixReport" => {
            let session = session_field(&request)?;
            let instance = req_str(&request, "instance")?;
            let fix = req_str(&request, "fix")?;
            let scope = ReadScope::from_option(opt_str(&request, "scope"))?;
            json!({ "report": session.hand_fix_report_scope(instance, fix, scope)? })
        }
        "session.cancelWardrobe" => {
            let mut session = session_field(&request)?;
            let token = opt_u64(&request, "token")?;
            let outfit = session.cancel_wardrobe_token(token)?;
            json!({ "session": session, "outfit": outfit })
        }
        "session.commitWardrobe" => {
            let mut session = session_field(&request)?;
            let token = opt_u64(&request, "token")?;
            let outfit = session.commit_wardrobe_token(token)?;
            json!({ "session": session, "outfit": outfit })
        }
        "session.evaluate" => {
            let session = session_field(&request)?;
            let scope = ReadScope::from_option(opt_str(&request, "scope"))?;
            let frame = opt_u32(&request, "frame")?.unwrap_or(session.playhead.max(0.0).floor() as u32);
            json!({ "table": session.frame_table_scope(scope, frame)? })
        }
        "session.info" => {
            let session = session_field(&request)?;
            json!({
                "playhead": session.playhead,
                "selection": session.selection,
                "revision": session.project.revision,
                "pending": session.pending.is_some(),
                "canUndo": session.can_undo(),
                "canRedo": session.can_redo(),
            })
        }
        "session.project" => {
            let session = session_field(&request)?;
            json!({ "project": session.project })
        }
        "wardrobe.outfit" => {
            let project = project_field(&request)?;
            let instance = req_str(&request, "instance")?;
            json!({ "outfit": instance_outfit(&project, instance)? })
        }
        "resident.open" => {
            let project = project_field(&request)?;
            let playhead = match request.get("playhead") {
                None | Some(Value::Null) => 0.0,
                Some(_) => req_f64(&request, "playhead")?,
            };
            let selection = opt_str(&request, "selection").map(str::to_owned);
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let handle = store.open(project, playhead, selection)?;
            let session = store.get(handle, 1)?;
            json!({ "handle": handle, "generation": session.generation, "revision": session.project.revision })
        }
        "resident.close" => {
            let (handle, generation) = resident_handle(&request)?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            store.close(handle, generation)?;
            json!({ "closed": true, "count": store.len(), "nextHandle": store.next_handle() })
        }
        "resident.info" => {
            let (handle, generation) = resident_handle(&request)?;
            let store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get(handle, generation)?;
            json!({
                "handle": session.handle,
                "generation": session.generation,
                "revision": session.project.revision,
                "playhead": session.playhead,
                "selection": session.selection,
                "pending": session.pending.is_some(),
                "count": store.len(),
                "nextHandle": store.next_handle(),
            })
        }
        "resident.explain" => {
            let (handle, generation) = resident_handle(&request)?;
            let instance = req_str(&request, "instance")?;
            let frame = opt_u32(&request, "frame")?.unwrap_or(0);
            let store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            json!({ "explain": store.explain(handle, generation, instance, frame)? })
        }
        "resident.plan" => {
            let (handle, generation) = resident_handle(&request)?;
            let instance = req_str(&request, "instance")?;
            let store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            json!({ "plan": store.plan(handle, generation, instance)? })
        }
        "resident.ticket" => {
            let (handle, generation) = resident_handle(&request)?;
            let scope = ReadScope::from_option(opt_str(&request, "scope"))?;
            let frame = req_u32(&request, "frame")?;
            let store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            json!({ "ticket": store.issue_ticket(handle, generation, scope, frame)? })
        }
        "resident.begin" => {
            let (handle, generation) = resident_handle(&request)?;
            let instance = req_str(&request, "instance")?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            let outfit = session.begin_wardrobe(instance)?;
            json!({ "generation": session.generation, "outfit": outfit })
        }
        "resident.equip" => {
            let (handle, generation) = resident_handle(&request)?;
            let slot = WardrobeSlot::parse(req_str(&request, "slot")?)?;
            let item = req_str(&request, "item")?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            let outfit = session.equip(slot, item)?;
            json!({ "generation": session.generation, "outfit": outfit })
        }
        "resident.equipAt" => {
            let (handle, generation) = resident_handle(&request)?;
            let slot = WardrobeSlot::parse(req_str(&request, "slot")?)?;
            let item = req_str(&request, "item")?;
            let frame = req_u32(&request, "frame")?;
            let end = opt_u32(&request, "end")?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            let outfit = session.equip_at(frame, end, slot, item)?;
            json!({ "generation": session.generation, "outfit": outfit })
        }
        "resident.preview" => {
            let (handle, generation) = resident_handle(&request)?;
            let store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get(handle, generation)?;
            json!({ "preview": session.preview_wardrobe()? })
        }
        "resident.cancel" => {
            let (handle, generation) = resident_handle(&request)?;
            let token = opt_u64(&request, "token")?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            let outfit = session.cancel_wardrobe_token(token)?;
            json!({ "generation": session.generation, "outfit": outfit })
        }
        "resident.commit" => {
            let (handle, generation) = resident_handle(&request)?;
            let token = opt_u64(&request, "token")?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            let outfit = session.commit_wardrobe_token(token)?;
            json!({ "generation": session.generation, "revision": session.project.revision, "outfit": outfit })
        }
        "resident.undo" => {
            let (handle, generation) = resident_handle(&request)?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            session.undo()?;
            json!({ "generation": session.generation, "revision": session.project.revision })
        }
        "resident.redo" => {
            let (handle, generation) = resident_handle(&request)?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            session.redo()?;
            json!({ "generation": session.generation, "revision": session.project.revision })
        }
        "resident.beginPatch" => {
            let (handle, generation) = resident_handle(&request)?;
            let instance = req_str(&request, "instance")?;
            let start = req_u32(&request, "start")?;
            let end = req_u32(&request, "end")?;
            let base_ref = req_str(&request, "baseRef")?;
            let scope = crate::patch::PatchScope::from_option(opt_str(&request, "scope"))?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            session.begin_patch(instance, start, end, base_ref, scope)?;
            json!({ "generation": session.generation, "token": session.pending_patch.as_ref().map(|txn| txn.token) })
        }
        "resident.setPatchMarker" => {
            let (handle, generation) = resident_handle(&request)?;
            let rect = req_f32_array4(&request, "rect")?;
            let color = req_u8_array4(&request, "color")?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            session.set_patch_marker(rect, color)?;
            json!({ "generation": session.generation })
        }
        "resident.patchPreview" => {
            let (handle, generation) = resident_handle(&request)?;
            let store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get(handle, generation)?;
            json!({ "plan": session.patch_preview()? })
        }
        "resident.commitPatch" => {
            let (handle, generation) = resident_handle(&request)?;
            let token = opt_u64(&request, "token")?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            let plan = session.commit_patch_token(token)?;
            json!({ "generation": session.generation, "revision": session.project.revision, "plan": plan })
        }
        "resident.cancelPatch" => {
            let (handle, generation) = resident_handle(&request)?;
            let token = opt_u64(&request, "token")?;
            let mut store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get_mut(handle, generation)?;
            session.cancel_patch_token(token)?;
            json!({ "generation": session.generation })
        }
        "resident.patchExplain" => {
            let (handle, generation) = resident_handle(&request)?;
            let instance = req_str(&request, "instance")?;
            let frame = req_u32(&request, "frame")?;
            let store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get(handle, generation)?;
            json!({ "explain": session.patch_explain(instance, frame)? })
        }
        "resident.audioTrack" => {
            let (handle, generation) = resident_handle(&request)?;
            let sample_rate = opt_u32(&request, "sampleRate")?.unwrap_or(48_000);
            let store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            let session = store.get(handle, generation)?;
            json!({ "track": session.audio_track(sample_rate) })
        }
        "resident.observe" => {
            let ticket = ticket_field(&request)?;
            let kind = req_str(&request, "kind")?;
            let store = resident_store().lock().map_err(|error| Open2dError::internal(format!("resident store lock: {error}")))?;
            match kind {
                "table" => json!({ "table": store.observe_table(&ticket)? }),
                "hit" => {
                    let x = req_f64(&request, "x")? as f32;
                    let y = req_f64(&request, "y")? as f32;
                    json!({ "hit": store.observe_hit(&ticket, x, y)? })
                }
                "fix" => {
                    let instance = req_str(&request, "instance")?;
                    let fix = req_str(&request, "fix")?;
                    json!({ "report": store.observe_fix(&ticket, instance, fix)? })
                }
                other => return Err(Open2dError::invalid_input(format!("unknown observe kind `{other}`"))),
            }
        }
        "correspondence.probe" => {
            let mode = req_str(&request, "mode")?;
            let point = req_f32_pair(&request, "point")?;
            let frame = req_u32(&request, "frame")?;
            let element_box = req_f32_array4(&request, "elementBox")?;
            let clip_box = opt_f32_array4(&request, "clipBox")?;
            let pending_range = opt_u32_pair(&request, "pendingRange")?;
            let mesh = parse_optional_field::<ResolvedUvMesh>(&request, "mesh")?;
            let mut probe = match mode {
                "stage-fixed" => CorrespondenceProbe {
                    mode: crate::correspondence::BindingMode::StageFixed,
                    element_box,
                    clip_box,
                    mapping: None,
                    pending_range,
                },
                "clip-following" => match mesh {
                    Some(mesh) => CorrespondenceProbe::clip_following(&mesh, element_box, clip_box),
                    None => CorrespondenceProbe::missing_mapping(element_box),
                },
                other => {
                    return Err(Open2dError::invalid_input(format!("unknown correspondence mode `{other}`")));
                }
            };
            if let Some(range) = pending_range {
                probe = probe.with_pending_range(range);
            }
            let result = probe.probe(point, frame);
            json!({ "result": result })
        }
        "drawOrder.analyze" => {
            let nodes = parse_field::<Vec<DrawNode>>(&request, "nodes")?;
            let constraints = parse_field::<Vec<DrawOrderConstraint>>(&request, "constraints")?;
            let duration = req_u32(&request, "duration")?;
            let analysis = analyze_draw_order(&nodes, &constraints, duration);
            json!({ "analysis": analysis })
        }
        "pathMotion.evaluate" => {
            let points = parse_field::<Vec<[f32; 2]>>(&request, "points")?;
            let t = req_f64(&request, "t")?;
            let position = PathMotion::new(points).evaluate(t as f32);
            json!({ "position": position })
        }
        other => return Err(Open2dError::invalid_input(format!("unknown command `{other}`"))),
    };
    Ok(serde_json::to_string(&result)?)
}
