//! CPU frame rendering through the neutral raster and canvas primitives.

use geometry::{Affine2, Rgba};
use media_canvas::LayerStack;
use media_image::{Bitmap, Fit, Frame};
use media_raster::{AlphaMatte, Paint};

use crate::Open2dError;
use crate::eval::{DrawLayer, EvalOverrides, ResolvedDraw, ResolvedFix, ResolvedUvMesh, collect_frame};
use crate::model::{BitmapAsset, Element, Mask, Stage, Stroke, VectorShape};

fn matrix_affine(matrix: [f32; 6]) -> Affine2 {
    Affine2 { a: matrix[0], b: matrix[1], c: matrix[2], d: matrix[3], tx: matrix[4], ty: matrix[5] }
}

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
                if w0 < -1e-6 || w1 < -1e-6 || w2 < -1e-6 {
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

fn draw_mask(frame: &mut Frame, mask: &Mask, affine: &Affine2) {
    let points = transform_points(&mask_points(mask), affine);
    frame.fill_polygon(&points, Rgba([255, 255, 255, 255]), false);
}

fn draw_fix(frame: &mut Frame, fix: &ResolvedFix) {
    if fix.points.len() < 2 || fix.width <= 0.0 {
        return;
    }
    let Some(matrix) = fix.matrix else {
        return;
    };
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
        if let Some(entry) = stack.layer_entry(index) {
            entry.opacity = draw.info.opacity.clamp(0.0, 1.0);
        }
        if let Some(mask) = &draw.info.mask {
            let mut matte = Frame::new(width, height);
            draw_mask(&mut matte, mask, &effective_affine(&draw.info));
            matte_frames.push(Some(matte));
        }
        else {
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
    media_codec::encode_png(rendered.width, rendered.height, &rendered.pixels)
        .map_err(|error| Open2dError::internal(format!("png encode: {error}")))
}
