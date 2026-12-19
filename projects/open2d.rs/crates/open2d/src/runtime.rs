//! Published runtime playback: side-effect-free sampling, forward events and clicks.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Open2dError;
use crate::eval::{FrameTable, HitResult, child_frame, evaluate, hit_test};
use crate::model::{ComponentDef, Element, HitAction, RuntimePackage, Stage, TimelineEvent, validate_stage};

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
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self { cursor: 0.0, emitted: BTreeSet::new(), log: Vec::new() }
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

    /// Root-local frame at the current cursor.
    pub fn frame(&self, package: &RuntimePackage) -> u32 {
        Self::frame_at(package, self.cursor)
    }

    /// Loop cycle at the current cursor.
    pub fn cycle(&self, package: &RuntimePackage) -> i64 {
        Self::cycle_at(package, self.cursor)
    }

    /// Evaluates one root frame purely, without touching cursor or log.
    pub fn evaluate(&self, package: &RuntimePackage, frame: u32) -> Result<FrameTable, Open2dError> {
        evaluate(package, frame)
    }

    /// Evaluates one frame purely; a companion for scrubbing.
    pub fn scrub(&self, package: &RuntimePackage, frame: f64) -> Result<FrameTable, Open2dError> {
        if !frame.is_finite() {
            return Err(Open2dError::invalid_input("scrub frame must be finite"));
        }
        let local = frame.max(0.0).floor() as u32;
        evaluate(package, local)
    }

    /// Moves the cursor without emitting any external event.
    pub fn seek(&mut self, package: &RuntimePackage, frame: f64) -> Result<FrameTable, Open2dError> {
        validate_package(package)?;
        if !frame.is_finite() {
            return Err(Open2dError::invalid_input("seek frame must be finite"));
        }
        let duration = package.duration_frames as f64;
        let clamped = if package.loops { frame.max(0.0) } else { frame.clamp(0.0, duration) };
        self.cursor = clamped;
        self.emitted.clear();
        evaluate(package, self.frame(package))
    }

    /// Advances forward and returns events whose occurrences lie in `(last, now]`.
    ///
    /// Backward movement behaves like a seek and emits nothing. Events are
    /// de-duplicated by `(event id, cycle)` identity so a loop seam never
    /// repeats the same occurrence across step boundaries.
    pub fn advance(&mut self, package: &RuntimePackage, to: f64) -> Result<Vec<EmittedEvent>, Open2dError> {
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
        let root = package
            .component(package.stage_root())
            .ok_or_else(|| Open2dError::invalid_scene("root component missing"))?;
        let mut occurrences: Vec<PendingOccurrence> = Vec::new();
        for (index, event) in root.events.iter().enumerate() {
            let frame = event.frame as f64;
            if loops {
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
        let scan_end = if loops { to.floor() as i64 } else { (to.floor() as i64).min(duration as i64 - 1) };
        if scan_end >= scan_start {
            for global_frame in scan_start..=scan_end {
                let root_local = Self::frame_at(package, global_frame as f64);
                let cycle = Self::cycle_at(package, global_frame as f64);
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
        hit_test(package, self.frame(package), x, y)
    }

    /// Clicks one stage point; a jump hit region moves the cursor without emitting events.
    pub fn click(&mut self, package: &RuntimePackage, x: f32, y: f32) -> Result<ClickResult, Open2dError> {
        validate_package(package)?;
        let hit = self.hit_test(package, x, y)?;
        let mut jumped = false;
        if let Some(result) = &hit
            && let HitAction::Jump { .. } = &result.action
        {
            if let Some(target) = result.target_frame {
                let duration = package.duration_frames.max(1);
                let target = target.min(duration - 1);
                let new_cursor = if package.loops {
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

/// Validates a runtime package against the same stage invariants as a project.
pub fn validate_package(package: &RuntimePackage) -> Result<(), Open2dError> {
    if package.schema != crate::model::PACKAGE_SCHEMA {
        return Err(Open2dError::invalid_scene(format!(
            "unsupported runtime package schema `{}`; expected `{}`",
            package.schema,
            crate::model::PACKAGE_SCHEMA
        )));
    }
    validate_stage(package)
}
