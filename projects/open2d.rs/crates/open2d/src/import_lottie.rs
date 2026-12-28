//! Native Lottie JSON / dotLottie / Telegram `.tgs` importer.
//!
//! Evaluates the Lottie subset (composition timing, layer/group transforms with keyframes
//! and cubic-bezier easing, solid/shape/image/precomp layers, parent transform chains,
//! rectangle/ellipse/bezier paths, fills and strokes) at each output frame and rasterizes
//! each layer with Boost's native `media-svg` rasterizer (images and precomps are sampled
//! natively with a bilinear affine compositor). No external renderer, lottie-web runtime or
//! converter is used. Vector geometry is baked into per-layer bitmap frame assets, which is
//! reported honestly as a loss: layer decomposition and timing stay editable, but paths are
//! not preserved as editable vector curves.

use std::collections::{BTreeMap, BTreeSet};

use data_compression::{CodecLimits, Gzip};
use serde_json::Value;

use crate::model::{BitmapAsset, Element, Layer, Transform};

use super::import_json_atlas::decode_still_bytes;
use super::{
    AnimationInfo, DependencyStatus, ImportAssetRequest, ImportAssetResult, ImportLoss, ImportReport,
    Open2dError, ResourceLoader, add_loss, highest_level, levels_for, new_project, verify_roundtrip,
};

/// Content-based detection for a plain Lottie animation JSON document.
pub(super) fn looks_like_lottie(value: &Value) -> bool {
    let Some(obj) = value.as_object() else { return false };
    let Some(layers) = obj.get("layers").and_then(Value::as_array) else { return false };
    if layers.is_empty() {
        return false;
    }
    let fr_ok = obj.get("fr").and_then(Value::as_f64).map(|f| f > 0.0).unwrap_or(false);
    if !fr_ok {
        return false;
    }
    let timing = obj.get("ip").and_then(Value::as_f64).is_some() || obj.get("op").and_then(Value::as_f64).is_some();
    let canvas = obj.get("w").and_then(Value::as_f64).is_some() && obj.get("h").and_then(Value::as_f64).is_some();
    timing && canvas
}

pub(super) fn lottie_version(value: &Value) -> String {
    value.get("v").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| "unknown".to_owned())
}

/// Recognizes a gzip-compressed Lottie animation (Telegram animated sticker `.tgs`).
pub(super) fn gunzip_lottie(bytes: &[u8]) -> Option<Value> {
    if bytes.len() < 4 || bytes[0] != 0x1f || bytes[1] != 0x8b {
        return None;
    }
    let limits = CodecLimits::new().with_max_output_bytes(64 * 1024 * 1024);
    let facts = Gzip::decode(bytes, limits).ok()?;
    let value: Value = serde_json::from_slice(&facts.value).ok()?;
    if looks_like_lottie(&value) { Some(value) } else { None }
}

// ---------------------------------------------------------------------------
// 2D affine matrix (row-vector convention used by SVG matrix(a b c d e f))
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Mat {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Mat {
    fn identity() -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 }
    }
    fn translate(tx: f64, ty: f64) -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: tx, f: ty }
    }
    fn scale(sx: f64, sy: f64) -> Self {
        Self { a: sx, b: 0.0, c: 0.0, d: sy, e: 0.0, f: 0.0 }
    }
    fn rotate(deg: f64) -> Self {
        let rad = deg.to_radians();
        let (s, c) = rad.sin_cos();
        Self { a: c, b: s, c: -s, d: c, e: 0.0, f: 0.0 }
    }
    /// Returns `self * other` (apply `other` first, then `self`).
    fn mul(self, o: Mat) -> Mat {
        Mat {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }
    fn apply(self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }
    fn inverse(self) -> Option<Mat> {
        let det = self.a * self.d - self.b * self.c;
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        Some(Mat {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            e: (self.c * self.f - self.d * self.e) * inv,
            f: (self.b * self.e - self.a * self.f) * inv,
        })
    }
    fn svg(self) -> String {
        format!(
            "matrix({:.6} {:.6} {:.6} {:.6} {:.4} {:.4})",
            self.a, self.b, self.c, self.d, self.e, self.f
        )
    }
    fn is_identity(self) -> bool {
        (self.a - 1.0).abs() < 1e-9
            && self.b.abs() < 1e-9
            && self.c.abs() < 1e-9
            && (self.d - 1.0).abs() < 1e-9
            && self.e.abs() < 1e-9
            && self.f.abs() < 1e-9
    }
}

fn fmt_num(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_owned();
    }
    if v.abs() < 0.00005 {
        return "0".to_owned();
    }
    let s = format!("{v:.4}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" { "0".to_owned() } else { trimmed.to_owned() }
}

// ---------------------------------------------------------------------------
// Property evaluation (static values + keyframes + cubic-bezier easing)
// ---------------------------------------------------------------------------

