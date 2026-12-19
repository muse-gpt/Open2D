//! Boneless parametric components: semantic parameters, key shapes, combined
//! corrections, view domains and per-view piece coverage.

use std::collections::{BTreeMap, BTreeSet};

use geometry::Affine2;
use serde::{Deserialize, Serialize};

use crate::Open2dError;
use crate::eval::FrameDiagnostic;
use crate::model::{ComponentDef, ParametricDef, ParametricLayerDef, ParameterTrack, TrackInterpolation};

const EPSILON: f32 = 1e-6;

/// Resolved rotation node in layer-local coordinates.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResolvedParametricNode {
    pub id: String,
    pub pivot: [f32; 2],
    pub rotation: f32,
    pub offset: [f32; 2],
    pub local_matrix: Affine2,
}

/// Resolved parametric state of one layer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResolvedParametricLayer {
    pub element: Option<String>,
    pub nodes: Vec<ResolvedParametricNode>,
    pub grid: Option<Vec<[f32; 2]>>,
}

/// Resolved parametric state of one component instance at one frame.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ParametricResolution {
    pub parameters: BTreeMap<String, f32>,
    pub view: Option<String>,
    pub layers: BTreeMap<String, ResolvedParametricLayer>,
    pub diagnostics: Vec<FrameDiagnostic>,
}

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

fn check_parameter_value(def: &ParametricDef, parameter: &str, value: f32, label: &str) -> Result<(), Open2dError> {
    let Some(entry) = def.parameters.iter().find(|entry| entry.id == parameter) else {
        return Err(Open2dError::invalid_scene(format!("{label} references unknown parameter `{parameter}`")));
    };
    finite(value, label)?;
    if value < entry.min - EPSILON || value > entry.max + EPSILON {
        return Err(Open2dError::invalid_scene(format!(
            "{label} value {value} is outside parameter `{parameter}` range [{}, {}]",
            entry.min, entry.max
        )));
    }
    Ok(())
}

fn check_view_ref(def: &ParametricDef, view: Option<&str>, label: &str) -> Result<(), Open2dError> {
    let Some(view) = view else {
        return Ok(());
    };
    if !def.views.iter().any(|entry| entry.id == view) {
        return Err(Open2dError::invalid_scene(format!("{label} references unknown view `{view}`")));
    }
    Ok(())
}

fn validate_nodes(def: &ParametricDef, layer: &ParametricLayerDef) -> Result<(), Open2dError> {
    let mut node_ids = BTreeSet::new();
    for node in &layer.nodes {
        if node.id.is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "parametric layer `{}` has a rotation node with an empty id",
                layer.layer
            )));
        }
        if !node_ids.insert(node.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "parametric layer `{}` declares node `{}` more than once",
                layer.layer, node.id
            )));
        }
        finite_pair(node.pivot, &format!("parametric layer `{}` node `{}` pivot", layer.layer, node.id))?;
        for key in &node.keys {
            check_parameter_value(
                def,
                &key.parameter,
                key.value,
                &format!("parametric layer `{}` node `{}` key", layer.layer, node.id),
            )?;
            finite(key.rotation, &format!("parametric layer `{}` node `{}` rotation", layer.layer, node.id))?;
            finite_pair(key.offset, &format!("parametric layer `{}` node `{}` offset", layer.layer, node.id))?;
            check_view_ref(def, key.view.as_deref(), &format!("parametric layer `{}` node key", layer.layer))?;
        }
    }
    Ok(())
}

fn validate_grid(def: &ParametricDef, layer: &ParametricLayerDef) -> Result<(), Open2dError> {
    let Some(grid) = &layer.grid else {
        if !layer.grid_keys.is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "parametric layer `{}` declares grid keys without a rest grid",
                layer.layer
            )));
        }
        return Ok(());
    };
    if grid.rest.is_empty() {
        return Err(Open2dError::invalid_scene(format!(
            "parametric layer `{}` rest grid must not be empty",
            layer.layer
        )));
    }
    for (index, point) in grid.rest.iter().enumerate() {
        finite_pair(*point, &format!("parametric layer `{}` grid vertex {index}", layer.layer))?;
    }
    for key in &layer.grid_keys {
        check_parameter_value(def, &key.parameter, key.value, &format!("parametric layer `{}` grid key", layer.layer))?;
        if key.offsets.len() != grid.rest.len() {
            return Err(Open2dError::invalid_scene(format!(
                "parametric layer `{}` grid key has {} offsets but the grid has {} vertices",
                layer.layer,
                key.offsets.len(),
                grid.rest.len()
            )));
        }
        for (index, offset) in key.offsets.iter().enumerate() {
            finite_pair(*offset, &format!("parametric layer `{}` grid offset {index}", layer.layer))?;
        }
        check_view_ref(def, key.view.as_deref(), &format!("parametric layer `{}` grid key", layer.layer))?;
    }
    Ok(())
}

