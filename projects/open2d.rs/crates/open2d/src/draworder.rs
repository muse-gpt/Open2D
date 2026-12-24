//! Per-frame draw order resolved from discrete constraints.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use serde::{Deserialize, Serialize};

use crate::Open2dError;

fn default_end() -> u32 {
    u32::MAX
}

/// Stable draw slot declared by a role template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawSlotDef {
    /// Stable slot id, also the draw-order key.
    pub id: String,
    /// Template order; lower numbers draw first.
    pub order: i32,
    /// Whether publish validation requires this slot to be covered over the action range.
    #[serde(default)]
    pub required: bool,
}

/// Discrete draw-order constraint active over a half-open frame interval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawOrderConstraint {
    /// Stable constraint id.
    pub id: String,
    /// Draw key that must be drawn first (behind).
    pub before: String,
    /// Draw key that must be drawn after `before` (in front).
    pub after: String,
    /// Inclusive start frame.
    #[serde(default)]
    pub start: u32,
    /// Exclusive end frame; omitted means the whole timeline.
    #[serde(default = "default_end")]
    pub end: u32,
}

/// One node handed to the draw-order resolver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawNode {
    /// Stable draw key referenced by constraints.
    pub key: String,
    /// Template base order used when no constraint separates two nodes.
    pub base_order: i32,
    /// Stable tie-break sequence from template traversal.
    pub seq: usize,
}

/// Validates structural invariants of draw-order constraints.
pub fn validate_constraints(
    constraints: &[DrawOrderConstraint],
    known_keys: &BTreeSet<String>,
    duration_frames: u32,
) -> Result<(), Open2dError> {
    let mut ids = BTreeSet::new();
    for constraint in constraints {
        if constraint.id.is_empty() {
            return Err(Open2dError::invalid_scene("draw order constraint id must not be empty"));
        }
        if !ids.insert(constraint.id.as_str()) {
            return Err(Open2dError::invalid_scene(format!(
                "duplicate draw order constraint id `{}`",
                constraint.id
            )));
        }
        if constraint.before.is_empty() || constraint.after.is_empty() {
            return Err(Open2dError::invalid_scene(format!(
                "draw order constraint `{}` needs non-empty `before` and `after` keys",
                constraint.id
            )));
        }
        if constraint.before == constraint.after {
            return Err(Open2dError::invalid_scene(format!(
                "draw order constraint `{}` references `{}` on both sides",
                constraint.id, constraint.before
            )));
        }
        if !known_keys.contains(&constraint.before) {
            return Err(Open2dError::invalid_scene(format!(
                "draw order constraint `{}` references unknown key `{}`",
                constraint.id, constraint.before
            )));
        }
        if !known_keys.contains(&constraint.after) {
            return Err(Open2dError::invalid_scene(format!(
                "draw order constraint `{}` references unknown key `{}`",
                constraint.id, constraint.after
            )));
        }
        if constraint.start >= constraint.end {
            return Err(Open2dError::invalid_scene(format!(
                "draw order constraint `{}` has an empty range [{}, {})",
                constraint.id, constraint.start, constraint.end
            )));
        }
        if constraint.start >= duration_frames {
            return Err(Open2dError::invalid_scene(format!(
                "draw order constraint `{}` starts at frame {} outside duration {duration_frames}",
                constraint.id, constraint.start
            )));
        }
    }
    Ok(())
}

fn find_cycle(remaining: &BTreeSet<usize>, edges: &[BTreeSet<usize>], order: &[usize]) -> Vec<usize> {
    // Depth-first search over the remaining cyclic subgraph; deterministic
    // because the roots are visited in template order and edges are sorted.
    let mut state: BTreeMap<usize, u8> = BTreeMap::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut position: BTreeMap<usize, usize> = BTreeMap::new();
    fn visit(
        node: usize,
        remaining: &BTreeSet<usize>,
        edges: &[BTreeSet<usize>],
        state: &mut BTreeMap<usize, u8>,
        stack: &mut Vec<usize>,
        position: &mut BTreeMap<usize, usize>,
    ) -> Option<Vec<usize>> {
        state.insert(node, 1);
        position.insert(node, stack.len());
        stack.push(node);
        for &next in &edges[node] {
            if !remaining.contains(&next) {
                continue;
            }
            match state.get(&next).copied().unwrap_or(0) {
                0 => {
                    if let Some(cycle) = visit(next, remaining, edges, state, stack, position) {
                        return Some(cycle);
                    }
                }
                1 => {
                    let start = *position.get(&next).unwrap_or(&0);
                    return Some(stack[start..].to_vec());
                }
                _ => {}
            }
        }
        stack.pop();
        position.remove(&node);
        state.insert(node, 2);
        None
    }
    for &root in order {
        if remaining.contains(&root) && state.get(&root).copied().unwrap_or(0) == 0
            && let Some(cycle) = visit(root, remaining, edges, &mut state, &mut stack, &mut position)
        {
            return cycle;
        }
    }
    remaining.iter().copied().collect()
}

/// One declared draw-order edge active over a half-open frame interval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderEdge {
    /// Stable constraint id.
    pub id: String,
    /// Draw key that must be drawn first (behind).
    pub before: String,
    /// Draw key that must be drawn after `before` (in front).
    pub after: String,
    /// Inclusive start frame.
    pub start: u32,
    /// Exclusive end frame.
    pub end: u32,
}

