//! CPU frame rendering through the neutral raster and canvas primitives.
//!
//! The renderer separates three source spaces explicitly:
//!
//! * [`ClipSpace::LayerClip`] — the old layer-local clip window. The authored
//!   mask lives in layer-local coordinates and is placed by the layer effective
//!   affine (entry placement followed by the first resolved parametric node).
//!   This preserves the behaviour of existing projects untouched.
//! * [`ClipSpace::StageFixed`] — a window authored directly in stage
//!   coordinates; it receives no layer affine. Kept as a distinct placement so a
//!   fixed clip cannot be confused with a layer- or mesh-following one.
//! * [`ClipSpace::ClipFollowing`] — the mask follows the piece. The authored
//!   polygon lives in the mesh source frame and is placed through the same final
//!   vertices and triangle mapping used by the texture, strokes, anchors and
//!   inverse hit lookup.
//!
//! A resolved mesh is the only clip-following signal carried by the frame
//! table; a plain layer keeps the old layer-clip path.

use geometry::{Affine2, Rgba};
use media_canvas::{BlendMode, LayerStack};
pub use media_image::Frame;
use media_image::{Bitmap, Fit};
use media_raster::{AlphaMatte, Paint};

use crate::Open2dError;
use crate::eval::{DrawLayer, EvalOverrides, ResolvedDraw, ResolvedFix, ResolvedUvMesh, collect_frame};
use crate::model::{BitmapAsset, Element, Mask, Stage, Stroke, VectorShape};

/// Half-open interior test epsilon shared by mesh location and mask tests.
const EPSILON: f32 = 1e-6;

fn matrix_affine(matrix: [f32; 6]) -> Affine2 {
    Affine2 { a: matrix[0], b: matrix[1], c: matrix[2], d: matrix[3], tx: matrix[4], ty: matrix[5] }
}

/// Old layer clip placement: entry placement followed by the first resolved
/// parametric node's local matrix. The non-mesh branch applies only the first
/// node's applicable range; later nodes stay on their own resolved positions.
fn effective_affine(info: &DrawLayer) -> Affine2 {
    let base = matrix_affine(info.matrix);
    match info.nodes.first() {
        Some(node) => base.then(&matrix_affine(node.local_matrix)),
        None => base,
    }
}

fn transform_points(points: &[[f32; 2]], affine: &Affine2) -> Vec<[f32; 2]> {
    points.iter().map(|point| affine.apply(*point)).collect()
}

fn shape_points(shape: &VectorShape) -> Vec<[f32; 2]> {
    match shape {
        VectorShape::Rect { x, y, width, height } => {
            vec![[*x, *y], [*x + *width, *y], [*x + *width, *y + *height], [*x, *y + *height]]
        }
        VectorShape::Circle { cx, cy, radius } => {
            let steps = 48;
            (0..steps)
                .map(|step| {
                    let angle = step as f32 / steps as f32 * std::f32::consts::TAU;
                    [*cx + radius * angle.cos(), *cy + radius * angle.sin()]
                })
                .collect()
        }
        VectorShape::Polygon { points } => points.clone(),
    }
}

