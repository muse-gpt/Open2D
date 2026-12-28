//! Published runtime playback: side-effect-free sampling, forward events and clicks.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Open2dError;
use crate::eval::{EvalOverrides, FrameTable, HitResult, child_frame, hit_test_with};
use crate::model::{
    ComponentDef, Element, HitAction, RuntimePackage, Stage, TimelineEvent, WardrobeSlot, validate_stage,
};
use crate::wardrobe::validate_assignment;

const EVENT_EPSILON: f64 = 1e-9;

/// One external event delivered while advancing forward.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmittedEvent {
    /// Stable event id.
    pub id: String,
    /// Event name delivered to hosts.
    pub name: String,
    /// Root-local frame declared on the timeline.
    pub frame: u32,
    /// Instance path when the event comes from a nested component instance.
    #[serde(default)]
    pub instance: Option<String>,
    /// Loop cycle that produced this occurrence.
    pub cycle: i64,
    /// Global root frame position of the occurrence.
    pub at: f64,
    /// Global occurrence time in seconds.
    pub time: f64,
    /// Optional host payload.
    #[serde(default)]
    pub payload: Option<Value>,
}

/// Active labeled clip range on a runtime instance. While set, `frame`/`cycle`/`advance`
/// operate inside `[start, end)` and wrap back to `start` every `end - start` frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeClip {
    /// FrameLabel name currently playing.
    pub label: String,
    /// Inclusive clip start root frame.
    pub start: u32,
    /// Exclusive clip end root frame.
    pub end: u32,
}

impl RuntimeClip {
    /// Clip length in frames (always >= 1).
    pub fn len(&self) -> u32 {
        self.end.saturating_sub(self.start).max(1)
    }

    /// Whether the clip range contains no frames.
    pub fn is_empty(&self) -> bool {
        self.end <= self.start
    }
}

/// Serializable playback state of one runtime instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeState {
    /// Global cursor in root frames; grows past the duration when looping.
    pub cursor: f64,
    /// Event identities `(event id, cycle)` already delivered since the last seek.
    #[serde(default)]
    pub emitted: BTreeSet<(String, i64)>,
    /// Ordered external event log since runtime creation.
    #[serde(default)]
    pub log: Vec<EmittedEvent>,
    /// Runtime outfit assignments per instance path, layered over authored assignments.
    #[serde(default)]
    pub outfits: BTreeMap<String, BTreeMap<WardrobeSlot, Option<String>>>,
    /// Runtime parameter values per instance path.
    #[serde(default)]
    pub parameters: BTreeMap<String, BTreeMap<String, f32>>,
    /// Active named skin per instance path.
    #[serde(default)]
    pub skins: BTreeMap<String, String>,
    /// Active labeled clip range, when a host called `play_label`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<RuntimeClip>,
    /// Whether this instance has been destroyed.
    #[serde(default)]
    pub destroyed: bool,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            cursor: 0.0,
            emitted: BTreeSet::new(),
            log: Vec::new(),
            outfits: BTreeMap::new(),
            parameters: BTreeMap::new(),
            skins: BTreeMap::new(),
            clip: None,
            destroyed: false,
        }
    }
}

/// Outcome of a runtime click.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClickResult {
    /// Hit region under the point, if any.
    pub hit: Option<HitResult>,
    /// Whether a jump action moved the cursor.
    pub jumped: bool,
    /// Global cursor position after the click.
    pub position: f64,
    /// Root-local frame after the click.
    pub frame: u32,
    /// Loop cycle after the click.
    pub cycle: i64,
}

impl RuntimeState {
    /// Creates a fresh runtime state at frame zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a fresh runtime state after validating the package.
    pub fn from_package(package: &RuntimePackage) -> Result<Self, Open2dError> {
        validate_package(package)?;
        Ok(Self::new())
    }

    /// Global cursor in root frames.
    pub fn position(&self) -> f64 {
        self.cursor
    }

    /// Whether this instance has been destroyed.
    pub fn is_destroyed(&self) -> bool {
        self.destroyed
    }

    fn ensure_alive(&self) -> Result<(), Open2dError> {
        if self.destroyed {
            Err(Open2dError::destroyed("runtime instance has been destroyed"))
        }
        else {
            Ok(())
        }
    }

    /// Destroys this runtime instance. Shared packages and other instances stay valid.
    pub fn destroy(&mut self) -> Result<(), Open2dError> {
        self.destroyed = true;
        Ok(())
    }

    fn overrides(&self) -> EvalOverrides {
        EvalOverrides {
            parameters: BTreeMap::new(),
            instance_parameters: self.parameters.clone(),
            outfits: self.outfits.clone(),
            skins: self.skins.clone(),
            ..Default::default()
        }
    }