/// Validates one boneless parametric rig against its owning component.
pub fn validate_parametric(component: &ComponentDef, def: &ParametricDef) -> Result<(), Open2dError> {
    if def.parameters.is_empty() {
        return Err(Open2dError::invalid_scene("parametric rig needs at least one parameter"));
    }
    let mut parameter_ids = BTreeSet::new();
    for parameter in &def.parameters {
        if parameter.id.is_empty() {
            return Err(Open2dError::invalid_scene("parametric parameter id must not be empty"));
        }
        if !parameter_ids.insert(parameter.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!("duplicate parametric parameter `{}`", parameter.id)));
        }
        finite(parameter.min, &format!("parameter `{}` min", parameter.id))?;
        finite(parameter.max, &format!("parameter `{}` max", parameter.id))?;
        finite(parameter.neutral, &format!("parameter `{}` neutral", parameter.id))?;
        if parameter.min >= parameter.max {
            return Err(Open2dError::invalid_scene(format!(
                "parameter `{}` min {} must be less than max {}",
                parameter.id, parameter.min, parameter.max
            )));
        }
        if parameter.neutral < parameter.min - EPSILON || parameter.neutral > parameter.max + EPSILON {
            return Err(Open2dError::invalid_scene(format!(
                "parameter `{}` neutral {} is outside [{}, {}]",
                parameter.id, parameter.neutral, parameter.min, parameter.max
            )));
        }
    }
    let mut track_parameters = BTreeSet::new();
    for track in &def.tracks {
        if !parameter_ids.contains(track.parameter.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "parameter track references unknown parameter `{}`",
                track.parameter
            )));
        }
        if !track_parameters.insert(track.parameter.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "parameter `{}` has more than one track",
                track.parameter
            )));
        }
        if track.keys.is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "parameter track `{}` must contain at least one key",
                track.parameter
            )));
        }
        let mut last_frame: Option<u32> = None;
        for key in &track.keys {
            check_parameter_value(
                def,
                &track.parameter,
                key.value,
                &format!("parameter track `{}` key", track.parameter),
            )?;
            if key.frame >= component.duration_frames {
                return Err(Open2dError::invalid_scene(format!(
                    "parameter track `{}` key frame {} is outside duration {}",
                    track.parameter, key.frame, component.duration_frames
                )));
            }
            if let Some(previous) = last_frame
                && key.frame <= previous
            {
                return Err(Open2dError::invalid_scene(format!(
                    "parameter track `{}` keys must be strictly ascending (frame {} after {})",
                    track.parameter, key.frame, previous
                )));
            }
            last_frame = Some(key.frame);
        }
    }
    if !def.views.is_empty() {
        let any_frames = def.views.iter().any(|view| view.frames.is_some());
        let all_frames = def.views.iter().all(|view| view.frames.is_some());
        if any_frames && !all_frames {
            return Err(Open2dError::invalid_scene(
                "parametric views must select either all by `frames` or all by a parameter domain",
            ));
        }
        let frame_mode = all_frames;
        let selector = if frame_mode { String::new() } else { def.views[0].parameter.clone() };
        let mut view_ids = BTreeSet::new();
        for view in &def.views {
            if view.id.is_empty() {
                return Err(Open2dError::invalid_scene("parametric view id must not be empty"));
            }
            if !view_ids.insert(view.id.as_str()) {
                return Err(Open2dError::invalid_scene(format!("duplicate parametric view `{}`", view.id)));
            }
            if !frame_mode && view.parameter != selector {
                return Err(Open2dError::invalid_scene(format!(
                    "parametric view `{}` uses parameter `{}` but the selector parameter is `{selector}`",
                    view.id, view.parameter
                )));
            }
            if !frame_mode {
                let Some(parameter) = def.parameters.iter().find(|entry| entry.id == selector) else {
                    return Err(Open2dError::invalid_scene(format!("view `{}` references unknown parameter `{selector}`", view.id)));
                };
                finite(view.min, &format!("view `{}` min", view.id))?;
                finite(view.max, &format!("view `{}` max", view.id))?;
                if view.min >= view.max {
                    return Err(Open2dError::invalid_scene(format!(
                        "view `{}` min {} must be less than max {}",
                        view.id, view.min, view.max
                    )));
                }
                if view.min < parameter.min - EPSILON || view.max > parameter.max + EPSILON {
                    return Err(Open2dError::invalid_scene(format!(
                        "view `{}` domain [{}, {}] exceeds parameter `{selector}` range [{}, {}]",
                        view.id, view.min, view.max, parameter.min, parameter.max
                    )));
                }
            }
            for required in &view.required {
                if component.layer(&required.layer).is_none() {
                    return Err(Open2dError::invalid_scene(format!(
                        "view `{}` requires unknown layer `{}`",
                        view.id, required.layer
                    )));
                }
                if component.element(&required.element).is_none() {
                    return Err(Open2dError::invalid_scene(format!(
                        "view `{}` requires unknown element `{}`",
                        view.id, required.element
                    )));
                }
                if !parameter_ids.contains(required.parameter.as_str()) {
                    return Err(Open2dError::invalid_scene(format!(
                        "view `{}` required piece references unknown parameter `{}`",
                        view.id, required.parameter
                    )));
                }
            }
        }
        if frame_mode {
            let mut ordered: Vec<_> = def.views.iter().collect();
            ordered.sort_by_key(|view| view.frames.map(|range| range[0]).unwrap_or(0));
            for view in &ordered {
                let [start, end] = view.frames.expect("frame mode checked");
                if start >= end {
                    return Err(Open2dError::invalid_scene(format!(
                        "view `{}` frame range [{}, {}) must be non-empty",
                        view.id, start, end
                    )));
                }
                if end > component.duration_frames {
                    return Err(Open2dError::invalid_scene(format!(
                        "view `{}` frame range [{}, {}) exceeds component duration {}",
                        view.id, start, end, component.duration_frames
                    )));
                }
            }
            if ordered[0].frames.expect("frame mode checked")[0] != 0 {
                return Err(Open2dError::invalid_scene(format!(
                    "view `{}` must start at local frame 0",
                    ordered[0].id
                )));
            }
            for pair in ordered.windows(2) {
                let previous = pair[0].frames.expect("frame mode checked");
                let next = pair[1].frames.expect("frame mode checked");
                if previous[1] != next[0] {
                    return Err(Open2dError::invalid_scene(format!(
                        "view frame ranges `{}` and `{}` must touch without gaps or overlap",
                        pair[0].id, pair[1].id
                    )));
                }
            }
            let last = ordered[ordered.len() - 1];
            if last.frames.expect("frame mode checked")[1] != component.duration_frames {
                return Err(Open2dError::invalid_scene(format!(
                    "view `{}` must end at component duration {}",
                    last.id, component.duration_frames
                )));
            }
        }
        else {
            let mut ordered: Vec<_> = def.views.iter().collect();
            ordered.sort_by(|a, b| a.min.partial_cmp(&b.min).unwrap_or(std::cmp::Ordering::Equal));
            let parameter = def.parameters.iter().find(|entry| entry.id == selector).expect("selector checked");
            if (ordered[0].min - parameter.min).abs() > EPSILON {
                return Err(Open2dError::invalid_scene(format!(
                    "view `{}` must start at parameter `{selector}` minimum {}",
                    ordered[0].id, parameter.min
                )));
            }
            for pair in ordered.windows(2) {
                if (pair[0].max - pair[1].min).abs() > EPSILON {
                    return Err(Open2dError::invalid_scene(format!(
                        "view domains `{}` and `{}` must touch without gaps or overlap",
                        pair[0].id, pair[1].id
                    )));
                }
            }
            let last = ordered[ordered.len() - 1];
            if (last.max - parameter.max).abs() > EPSILON {
                return Err(Open2dError::invalid_scene(format!(
                    "view `{}` must end at parameter `{selector}` maximum {}",
                    last.id, parameter.max
                )));
            }
        }
    }
    let view_ids: BTreeSet<&str> = def.views.iter().map(|view| view.id.as_str()).collect();
    let mut layer_ids = BTreeSet::new();
    for layer in &def.layers {
        if component.layer(&layer.layer).is_none() {
            return Err(Open2dError::invalid_scene(format!(
                "parametric layer `{}` does not exist on the component",
                layer.layer
            )));
        }
        if !layer_ids.insert(layer.layer.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "parametric layer `{}` is declared more than once",
                layer.layer
            )));
        }
        for view in &layer.views {
            if !view_ids.contains(view.as_str()) {
                return Err(Open2dError::invalid_scene(format!(
                    "parametric layer `{}` references unknown view `{view}`",
                    layer.layer
                )));
            }
        }
        for key in &layer.elements {
            check_parameter_value(def, &key.parameter, key.value, &format!("parametric layer `{}` element key", layer.layer))?;
            if component.element(&key.element).is_none() {
                return Err(Open2dError::invalid_scene(format!(
                    "parametric layer `{}` element key references unknown element `{}`",
                    layer.layer, key.element
                )));
            }
            check_view_ref(def, key.view.as_deref(), &format!("parametric layer `{}` element key", layer.layer))?;
        }
        validate_nodes(def, layer)?;
        validate_grid(def, layer)?;
    }
    let mut correction_ids = BTreeSet::new();
    for correction in &def.corrections {
        if correction.id.is_empty() {
            return Err(Open2dError::invalid_scene("parametric correction id must not be empty"));
        }
        if !correction_ids.insert(correction.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!("duplicate parametric correction `{}`", correction.id)));
        }
        if correction.at.is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "parametric correction `{}` needs at least one parameter condition",
                correction.id
            )));
        }
        for (parameter, value) in &correction.at {
            check_parameter_value(def, parameter, *value, &format!("correction `{}`", correction.id))?;
        }
        let Some(layer) = def.layers.iter().find(|layer| layer.layer == correction.layer) else {
            return Err(Open2dError::invalid_scene(format!(
                "parametric correction `{}` references layer `{}` with no parametric definition",
                correction.id, correction.layer
            )));
        };
        if let Some(element) = &correction.element
            && component.element(element).is_none()
        {
            return Err(Open2dError::invalid_scene(format!(
                "parametric correction `{}` references unknown element `{element}`",
                correction.id
            )));
        }
        if !correction.grid_offsets.is_empty() {
            let Some(grid) = &layer.grid else {
                return Err(Open2dError::invalid_scene(format!(
                    "parametric correction `{}` has grid offsets but layer `{}` has no rest grid",
                    correction.id, layer.layer
                )));
            };
            if correction.grid_offsets.len() != grid.rest.len() {
                return Err(Open2dError::invalid_scene(format!(
                    "parametric correction `{}` has {} grid offsets but the grid has {} vertices",
                    correction.id,
                    correction.grid_offsets.len(),
                    grid.rest.len()
                )));
            }
            for (index, offset) in correction.grid_offsets.iter().enumerate() {
                finite_pair(*offset, &format!("correction `{}` grid offset {index}", correction.id))?;
            }
        }
        for node in &correction.nodes {
            if !layer.nodes.iter().any(|entry| entry.id == node.node) {
                return Err(Open2dError::invalid_scene(format!(
                    "parametric correction `{}` references unknown node `{}` on layer `{}`",
                    correction.id, node.node, layer.layer
                )));
            }
            finite(node.rotation, &format!("correction `{}` node rotation", correction.id))?;
            finite_pair(node.offset, &format!("correction `{}` node offset", correction.id))?;
        }
        check_view_ref(def, correction.view.as_deref(), &format!("parametric correction `{}`", correction.id))?;
    }
    Ok(())
}