fn ellipse_points(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<[f32; 2]> {
    let steps = 48;
    (0..steps)
        .map(|step| {
            let angle = step as f32 / steps as f32 * std::f32::consts::TAU;
            [cx + rx * angle.cos(), cy + ry * angle.sin()]
        })
        .collect()
}

fn mask_points(mask: &Mask) -> Vec<[f32; 2]> {
    match mask {
        Mask::Rect { x, y, width, height } => {
            vec![[*x, *y], [*x + *width, *y], [*x + *width, *y + *height], [*x, *y + *height]]
        }
        Mask::Ellipse { cx, cy, radius_x, radius_y } => ellipse_points(*cx, *cy, *radius_x, *radius_y),
        Mask::Polygon { points } => points.clone(),
    }
}

fn draw_stroke(frame: &mut Frame, points: &[[f32; 2]], stroke: &Stroke) {
    if points.len() < 2 || stroke.width <= 0.0 {
        return;
    }
    let mut closed = points.to_vec();
    closed.push(points[0]);
    frame.stroke_polyline(&closed, stroke.width, Rgba(stroke.color), 1.0, false);
}

#[inline]
fn cross2(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

/// Which source space an authored clip window lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipSpace {
    /// Old layer-local clip, placed by the layer effective affine.
    LayerClip,
    /// Stage-coordinate fixed window; no layer affine applies.
    StageFixed,
    /// Clip-following: mapped through the final mesh vertices and triangles.
    ClipFollowing,
}

/// Resolves the clip space for one resolved draw from existing signals only.
/// A resolved mesh means the window follows the piece; a plain layer keeps the
/// old layer-clip behaviour so existing projects are not globally rewritten.
fn clip_space(info: &DrawLayer) -> ClipSpace {
    if info.mask_space == "stage" {
        return ClipSpace::StageFixed;
    }
    if info.uv_mesh.is_some() || info.mesh.is_some() {
        ClipSpace::ClipFollowing
    }
    else {
        ClipSpace::LayerClip
    }
}

/// Outcome of locating a stage point in the shared final mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MeshLocation {
    /// Inside a non-degenerate triangle; carries the triangle index and weights.
    Hit(usize, [f32; 3]),
    /// Outside every triangle.
    Miss,
    /// Covered only by a degenerate triangle; skipped and reported separately.
    Degenerate,
}

fn point_in_triangle_bounds(point: [f32; 2], v0: [f32; 2], v1: [f32; 2], v2: [f32; 2]) -> bool {
    let min_x = v0[0].min(v1[0]).min(v2[0]) - EPSILON;
    let max_x = v0[0].max(v1[0]).max(v2[0]) + EPSILON;
    let min_y = v0[1].min(v1[1]).min(v2[1]) - EPSILON;
    let max_y = v0[1].max(v1[1]).max(v2[1]) + EPSILON;
    point[0] >= min_x && point[0] <= max_x && point[1] >= min_y && point[1] <= max_y
}

/// Shared final vertex and triangle mapping for a clip-following piece.
///
/// The same mapping feeds the matte, the fix stroke, anchors and inverse hit
/// lookup. A mesh is located per frame: the solver never keeps a vertex-index
/// binding to a previous topology, so a topology change does not implicitly
/// rebind old indices.
#[derive(Debug, Clone)]
pub struct MeshMapping {
    /// Final stage-space vertices.
    vertices: Vec<[f32; 2]>,
    /// Normalized source coordinates matching [`Self::vertices`].
    uvs: Vec<[f32; 2]>,
    /// Triangles of vertex indices.
    triangles: Vec<[u32; 3]>,
    /// Element-local source box `[x, y, width, height]` the UVs sample.
    source_box: [f32; 4],
}

impl MeshMapping {
    /// Builds the shared mapping from a resolved UV mesh and its element-local
    /// source box.
    pub fn from_uv_mesh(mesh: &ResolvedUvMesh, source_box: [f32; 4]) -> Self {
        Self {
            vertices: mesh.vertices.clone(),
            uvs: mesh.uvs.clone(),
            triangles: mesh.triangles.clone(),
            source_box,
        }
    }

    /// Locates a stage point in the mesh. Returns the triangle index and the
    /// barycentric weights when the point lies in a non-degenerate triangle.
    /// Degenerate triangles are skipped; a seam splits the same vertex into the
    /// two triangles on either side.
    pub fn locate(&self, point: [f32; 2]) -> Option<(usize, [f32; 3])> {
        match self.locate_classified(point) {
            MeshLocation::Hit(tri_index, weights) => Some((tri_index, weights)),
            MeshLocation::Miss | MeshLocation::Degenerate => None,
        }
    }