    fn instance_component(&self, package: &RuntimePackage, instance: &str) -> Result<String, Open2dError> {
        validate_package(package)?;
        if instance == package.stage_root() {
            return Ok(package.stage_root().to_owned());
        }
        let segments: Vec<&str> = instance.split('/').filter(|segment| !segment.is_empty()).collect();
        if segments.len() < 2 || segments[0] != package.stage_root() {
            return Err(Open2dError::not_found(format!(
                "instance path `{instance}` must start with `{}/` and name an instance",
                package.stage_root()
            )));
        }
        let mut current = package.stage_root().to_owned();
        for (index, segment) in segments.iter().enumerate().skip(1) {
            let component = package
                .component(&current)
                .ok_or_else(|| Open2dError::not_found(format!("component `{current}` does not exist")))?;
            let element = component
                .elements
                .iter()
                .find(|element| element.id() == *segment)
                .ok_or_else(|| Open2dError::not_found(format!("instance `{segment}` does not exist in `{current}`")))?;
            let Element::Instance { component: next, .. } = element else {
                return Err(Open2dError::invalid_input(format!(
                    "element `{segment}` in `{current}` is not an instance"
                )));
            };
            if index + 1 == segments.len() {
                return Ok(next.clone());
            }
            current = next.clone();
        }
        Err(Open2dError::not_found(format!("instance path `{instance}` does not name an instance")))
    }

    /// Switches one outfit slot on a runtime instance without resetting cursor, events or logs.
    pub fn equip_outfit(
        &mut self,
        package: &RuntimePackage,
        instance: &str,
        slot: WardrobeSlot,
        item: Option<&str>,
    ) -> Result<(), Open2dError> {
        self.ensure_alive()?;
        let component_id = self.instance_component(package, instance)?;
        let component = package
            .component(&component_id)
            .ok_or_else(|| Open2dError::not_found(format!("component `{component_id}` does not exist")))?;
        if !component.wardrobe_slots.iter().any(|def| def.slot == slot) {
            return Err(Open2dError::invalid_input(format!(
                "component `{component_id}` does not declare wardrobe slot `{}`",
                slot.as_str()
            )));
        }
        validate_assignment(slot, item, &package.wardrobe.items)?;
        self.outfits
            .entry(instance.to_owned())
            .or_default()
            .insert(slot, item.map(str::to_owned));
        Ok(())
    }

    /// Switches the active named skin on a runtime instance without resetting cursor, events or logs.
    pub fn set_skin(&mut self, package: &RuntimePackage, instance: &str, skin: &str) -> Result<(), Open2dError> {
        self.ensure_alive()?;
        let component_id = self.instance_component(package, instance)?;
        let component = package
            .component(&component_id)
            .ok_or_else(|| Open2dError::not_found(format!("component `{component_id}` does not exist")))?;
        let available = component.skin_names();
        if !available.iter().any(|name| name == skin) {
            return Err(Open2dError::invalid_input_candidates(
                format!("component `{component_id}` has no skin `{skin}`"),
                available,
            ));
        }
        self.skins.insert(instance.to_owned(), skin.to_owned());
        Ok(())
    }

    /// Sets one runtime parameter on an instance without resetting cursor, events or logs.
    pub fn set_parameter(
        &mut self,
        package: &RuntimePackage,
        instance: &str,
        name: &str,
        value: f32,
    ) -> Result<(), Open2dError> {
        self.ensure_alive()?;
        let component_id = self.instance_component(package, instance)?;
        let component = package
            .component(&component_id)
            .ok_or_else(|| Open2dError::not_found(format!("component `{component_id}` does not exist")))?;
        let declared = component
            .parametric
            .as_ref()
            .and_then(|parametric| parametric.parameters.iter().find(|parameter| parameter.id == name));
        if declared.is_none() {
            return Err(Open2dError::invalid_input(format!(
                "component `{component_id}` has no parameter `{name}`"
            )));
        }
        if !value.is_finite() {
            return Err(Open2dError::invalid_input(format!("parameter `{name}` value must be finite")));
        }
        self.parameters.entry(instance.to_owned()).or_default().insert(name.to_owned(), value);
        Ok(())
    }

    /// Clears one runtime outfit slot override on an instance.
    pub fn unequip_outfit(
        &mut self,
        package: &RuntimePackage,
        instance: &str,
        slot: WardrobeSlot,
    ) -> Result<(), Open2dError> {
        self.equip_outfit(package, instance, slot, None)
    }