fn view_compatible(key_view: Option<&str>, active_view: Option<&str>) -> bool {
    match key_view {
        None => true,
        Some(view) => active_view == Some(view),
    }
}

fn node_matrix(pivot: [f32; 2], rotation: f32, offset: [f32; 2]) -> Affine2 {
    Affine2::translate(pivot[0] + offset[0], pivot[1] + offset[1])
        .then(&Affine2::rotate(rotation))
        .then(&Affine2::translate(-pivot[0], -pivot[1]))
}

fn select_view(
    def: &ParametricDef,
    parameters: &BTreeMap<String, f32>,
    local_frame: u32,
) -> Result<Option<String>, Open2dError> {
    if def.views.is_empty() {
        return Ok(None);
    }
    if def.views.iter().all(|view| view.frames.is_some()) {
        for view in &def.views {
            let [start, end] = view.frames.expect("frame mode checked");
            if local_frame >= start && local_frame < end {
                return Ok(Some(view.id.clone()));
            }
        }
        return Err(Open2dError::invalid_scene(format!(
            "no parametric view matches local frame {local_frame} in component `{}`",
            def.views[0].id
        )));
    }
    let selector = def.views[0].parameter.as_str();
    let value = parameters[selector];
    let parameter = def
        .parameters
        .iter()
        .find(|entry| entry.id == selector)
        .ok_or_else(|| Open2dError::internal("parametric selector parameter missing"))?;
    for view in &def.views {
        let at_top = (view.max - parameter.max).abs() <= EPSILON && (value - view.max).abs() <= EPSILON;
        if value >= view.min && (value < view.max || at_top) {
            return Ok(Some(view.id.clone()));
        }
    }
    Err(Open2dError::invalid_scene(format!(
        "no parametric view matches `{selector}` = {value} in component `{}`",
        def.views[0].id
    )))
}

