//! CPU frame rendering through the neutral raster and canvas primitives.

use geometry::{Affine2, Rgba};
use media_canvas::LayerStack;
use media_image::{Bitmap, Fit, Frame};
use media_raster::{AlphaMatte, Paint};

use crate::Open2dError;
use crate::eval::{DrawLayer, EvalOverrides, ResolvedFix, ResolvedDraw, collect_frame};
use crate::model::{Element, Mask, Stage, Stroke, VectorShape};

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