fn value_to_vec(v: &Value) -> Vec<f64> {
    match v {
        Value::Number(n) => n.as_f64().map(|x| vec![x]).unwrap_or_default(),
        Value::Array(arr) => {
            if arr.len() == 1 && arr[0].is_array() {
                return arr[0].as_array().map(|inner| inner.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
            }
            arr.iter().filter_map(Value::as_f64).collect()
        }
        Value::Object(o) => {
            if let Some(x) = o.get("x").and_then(Value::as_f64) {
                vec![x]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn cubic_bezier_ease(x1: f64, y1: f64, x2: f64, y2: f64, x: f64) -> f64 {
    if !(x1.is_finite() && y1.is_finite() && x2.is_finite() && y2.is_finite()) {
        return x;
    }
    if (x1 - y1).abs() < 1e-6 && (x2 - y2).abs() < 1e-6 {
        return x;
    }
    let sample = |p1: f64, p2: f64, s: f64| {
        let inv = 1.0 - s;
        3.0 * inv * inv * s * p1 + 3.0 * inv * s * s * p2 + s * s * s
    };
    let mut lo = 0.0f64;
    let mut hi = 1.0f64;
    let mut s = x;
    for _ in 0..48 {
        s = 0.5 * (lo + hi);
        let cx = sample(x1, x2, s);
        if (cx - x).abs() < 1e-6 {
            break;
        }
        if cx < x {
            lo = s;
        } else {
            hi = s;
        }
    }
    sample(y1, y2, s)
}

fn ease_comp(prop: Option<&Value>, axis: &str, idx: usize) -> Option<f64> {
    let v = prop?.get(axis)?;
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Array(arr) => arr.get(idx).or_else(|| arr.first()).and_then(Value::as_f64),
        _ => None,
    }
}

fn kf_start(k: &Value) -> Vec<f64> {
    if let Some(s) = k.get("s") {
        let v = value_to_vec(s);
        if !v.is_empty() {
            return v;
        }
        if s.as_array().and_then(|a| a.first()).map(Value::is_object).unwrap_or(false) {
            return Vec::new();
        }
    }
    if let Some(e) = k.get("e") {
        return value_to_vec(e);
    }
    Vec::new()
}

fn kf_end(k: &Value) -> Vec<f64> {
    if let Some(e) = k.get("e") {
        let v = value_to_vec(e);
        if !v.is_empty() {
            return v;
        }
    }
    Vec::new()
}

fn eval_keyframes(keys: &[Value], t: f64) -> Vec<f64> {
    let ks: Vec<&Value> = keys.iter().filter(|k| k.is_object() && k.get("t").is_some()).collect();
    if ks.is_empty() {
        return Vec::new();
    }
    let kt = |k: &Value| k.get("t").and_then(Value::as_f64).unwrap_or(0.0);
    if t <= kt(ks[0]) {
        return kf_start(ks[0]);
    }
    for i in 0..ks.len() {
        let cur = ks[i];
        let ti = kt(cur);
        if i == ks.len() - 1 {
            let s = kf_start(cur);
            if !s.is_empty() {
                return s;
            }
            if i > 0 {
                let prev = kf_end(ks[i - 1]);
                if !prev.is_empty() {
                    return prev;
                }
            }
            return Vec::new();
        }
        let next = ks[i + 1];
        let tj = kt(next);
        if t < tj {
            let mut start = kf_start(cur);
            let mut end = kf_end(cur);
            if end.is_empty() {
                end = kf_start(next);
            }
            if start.is_empty() {
                start = end.clone();
            }
            if end.is_empty() {
                end = start.clone();
            }
            if start.is_empty() {
                return Vec::new();
            }
            let hold = cur.get("h").and_then(Value::as_f64).unwrap_or(0.0) != 0.0;
            if hold || tj <= ti {
                return start;
            }
            let mut u = ((t - ti) / (tj - ti)).clamp(0.0, 1.0);
            let out_ease = cur.get("o");
            let in_ease = cur.get("i");
            let mut result = vec![0.0f64; start.len().max(end.len())];
            for c in 0..result.len() {
                let s = start.get(c).copied().unwrap_or_else(|| *start.last().unwrap_or(&0.0));
                let e = end.get(c).copied().unwrap_or_else(|| *end.last().unwrap_or(&0.0));
                let eased = match (
                    ease_comp(out_ease, "x", c),
                    ease_comp(out_ease, "y", c),
                    ease_comp(in_ease, "x", c),
                    ease_comp(in_ease, "y", c),
                ) {
                    (Some(x1), Some(y1), Some(x2), Some(y2)) => cubic_bezier_ease(x1, y1, x2, y2, u),
                    _ => {
                        let _ = &mut u;
                        u
                    }
                };
                result[c] = s + (e - s) * eased;
            }
            return result;
        }
    }
    kf_start(ks[ks.len() - 1])
}

fn eval_prop(prop: Option<&Value>, t: f64) -> Vec<f64> {
    let Some(prop) = prop else { return Vec::new() };
    match prop {
        Value::Number(n) => n.as_f64().map(|x| vec![x]).unwrap_or_default(),
        Value::Array(arr) => arr.iter().filter_map(Value::as_f64).collect(),
        Value::Object(obj) => {
            if let Some(k) = obj.get("k") {
                if let Some(arr) = k.as_array() {
                    if arr.first().map(|v| v.get("t").is_some()).unwrap_or(false) {
                        return eval_keyframes(arr, t);
                    }
                    return value_to_vec(k);
                }
                if k.is_object() {
                    return Vec::new();
                }
                return value_to_vec(k);
            }
            value_to_vec(prop)
        }
        _ => Vec::new(),
    }
}

fn eval_point_prop(prop: Option<&Value>, t: f64, default: [f64; 2]) -> [f64; 2] {
    let Some(prop) = prop else { return default };
    if let Some(obj) = prop.as_object() {
        let split_flag = obj.get("s").and_then(Value::as_bool) == Some(true);
        let has_xy_props = obj.get("x").and_then(|x| x.get("k")).is_some() && obj.get("y").and_then(|y| y.get("k")).is_some();
        if split_flag || has_xy_props {
            let x = eval_prop(obj.get("x"), t).first().copied().unwrap_or(default[0]);
            let y = eval_prop(obj.get("y"), t).first().copied().unwrap_or(default[1]);
            return [x, y];
        }
    }
    let v = eval_prop(Some(prop), t);
    if v.is_empty() {
        return default;
    }
    [v.first().copied().unwrap_or(default[0]), v.get(1).copied().unwrap_or(default[1])]
}

fn eval_scalar(prop: Option<&Value>, t: f64, default: f64) -> f64 {
    eval_prop(prop, t).first().copied().filter(|v| v.is_finite()).unwrap_or(default)
}

// ---------------------------------------------------------------------------
// Loss aggregation
// ---------------------------------------------------------------------------

#[derive(Default)]
struct LossSink {
    entries: BTreeMap<String, (String, String, BTreeSet<String>)>,
}

impl LossSink {
    fn flag(&mut self, code: &str, feature: &str, detail: &str, subject: &str) {
        let entry = self
            .entries
            .entry(code.to_owned())
            .or_insert_with(|| (feature.to_owned(), detail.to_owned(), BTreeSet::new()));
        if entry.2.len() < 16 {
            entry.2.insert(subject.to_owned());
        }
    }
    fn into_losses(self, source: &str) -> Vec<ImportLoss> {
        let mut out = Vec::new();
        for (code, (feature, detail, subjects)) in self.entries {
            let subj = if subjects.is_empty() {
                source.to_owned()
            } else {
                let mut list: Vec<String> = subjects.into_iter().collect();
                if list.len() >= 16 {
                    list.push("…".to_owned());
                }
                list.join(", ")
            };
            add_loss(&mut out, &code, &feature, &subj, detail);
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Lottie vector paths and shape tree -> SVG fragment
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct PathData {
    closed: bool,
    v: Vec<[f64; 2]>,
    i: Vec<[f64; 2]>,
    o: Vec<[f64; 2]>,
}

fn parse_point_list(v: &Value) -> Option<Vec<[f64; 2]>> {
    match v {
        Value::Array(arr) => {
            if !arr.is_empty() && arr.iter().all(Value::is_number) {
                if arr.len() % 2 != 0 {
                    return None;
                }
                let nums: Vec<f64> = arr.iter().filter_map(Value::as_f64).collect();
                return Some(nums.chunks_exact(2).map(|c| [c[0], c[1]]).collect());
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                match item {
                    Value::Array(a) if a.len() >= 2 => {
                        out.push([a[0].as_f64()?, a[1].as_f64()?]);
                    }
                    Value::Object(o) => {
                        out.push([o.get("x")?.as_f64()?, o.get("y")?.as_f64()?]);
                    }
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

fn parse_path_obj(v: &Value) -> Option<PathData> {
    let obj = v.as_object()?;
    let verts = parse_point_list(obj.get("v")?)?;
    if verts.is_empty() {
        return None;
    }
    let n = verts.len();
    let mut ins = parse_point_list(obj.get("i")?).unwrap_or_default();
    let mut outs = parse_point_list(obj.get("o")?).unwrap_or_default();
    if ins.len() != n {
        ins.resize(n, [0.0, 0.0]);
    }
    if outs.len() != n {
        outs.resize(n, [0.0, 0.0]);
    }
    let closed = match obj.get("c") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        _ => false,
    };
    Some(PathData { closed, v: verts, i: ins, o: outs })
}

fn path_from_kf_value(v: &Value) -> Option<PathData> {
    if v.is_object() && v.get("v").is_some() {
        return parse_path_obj(v);
    }
    if let Some(arr) = v.as_array() {
        for item in arr {
            if item.is_object() && item.get("v").is_some() {
                return parse_path_obj(item);
            }
        }
    }
    None
}

fn lerp_path(a: &PathData, b: &PathData, u: f64) -> PathData {
    if a.v.len() != b.v.len() {
        return a.clone();
    }
    let lerp_pt = |p: [f64; 2], q: [f64; 2]| [p[0] + (q[0] - p[0]) * u, p[1] + (q[1] - p[1]) * u];
    let n = a.v.len();
    PathData {
        closed: a.closed,
        v: (0..n).map(|k| lerp_pt(a.v[k], b.v[k])).collect(),
        i: (0..n).map(|k| lerp_pt(*a.i.get(k).unwrap_or(&[0.0, 0.0]), *b.i.get(k).unwrap_or(&[0.0, 0.0]))).collect(),
        o: (0..n).map(|k| lerp_pt(*a.o.get(k).unwrap_or(&[0.0, 0.0]), *b.o.get(k).unwrap_or(&[0.0, 0.0]))).collect(),
    }
}

fn eval_path_prop(prop: Option<&Value>, t: f64) -> Option<PathData> {
    let prop = prop?;
    let obj = prop.as_object()?;
    let k = obj.get("k")?;
    if k.is_object() {
        return parse_path_obj(k);
    }
    let arr = k.as_array()?;
    if arr.first().map(|v| v.get("t").is_some()).unwrap_or(false) {
        let ks: Vec<&Value> = arr.iter().filter(|v| v.get("t").is_some()).collect();
        if ks.is_empty() {
            return None;
        }
        let kt = |k: &Value| k.get("t").and_then(Value::as_f64).unwrap_or(0.0);
        let path_at = |k: &Value| k.get("s").and_then(path_from_kf_value).or_else(|| k.get("e").and_then(path_from_kf_value));
        if t <= kt(ks[0]) {
            return path_at(ks[0]);
        }
        for i in 0..ks.len() {
            let cur = ks[i];
            let ti = kt(cur);
            if i == ks.len() - 1 {
                return path_at(cur);
            }
            let next = ks[i + 1];
            let tj = kt(next);
            if t < tj {
                let Some(start) = path_at(cur) else { return path_at(next) };
                let end = cur.get("e").and_then(path_from_kf_value).or_else(|| path_at(next)).unwrap_or_else(|| start.clone());
                let hold = cur.get("h").and_then(Value::as_f64).unwrap_or(0.0) != 0.0;
                if hold || tj <= ti {
                    return Some(start);
                }
                let mut u = ((t - ti) / (tj - ti)).clamp(0.0, 1.0);
                let eased = match (
                    ease_comp(cur.get("o"), "x", 0),
                    ease_comp(cur.get("o"), "y", 0),
                    ease_comp(cur.get("i"), "x", 0),
                    ease_comp(cur.get("i"), "y", 0),
                ) {
                    (Some(x1), Some(y1), Some(x2), Some(y2)) => cubic_bezier_ease(x1, y1, x2, y2, u),
                    _ => u,
                };
                u = eased;
                return Some(lerp_path(&start, &end, u));
            }
        }
        return None;
    }
    path_from_kf_value(k)
}

fn path_to_d(p: &PathData) -> String {
    let n = p.v.len();
    if n == 0 {
        return String::new();
    }
    let mut s = format!("M {} {}", fmt_num(p.v[0][0]), fmt_num(p.v[0][1]));
    if n == 1 {
        return s;
    }
    let segments = if p.closed { n } else { n - 1 };
    for k in 0..segments {
        let i0 = k % n;
        let i1 = (k + 1) % n;
        let c1 = [p.v[i0][0] + p.o[i0][0], p.v[i0][1] + p.o[i0][1]];
        let c2 = [p.v[i1][0] + p.i[i1][0], p.v[i1][1] + p.i[i1][1]];
        s.push_str(&format!(
            " C {} {} {} {} {} {}",
            fmt_num(c1[0]), fmt_num(c1[1]),
            fmt_num(c2[0]), fmt_num(c2[1]),
            fmt_num(p.v[i1][0]), fmt_num(p.v[i1][1])
        ));
    }
    if p.closed {
        s.push_str(" Z");
    }
    s
}

#[derive(Debug, Clone)]
struct Geom {
    tag: &'static str,
    attrs: String,
}

fn color_hex(v: &[f64]) -> String {
    let ch = |i: usize| -> u8 { (v.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as u8 };
    format!("#{:02x}{:02x}{:02x}", ch(0), ch(1), ch(2))
}


fn push_fill(svg: &mut String, geoms: &[Geom], fill: &Value, t: f64) {
    let color_v = eval_prop(fill.get("c"), t);
    if color_v.len() < 3 {
        return;
    }
    let color = color_hex(&color_v);
    let mut alpha = eval_scalar(fill.get("o"), t, 100.0) / 100.0;
    if let Some(a) = color_v.get(3) {
        alpha *= a.clamp(0.0, 1.0);
    }
    if alpha <= 0.0001 {
        return;
    }
    let rule = if eval_scalar(fill.get("r"), t, 1.0).round() as i32 == 2 { "evenodd" } else { "nonzero" };
    for g in geoms {
        svg.push_str(&format!(
            "<{} {} fill=\"{}\" fill-opacity=\"{}\" fill-rule=\"{}\"/>",
            g.tag, g.attrs, color, fmt_num(alpha), rule
        ));
    }
}

fn push_stroke(svg: &mut String, geoms: &[Geom], stroke: &Value, t: f64, sink: &mut LossSink, subject: &str) {
    let color_v = eval_prop(stroke.get("c"), t);
    if color_v.len() < 3 {
        return;
    }
    let color = color_hex(&color_v);
    let mut alpha = eval_scalar(stroke.get("o"), t, 100.0) / 100.0;
    if let Some(a) = color_v.get(3) {
        alpha *= a.clamp(0.0, 1.0);
    }
    let width = eval_scalar(stroke.get("w"), t, 1.0).max(0.0);
    if alpha <= 0.0001 || width <= 0.0 {
        return;
    }
    let cap = match eval_scalar(stroke.get("lc"), t, 2.0).round() as i32 {
        1 => "butt",
        3 => "square",
        _ => "round",
    };
    let join = match eval_scalar(stroke.get("lj"), t, 2.0).round() as i32 {
        1 => "miter",
        3 => "bevel",
        _ => "round",
    };
    let miter = eval_scalar(stroke.get("ml"), t, 4.0).max(1.0);
    if stroke.get("d").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false) {
        sink.flag(
            "lottie-dash-unsupported",
            "Lottie dashed stroke",
            "Stroke dash array is not evaluated by the SVG subset; stroke drawn solid",
            subject,
        );
    }
    for g in geoms {
        svg.push_str(&format!(
            "<{} {} fill=\"none\" stroke=\"{}\" stroke-opacity=\"{}\" stroke-width=\"{}\" stroke-linecap=\"{}\" stroke-linejoin=\"{}\" stroke-miterlimit=\"{}\"/>",
            g.tag, g.attrs, color, fmt_num(alpha), fmt_num(width), cap, join, fmt_num(miter)
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn build_shape_items(
    items: &[Value],
    t: f64,
    sink: &mut LossSink,
    subject: &str,
    out: &mut String,
) {
    let mut pending: Vec<Geom> = Vec::new();
    let mut styled = false;

    let flush_unstyled = |pending: &mut Vec<Geom>, styled: &mut bool| {
        if *styled {
            pending.clear();
            *styled = false;
        }
    };

    for item in items {
        let ty = item.get("ty").and_then(Value::as_str).unwrap_or("");
        match ty {
            "gr" => {
                let Some(children) = item.get("it").and_then(Value::as_array) else { continue };
                let mut inner = String::new();
                let tr = children.iter().find(|c| c.get("ty").and_then(Value::as_str) == Some("tr"));
                let mut group_opacity = 1.0f64;
                let mut mat = Mat::identity();
                if let Some(tr) = tr {
                    let a = eval_point_prop(tr.get("a"), t, [0.0, 0.0]);
                    let p = eval_point_prop(tr.get("p"), t, [0.0, 0.0]);
                    let s = eval_prop(tr.get("s"), t);
                    let sx = s.first().copied().unwrap_or(100.0) / 100.0;
                    let sy = s.get(1).copied().unwrap_or(s.first().copied().unwrap_or(100.0)) / 100.0;
                    let r = eval_scalar(tr.get("r"), t, 0.0);
                    group_opacity = (eval_scalar(tr.get("o"), t, 100.0) / 100.0).clamp(0.0, 1.0);
                    let sk = eval_scalar(tr.get("sk"), t, 0.0);
                    let sa = eval_scalar(tr.get("sa"), t, 0.0);
                    if sk.abs() > 1e-6 || sa.abs() > 1e-6 {
                        sink.flag(
                            "lottie-skew-unsupported",
                            "Lottie shape group skew",
                            "Group skew (sk/sa) is not approximated in the SVG transform subset; skew ignored",
                            subject,
                        );
                    }
                    mat = Mat::translate(p[0], p[1])
                        .mul(Mat::rotate(r))
                        .mul(Mat::scale(sx, sy))
                        .mul(Mat::translate(-a[0], -a[1]));
                }
                let inner_items: Vec<Value> = children.iter().filter(|c| c.get("ty").and_then(Value::as_str) != Some("tr")).cloned().collect();
                build_shape_items(&inner_items, t, sink, subject, &mut inner);
                if inner.is_empty() {
                    continue;
                }
                let mut attrs = String::new();
                if !mat.is_identity() {
                    attrs.push_str(&format!(" transform=\"{}\"", mat.svg()));
                }
                if group_opacity < 0.9999 {
                    attrs.push_str(&format!(" opacity=\"{}\"", fmt_num(group_opacity)));
                }
                if attrs.is_empty() {
                    out.push_str(&inner);
                } else {
                    out.push_str(&format!("<g{attrs}>{inner}</g>"));
                }
            }
            "sh" | "rc" | "el" => {
                flush_unstyled(&mut pending, &mut styled);
                let geom = match ty {
                    "sh" => {
                        let path = eval_path_prop(item.get("ks"), t);
                        path.map(|p| Geom { tag: "path", attrs: format!("d=\"{}\"", path_to_d(&p)) })
                    }
                    "rc" => {
                        let p = eval_point_prop(item.get("p"), t, [0.0, 0.0]);
                        let s = eval_prop(item.get("s"), t);
                        let w = s.first().copied().unwrap_or(0.0);
                        let h = s.get(1).copied().unwrap_or(0.0);
                        let r = eval_scalar(item.get("r"), t, 0.0).max(0.0);
                        let rx = r.min(w.abs() / 2.0);
                        let ry = r.min(h.abs() / 2.0);
                        if w.abs() < 1e-6 || h.abs() < 1e-6 {
                            None
                        } else {
                            Some(Geom {
                                tag: "rect",
                                attrs: format!(
                                    "x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{}\" ry=\"{}\"",
                                    fmt_num(p[0] - w / 2.0),
                                    fmt_num(p[1] - h / 2.0),
                                    fmt_num(w),
                                    fmt_num(h),
                                    fmt_num(rx),
                                    fmt_num(ry)
                                ),
                            })
                        }
                    }
                    "el" => {
                        let p = eval_point_prop(item.get("p"), t, [0.0, 0.0]);
                        let s = eval_prop(item.get("s"), t);
                        let rx = s.first().copied().unwrap_or(0.0).abs() / 2.0;
                        let ry = s.get(1).copied().unwrap_or(0.0).abs() / 2.0;
                        if rx < 1e-6 || ry < 1e-6 {
                            None
                        } else {
                            Some(Geom {
                                tag: "ellipse",
                                attrs: format!(
                                    "cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\"",
                                    fmt_num(p[0]), fmt_num(p[1]), fmt_num(rx), fmt_num(ry)
                                ),
                            })
                        }
                    }
                    _ => None,
                };
                if let Some(g) = geom {
                    pending.push(g);
                }
            }
            "fl" => {
                if !pending.is_empty() && !styled {
                    push_fill(out, &pending, item, t);
                    styled = true;
                }
            }
            "st" => {
                if !pending.is_empty() && !styled {
                    push_stroke(out, &pending, item, t, sink, subject);
                    styled = true;
                }
            }
            "tr" => {}
            "gf" | "gs" => sink.flag(
                "lottie-gradient-unsupported",
                "Lottie gradient fill/stroke",
                "Gradient fill/stroke (gf/gs) is not rendered; gradient paint omitted",
                subject,
            ),
            "tm" => sink.flag(
                "lottie-trim-path-unsupported",
                "Lottie trim path modifier",
                "Trim path modifier (tm) is not evaluated; paths drawn untrimmed",
                subject,
            ),
            "rd" => sink.flag(
                "lottie-round-corners-unsupported",
                "Lottie round corners modifier",
                "Round corners modifier (rd) is not evaluated",
                subject,
            ),
            "rp" => sink.flag(
                "lottie-repeater-unsupported",
                "Lottie repeater modifier",
                "Repeater modifier (rp) is not evaluated",
                subject,
            ),
            "sr" => sink.flag(
                "lottie-polystar-unsupported",
                "Lottie polystar shape",
                "Polystar geometry (sr) is not rendered",
                subject,
            ),
            "mm" => sink.flag(
                "lottie-merge-paths-unsupported",
                "Lottie merge paths modifier",
                "Merge paths modifier (mm) is not evaluated",
                subject,
            ),
            "no" => {}
            other => sink.flag(
                "lottie-shape-item-unsupported",
                "Unsupported Lottie shape item",
                "Shape item type is not mapped by the native SVG subset; skipped",
                &format!("{subject}:{other}"),
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Layer transform / parent chains
// ---------------------------------------------------------------------------


fn layer_local_matrix(layer: &Value, t: f64, sink: &mut LossSink, subject: &str) -> Mat {
    let Some(ks) = layer.get("ks") else { return Mat::identity() };
    let a = eval_point_prop(ks.get("a"), t, [0.0, 0.0]);
    let p = eval_point_prop(ks.get("p"), t, [0.0, 0.0]);
    let s = eval_prop(ks.get("s"), t);
    let sx = s.first().copied().unwrap_or(100.0) / 100.0;
    let sy = s.get(1).copied().unwrap_or(s.first().copied().unwrap_or(100.0)) / 100.0;
    let r = eval_prop(ks.get("r").or_else(|| ks.get("rz")), t).first().copied().unwrap_or(0.0);
    if ks.get("sk").and_then(|sk| eval_prop(Some(sk), t).first().copied()).map(|v| v.abs() > 1e-6).unwrap_or(false) {
        sink.flag(
            "lottie-skew-unsupported",
            "Lottie layer skew",
            "Layer skew is not approximated in the transform subset; skew ignored",
            subject,
        );
    }
    Mat::translate(p[0], p[1])
        .mul(Mat::rotate(r))
        .mul(Mat::scale(sx, sy))
        .mul(Mat::translate(-a[0], -a[1]))
}

fn resolve_layer_matrix(
    layers: &[Value],
    idx: usize,
    t: f64,
    sink: &mut LossSink,
    subject: &str,
    depth: usize,
) -> Result<Mat, Open2dError> {
    let own = layer_local_matrix(&layers[idx], t, sink, subject);
    if depth > 32 {
        return Err(Open2dError::invalid_input("Lottie parent transform chain exceeds depth limit (cycle?)"));
    }
    let Some(parent_ind) = layers[idx].get("parent").and_then(Value::as_i64) else {
        return Ok(own);
    };
    if let Some(p_idx) = layers.iter().position(|l| l.get("ind").and_then(Value::as_i64) == Some(parent_ind)) {
        if p_idx == idx {
            return Ok(own);
        }
        let parent_mat = resolve_layer_matrix(layers, p_idx, t, sink, subject, depth + 1)?;
        Ok(parent_mat.mul(own))
    } else {
        Ok(own)
    }
}

fn layer_opacity(layer: &Value, t: f64) -> f64 {
    let o = layer.get("ks").and_then(|ks| ks.get("o"));
    (eval_scalar(o, t, 100.0) / 100.0).clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// Native pixel compositing for image and precomp layers
// ---------------------------------------------------------------------------

fn alpha_over_straight(dst: &mut [u8], src: &[u8]) {
    let n = dst.len().min(src.len()) / 4;
    for i in 0..n {
        let o = i * 4;
        let sa = src[o + 3] as f64 / 255.0;
        if sa <= 0.0 {
            continue;
        }
        let da = dst[o + 3] as f64 / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 0.0 {
            dst[o..o + 4].fill(0);
            continue;
        }
        for c in 0..3 {
            let sv = src[o + c] as f64 * sa;
            let dv = dst[o + c] as f64 * da;
            let over = sv + dv * (1.0 - sa);
            dst[o + c] = (over / out_a).round().clamp(0.0, 255.0) as u8;
        }
        dst[o + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

fn sample_bilinear(src: &[u8], sw: u32, sh: u32, x: f64, y: f64) -> [f64; 4] {
    // Sample at continuous pixel coordinates where pixel (i,j) spans [i,i+1)x[j,j+1)
    // and its center is (i+0.5, j+0.5). Coordinates are clamped to the outermost
    // texel centers (clamp-to-edge) so scaling a sprite up never blends its border
    // with non-existent transparent texels outside the image.
    if sw == 0 || sh == 0 {
        return [0.0; 4];
    }
    let gx = (x - 0.5).clamp(0.0, (sw - 1) as f64);
    let gy = (y - 0.5).clamp(0.0, (sh - 1) as f64);
    let x0 = gx.floor();
    let y0 = gy.floor();
    let fx = gx - x0;
    let fy = gy - y0;
    let ix0 = x0 as i64;
    let iy0 = y0 as i64;
    let ix1 = (ix0 + 1).min(sw as i64 - 1);
    let iy1 = (iy0 + 1).min(sh as i64 - 1);
    let mut acc = [0.0f64; 4];
    let taps = [
        (ix0, iy0, (1.0 - fx) * (1.0 - fy)),
        (ix1, iy0, fx * (1.0 - fy)),
        (ix0, iy1, (1.0 - fx) * fy),
        (ix1, iy1, fx * fy),
    ];
    for (ix, iy, w) in taps {
        if ix < 0 || iy < 0 || ix >= sw as i64 || iy >= sh as i64 || w <= 0.0 {
            continue;
        }
        let o = ((iy as usize) * (sw as usize) + ix as usize) * 4;
        let sa = src[o + 3] as f64 / 255.0;
        acc[0] += src[o] as f64 * sa * w;
        acc[1] += src[o + 1] as f64 * sa * w;
        acc[2] += src[o + 2] as f64 * sa * w;
        acc[3] += sa * w;
    }
    acc
}

#[allow(clippy::too_many_arguments)]
fn composite_transformed(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    src: &[u8],
    src_w: u32,
    src_h: u32,
    mat: Mat,
    opacity: f64,
) {
    if dst_w == 0 || dst_h == 0 || src_w == 0 || src_h == 0 || opacity <= 0.0001 {
        return;
    }
    let Some(inv) = mat.inverse() else { return };
    let corners = [mat.apply(0.0, 0.0), mat.apply(src_w as f64, 0.0), mat.apply(0.0, src_h as f64), mat.apply(src_w as f64, src_h as f64)];
    let min_x = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
    let max_x = corners.iter().map(|c| c.0).fold(f64::NEG_INFINITY, f64::max);
    let min_y = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
    let max_y = corners.iter().map(|c| c.1).fold(f64::NEG_INFINITY, f64::max);
    let x0 = (min_x.floor() as i64).max(0);
    let y0 = (min_y.floor() as i64).max(0);
    let x1 = (max_x.ceil() as i64).min(dst_w as i64);
    let y1 = (max_y.ceil() as i64).min(dst_h as i64);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for py in y0..y1 {
        for px in x0..x1 {
            let cx = px as f64 + 0.5;
            let cy = py as f64 + 0.5;
            let (sx, sy) = inv.apply(cx, cy);
            if sx < -0.5 || sy < -0.5 || sx > src_w as f64 + 0.5 || sy > src_h as f64 + 0.5 {
                continue;
            }
            let [sr, sg, sb, sa_raw] = sample_bilinear(src, src_w, src_h, sx, sy);
            let sa = (sa_raw * opacity).clamp(0.0, 1.0);
            if sa <= 0.0001 {
                continue;
            }
            let o = ((py as usize) * (dst_w as usize) + px as usize) * 4;
            let da = dst[o + 3] as f64 / 255.0;
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 0.0 {
                continue;
            }
            let dst_r = dst[o] as f64 * da;
            let dst_g = dst[o + 1] as f64 * da;
            let dst_b = dst[o + 2] as f64 * da;
            let inv_a = 1.0 / out_a;
            // sample_bilinear returns premultiplied RGB (straight * alpha), matching source-over math.
            let out_r = sr * opacity + dst_r * (1.0 - sa);
            let out_g = sg * opacity + dst_g * (1.0 - sa);
            let out_b = sb * opacity + dst_b * (1.0 - sa);
            dst[o] = (out_r * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[o + 1] = (out_g * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[o + 2] = (out_b * inv_a).round().clamp(0.0, 255.0) as u8;
            dst[o + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

// ---------------------------------------------------------------------------
// Render context and layer rasterization
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ImageAssetData {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

struct RenderCtx<'a> {
    assets: BTreeMap<String, Value>,
    loader: &'a ResourceLoader,
    base_dir: String,
    image_cache: BTreeMap<String, Option<ImageAssetData>>,
    image_errors: BTreeMap<String, String>,
    sink: LossSink,
    strict: bool,
    src_fps: f64,
}

impl<'a> RenderCtx<'a> {
    fn placeholder(&mut self, w: u32, h: u32, asset_id: &str, detail: &str) -> Option<ImageAssetData> {
        let subject = format!("asset:{asset_id}");
        self.sink.flag(
            "lottie-image-asset-missing",
            "Lottie image asset missing/undecodable",
            "Image asset pixels unavailable; magenta placeholder drawn for that layer (strict mode fails atomically)",
            &subject,
        );
        self.image_errors.insert(asset_id.to_owned(), detail.to_owned());
        if self.strict {
            return None;
        }
        let w = w.max(1);
        let h = h.max(1);
        let mut rgba = vec![255u8; (w as usize) * (h as usize) * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 255;
            px[1] = 0;
            px[2] = 255;
            px[3] = 255;
        }
        Some(ImageAssetData { w, h, rgba })
    }

    fn load_image_asset(&mut self, asset_id: &str) -> Result<ImageAssetData, Open2dError> {
        if let Some(cached) = self.image_cache.get(asset_id) {
            return cached.clone().ok_or_else(|| {
                let why = self.image_errors.get(asset_id).cloned().unwrap_or_else(|| "missing".to_owned());
                Open2dError::invalid_input(format!("Strict Lottie import: image asset `{asset_id}` unavailable: {why}"))
            });
        }
        let Some(asset) = self.assets.get(asset_id).cloned() else {
            if self.strict {
                return Err(Open2dError::invalid_input(format!("Strict Lottie import: missing image asset `{asset_id}` (refId)")));
            }
            let data = self.placeholder(1, 1, asset_id, "asset id not present in `assets`");
            self.image_cache.insert(asset_id.to_owned(), data.clone());
            return Ok(data.unwrap_or(ImageAssetData { w: 1, h: 1, rgba: vec![255, 0, 255, 255] }));
        };
        let aw = asset.get("w").and_then(Value::as_f64).map(|v| v.round().max(1.0) as u32).unwrap_or(1);
        let ah = asset.get("h").and_then(Value::as_f64).map(|v| v.round().max(1.0) as u32).unwrap_or(1);
        let p = asset.get("p").and_then(Value::as_str).unwrap_or("");
        let u = asset.get("u").and_then(Value::as_str).unwrap_or("");
        let decoded: Option<(u32, u32, Vec<u8>)> = if p.starts_with("data:") {
            let b64 = p.split_once(',').map(|(_, b)| b).unwrap_or("");
            match super::decode_base64(b64) {
                Ok(bytes) => decode_still_bytes(&bytes).ok(),
                Err(_) => None,
            }
        } else if !p.is_empty() {
            let mut candidates: Vec<String> = Vec::new();
            let joined = format!("{u}{p}");
            if !joined.is_empty() {
                candidates.push(joined);
            }
            if !p.is_empty() {
                candidates.push(p.to_owned());
            }
            let mut found = None;
            for cand in candidates {
                if let Some((_, bytes)) = self.loader.read_rel(&self.base_dir, &cand) {
                    if let Ok((w, h, rgba)) = decode_still_bytes(&bytes) {
                        found = Some((w, h, rgba));
                        break;
                    }
                }
                if let Some((_, bytes)) = self.loader.read_rel("", &cand) {
                    if let Ok((w, h, rgba)) = decode_still_bytes(&bytes) {
                        found = Some((w, h, rgba));
                        break;
                    }
                }
                let bare = cand.rsplit(['/', '\\']).next().unwrap_or(&cand);
                if let Some((_, bytes)) = self.loader.find_named_file(bare) {
                    if let Ok((w, h, rgba)) = decode_still_bytes(&bytes) {
                        found = Some((w, h, rgba));
                        break;
                    }
                }
            }
            found
        } else {
            None
        };
        let data = match decoded {
            Some((w, h, rgba)) => Some(ImageAssetData { w, h, rgba }),
            None => {
                if self.strict {
                    self.sink.flag(
                        "lottie-image-asset-missing",
                        "Lottie image asset missing/undecodable",
                        "Image asset pixels unavailable; strict mode fails atomically",
                        &format!("asset:{asset_id}"),
                    );
                    return Err(Open2dError::invalid_input(format!(
                        "Strict Lottie import: image asset `{asset_id}` (`{u}{p}`) is missing or undecodable"
                    )));
                }
                self.placeholder(aw, ah, asset_id, &format!("`{u}{p}` missing or undecodable"))
            }
        };
        self.image_cache.insert(asset_id.to_owned(), data.clone());
        data.ok_or_else(|| Open2dError::invalid_input(format!("Strict Lottie import: image asset `{asset_id}` unavailable")))
    }
}

fn has_nonzero_alpha(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4).any(|px| px[3] != 0)
}


/// Renders one layer list at composition time `t`. Returns one full-canvas RGBA entry per input layer
/// (`None` for invisible, null, inactive or empty layers).
fn render_layer_list(
    layers: &[Value],
    ctx: &mut RenderCtx,
    canvas_w: u32,
    canvas_h: u32,
    t: f64,
    depth: usize,
) -> Result<Vec<Option<(String, Vec<u8>)>>, Open2dError> {
    if depth > 8 {
        return Err(Open2dError::invalid_input("Lottie precomp nesting exceeds depth limit (8)"));
    }
    let mut results: Vec<Option<(String, Vec<u8>)>> = Vec::with_capacity(layers.len());
    for (idx, layer) in layers.iter().enumerate() {
        let name = layer.get("nm").and_then(Value::as_str).unwrap_or("").to_owned();
        let display = if name.is_empty() { format!("layer-{idx}") } else { name.clone() };
        let ty = layer.get("ty").and_then(Value::as_f64).unwrap_or(-1.0).round() as i32;
        let ip = layer.get("ip").and_then(Value::as_f64).unwrap_or(0.0);
        let op = layer.get("op").and_then(Value::as_f64).unwrap_or(f64::INFINITY);
        let active = t >= ip && t < op;
        if !active {
            results.push(None);
            continue;
        }
        if ty == 3 {
            // Null adjustment layer: contributes transform to children via `parent`, draws nothing.
            results.push(None);
            continue;
        }
        let subject = format!("layer:{display}");
        if layer.get("ddd").and_then(Value::as_f64).unwrap_or(0.0) != 0.0 {
            ctx.sink.flag(
                "lottie-3d-projected",
                "Lottie 3D layer",
                "3D layer (ddd=1) flattened to its 2D transform; perspective/camera ignored",
                &subject,
            );
        }
        if layer.get("bm").and_then(Value::as_f64).unwrap_or(0.0) != 0.0 {
            ctx.sink.flag(
                "lottie-blend-mode-normalized",
                "Lottie layer blend mode",
                "Non-normal layer blend mode (bm) composited as normal source-over",
                &subject,
            );
        }
        if layer.get("masksProperties").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false) {
            ctx.sink.flag(
                "lottie-mask-unmapped",
                "Lottie layer mask",
                "masksProperties are not evaluated; layer drawn unmasked",
                &subject,
            );
        }
        if layer.get("tt").and_then(Value::as_f64).unwrap_or(0.0) != 0.0 || layer.get("td").is_some() {
            ctx.sink.flag(
                "lottie-matte-unmapped",
                "Lottie track matte",
                "Track matte (tt/td) is not evaluated; layer drawn without matte",
                &subject,
            );
        }
        if layer.get("ef").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false) {
            ctx.sink.flag(
                "lottie-effect-unmapped",
                "Lottie layer effect",
                "Layer effects (ef) are not evaluated",
                &subject,
            );
        }
        if layer.get("ao").and_then(Value::as_f64).unwrap_or(0.0) != 0.0 {
            ctx.sink.flag(
                "lottie-auto-orient-unsupported",
                "Lottie auto-orient layer",
                "Auto-orient (ao) path-following rotation is not evaluated",
                &subject,
            );
        }

        let mat = resolve_layer_matrix(layers, idx, t, &mut ctx.sink, &subject, 0)?;
        let opacity = layer_opacity(layer, t);
        if opacity <= 0.0001 {
            results.push(None);
            continue;
        }
        match ty {
            4 => {
                let items = layer.get("shapes").and_then(Value::as_array).cloned().unwrap_or_default();
                let mut content = String::new();
                let mut sink = std::mem::take(&mut ctx.sink);
                build_shape_items(&items, t, &mut sink, &subject, &mut content);
                ctx.sink = sink;
                if content.is_empty() {
                    results.push(None);
                    continue;
                }
                let svg = format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{canvas_w}\" height=\"{canvas_h}\" viewBox=\"0 0 {canvas_w} {canvas_h}\"><g transform=\"{}\" opacity=\"{}\">{content}</g></svg>",
                    mat.svg(),
                    fmt_num(opacity)
                );
                match media_svg::rasterize_svg_rgba_sized(&svg, canvas_w, canvas_h) {
                    Ok(rgba) if rgba.len() == (canvas_w as usize) * (canvas_h as usize) * 4 => {
                        results.push(if has_nonzero_alpha(&rgba) { Some((display, rgba)) } else { None });
                    }
                    Ok(_) => {
                        ctx.sink.flag(
                            "lottie-rasterize-failed",
                            "Lottie SVG rasterization",
                            "Boost media-svg returned an unexpected buffer size for a shape layer; layer skipped",
                            &subject,
                        );
                        results.push(None);
                    }
                    Err(e) => {
                        if ctx.strict {
                            return Err(Open2dError::invalid_input(format!("Strict Lottie import: shape layer `{display}` rasterization failed: {e}")));
                        }
                        ctx.sink.flag(
                            "lottie-rasterize-failed",
                            "Lottie SVG rasterization",
                            &format!("Boost media-svg rasterization failed for a shape layer ({e}); layer skipped"),
                            &subject,
                        );
                        results.push(None);
                    }
                }
            }
            1 => {
                let color = layer.get("sc").and_then(Value::as_str).unwrap_or("#000000");
                let sw = layer.get("sw").and_then(Value::as_f64).unwrap_or(canvas_w as f64);
                let sh = layer.get("sh").and_then(Value::as_f64).unwrap_or(canvas_h as f64);
                let safe_color = if color.starts_with('#') && color.len() <= 9 && color[1..].chars().all(|c| c.is_ascii_hexdigit()) { color } else { "#000000" };
                let svg = format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{canvas_w}\" height=\"{canvas_h}\" viewBox=\"0 0 {canvas_w} {canvas_h}\"><g transform=\"{}\" opacity=\"{}\"><rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"{}\"/></g></svg>",
                    mat.svg(),
                    fmt_num(opacity),
                    fmt_num(sw),
                    fmt_num(sh),
                    safe_color
                );
                match media_svg::rasterize_svg_rgba_sized(&svg, canvas_w, canvas_h) {
                    Ok(rgba) if rgba.len() == (canvas_w as usize) * (canvas_h as usize) * 4 => {
                        results.push(if has_nonzero_alpha(&rgba) { Some((display, rgba)) } else { None });
                    }
                    _ => {
                        ctx.sink.flag(
                            "lottie-rasterize-failed",
                            "Lottie SVG rasterization",
                            "Boost media-svg failed to rasterize a solid layer; layer skipped",
                            &subject,
                        );
                        results.push(None);
                    }
                }
            }
            2 => {
                let Some(ref_id) = layer.get("refId").and_then(Value::as_str) else {
                    ctx.sink.flag(
                        "lottie-image-asset-missing",
                        "Lottie image asset missing/undecodable",
                        "Image layer has no `refId`; layer skipped",
                        &subject,
                    );
                    if ctx.strict {
                        return Err(Open2dError::invalid_input(format!("Strict Lottie import: image layer `{display}` has no refId")));
                    }
                    results.push(None);
                    continue;
                };
                let data = match ctx.load_image_asset(ref_id) {
                    Ok(d) => d,
                    Err(e) => return Err(e),
                };
                let mut canvas = vec![0u8; (canvas_w as usize) * (canvas_h as usize) * 4];
                composite_transformed(&mut canvas, canvas_w, canvas_h, &data.rgba, data.w, data.h, mat, opacity);
                results.push(if has_nonzero_alpha(&canvas) { Some((display, canvas)) } else { None });
            }
            0 => {
                let Some(ref_id) = layer.get("refId").and_then(Value::as_str) else {
                    ctx.sink.flag(
                        "lottie-precomp-asset-missing",
                        "Lottie precomp asset missing",
                        "Precomp layer has no refId; layer skipped",
                        &subject,
                    );
                    if ctx.strict {
                        return Err(Open2dError::invalid_input(format!("Strict Lottie import: precomp layer `{display}` has no refId")));
                    }
                    results.push(None);
                    continue;
                };
                let Some(asset) = ctx.assets.get(ref_id).cloned() else {
                    ctx.sink.flag(
                        "lottie-precomp-asset-missing",
                        "Lottie precomp asset missing",
                        "Precomp asset id not found in `assets`; layer skipped",
                        &subject,
                    );
                    if ctx.strict {
                        return Err(Open2dError::invalid_input(format!("Strict Lottie import: precomp asset `{ref_id}` missing")));
                    }
                    results.push(None);
                    continue;
                };
                let Some(children) = asset.get("layers").and_then(Value::as_array).cloned() else {
                    ctx.sink.flag(
                        "lottie-precomp-asset-missing",
                        "Lottie precomp asset missing",
                        "Precomp asset has no `layers` array; layer skipped",
                        &subject,
                    );
                    if ctx.strict {
                        return Err(Open2dError::invalid_input(format!("Strict Lottie import: precomp asset `{ref_id}` has no layers")));
                    }
                    results.push(None);
                    continue;
                };
                let pw = asset.get("w").and_then(Value::as_f64).map(|v| v.round().max(1.0) as u32).unwrap_or(canvas_w.max(1));
                let ph = asset.get("h").and_then(Value::as_f64).map(|v| v.round().max(1.0) as u32).unwrap_or(canvas_h.max(1));
                if (pw as u64) * (ph as u64) > 64_000_000 {
                    return Err(Open2dError::invalid_input(format!("Lottie precomp asset `{ref_id}` exceeds 64M pixel budget")));
                }
                let st = layer.get("st").and_then(Value::as_f64).unwrap_or(0.0);
                let sr = layer.get("sr").and_then(Value::as_f64).filter(|v| v.is_finite() && v.abs() > 1e-9).unwrap_or(1.0);
                let local_t = if layer.get("tm").is_some() {
                    let remap = eval_scalar(layer.get("tm"), t, 0.0);
                    remap * ctx.src_fps
                } else {
                    (t - st) / sr
                };
                let child_results = render_layer_list(&children, ctx, pw, ph, local_t, depth + 1)?;
                let mut precomp = vec![0u8; (pw as usize) * (ph as usize) * 4];
                for entry in child_results.into_iter().rev() {
                    if let Some((_, rgba)) = entry {
                        alpha_over_straight(&mut precomp, &rgba);
                    }
                }
                if !has_nonzero_alpha(&precomp) {
                    results.push(None);
                    continue;
                }
                let mut canvas = vec![0u8; (canvas_w as usize) * (canvas_h as usize) * 4];
                composite_transformed(&mut canvas, canvas_w, canvas_h, &precomp, pw, ph, mat, opacity);
                results.push(if has_nonzero_alpha(&canvas) { Some((display, canvas)) } else { None });
            }
            other => {
                ctx.sink.flag(
                    "lottie-layer-type-unsupported",
                    "Unsupported Lottie layer type",
                    &format!("Layer type ty={other} (e.g. text/audio/camera) is not mapped; layer skipped"),
                    &format!("{subject}:ty={other}"),
                );
                if ctx.strict {
                    return Err(Open2dError::invalid_input(format!(
                        "Strict Lottie import: unsupported layer type ty={other} on layer `{display}`"
                    )));
                }
                results.push(None);
            }
        }
    }
    Ok(results)
}

// ---------------------------------------------------------------------------
// Import entry
// ---------------------------------------------------------------------------

pub(super) fn import_lottie_value(
    value: &Value,
    format_id: &str,
    format_version: &str,
    main_name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
    extra_notes: Vec<String>,
    extra_dependencies: Vec<DependencyStatus>,
) -> Result<ImportAssetResult, Open2dError> {
    let obj = value.as_object().ok_or_else(|| Open2dError::invalid_input("Lottie JSON root must be an object"))?;
    let sr_fr = obj.get("fr").and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(30.0);
    let lw_f = obj.get("w").and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(512.0);
    let lh_f = obj.get("h").and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(512.0);
    let lw = lw_f.round().max(1.0) as u32;
    let lh = lh_f.round().max(1.0) as u32;
    let out_w = request.width.unwrap_or(lw).max(1);
    let out_h = request.height.unwrap_or(lh).max(1);
    if (lw as u64) * (lh as u64) > 64_000_000 || (out_w as u64) * (out_h as u64) > 64_000_000 {
        return Err(Open2dError::invalid_input(format!(
            "Lottie canvas {lw}x{lh} (output {out_w}x{out_h}) exceeds the 64M pixel budget"
        )));
    }
    let ip = obj.get("ip").and_then(Value::as_f64).unwrap_or(0.0);
    let op = obj.get("op").and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(ip + sr_fr);
    if op <= ip {
        return Err(Open2dError::invalid_input(format!("Lottie composition has empty frame range ip={ip} op={op}")));
    }
    let out_fps = request.fps.unwrap_or_else(|| sr_fr.round().clamp(1.0, 120.0) as u32).clamp(1, 240);
    let natural_frames = (((op - ip) * out_fps as f64 / sr_fr).round() as i64).max(1) as u32;
    let duration_frames = request.duration_frames.unwrap_or(natural_frames).max(1);

    let layers = obj.get("layers").and_then(Value::as_array).cloned().unwrap_or_default();
    if layers.is_empty() {
        return Err(Open2dError::invalid_input("Lottie JSON has no layers"));
    }
    let mut assets: BTreeMap<String, Value> = BTreeMap::new();
    if let Some(arr) = obj.get("assets").and_then(Value::as_array) {
        for a in arr {
            if let Some(id) = a.get("id").and_then(Value::as_str) {
                assets.insert(id.to_owned(), a.clone());
            }
        }
    }

    let mut ctx = RenderCtx {
        assets: assets.clone(),
        loader,
        base_dir: main_dir.to_owned(),
        image_cache: BTreeMap::new(),
        image_errors: BTreeMap::new(),
        sink: LossSink::default(),
        strict: request.strict,
        src_fps: sr_fr,
    };

// When the requested output canvas differs from the Lottie composition size, wrap every
    // layer under a synthetic scaled null parent so SVG viewport and pixel compositor share it.
    let mut work_layers: Vec<Value> = Vec::with_capacity(layers.len() + 1);
    let mut layer_slot: Vec<Option<usize>> = vec![None; layers.len()];
    if out_w != lw || out_h != lh {
        let sx = out_w as f64 / lw as f64;
        let sy = out_h as f64 / lh as f64;
        work_layers.push(serde_json::json!({
            "ind": 9_000_000,
            "nm": "stage-scale",
            "ty": 3,
            "ip": ip,
            "op": op,
            "ks": {
                "a": {"a": 0, "k": [0, 0]},
                "p": {"a": 0, "k": [0, 0]},
                "s": {"a": 0, "k": [sx * 100.0, sy * 100.0]},
                "r": {"a": 0, "k": 0},
                "o": {"a": 0, "k": 100}
            }
        }));
        for (src_idx, layer) in layers.iter().enumerate() {
            let mut copy = layer.clone();
            if let Some(obj) = copy.as_object_mut() {
                if obj.get("parent").is_none() {
                    obj.insert("parent".to_owned(), Value::from(9_000_000));
                }
            }
            layer_slot[src_idx] = Some(work_layers.len());
            work_layers.push(copy);
        }
    } else {
        for (src_idx, layer) in layers.iter().enumerate() {
            layer_slot[src_idx] = Some(work_layers.len());
            work_layers.push(layer.clone());
        }
    }

    let mut project = new_project(main_name, out_w, out_h, out_fps, duration_frames, true)?;
    project.name = main_name.to_owned();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);

    let mut created_layers: Vec<Layer> = Vec::new();
    let mut created_assets: Vec<BitmapAsset> = Vec::new();
    let mut created_elements: Vec<Element> = Vec::new();
    let mut source_map: BTreeMap<String, String> = BTreeMap::new();
    let mut next_order = 0i32;
    let mut skipped_invisible = 0usize;

    // Bottom -> top in Open2D; Lottie's `layers` array is top -> bottom.
    for src_idx in (0..layers.len()).rev() {
        let Some(work_idx) = layer_slot[src_idx] else { continue };
        let layer_def = &layers[src_idx];
        let layer_name = layer_def.get("nm").and_then(Value::as_str).unwrap_or("").to_owned();
        let base_label = if layer_name.is_empty() { format!("layer-{src_idx}") } else { layer_name };
        let layer_id = format!("lottie-layer-{src_idx}");
        let mut frame_entries: Vec<Option<String>> = Vec::with_capacity(duration_frames as usize);
        let mut last_elem: Option<(String, Vec<u8>)> = None;
        let mut produced_any = false;

        for out_idx in 0..duration_frames {
            let t = ip + out_idx as f64 * sr_fr / out_fps as f64;
            let per_layer = render_layer_list(&work_layers, &mut ctx, out_w, out_h, t, 0)?;
            let rendered = per_layer
                .get(work_idx)
                .and_then(|entry| entry.as_ref())
                .map(|(_, rgba)| rgba.clone());
            let Some(rgba) = rendered else {
                frame_entries.push(None);
                last_elem = None;
                continue;
            };
            if let Some((elem_id, prev_rgba)) = &last_elem {
                if prev_rgba == &rgba {
                    frame_entries.push(Some(elem_id.clone()));
                    produced_any = true;
                    continue;
                }
            }
            let asset_id = format!("lottie-asset-{src_idx}-f{out_idx}");
            let elem_id = format!("lottie-elem-{src_idx}-f{out_idx}");
            created_assets.push(BitmapAsset { id: asset_id.clone(), width: out_w, height: out_h, rgba: rgba.clone() });
            created_elements.push(Element::Bitmap {
                id: elem_id.clone(),
                asset: asset_id,
                x: 0.0,
                y: 0.0,
                width: out_w as f32,
                height: out_h as f32,
            });
            frame_entries.push(Some(elem_id.clone()));
            last_elem = Some((elem_id, rgba));
            produced_any = true;
        }
        if !produced_any {
            skipped_invisible += 1;
            continue;
        }
        let layer = Layer {
            id: layer_id.clone(),
            name: base_label.clone(),
            order: next_order,
            frames: frame_entries,
            transform: Transform::default(),
            opacity: 1.0,
            opacity_keys: Vec::new(),
            blend: "normal".to_owned(),
            order_keys: Vec::new(),
            tint: [1.0, 1.0, 1.0],
            tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
            tween: None,
            mask: None,
            mask_space: "layer".to_owned(),
            mask_keys: Vec::new(),
            binding: None,
            visible: true,
            deformers: Vec::new(),
            secondary: false,
            skin: None,
        };
        next_order += 1;
        source_map.insert(format!("lottie:layer:{src_idx}:{base_label}"), layer_id);
        created_layers.push(layer);
    }

    if created_layers.is_empty() {
        ctx.sink.flag(
            "lottie-no-visible-content",
            "Lottie timeline content",
            "No layer produced visible pixels in the sampled frame range",
            main_name,
        );
    }

    let layer_count = created_layers.len();
    let asset_count = created_assets.len();
    project.assets = created_assets;
    project.components[root_index].elements = created_elements;
    project.components[root_index].layers = created_layers;
    verify_roundtrip(&project)?;

    if request.strict && layer_count == 0 {
        return Err(Open2dError::invalid_input("Strict Lottie import: no visible rasterizable layer produced in the timeline range"));
    }

    let image_failures = ctx.image_errors.len();
    let clean = image_failures == 0 && layer_count > 0;
    // Vectors are intentionally baked to bitmaps; always disclose.
    ctx.sink.flag(
        "lottie-vectors-baked-to-bitmaps",
        "Lottie vector geometry",
        "Vector shapes/fills/strokes are rasterized per layer per frame via Boost media-svg; layers and timing remain editable, vector curves are not preserved as editable geometry",
        main_name,
    );
    let losses: Vec<ImportLoss> = ctx.sink.into_losses(main_name);

    let mut dependencies = extra_dependencies;
    dependencies.push(DependencyStatus {
        kind: "source-document".to_owned(),
        path: main_name.to_owned(),
        status: "embedded".to_owned(),
        detail: format!(
            "Lottie JSON parsed: {lw}x{lh} @ {sr_fr} fps, frames [{ip}, {op}), {} top-level layer(s)",
            layers.len()
        ),
    });
    let mut notes = extra_notes;
    notes.push(format!(
        "Lottie composition `{main_name}` v{format_version}: {lw}x{lh} @ {sr_fr} fps, sampled {duration_frames} frame(s) at {out_fps} fps into output canvas {out_w}x{out_h}"
    ));
    notes.push(format!(
        "Layer order reversed from Lottie top-first to Open2D bottom-first (`order` ascending); {layer_count} drawable layer(s) created, {skipped_invisible} invisible/empty layer(s) skipped"
    ));
    notes.push("Each layer is baked to full-canvas transparent bitmap frames (identical consecutive frames reuse one asset); pure 2D affine only".to_owned());
    notes.push("F2 (frame exposure switching) is scoped to timeline playback of the baked frame sequence; F3 covers editable per-layer frame lists".to_owned());

    let mut achieved: Vec<&str> = vec!["F0"];
    if clean {
        achieved.push("F1");
    }
    if clean && duration_frames > 1 {
        achieved.push("F2");
    }
    if layer_count > 0 {
        achieved.push("F3");
    }
    achieved.push("F4");

    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: format_id.to_owned(),
            format_version: format_version.to_owned(),
            achieved_level: highest_level(&achieved).to_owned(),
            levels: levels_for(&achieved),
            losses,
            source_map,
            dependencies,
            animations: vec![AnimationInfo {
                name: "main".to_owned(),
                duration_seconds: ((op - ip) / sr_fr).max(0.0),
                imported: true,
            }],
            layers_created: layer_count,
            parameters_created: 0,
            assets_created: asset_count,
            verified_roundtrip: true,
            notes,
        },
    })
}

// ---------------------------------------------------------------------------
// dotLottie (ZIP container) detection and import
// ---------------------------------------------------------------------------

/// Returns `Some(manifest_version)` when the ZIP looks like a dotLottie bundle.
pub(super) fn is_dotlottie_zip(zip: &super::import_zip::ZipStore) -> Option<String> {
    let manifest_bytes = zip
        .read_exact_norm("manifest.json")
        .map(|(_, b)| b)
        .or_else(|| zip.read_named("manifest.json").map(|(_, b)| b))?;
    let manifest: Value = serde_json::from_slice(&manifest_bytes).ok()?;
    let manifest_obj = manifest.as_object()?;
    let has_manifest_anims = manifest_obj.get("animations").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false);
    let has_anim_files = zip.norm_keys().iter().any(|k| {
        let lower = k.to_ascii_lowercase();
        lower.starts_with("animations/") && lower.ends_with(".json")
    });
    if !has_manifest_anims && !has_anim_files {
        return None;
    }
    let version = manifest_obj.get("version").and_then(Value::as_str).unwrap_or("1.0").to_owned();
    Some(version)
}

pub(super) fn import_dotlottie(
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let zip = loader
        .zip
        .as_ref()
        .ok_or_else(|| Open2dError::invalid_input("dotLottie import requires a ZIP container"))?;
    let manifest_bytes = zip
        .read_exact_norm("manifest.json")
        .map(|(_, b)| b)
        .or_else(|| zip.read_named("manifest.json").map(|(_, b)| b))
        .ok_or_else(|| Open2dError::invalid_input("dotLottie archive missing manifest.json"))?;
    let manifest: Value = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| Open2dError::invalid_input(format!("dotLottie manifest.json parse failed: {e}")))?;
    let manifest_version = manifest.get("version").and_then(Value::as_str).unwrap_or("1.0").to_owned();

    // Build animation id list from manifest (preferred) or animation JSON members.
    let mut anim_ids: Vec<String> = Vec::new();
    if let Some(arr) = manifest.get("animations").and_then(Value::as_array) {
        for a in arr {
            if let Some(id) = a.get("id").and_then(Value::as_str) {
                if !id.trim().is_empty() {
                    anim_ids.push(id.trim().to_owned());
                }
            }
        }
    }
    if anim_ids.is_empty() {
        for key in zip.norm_keys() {
            let lower = key.to_ascii_lowercase();
            if lower.starts_with("animations/") && lower.ends_with(".json") {
                let id = key.rsplit('/').next().unwrap_or(&key).trim_end_matches(".json").trim_end_matches(".JSON");
                if !id.is_empty() {
                    anim_ids.push(id.to_owned());
                }
            }
        }
    }
    if anim_ids.is_empty() {
        return Err(Open2dError::invalid_input("dotLottie archive contains no animations"));
    }
    let selected = match &request.animation {
        Some(want) => {
            if !anim_ids.iter().any(|id| id == want) {
                return Err(Open2dError::invalid_input(format!(
                    "dotLottie animation `{want}` not found (available: {})",
                    anim_ids.join(", ")
                )));
            }
            want.clone()
        }
        None => anim_ids[0].clone(),
    };

    let key_candidates = [
        format!("animations/{selected}.json"),
        format!("animations/{selected}.JSON"),
    ];
    let mut anim_bytes: Option<Vec<u8>> = None;
    for cand in &key_candidates {
        if let Some((_, b)) = zip.read_exact_norm(cand) {
            anim_bytes = Some(b);
            break;
        }
    }
    if anim_bytes.is_none() {
        // Case-insensitive match.
        let want_lower = format!("animations/{selected}.json").to_ascii_lowercase();
        for key in zip.norm_keys() {
            if key.to_ascii_lowercase() == want_lower {
                anim_bytes = zip.read_by_norm(&key);
                if anim_bytes.is_some() {
                    break;
                }
            }
        }
    }
    let anim_bytes = anim_bytes.ok_or_else(|| {
        Open2dError::invalid_input(format!("dotLottie archive missing animation JSON for `{selected}`"))
    })?;
    let value: Value = serde_json::from_slice(&anim_bytes)
        .map_err(|e| Open2dError::invalid_input(format!("dotLottie animation `{selected}` JSON parse failed: {e}")))?;
    if !looks_like_lottie(&value) {
        return Err(Open2dError::invalid_input(format!(
            "dotLottie animation `{selected}` JSON is not a Lottie document"
        )));
    }
    let version = value.get("v").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| manifest_version.clone());
    let extra_notes = vec![
        format!("dotLottie manifest version {manifest_version}: imported animation `{selected}` of [{}]", anim_ids.join(", ")),
        "Companion images resolved from the archive root/`images` directory via the ZIP resource loader".to_owned(),
    ];
    let extra_deps = vec![
        DependencyStatus {
            kind: "dotlottie-manifest".to_owned(),
            path: "manifest.json".to_owned(),
            status: "embedded".to_owned(),
            detail: format!("dotLottie manifest parsed ({} animation(s))", anim_ids.len()),
        },
        DependencyStatus {
            kind: "dotlottie-animation".to_owned(),
            path: format!("animations/{selected}.json"),
            status: "embedded".to_owned(),
            detail: "Selected Lottie animation JSON from the dotLottie ZIP".to_owned(),
        },
    ];
    let main_name = request.name.clone().unwrap_or_else(|| "dotlottie".to_owned());
    import_lottie_value(&value, "dotlottie", &version, &main_name, "", loader, request, extra_notes, extra_deps)
}