fn check_view_coverage(
    component: &ComponentDef,
    def: &ParametricDef,
    view_id: &str,
    parameters: &BTreeMap<String, f32>,
) -> Result<(), Open2dError> {
    let Some(view) = def.views.iter().find(|entry| entry.id == view_id) else {
        return Ok(());
    };
    for required in &view.required {
        let layer_def = def.layers.iter().find(|layer| layer.layer == required.layer);
        let reason = match layer_def {
            None => Some("layer has no parametric definition".to_owned()),
            Some(layer_def) if !layer_def.views.is_empty() && !layer_def.views.iter().any(|entry| entry == view_id) => {
                Some(format!("layer only covers views [{}]", layer_def.views.join(", ")))
            }
            Some(layer_def) => {
                let static_exposed = component
                    .layer(&required.layer)
                    .map(|layer| layer.frames.iter().any(|slot| slot.as_deref() == Some(required.element.as_str())))
                    .unwrap_or(false);
                let keyed = layer_def
                    .elements
                    .iter()
                    .any(|key| key.element == required.element && view_compatible(key.view.as_deref(), Some(view_id)));
                if static_exposed || keyed {
                    None
                }
                else {
                    Some("element has no exposure or key shape in this view".to_owned())
                }
            }
        };
        if let Some(reason) = reason {
            let parameter_value = parameters.get(&required.parameter).copied().unwrap_or(0.0);
            return Err(Open2dError::missing_piece(format!(
                "missing piece element `{}` for view `{}` on layer `{}` at parameter `{}` = {parameter_value} in component `{}`: {reason}",
                required.element, view_id, required.layer, required.parameter, component.id
            )));
        }
    }
    Ok(())
}