    /// Locates a stage point, distinguishing a real hit from a point covered
    /// only by a degenerate triangle. A degenerate triangle is reported
    /// separately and is never used to attribute a source coordinate.
    pub fn locate_classified(&self, point: [f32; 2]) -> MeshLocation {
        let mut saw_degenerate = false;
        for (tri_index, triangle) in self.triangles.iter().enumerate() {
            let (Some(&v0), Some(&v1), Some(&v2)) = (
                self.vertices.get(triangle[0] as usize),
                self.vertices.get(triangle[1] as usize),
                self.vertices.get(triangle[2] as usize),
            )
            else {
                continue;
            };
            let area = cross2([v1[0] - v0[0], v1[1] - v0[1]], [v2[0] - v0[0], v2[1] - v0[1]]);
            if area.abs() <= EPSILON {
                if point_in_triangle_bounds(point, v0, v1, v2) {
                    saw_degenerate = true;
                }
                continue;
            }
            let w0 = cross2([v1[0] - point[0], v1[1] - point[1]], [v2[0] - point[0], v2[1] - point[1]]) / area;
            let w1 = cross2([v2[0] - point[0], v2[1] - point[1]], [v0[0] - point[0], v0[1] - point[1]]) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 >= -EPSILON && w1 >= -EPSILON && w2 >= -EPSILON {
                return MeshLocation::Hit(tri_index, [w0, w1, w2]);
            }
        }
        if saw_degenerate {
            MeshLocation::Degenerate
        }
        else {
            MeshLocation::Miss
        }
    }

    /// Recovers the element-local source point for a located triangle and weights.
    pub fn source_point(&self, tri_index: usize, weights: [f32; 3]) -> [f32; 2] {
        let triangle = self.triangles[tri_index];
        let uv = [
            weights[0] * self.uvs[triangle[0] as usize][0]
                + weights[1] * self.uvs[triangle[1] as usize][0]
                + weights[2] * self.uvs[triangle[2] as usize][0],
            weights[0] * self.uvs[triangle[0] as usize][1]
                + weights[1] * self.uvs[triangle[1] as usize][1]
                + weights[2] * self.uvs[triangle[2] as usize][1],
        ];
        let [bx, by, bw, bh] = self.source_box;
        [bx + uv[0] * bw, by + uv[1] * bh]
    }

    /// Stage-space bounding box of the final vertices.
    fn bounds(&self) -> [f32; 4] {
        let mut min = [f32::INFINITY, f32::INFINITY];
        let mut max = [f32::NEG_INFINITY, f32::NEG_INFINITY];
        for vertex in &self.vertices {
            min[0] = min[0].min(vertex[0]);
            min[1] = min[1].min(vertex[1]);
            max[0] = max[0].max(vertex[0]);
            max[1] = max[1].max(vertex[1]);
        }
        [min[0], min[1], max[0], max[1]]
    }
}

/// Inverts one stage point through a resolved UV mesh into its element-local
/// source point. This is the shared inverse used by the clip-following matte
/// and by anchor / hit inverse lookups.
#[must_use]
pub fn inverse_uv_point(mesh: &ResolvedUvMesh, source_box: [f32; 4], point: [f32; 2]) -> Option<[f32; 2]> {
    let mapping = MeshMapping::from_uv_mesh(mesh, source_box);
    mapping.locate(point).map(|(tri, weights)| mapping.source_point(tri, weights))
}

/// Half-open point-in-mask test in the authored source frame.
fn mask_contains(mask: &Mask, point: [f32; 2]) -> bool {
    match mask {
        Mask::Rect { x, y, width, height } => {
            point[0] >= *x && point[0] < x + width && point[1] >= *y && point[1] < y + height
        }
        Mask::Ellipse { cx, cy, radius_x, radius_y } => {
            let dx = (point[0] - cx) / radius_x;
            let dy = (point[1] - cy) / radius_y;
            dx * dx + dy * dy <= 1.0 + EPSILON
        }
        Mask::Polygon { points } => point_in_polygon(point, points),
    }
}