/// Interval-aware analysis of a component's draw-order constraints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderAnalysis {
    /// Declared edges, each with its active half-open interval. No derived or
    /// transitive edges are added.
    pub edges: Vec<OrderEdge>,
    /// Half-open frame ranges where the active constraints form a cycle.
    pub cyclic_ranges: Vec<[u32; 2]>,
    /// Half-open frame ranges that resolve without a cycle.
    pub resolved_ranges: Vec<[u32; 2]>,
}

fn merge_ranges(frames: &[u32]) -> Vec<[u32; 2]> {
    let mut sorted: Vec<u32> = frames.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut ranges = Vec::new();
    let Some(mut start) = sorted.first().copied() else { return ranges };
    let mut end = start + 1;
    for &frame in sorted.iter().skip(1) {
        if frame == end {
            end = frame + 1;
        } else {
            ranges.push([start, end]);
            start = frame;
            end = frame + 1;
        }
    }
    ranges.push([start, end]);
    ranges
}

/// Sweeps the timeline and reports the declared edges, their intervals, and the
/// frame ranges where the active constraints resolve or form a cycle. Only the
/// declared constraints appear as edges; transitive precedence is not
/// materialized.
pub fn analyze_draw_order(
    nodes: &[DrawNode],
    constraints: &[DrawOrderConstraint],
    duration: u32,
) -> OrderAnalysis {
    let edges = constraints
        .iter()
        .map(|constraint| OrderEdge {
            id: constraint.id.clone(),
            before: constraint.before.clone(),
            after: constraint.after.clone(),
            start: constraint.start,
            end: constraint.end.min(duration),
        })
        .collect();
    let mut cyclic = Vec::new();
    let mut resolved = Vec::new();
    for frame in 0..duration {
        match resolve_draw_order(nodes, constraints, frame) {
            Ok(_) => resolved.push(frame),
            Err(error) if error.code() == "draw_order_cycle" => cyclic.push(frame),
            // Other validation errors are owned by `validate_stage`; this sweep
            // only classifies cycle vs non-cycle per frame.
            Err(_) => resolved.push(frame),
        }
    }
    OrderAnalysis {
        edges,
        cyclic_ranges: merge_ranges(&cyclic),
        resolved_ranges: merge_ranges(&resolved),
    }
}

/// Resolves draw order for one frame by topological sort.
///
/// Explicit active constraints add precedence edges. Unconstrained nodes fall
/// back to their template order and stable sequence, so evaluation never
/// depends on load order. When active constraints form a cycle the error names
/// the frame and the minimal set of involved draw keys.
pub fn resolve_draw_order(
    nodes: &[DrawNode],
    constraints: &[DrawOrderConstraint],
    frame: u32,
) -> Result<Vec<usize>, Open2dError> {
    let mut by_key: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, node) in nodes.iter().enumerate() {
        if by_key.insert(node.key.as_str(), vec![index]).is_some() {
            return Err(Open2dError::invalid_scene(format!(
                "duplicate draw key `{}` at frame {frame}",
                node.key
            )));
        }
    }
    let mut edges: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); nodes.len()];
    let mut indegree = vec![0_usize; nodes.len()];
    for constraint in constraints {
        if frame < constraint.start || frame >= constraint.end {
            continue;
        }
        let Some(before) = by_key.get(constraint.before.as_str()) else {
            continue;
        };
        let Some(after) = by_key.get(constraint.after.as_str()) else {
            continue;
        };
        for &from in before {
            for &to in after {
                if from == to {
                    return Err(Open2dError::draw_order_cycle(format!(
                        "draw order cycle at frame {frame}: {} -> {}",
                        nodes[from].key, nodes[from].key
                    )));
                }
                if edges[from].insert(to) {
                    indegree[to] += 1;
                }
            }
        }
    }
    let mut ready: BinaryHeap<Reverse<(i32, usize, usize)>> = BinaryHeap::new();
    for (index, node) in nodes.iter().enumerate() {
        if indegree[index] == 0 {
            ready.push(Reverse((node.base_order, node.seq, index)));
        }
    }
    let mut resolved = Vec::with_capacity(nodes.len());
    while let Some(Reverse((_, _, index))) = ready.pop() {
        resolved.push(index);
        for &next in &edges[index] {
            indegree[next] -= 1;
            if indegree[next] == 0 {
                let node = &nodes[next];
                ready.push(Reverse((node.base_order, node.seq, next)));
            }
        }
    }
    if resolved.len() != nodes.len() {
        let remaining: BTreeSet<usize> = (0..nodes.len()).filter(|index| !resolved.contains(index)).collect();
        let order: Vec<usize> = {
            let mut ordered = remaining.iter().copied().collect::<Vec<_>>();
            ordered.sort_by_key(|&index| (nodes[index].base_order, nodes[index].seq, index));
            ordered
        };
        let mut cycle = find_cycle(&remaining, &edges, &order);
        if cycle.is_empty() {
            cycle = order;
        }
        let mut names: Vec<&str> = cycle.iter().map(|&index| nodes[index].key.as_str()).collect();
        names.push(names[0]);
        return Err(Open2dError::draw_order_cycle(format!(
            "draw order cycle at frame {frame}: {}",
            names.join(" -> ")
        )));
    }
    Ok(resolved)
}