    /// Root-local frame at one cursor position.
    pub fn frame_at(package: &RuntimePackage, cursor: f64) -> u32 {
        let duration = package.duration_frames.max(1);
        if package.loops {
            let local = cursor.rem_euclid(duration as f64);
            (local.floor() as u32) % duration
        }
        else {
            let clamped = cursor.clamp(0.0, duration as f64);
            (clamped.floor() as u32).min(duration - 1)
        }
    }

    /// Loop cycle at one cursor position.
    pub fn cycle_at(package: &RuntimePackage, cursor: f64) -> i64 {
        if package.loops {
            let duration = package.duration_frames.max(1) as f64;
            (cursor / duration).floor() as i64
        }
        else {
            0
        }
    }

    /// Root-local frame and cycle at one cursor position, honoring an active clip range.
    fn cursor_place(&self, package: &RuntimePackage, cursor: f64) -> (u32, i64) {
        if let Some(clip) = &self.clip {
            let len = clip.len() as f64;
            let relative = cursor - clip.start as f64;
            let cycle = (relative / len).floor() as i64;
            let local = relative.rem_euclid(len).floor() as u32;
            (clip.start + local.min(clip.len() - 1), cycle)
        } else {
            (Self::frame_at(package, cursor), Self::cycle_at(package, cursor))
        }
    }

    /// Root-local frame at the current cursor.
    pub fn frame(&self, package: &RuntimePackage) -> u32 {
        self.cursor_place(package, self.cursor).0
    }

    /// Loop cycle at the current cursor.
    pub fn cycle(&self, package: &RuntimePackage) -> i64 {
        self.cursor_place(package, self.cursor).1
    }

    /// Starts looping one labeled clip (`[label.frame, next label or duration)`) from its start frame.
    pub fn play_label(&mut self, package: &RuntimePackage, label: &str) -> Result<FrameTable, Open2dError> {
        self.ensure_alive()?;
        validate_package(package)?;
        let root = package
            .component(package.stage_root())
            .ok_or_else(|| Open2dError::invalid_scene("root component missing"))?;
        let start = root
            .labels
            .iter()
            .find(|entry| entry.name == label)
            .map(|entry| entry.frame)
            .ok_or_else(|| Open2dError::not_found(format!("runtime label `{label}` does not exist on the root component")))?;
        let duration = package.duration_frames.max(1);
        let end = root
            .labels
            .iter()
            .filter(|entry| entry.frame > start && entry.frame < duration)
            .map(|entry| entry.frame)
            .min()
            .unwrap_or(duration);
        if start >= end || start >= duration {
            return Err(Open2dError::invalid_input(format!(
                "runtime label `{label}` frame {start} does not define a non-empty clip inside duration {duration}"
            )));
        }
        self.clip = Some(RuntimeClip { label: label.to_owned(), start, end });
        self.cursor = f64::from(start);
        self.emitted.clear();
        crate::eval::evaluate_with(package, start, &self.overrides())
    }

    /// Stops labeled-clip looping without moving the cursor; the whole package timeline applies again.
    pub fn clear_clip(&mut self, package: &RuntimePackage) -> Result<FrameTable, Open2dError> {
        self.ensure_alive()?;
        validate_package(package)?;
        self.clip = None;
        let frame = self.frame(package);
        crate::eval::evaluate_with(package, frame, &self.overrides())
    }

    /// Evaluates one root frame purely, without touching cursor or log.
    pub fn evaluate(&self, package: &RuntimePackage, frame: u32) -> Result<FrameTable, Open2dError> {
        self.ensure_alive()?;
        crate::eval::evaluate_with(package, frame, &self.overrides())
    }

    /// Evaluates one frame purely; a companion for scrubbing.
    pub fn scrub(&self, package: &RuntimePackage, frame: f64) -> Result<FrameTable, Open2dError> {
        self.ensure_alive()?;
        if !frame.is_finite() {
            return Err(Open2dError::invalid_input("scrub frame must be finite"));
        }
        let local = frame.max(0.0).floor() as u32;
        crate::eval::evaluate_with(package, local, &self.overrides())
    }

    /// Moves the cursor without emitting any external event.
    pub fn seek(&mut self, package: &RuntimePackage, frame: f64) -> Result<FrameTable, Open2dError> {
        self.ensure_alive()?;
        validate_package(package)?;
        if !frame.is_finite() {
            return Err(Open2dError::invalid_input("seek frame must be finite"));
        }
        let duration = package.duration_frames as f64;
        let clamped = if let Some(clip) = &self.clip {
            let start = f64::from(clip.start);
            start + (frame - start).max(0.0)
        } else if package.loops {
            frame.max(0.0)
        } else {
            frame.clamp(0.0, duration)
        };
        self.cursor = clamped;
        self.emitted.clear();
        crate::eval::evaluate_with(package, self.frame(package), &self.overrides())
    }

