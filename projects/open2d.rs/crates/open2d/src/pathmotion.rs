//! A3: boneless path-driven registration point (49A §2).
//!
//! A movement intent without a skeleton: a registration point travels along a
//! declared polyline by a normalized parameter `t ∈ [0, 1]`, sampled by arc
//! length. A zero-length (degenerate) path cannot supply a position or
//! orientation and is reported as such; it does not fall back to an implicit
//! screen-coordinate guess.

use serde::{Deserialize, Serialize};

const EPSILON: f32 = 1e-6;

/// Evaluation of a path-driven registration point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PathPosition {
    /// Position on the polyline at parameter `t`.
    At {
        /// Evaluated registration-point position.
        position: [f32; 2],
    },
    /// Zero-length path: no position or orientation can be supplied.
    Degenerate,
}

/// A registration-point movement path in registration-point space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathMotion {
    /// Polyline control points in declaration order.
    pub points: Vec<[f32; 2]>,
}

impl PathMotion {
    /// Builds a path from control points.
    pub fn new(points: Vec<[f32; 2]>) -> Self {
        Self { points }
    }

    /// Total polyline arc length.
    #[must_use]
    pub fn length(&self) -> f32 {
        self.points.windows(2).map(|pair| distance(pair[0], pair[1])).sum()
    }

    /// Evaluates the registration point at normalized `t`, clamped to `[0, 1]`.
    /// A path with fewer than two distinct points reports
    /// [`PathPosition::Degenerate`].
    #[must_use]
    pub fn evaluate(&self, t: f32) -> PathPosition {
        if self.points.len() < 2 {
            return PathPosition::Degenerate;
        }
        let total = self.length();
        if total <= EPSILON {
            return PathPosition::Degenerate;
        }
        let target = t.clamp(0.0, 1.0) * total;
        let mut acc = 0.0;
        for (index, pair) in self.points.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let seg_len = distance(a, b);
            let last = index == self.points.len() - 2;
            if acc + seg_len >= target || last {
                let factor = if seg_len <= EPSILON { 0.0 } else { (target - acc) / seg_len };
                let factor = factor.clamp(0.0, 1.0);
                let position = [
                    a[0] + (b[0] - a[0]) * factor,
                    a[1] + (b[1] - a[1]) * factor,
                ];
                return PathPosition::At { position };
            }
            acc += seg_len;
        }
        PathPosition::Degenerate
    }
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    (dx * dx + dy * dy).sqrt()
}