fn sample_track(track: &ParameterTrack, frame: u32) -> f32 {
    let Some(first) = track.keys.first() else {
        return 0.0;
    };
    if frame <= first.frame {
        return first.value;
    }
    let last = track.keys.last().expect("non-empty track");
    if frame >= last.frame {
        return last.value;
    }
    for pair in track.keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if frame >= a.frame && frame <= b.frame {
            return match track.interpolation {
                TrackInterpolation::Step => a.value,
                TrackInterpolation::Linear => {
                    let span = (b.frame - a.frame) as f32;
                    if span <= 0.0 {
                        a.value
                    }
                    else {
                        let t = (frame - a.frame) as f32 / span;
                        a.value + (b.value - a.value) * t
                    }
                }
            };
        }
    }
    last.value
}

fn interpolate_scalar(keys: &[(f32, f32)], value: f32) -> f32 {
    if keys.is_empty() {
        return 0.0;
    }
    if value <= keys[0].0 {
        return keys[0].1;
    }
    let last = keys[keys.len() - 1];
    if value >= last.0 {
        return last.1;
    }
    for pair in keys.windows(2) {
        let (a_value, a_result) = pair[0];
        let (b_value, b_result) = pair[1];
        if value <= b_value {
            let span = (b_value - a_value).max(EPSILON);
            let t = ((value - a_value) / span).clamp(0.0, 1.0);
            return a_result + (b_result - a_result) * t;
        }
    }
    last.1
}