    /// Advances forward and returns events whose occurrences lie in `(last, now]`.
    ///
    /// Backward movement behaves like a seek and emits nothing. Events are
    /// de-duplicated by `(event id, cycle)` identity so a loop seam never
    /// repeats the same occurrence across step boundaries.
    pub fn advance(&mut self, package: &RuntimePackage, to: f64) -> Result<Vec<EmittedEvent>, Open2dError> {
        self.ensure_alive()?;
        validate_package(package)?;
        if !to.is_finite() {
            return Err(Open2dError::invalid_input("advance target must be finite"));
        }
        if to < self.cursor {
            self.seek(package, to)?;
            return Ok(Vec::new());
        }
        let from = self.cursor;
        if (to - from).abs() <= f64::EPSILON {
            return Ok(Vec::new());
        }
        let duration = package.duration_frames.max(1) as f64;
        let fps = package.fps.max(1) as f64;
        let loops = package.loops;
        let clip = self.clip.clone();
        let root = package
            .component(package.stage_root())
            .ok_or_else(|| Open2dError::invalid_scene("root component missing"))?;
        let mut occurrences: Vec<PendingOccurrence> = Vec::new();
        for (index, event) in root.events.iter().enumerate() {
            let frame = event.frame as f64;
            if let Some(clip) = &clip {
                if event.frame < clip.start || event.frame >= clip.end {
                    continue;
                }
                let len = clip.len() as f64;
                let phase = clip.start as f64 + f64::from(event.frame - clip.start);
                let c_min = (((from - phase) / len).floor() as i64 + 1).max(0);
                let c_max = ((to - phase) / len).floor() as i64;
                if c_max < c_min {
                    continue;
                }
                for cycle in c_min..=c_max {
                    let at = cycle as f64 * len + phase;
                    if at > from + EVENT_EPSILON && at <= to + EVENT_EPSILON {
                        occurrences.push(PendingOccurrence {
                            at,
                            order: index,
                            cycle,
                            identity: (event.id.clone(), cycle),
                            event: event.clone(),
                            instance: None,
                        });
                    }
                }
            } else if loops {
                let c_min = (((from - frame) / duration).floor() as i64 + 1).max(0);
                let c_max = ((to - frame) / duration).floor() as i64;
                if c_max < c_min {
                    continue;
                }
                for cycle in c_min..=c_max {
                    let at = cycle as f64 * duration + frame;
                    if at > from + EVENT_EPSILON && at <= to + EVENT_EPSILON {
                        occurrences.push(PendingOccurrence {
                            at,
                            order: index,
                            cycle,
                            identity: (event.id.clone(), cycle),
                            event: event.clone(),
                            instance: None,
                        });
                    }
                }
            }
            else {
                let at = frame;
                if at > from + EVENT_EPSILON && at <= to + EVENT_EPSILON {
                    occurrences.push(PendingOccurrence {
                        at,
                        order: index,
                        cycle: 0,
                        identity: (event.id.clone(), 0),
                        event: event.clone(),
                        instance: None,
                    });
                }
            }
        }
        // Nested component events are evaluated on integer global frames crossed
        // by this step. Each occurrence is identified by its instance path and
        // global frame so step boundaries and loop seams never repeat it.
        let scan_start = (from.floor() as i64) + 1;
        let scan_end = if loops || clip.is_some() { to.floor() as i64 } else { (to.floor() as i64).min(duration as i64 - 1) };
        if scan_end >= scan_start {
            for global_frame in scan_start..=scan_end {
                let (root_local, cycle) = self.cursor_place(package, global_frame as f64);
                let mut nested = Vec::new();
                collect_nested_events(package, root, root_local, package.stage_root(), &mut nested, 0);
                for (offset, (path, event)) in nested.into_iter().enumerate() {
                    let identity = (format!("{path}:{}", event.id), global_frame);
                    occurrences.push(PendingOccurrence {
                        at: global_frame as f64,
                        order: 1000 + offset,
                        cycle,
                        identity,
                        event,
                        instance: Some(path),
                    });
                }
            }
        }
        occurrences.sort_by(|a, b| {
            a.at.partial_cmp(&b.at).unwrap_or(std::cmp::Ordering::Equal).then(a.order.cmp(&b.order))
        });
        let mut delivered = Vec::new();
        for occurrence in occurrences {
            if !self.emitted.insert(occurrence.identity) {
                continue;
            }
            let emitted = EmittedEvent {
                id: occurrence.event.id.clone(),
                name: occurrence.event.name.clone(),
                frame: occurrence.event.frame,
                instance: occurrence.instance,
                cycle: occurrence.cycle,
                at: occurrence.at,
                time: occurrence.at / fps,
                payload: occurrence.event.payload.clone(),
            };
            self.log.push(emitted.clone());
            delivered.push(emitted);
        }
        self.cursor = to;
        Ok(delivered)
    }