fn point_in_polygon(point: [f32; 2], polygon: &[[f32; 2]]) -> bool {
    if polygon.len() < 3 {
        return false;
    }
    let mut inside = false;
    for i in 0..polygon.len() {
        let a = polygon[i];
        let b = polygon[(i + 1) % polygon.len()];
        if (a[1] > point[1]) != (b[1] > point[1]) {
            let crossing = a[0] + (point[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if crossing > point[0] {
                inside = !inside;
            }
        }
    }
    inside
}

/// Element-local source box for the mesh mapping.
fn source_box(element: &Element) -> [f32; 4] {
    match element {
        Element::Bitmap { x, y, width, height, .. } => [*x, *y, *width, *height],
        Element::Vector { shape, .. } => {
            let points = shape_points(shape);
            let min_x = points.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
            let min_y = points.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
            let max_x = points.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
            let max_y = points.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
            [min_x, min_y, max_x - min_x, max_y - min_y]
        }
        Element::Instance { .. } => [0.0, 0.0, 1.0, 1.0],
    }
}

/// Bilinear source sample that premultiplies alpha before interpolation and
/// returns `[premultiplied r, g, b, straight alpha]`; straight RGB never picks
/// up the colour of transparent neighbours.
fn sample_asset_premultiplied(asset: &BitmapAsset, u: f32, v: f32) -> [f32; 4] {
    let max_x = asset.width.saturating_sub(1) as f32;
    let max_y = asset.height.saturating_sub(1) as f32;
    let x = (u.clamp(0.0, 1.0) * max_x).clamp(0.0, max_x);
    let y = (v.clamp(0.0, 1.0) * max_y).clamp(0.0, max_y);
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let x1 = (x0 + 1).min(asset.width.saturating_sub(1));
    let y1 = (y0 + 1).min(asset.height.saturating_sub(1));
    let at = |px: u32, py: u32| -> [f32; 4] {
        let index = ((py * asset.width + px) as usize) * 4;
        let alpha = f32::from(asset.rgba[index + 3]);
        let factor = alpha / 255.0;
        [
            f32::from(asset.rgba[index]) * factor,
            f32::from(asset.rgba[index + 1]) * factor,
            f32::from(asset.rgba[index + 2]) * factor,
            alpha,
        ]
    };
    let (c00, c10, c01, c11) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    let mut out = [0.0f32; 4];
    for channel in 0..4 {
        let top = c00[channel] * (1.0 - fx) + c10[channel] * fx;
        let bottom = c01[channel] * (1.0 - fx) + c11[channel] * fx;
        out[channel] = top * (1.0 - fy) + bottom * fy;
    }
    out
}

fn rasterize_uv_mesh(frame: &mut Frame, asset: &BitmapAsset, mesh: &ResolvedUvMesh) -> Result<(), Open2dError> {
    if asset.width == 0 || asset.height == 0 {
        return Err(Open2dError::invalid_scene(format!("bitmap asset `{}` has empty dimensions", asset.id)));
    }
    if mesh.vertices.len() != mesh.uvs.len() {
        return Err(Open2dError::internal("uv mesh vertices and uvs differ in length"));
    }
    let mut painted = vec![false; (frame.width as usize) * (frame.height as usize)];
    for triangle in &mesh.triangles {
        let mut indices = [triangle[0] as usize, triangle[1] as usize, triangle[2] as usize];
        for index in indices {
            if index >= mesh.vertices.len() {
                return Err(Open2dError::invalid_scene(format!(
                    "uv mesh triangle references vertex {index} out of {} vertices",
                    mesh.vertices.len()
                )));
            }
        }
        let p0 = mesh.vertices[indices[0]];
        let mut p1 = mesh.vertices[indices[1]];
        let mut p2 = mesh.vertices[indices[2]];
        let uv0 = mesh.uvs[indices[0]];
        let mut uv1 = mesh.uvs[indices[1]];
        let mut uv2 = mesh.uvs[indices[2]];
        let mut area = cross2([p1[0] - p0[0], p1[1] - p0[1]], [p2[0] - p0[0], p2[1] - p0[1]]);
        if area < 0.0 {
            std::mem::swap(&mut p1, &mut p2);
            std::mem::swap(&mut uv1, &mut uv2);
            indices.swap(1, 2);
            area = -area;
        }
        if area <= 1e-9 {
            continue;
        }
        let min_x = p0[0].min(p1[0]).min(p2[0]);
        let max_x = p0[0].max(p1[0]).max(p2[0]);
        let min_y = p0[1].min(p1[1]).min(p2[1]);
        let max_y = p0[1].max(p1[1]).max(p2[1]);
        let x_start = ((min_x - 0.5).floor() as i64).max(0);
        let x_end = ((max_x - 0.5).ceil() as i64).min(i64::from(frame.width) - 1);
        let y_start = ((min_y - 0.5).floor() as i64).max(0);
        let y_end = ((max_y - 0.5).ceil() as i64).min(i64::from(frame.height) - 1);
        if x_end < x_start || y_end < y_start {
            continue;
        }
        for py in y_start..=y_end {
            for px in x_start..=x_end {
                let sample = [px as f32 + 0.5, py as f32 + 0.5];
                let w0 = cross2([p1[0] - sample[0], p1[1] - sample[1]], [p2[0] - sample[0], p2[1] - sample[1]]) / area;
                let w1 = cross2([p2[0] - sample[0], p2[1] - sample[1]], [p0[0] - sample[0], p0[1] - sample[1]]) / area;
                let w2 = cross2([p0[0] - sample[0], p0[1] - sample[1]], [p1[0] - sample[0], p1[1] - sample[1]]) / area;
                if w0 < -EPSILON || w1 < -EPSILON || w2 < -EPSILON {
                    continue;
                }
                let index = py as u32 * frame.width + px as u32;
                if painted[index as usize] {
                    continue;
                }
                let u = (w0 * uv0[0] + w1 * uv1[0] + w2 * uv2[0]).clamp(0.0, 1.0);
                let v = (w0 * uv0[1] + w1 * uv1[1] + w2 * uv2[1]).clamp(0.0, 1.0);
                let texel = sample_asset_premultiplied(asset, u, v);
                let alpha = texel[3];
                if alpha <= 0.0 {
                    continue;
                }
                let inverse = 255.0 / alpha;
                let color = Rgba([
                    (texel[0] * inverse).clamp(0.0, 255.0).round() as u8,
                    (texel[1] * inverse).clamp(0.0, 255.0).round() as u8,
                    (texel[2] * inverse).clamp(0.0, 255.0).round() as u8,
                    alpha.clamp(0.0, 255.0).round() as u8,
                ]);
                frame.blend(px as u32, py as u32, color);
                painted[index as usize] = true;
            }
        }
    }
    Ok(())
}

fn draw_content<S: Stage + ?Sized>(frame: &mut Frame, draw: &ResolvedDraw, stage: &S) -> Result<(), Open2dError> {
    let info = &draw.info;
    let affine = effective_affine(info);
    match &draw.element {
        Element::Vector { shape, fill, stroke, .. } => {
            let color = info.fill.unwrap_or(*fill);
            if let Some(mesh) = &info.mesh
                && mesh.len() >= 3
            {
                frame.fill_polygon(mesh, Rgba(color), false);
                if let Some(stroke) = stroke {
                    draw_stroke(frame, mesh, stroke);
                }
                return Ok(());
            }
            let points = transform_points(&shape_points(shape), &affine);
            frame.fill_polygon(&points, Rgba(color), false);
            if let Some(stroke) = stroke {
                draw_stroke(frame, &points, stroke);
            }
            Ok(())
        }
        Element::Bitmap { asset, x, y, width, height, .. } => {
            let source = stage
                .asset(asset)
                .ok_or_else(|| Open2dError::invalid_scene(format!("missing bitmap asset `{asset}`")))?;
            if let Some(mesh) = &info.uv_mesh {
                rasterize_uv_mesh(frame, source, mesh)?;
                return Ok(());
            }
            let bitmap = Bitmap::new(source.width, source.height, source.rgba.clone());
            let mut local = Frame::new(frame.width, frame.height);
            local.draw_bitmap_cropped(&bitmap, *x, *y, *width, *height, Fit::Stretch, 1.0, 0.0, None);
            if info.scale > 1e-6 {
                let position = [info.x / frame.width as f32, info.y / frame.height as f32];
                frame.composite_transformed(&local, info.scale, info.rotation, [0.0, 0.0], position, 1.0);
            }
            Ok(())
        }
        Element::Instance { id, .. } => Err(Open2dError::internal(format!(
            "resolved draw table still contains instance `{id}`"
        ))),
    }
}

/// Old layer clip: authored polygon placed by the layer effective affine.
fn draw_layer_mask(frame: &mut Frame, mask: &Mask, affine: &Affine2) {
    let points = transform_points(&mask_points(mask), affine);
    frame.fill_polygon(&points, Rgba([255, 255, 255, 255]), false);
}

/// Stage-fixed window: authored polygon already lives in stage coordinates.
fn draw_stage_mask(frame: &mut Frame, mask: &Mask) {
    frame.fill_polygon(&mask_points(mask), Rgba([255, 255, 255, 255]), false);
}

/// Clip-following matte: each stage pixel in the final mesh is inverted through
/// the shared vertex/triangle mapping and tested against the authored mask in
/// the mesh source frame.
fn draw_mesh_mask(frame: &mut Frame, mask: &Mask, mapping: &MeshMapping) {
    let [min_x, min_y, max_x, max_y] = mapping.bounds();
    let x_start = ((min_x - 0.5).floor() as i64).max(0);
    let x_end = ((max_x - 0.5).ceil() as i64).min(i64::from(frame.width) - 1);
    let y_start = ((min_y - 0.5).floor() as i64).max(0);
    let y_end = ((max_y - 0.5).ceil() as i64).min(i64::from(frame.height) - 1);
    if x_end < x_start || y_end < y_start {
        return;
    }
    for py in y_start..=y_end {
        for px in x_start..=x_end {
            let sample = [px as f32 + 0.5, py as f32 + 0.5];
            let Some((tri, weights)) = mapping.locate(sample) else {
                continue;
            };
            let source = mapping.source_point(tri, weights);
            if mask_contains(mask, source) {
                frame.blend(px as u32, py as u32, Rgba([255, 255, 255, 255]));
            }
        }
    }
}

/// Applies the layer's straight-alpha tint: `tex * light + (1 - tex) * dark` per RGB channel.
fn apply_layer_tint(frame: &mut Frame, tint: [f32; 3], dark: [f32; 3]) {
    let light_identity = (tint[0] - 1.0).abs() <= 1e-6 && (tint[1] - 1.0).abs() <= 1e-6 && (tint[2] - 1.0).abs() <= 1e-6;
    let dark_identity = dark[0].abs() <= 1e-6 && dark[1].abs() <= 1e-6 && dark[2].abs() <= 1e-6;
    if light_identity && dark_identity {
        return;
    }
    let lr = tint[0].clamp(0.0, 1.0);
    let lg = tint[1].clamp(0.0, 1.0);
    let lb = tint[2].clamp(0.0, 1.0);
    let dr = dark[0].clamp(0.0, 1.0);
    let dg = dark[1].clamp(0.0, 1.0);
    let db = dark[2].clamp(0.0, 1.0);
    for px in frame.pixels.chunks_exact_mut(4) {
        if px[3] == 0 {
            continue;
        }
        let r = f32::from(px[0]) / 255.0;
        let g = f32::from(px[1]) / 255.0;
        let b = f32::from(px[2]) / 255.0;
        px[0] = ((r * lr + (1.0 - r) * dr).clamp(0.0, 1.0) * 255.0).round() as u8;
        px[1] = ((g * lg + (1.0 - g) * dg).clamp(0.0, 1.0) * 255.0).round() as u8;
        px[2] = ((b * lb + (1.0 - b) * db).clamp(0.0, 1.0) * 255.0).round() as u8;
    }
}

/// Renders one resolved draw's matte into its layer slot according to its clip
/// space. Mesh-following pieces reuse the same mapping as the texture.
fn draw_mask(frame: &mut Frame, draw: &ResolvedDraw) {
    let Some(mask) = &draw.info.mask else { return };
    match clip_space(&draw.info) {
        ClipSpace::LayerClip => draw_layer_mask(frame, mask, &effective_affine(&draw.info)),
        ClipSpace::StageFixed => draw_stage_mask(frame, mask),
        ClipSpace::ClipFollowing => {
            if let Some(mesh) = &draw.info.uv_mesh {
                let mapping = MeshMapping::from_uv_mesh(mesh, source_box(&draw.element));
                draw_mesh_mask(frame, mask, &mapping);
            } else {
                // Vector parametric grid: the silhouette follows the grid; the
                // authored mask keeps the old layer-clip placement for now.
                draw_layer_mask(frame, mask, &effective_affine(&draw.info));
            }
        }
    }
}

/// Fix strokes are placed by their own target-piece stage matrix only. The
/// layer affine and the mesh mapping are not reapplied, so a stroke neither
/// drifts with the piece nor transforms twice.
fn draw_fix(frame: &mut Frame, fix: &ResolvedFix) {
    if fix.points.len() < 2 || fix.width <= 0.0 {
        return;
    }
    let Some(matrix) = fix.matrix else { return };
    let affine = matrix_affine(matrix);
    let points = transform_points(&fix.points, &affine);
    frame.stroke_polyline(&points, fix.width, Rgba(fix.color), 1.0, false);
}

/// Renders one root frame to an RGBA8 frame using CPU rasterisation.
pub fn render_frame<S: Stage + ?Sized>(stage: &S, frame: u32) -> Result<Frame, Open2dError> {
    render_frame_with(stage, frame, &EvalOverrides::default())
}

/// Renders one root frame with caller-supplied parameter and outfit overrides.
pub fn render_frame_with<S: Stage + ?Sized>(
    stage: &S,
    frame: u32,
    overrides: &EvalOverrides,
) -> Result<Frame, Open2dError> {
    let (table, draws) = collect_frame(stage, frame, overrides)?;
    let width = stage.stage_width();
    let height = stage.stage_height();
    let mut stack = LayerStack::new(width, height);
    let mut matte_frames: Vec<Option<Frame>> = Vec::with_capacity(draws.len());
    for draw in &draws {
        let index = stack.add_layer(&draw.info.path);
        let layer_frame = stack
            .layer_mut(index)
            .ok_or_else(|| Open2dError::internal("layer stack lost a freshly added layer"))?;
        draw_content(layer_frame, draw, stage)?;
        for fix in &table.fixes {
            if fix.affects_draw(draw.info.item.as_deref(), &draw.info.key, &draw.info.path) {
                draw_fix(layer_frame, fix);
            }
        }
        apply_layer_tint(layer_frame, draw.info.tint, draw.info.dark);
        if let Some(entry) = stack.layer_entry(index) {
            entry.opacity = draw.info.opacity.clamp(0.0, 1.0);
            entry.blend = match draw.info.blend.as_str() {
                "add" => BlendMode::Add,
                "multiply" => BlendMode::Multiply,
                "screen" => BlendMode::Screen,
                _ => BlendMode::Normal,
            };
        }
        if draw.info.mask.is_some() {
            let mut matte = Frame::new(width, height);
            draw_mask(&mut matte, draw);
            matte_frames.push(Some(matte));
        } else {
            matte_frames.push(None);
        }
    }
    let mattes: Vec<Option<AlphaMatte<'_>>> = matte_frames.iter().map(|matte| matte.as_ref().map(AlphaMatte::Direct)).collect();
    stack
        .composite_with_mattes(Rgba([0, 0, 0, 0]), &mattes)
        .map_err(|error| Open2dError::internal(format!("composite: {error}")))
}

/// Renders one root frame and encodes it as PNG bytes through the shared codec.
pub fn render_png<S: Stage + ?Sized>(stage: &S, frame: u32) -> Result<Vec<u8>, Open2dError> {
    render_png_with(stage, frame, &EvalOverrides::default())
}

/// Renders one root frame with caller-supplied overrides and encodes it as PNG bytes.
pub fn render_png_with<S: Stage + ?Sized>(
    stage: &S,
    frame: u32,
    overrides: &EvalOverrides,
) -> Result<Vec<u8>, Open2dError> {
    let rendered = render_frame_with(stage, frame, overrides)?;
    data_binary_png::encode_png(rendered.width, rendered.height, &rendered.pixels)
        .map_err(|error| Open2dError::internal(format!("png encode: {error}")))
}