fn interpolate_pair(keys: &[(f32, [f32; 2])], value: f32) -> [f32; 2] {
    let xs: Vec<(f32, f32)> = keys.iter().map(|(at, offset)| (*at, offset[0])).collect();
    let ys: Vec<(f32, f32)> = keys.iter().map(|(at, offset)| (*at, offset[1])).collect();
    [interpolate_scalar(&xs, value), interpolate_scalar(&ys, value)]
}

fn correction_matches(correction: &crate::model::ParametricCorrection, parameters: &BTreeMap<String, f32>) -> bool {
    correction.at.iter().all(|(parameter, expected)| {
        parameters
            .get(parameter)
            .map(|value| (value - expected).abs() <= 1e-4)
            .unwrap_or(false)
    })
}

/// Resolves parameters, active view, layer key shapes and corrections for one
/// component instance. Out-of-range inputs clamp and emit diagnostics; unknown
/// or non-finite inputs and missing per-view coverage return errors.
pub(crate) fn resolve_parametric(
    component: &ComponentDef,
    def: &ParametricDef,
    instance: &str,
    inputs: &BTreeMap<String, f32>,
    local_frame: u32,
) -> Result<ParametricResolution, Open2dError> {
    let mut diagnostics = Vec::new();
    let mut parameters = BTreeMap::new();
    for parameter in &def.parameters {
        let requested = match inputs.get(&parameter.id) {
            Some(value) => {
                if !value.is_finite() {
                    return Err(Open2dError::invalid_input(format!(
                        "parameter `{}` for `{instance}` must be finite, got {value}",
                        parameter.id
                    )));
                }
                *value
            }
            None => match def.tracks.iter().find(|track| track.parameter == parameter.id) {
                Some(track) => sample_track(track, local_frame),
                None => parameter.neutral,
            },
        };
        let clamped = requested.clamp(parameter.min, parameter.max);
        if (requested - clamped).abs() > 1e-6 {
            diagnostics.push(FrameDiagnostic {
                kind: "parameter_clamped".to_owned(),
                instance: instance.to_owned(),
                parameter: Some(parameter.id.clone()),
                requested: Some(requested),
                clamped: Some(clamped),
                message: format!(
                    "parameter `{}` value {requested} clamped to {clamped} within [{}, {}]",
                    parameter.id, parameter.min, parameter.max
                ),
            });
        }
        parameters.insert(parameter.id.clone(), clamped);
    }
    for name in inputs.keys() {
        if !def.parameters.iter().any(|parameter| &parameter.id == name) {
            return Err(Open2dError::invalid_input(format!(
                "unknown parameter `{name}` for parametric component `{}`",
                component.id
            )));
        }
    }
    let active_view = select_view(def, &parameters, local_frame)?;
    if let Some(view) = &active_view {
        check_view_coverage(component, def, view, &parameters)?;
    }
    let active_view_ref = active_view.as_deref();
    let mut layers = BTreeMap::new();
    for layer_def in &def.layers {
        let mut element: Option<String> = None;
        let mut selected: BTreeMap<&str, usize> = BTreeMap::new();
        for (index, key) in layer_def.elements.iter().enumerate() {
            if !view_compatible(key.view.as_deref(), active_view_ref) {
                continue;
            }
            let value = parameters[&key.parameter];
            if key.value <= value + EPSILON {
                match selected.get(key.parameter.as_str()) {
                    Some(&previous) if layer_def.elements[previous].value > key.value => {}
                    _ => {
                        selected.insert(key.parameter.as_str(), index);
                    }
                }
            }
        }
        for (index, key) in layer_def.elements.iter().enumerate() {
            if selected.values().any(|&chosen| chosen == index) {
                element = Some(key.element.clone());
            }
        }
        let mut nodes = Vec::new();
        for node in &layer_def.nodes {
            let mut rotation = 0.0_f32;
            let mut offset = [0.0_f32, 0.0_f32];
            let mut parameter_names: Vec<&str> = Vec::new();
            for key in &node.keys {
                if view_compatible(key.view.as_deref(), active_view_ref) && !parameter_names.contains(&key.parameter.as_str()) {
                    parameter_names.push(key.parameter.as_str());
                }
            }
            for parameter_name in parameter_names {
                let mut keys: Vec<(f32, f32, [f32; 2])> = node
                    .keys
                    .iter()
                    .filter(|key| {
                        key.parameter == parameter_name && view_compatible(key.view.as_deref(), active_view_ref)
                    })
                    .map(|key| (key.value, key.rotation, key.offset))
                    .collect();
                keys.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                let value = parameters[parameter_name];
                let rotations: Vec<(f32, f32)> = keys.iter().map(|(at, rotation, _)| (*at, *rotation)).collect();
                let offsets: Vec<(f32, [f32; 2])> = keys.iter().map(|(at, _, offset)| (*at, *offset)).collect();
                rotation += interpolate_scalar(&rotations, value);
                let contribution = interpolate_pair(&offsets, value);
                offset[0] += contribution[0];
                offset[1] += contribution[1];
            }
            nodes.push(ResolvedParametricNode {
                id: node.id.clone(),
                pivot: node.pivot,
                rotation,
                offset,
                local_matrix: node_matrix(node.pivot, rotation, offset),
            });
        }
        let mut grid: Option<Vec<[f32; 2]>> = layer_def.grid.as_ref().map(|grid| grid.rest.clone());
        if let Some(grid_def) = &layer_def.grid {
            let rest = &grid_def.rest;
            let mut offsets = vec![[0.0_f32, 0.0_f32]; rest.len()];
            let mut parameter_names: Vec<&str> = Vec::new();
            for key in &layer_def.grid_keys {
                if view_compatible(key.view.as_deref(), active_view_ref) && !parameter_names.contains(&key.parameter.as_str()) {
                    parameter_names.push(key.parameter.as_str());
                }
            }
            for parameter_name in parameter_names {
                let mut keys: Vec<(f32, [f32; 2])> = Vec::new();
                let mut per_key: Vec<(f32, Vec<[f32; 2]>)> = layer_def
                    .grid_keys
                    .iter()
                    .filter(|key| {
                        key.parameter == parameter_name && view_compatible(key.view.as_deref(), active_view_ref)
                    })
                    .map(|key| (key.value, key.offsets.clone()))
                    .collect();
                per_key.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                let value = parameters[parameter_name];
                for vertex_index in 0..rest.len() {
                    keys.clear();
                    for (at, offsets) in &per_key {
                        keys.push((*at, offsets[vertex_index]));
                    }
                    let contribution = interpolate_pair(&keys, value);
                    offsets[vertex_index][0] += contribution[0];
                    offsets[vertex_index][1] += contribution[1];
                }
            }
            let points = rest
                .iter()
                .enumerate()
                .map(|(index, point)| [point[0] + offsets[index][0], point[1] + offsets[index][1]])
                .collect();
            grid = Some(points);
        }
        for correction in &def.corrections {
            if correction.layer != layer_def.layer
                || !view_compatible(correction.view.as_deref(), active_view_ref)
                || !correction_matches(correction, &parameters)
            {
                continue;
            }
            if let Some(replacement) = &correction.element {
                element = Some(replacement.clone());
            }
            for node_correction in &correction.nodes {
                if let Some(node) = nodes.iter_mut().find(|node| node.id == node_correction.node) {
                    node.rotation += node_correction.rotation;
                    node.offset[0] += node_correction.offset[0];
                    node.offset[1] += node_correction.offset[1];
                    node.local_matrix = node_matrix(node.pivot, node.rotation, node.offset);
                }
            }
            if !correction.grid_offsets.is_empty()
                && let Some(points) = grid.as_mut()
            {
                for (index, point) in points.iter_mut().enumerate() {
                    point[0] += correction.grid_offsets[index][0];
                    point[1] += correction.grid_offsets[index][1];
                }
            }
        }
        layers.insert(layer_def.layer.clone(), ResolvedParametricLayer { element, nodes, grid });
    }
    Ok(ParametricResolution { parameters, view: active_view, layers, diagnostics })
}

/// Serialized diagnostic shape shared with frame tables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricReport {
    /// Effective parameter values after clamping.
    pub parameters: BTreeMap<String, f32>,
    /// Active view id when the component declares views.
    #[serde(default)]
    pub view: Option<String>,
    /// Diagnostics emitted during resolution.
    #[serde(default)]
    pub diagnostics: Vec<FrameDiagnostic>,
}