    /// Hit tests one stage point at the current cursor frame.
    pub fn hit_test(&self, package: &RuntimePackage, x: f32, y: f32) -> Result<Option<HitResult>, Open2dError> {
        self.ensure_alive()?;
        hit_test_with(package, self.frame(package), &self.overrides(), x, y)
    }

    /// Clicks one stage point; a jump hit region moves the cursor without emitting events.
    pub fn click(&mut self, package: &RuntimePackage, x: f32, y: f32) -> Result<ClickResult, Open2dError> {
        self.ensure_alive()?;
        validate_package(package)?;
        let hit = self.hit_test(package, x, y)?;
        let mut jumped = false;
        if let Some(result) = &hit
            && let HitAction::Jump { .. } = &result.action
        {
            if let Some(target) = result.target_frame {
                let duration = package.duration_frames.max(1);
                let target = target.min(duration - 1);
                let new_cursor = if let Some(clip) = &self.clip {
                    if target >= clip.start && target < clip.end {
                        let len = f64::from(clip.len());
                        let cycle = ((self.cursor - f64::from(clip.start)) / len).floor().max(0.0) as i64;
                        cycle as f64 * len + f64::from(target)
                    } else {
                        self.clip = None;
                        target as f64
                    }
                } else if package.loops {
                    let cycle = self.cycle(package).max(0);
                    cycle as f64 * duration as f64 + target as f64
                }
                else {
                    target as f64
                };
                self.cursor = new_cursor;
                self.emitted.clear();
                jumped = true;
            }
        }
        Ok(ClickResult {
            hit,
            jumped,
            position: self.cursor,
            frame: self.frame(package),
            cycle: self.cycle(package),
        })
    }
}

struct PendingOccurrence {
    at: f64,
    order: usize,
    cycle: i64,
    identity: (String, i64),
    event: TimelineEvent,
    instance: Option<String>,
}

fn collect_nested_events(
    package: &RuntimePackage,
    component: &ComponentDef,
    local_frame: u32,
    path: &str,
    out: &mut Vec<(String, TimelineEvent)>,
    depth: usize,
) {
    if depth > 32 {
        return;
    }
    for element in &component.elements {
        let Element::Instance { id, component: child_id, time_offset, .. } = element else {
            continue;
        };
        let Some(child) = package.component(child_id) else {
            continue;
        };
        let child_path = format!("{path}/{id}");
        let mapped = child_frame(local_frame, component.fps, child, *time_offset);
        for event in &child.events {
            if event.frame == mapped {
                out.push((child_path.clone(), event.clone()));
            }
        }
        collect_nested_events(package, child, mapped, &child_path, out, depth + 1);
    }
}

/// Validates a runtime package against the same stage invariants as a project,
/// plus package version, action range and required capability checks.
pub fn validate_package(package: &RuntimePackage) -> Result<(), Open2dError> {
    if package.schema != crate::model::PACKAGE_SCHEMA {
        return Err(Open2dError::incompatible(format!(
            "unsupported runtime package schema `{}`; expected `{}`",
            package.schema,
            crate::model::PACKAGE_SCHEMA
        )));
    }
    if let Some([start, end]) = package.action_range
        && (start >= end || end > package.duration_frames)
    {
        return Err(Open2dError::incompatible(format!(
            "runtime package action range [{start}, {end}) is invalid for duration {}",
            package.duration_frames
        )));
    }
    for capability in &package.required_capabilities {
        if !crate::publish::SUPPORTED_CAPABILITIES.contains(&capability.as_str()) {
            return Err(Open2dError::incompatible(format!(
                "runtime package requires unsupported capability `{capability}`"
            )));
        }
    }
    validate_stage(package)?;
    for component in &package.components {
        for (slot, item) in &component.default_outfit {
            let Some(item_id) = item else {
                continue;
            };
            let Some(entry) = package.wardrobe_item(item_id) else {
                return Err(Open2dError::missing_dependency(format!(
                    "component `{}` default outfit references missing wardrobe item `{item_id}`",
                    component.id
                )));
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
    Ok(())
}
