//! Generic texture atlas metadata (DragonBones `SubTexture`/`textureAtlas`, TexturePacker
//! `frames`, Starling XML `TextureAtlas`) and sub-image extraction to upright untrimmed
//! canvases. Pixel geometry follows Starling/DragonBones packing conventions.

use std::collections::BTreeMap;

use serde_json::Value;

use super::{
    BitmapAsset, Element, ImportAssetRequest, ImportReport, Layer, Open2dError, ResourceLoader,
    Transform, add_loss, levels_for, new_project, verify_roundtrip,
};
use super::import_zip::{xml_attr_num, XmlNode};

#[derive(Debug, Clone)]
pub(super) struct AtlasRegionSpec {
    pub name: String,
    /// Packed rectangle top-left in the atlas page.
    pub x: u32,
    pub y: u32,
    /// Packed rectangle width/height in the page (swapped on disk when rotated).
    pub packed_w: u32,
    pub packed_h: u32,
    pub rotated: bool,
    /// Original untrimmed frame size (`frameWidth`/`frameHeight` or `sourceSize`).
    pub frame_w: u32,
    pub frame_h: u32,
    /// Placement of the unpacked upright pixels inside the original frame (>= 0).
    pub offset_x: i32,
    pub offset_y: i32,
}

#[derive(Debug, Clone)]
pub(super) struct JsonAtlasData {
    pub image_path: String,
    pub regions: Vec<AtlasRegionSpec>,
}

fn val_f64(v: &Value, key: &str, default: f64) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(default)
}

fn val_bool(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true") || s == "1",
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        _ => false,
    }
}

fn parse_region_value(name_hint: &str, r: &Value) -> Option<AtlasRegionSpec> {
    let name = r.get("name").and_then(Value::as_str)
        .or_else(|| r.get("filename").and_then(Value::as_str))
        .unwrap_or(name_hint)
        .to_owned();
    if name.is_empty() {
        return None;
    }
    if let Some(frame) = r.get("frame").filter(|f| f.is_object()) {
        // TexturePacker JSON: frame.w/h are the untrimmed packed dimensions before rotation
        // or after rotation depending on schema version; TexturePacker writes frame.w/h as the
        // packed region's unrotated (logical sprite) width/height.
        let fx = val_f64(frame, "x", 0.0) as i32;
        let fy = val_f64(frame, "y", 0.0) as i32;
        let fw = val_f64(frame, "w", val_f64(frame, "width", 0.0)) as i32;
        let fh = val_f64(frame, "h", val_f64(frame, "height", 0.0)) as i32;
        if fw <= 0 || fh <= 0 {
            return None;
        }
        let rotated = val_bool(r, "rotated");
        let source_w = r.get("sourceSize").and_then(|s| s.get("w").or_else(|| s.get("width"))).and_then(Value::as_f64).unwrap_or(fw as f64) as u32;
        let source_h = r.get("sourceSize").and_then(|s| s.get("h").or_else(|| s.get("height"))).and_then(Value::as_f64).unwrap_or(fh as f64) as u32;
        let ss = r.get("spriteSourceSize");
        let offset_x = ss.and_then(|s| s.get("x")).and_then(Value::as_f64).unwrap_or(0.0) as i32;
        let offset_y = ss.and_then(|s| s.get("y")).and_then(Value::as_f64).unwrap_or(0.0) as i32;
        // In TexturePacker JSON `frame.w`/`frame.h` describe the unrotated sprite bounds;
        // on disk the occupied width is `frame.h` when rotated.
        let packed_w = if rotated { fh as u32 } else { fw as u32 };
        let packed_h = if rotated { fw as u32 } else { fh as u32 };
        return Some(AtlasRegionSpec {
            name,
            x: fx.max(0) as u32,
            y: fy.max(0) as u32,
            packed_w,
            packed_h,
            rotated,
            frame_w: source_w.max(1),
            frame_h: source_h.max(1),
            offset_x,
            offset_y,
        });
    }

    // DragonBones / Starling SubTexture format: width/height are the packed page rectangle.
    let w = val_f64(r, "width", 0.0) as i32;
    let h = val_f64(r, "height", 0.0) as i32;
    if w <= 0 || h <= 0 {
        return None;
    }
    let packed_w = w as u32;
    let packed_h = h as u32;
    let rotated = val_bool(r, "rotated");
    let upright_w = if rotated { packed_h } else { packed_w };
    let upright_h = if rotated { packed_w } else { packed_h };
    let frame_w = val_f64(r, "frameWidth", 0.0) as i32;
    let frame_h = val_f64(r, "frameHeight", 0.0) as i32;
    if frame_w > 0 && frame_h > 0 {
        // Starling/DragonBones frameX/Y is the offset of the frame relative to trimmed region;
        // trimmed pixels start at (-frameX, -frameY) inside the untrimmed frame.
        let frame_x = val_f64(r, "frameX", 0.0) as i32;
        let frame_y = val_f64(r, "frameY", 0.0) as i32;
        Some(AtlasRegionSpec {
            name,
            x: val_f64(r, "x", 0.0).max(0.0) as u32,
            y: val_f64(r, "y", 0.0).max(0.0) as u32,
            packed_w,
            packed_h,
            rotated,
            frame_w: frame_w as u32,
            frame_h: frame_h as u32,
            offset_x: (-frame_x).max(0),
            offset_y: (-frame_y).max(0),
        })
    } else {
        Some(AtlasRegionSpec {
            name,
            x: val_f64(r, "x", 0.0).max(0.0) as u32,
            y: val_f64(r, "y", 0.0).max(0.0) as u32,
            packed_w,
            packed_h,
            rotated,
            frame_w: upright_w,
            frame_h: upright_h,
            offset_x: 0,
            offset_y: 0,
        })
    }
}

pub(super) fn parse_json_atlas_value(value: &Value) -> Option<Result<JsonAtlasData, String>> {
    let obj = value.as_object()?;
    let image_path = obj.get("imagePath").and_then(Value::as_str)
        .or_else(|| obj.get("image").and_then(Value::as_str))
        .or_else(|| obj.get("meta").and_then(|m| m.get("image")).and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();

    if let Some(arr) = obj.get("SubTexture").and_then(Value::as_array) {
        let regions: Vec<_> = arr.iter().filter_map(|r| parse_region_value("", r)).collect();
        if !regions.is_empty() {
            return Some(Ok(JsonAtlasData { image_path, regions }));
        }
    }
    if let Some(arr) = obj.get("textureAtlas").and_then(Value::as_array) {
        let regions: Vec<_> = arr.iter().filter_map(|r| parse_region_value("", r)).collect();
        if !regions.is_empty() {
            return Some(Ok(JsonAtlasData { image_path, regions }));
        }
    }
    if let Some(frames) = obj.get("frames") {
        let mut regions = Vec::new();
        if let Some(map) = frames.as_object() {
            for (key, r) in map {
                if let Some(parsed) = parse_region_value(key, r) {
                    regions.push(parsed);
                }
            }
        } else if let Some(arr) = frames.as_array() {
            for r in arr {
                let hint = r.get("filename").and_then(Value::as_str).unwrap_or("");
                if let Some(parsed) = parse_region_value(hint, r) {
                    regions.push(parsed);
                }
            }
        }
        if !regions.is_empty() {
            return Some(Ok(JsonAtlasData { image_path, regions }));
        }
    }
    None
}

/// Detects JSON atlas contracts (`SubTexture`, `textureAtlas`, TexturePacker `frames`).
pub(super) fn is_json_atlas(value: &Value) -> bool {
    parse_json_atlas_value(value).is_some()
}

/// Parses Starling/Sparrow XML `<TextureAtlas><SubTexture .../></TextureAtlas>`.
pub(super) fn parse_starling_xml(text: &str) -> Option<Result<JsonAtlasData, String>> {
    if !text.contains("<TextureAtlas") {
        return None;
    }
    let root = match XmlNode::parse(text) {
        Ok(node) => node,
        Err(e) => return Some(Err(e)),
    };
    if root.tag != "TextureAtlas" {
        return Some(Err("Root tag is not <TextureAtlas>".to_owned()));
    }
    let image_path = root.attr("imagePath").unwrap_or("").to_owned();
    let mut regions = Vec::new();
    let mut found = Vec::new();
    root.collect_tag("SubTexture", &mut found);
    for node in found {
        let v = serde_json::json!({
            "name": node.attr("name").unwrap_or(""),
            "x": xml_attr_num(node.attr("x")),
            "y": xml_attr_num(node.attr("y")),
            "width": xml_attr_num(node.attr("width")),
            "height": xml_attr_num(node.attr("height")),
            "rotated": node.attr("rotated").or_else(|| node.attr("rotate")).map(|s| s.eq_ignore_ascii_case("true") || s == "1").unwrap_or(false),
            "frameX": xml_attr_num(node.attr("frameX")),
            "frameY": xml_attr_num(node.attr("frameY")),
            "frameWidth": xml_attr_num(node.attr("frameWidth")),
            "frameHeight": xml_attr_num(node.attr("frameHeight")),
        });
        if let Some(r) = parse_region_value("", &v) {
            regions.push(r);
        }
    }
    if regions.is_empty() {
        Some(Err("Starling XML contains no valid <SubTexture> entries".to_owned()))
    } else {
        Some(Ok(JsonAtlasData { image_path, regions }))
    }
}

/// Looks up a region by exact name, stem name (without extension), or bare filename.
pub(super) fn find_region_spec<'a>(atlas: &'a JsonAtlasData, key: &str) -> Option<&'a AtlasRegionSpec> {
    if let Some(hit) = atlas.regions.iter().find(|r| r.name == key) {
        return Some(hit);
    }
    let stem = |s: &str| s.rsplit_once('.').map(|(a, _)| a).unwrap_or(s).to_owned();
    let key_stem = stem(key);
    atlas.regions.iter().find(|r| stem(&r.name) == key_stem)
        .or_else(|| {
            let bare = key.rsplit('/').next().unwrap_or(key);
            let bare_stem = stem(bare);
            atlas.regions.iter().find(|r| stem(r.name.rsplit('/').next().unwrap_or(&r.name)) == bare_stem)
        })
}

/// Extracts an atlas sub-image rotated back to upright and placed on its untrimmed original
/// canvas (`frame_w x frame_h` transparent RGBA canvas). Returns `(w, h, rgba)`.
pub(super) fn extract_region_canvas(
    spec: &AtlasRegionSpec,
    page_w: u32,
    page_h: u32,
    page_rgba: &[u8],
) -> Option<(u32, u32, Vec<u8>)> {
    if spec.packed_w == 0 || spec.packed_h == 0 {
        return None;
    }
    let x_end = spec.x.checked_add(spec.packed_w)?;
    let y_end = spec.y.checked_add(spec.packed_h)?;
    if x_end > page_w || y_end > page_h {
        return None;
    }
    // Copy packed rectangle first.
    let mut upright_w = if spec.rotated { spec.packed_h } else { spec.packed_w };
    let mut upright_h = if spec.rotated { spec.packed_w } else { spec.packed_h };
    let mut upright = vec![0u8; (upright_w as usize) * (upright_h as usize) * 4];
    if !spec.rotated {
        for row in 0..spec.packed_h {
            let src_off = (((spec.y + row) * page_w) + spec.x) as usize * 4;
            let dst_off = (row * upright_w) as usize * 4;
            let len = (spec.packed_w as usize) * 4;
            upright[dst_off..dst_off + len].copy_from_slice(&page_rgba[src_off..src_off + len]);
        }
    } else {
        // Packed block rotated 90 deg CW from original: (ix, iy) in packed block -> original
        // (iy, packed_w - 1 - ix). Equivalently, pack rotation places original (ox, oy) at
        // (orig_h - 1 - oy, ox) = (packed_w - 1 - oy, ox).
        for iy in 0..spec.packed_h {
            for ix in 0..spec.packed_w {
                let src_off = (((spec.y + iy) * page_w) + (spec.x + ix)) as usize * 4;
                let ox = iy;
                let oy = spec.packed_w - 1 - ix;
                let dst_off = (oy * upright_w + ox) as usize * 4;
                upright[dst_off..dst_off + 4].copy_from_slice(&page_rgba[src_off..src_off + 4]);
            }
        }
        upright_w = spec.packed_h;
        upright_h = spec.packed_w;
    }

    let cw = spec.frame_w.max(upright_w);
    let ch = spec.frame_h.max(upright_h);
    let mut canvas = vec![0u8; (cw as usize) * (ch as usize) * 4];
    let ox0 = spec.offset_x.max(0) as u32;
    let oy0 = spec.offset_y.max(0) as u32;
    for row in 0..upright_h {
        let cy = oy0 + row;
        if cy >= ch {
            continue;
        }
        let max_cols = cw.saturating_sub(ox0).min(upright_w);
        let src_off = (row * upright_w) as usize * 4;
        let dst_off = (cy * cw + ox0) as usize * 4;
        let len = (max_cols as usize) * 4;
        canvas[dst_off..dst_off + len].copy_from_slice(&upright[src_off..src_off + len]);
    }
    Some((cw, ch, canvas))
}

/// Loads the page image referenced by a JSON/Starling atlas (`imagePath`), relative to the
/// atlas manifest first, then cross-directory bare-name fallback.
pub(super) fn load_json_atlas_page(
    loader: &ResourceLoader,
    atlas_dir: &str,
    _atlas_name: &str,
    atlas: &JsonAtlasData,
    main_name: &str,
) -> Option<(String, u32, u32, Vec<u8>)> {
    let mut candidates = Vec::new();
    if !atlas.image_path.is_empty() {
        candidates.push(atlas.image_path.clone());
    }
    let stem_of = |s: &str| s.rsplit_once('.').map(|(a, _)| a).unwrap_or(s).to_owned();
    let atlas_stem = stem_of(main_name);
    if !atlas_stem.is_empty() {
        candidates.push(format!("{atlas_stem}.png"));
        candidates.push(format!("{atlas_stem}_tex.png"));
        candidates.push(format!("{atlas_stem}.jpg"));
    }
    candidates.dedup();
    for cand in candidates {
        if let Some((_, bytes)) = loader.read_rel(atlas_dir, &cand) {
            if let Ok((w, h, rgba)) = decode_still_bytes(&bytes) {
                return Some((cand, w, h, rgba));
            }
        }
        let bare = cand.rsplit('/').next().unwrap_or(&cand);
        if let Some((_, bytes)) = loader.find_named_file(bare) {
            if let Ok((w, h, rgba)) = decode_still_bytes(&bytes) {
                return Some((cand, w, h, rgba));
            }
        }
    }
    None
}

pub(super) fn decode_still_bytes(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let decoded = media_image::decode(bytes, media_image::DecodeLimits::pixel_budget(64 * 1024 * 1024))
        .map_err(|error| format!("Image decode failed: {error}"))?;
    Ok((decoded.bitmap.width, decoded.bitmap.height, decoded.bitmap.rgba))
}


/// Standalone import of a texture atlas JSON or Starling XML file: places every region's
/// untrimmed original canvas into a grid of ordinary editable bitmap layers.
pub(super) fn import_texture_atlas_data(
    atlas: &JsonAtlasData,
    main_name: &str,
    main_dir: &str,
    format_id: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<super::ImportAssetResult, Open2dError> {
    let page = load_json_atlas_page(loader, main_dir, main_name, atlas, main_name);
    let mut dependencies = Vec::new();
    let mut losses = Vec::new();
    let page_tex: Option<(u32, u32, Vec<u8>)> = match &page {
        Some((path, w, h, rgba)) => {
            dependencies.push(super::DependencyStatus {
                kind: "texture-page".to_owned(),
                path: path.clone(),
                status: "present".to_owned(),
                detail: format!("Decoded atlas page image {w}x{h}"),
            });
            Some((*w, *h, rgba.clone()))
        }
        None => {
            if request.strict {
                return Err(Open2dError::invalid_input(format!("Strict atlas import: page image `{}` not found", atlas.image_path)));
            }
            dependencies.push(super::DependencyStatus {
                kind: "texture-page".to_owned(),
                path: atlas.image_path.clone(),
                status: "missing".to_owned(),
                detail: "Atlas page image not found; sub-images use magenta placeholders".to_owned(),
            });
            add_loss(&mut losses, "atlas-page-missing", "Texture atlas page", &atlas.image_path, "Page image missing; all sub-images use placeholder texture");
            None
        }
    };

    let total = atlas.regions.len().max(1) as u32;
    let cols = ((total as f32).sqrt().ceil() as u32).max(1);
    let cell_w = atlas.regions.iter().map(|r| r.frame_w).max().unwrap_or(64).max(64) + 16;
    let cell_h = atlas.regions.iter().map(|r| r.frame_h).max().unwrap_or(64).max(64) + 16;
    let rows = total.div_ceil(cols);
    let width = request.width.unwrap_or(cols * cell_w).max(64);
    let height = request.height.unwrap_or(rows * cell_h).max(64);
    let fps = request.fps.unwrap_or(24).clamp(1, 120);
    let duration = request.duration_frames.unwrap_or(1).max(1);
    let mut project = new_project(main_name, width, height, fps, duration, false)?;
    project.name = main_name.to_owned();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    let mut source_map = BTreeMap::new();
    let mut layers_created = 0usize;
    let mut placeholder_count = 0usize;
    let mut assets = Vec::new();
    let mut elements = Vec::new();
    let mut layers = Vec::new();

    for (idx, spec) in atlas.regions.iter().enumerate() {
        let extracted = page_tex.as_ref().and_then(|(pw, ph, rgba)| extract_region_canvas(spec, *pw, *ph, rgba));
        let (cw, ch, rgba) = match extracted {
            Some(v) => v,
            None => {
                if request.strict {
                    return Err(Open2dError::invalid_input(format!("Atlas region `{}` ({}, {}) size {}x{} could not be extracted from its page (strict mode refuses placeholder regions)", spec.name, spec.x, spec.y, spec.packed_w, spec.packed_h)));
                }
                placeholder_count += 1;
                add_loss(&mut losses, "placeholder-texture", "Atlas sub-image", &spec.name, format!("Region {}x{} at ({},{}) could not be extracted; used 1x1 magenta placeholder", spec.packed_w, spec.packed_h, spec.x, spec.y));
                (1, 1, vec![255, 0, 255, 255])
            }
        };
        let asset_id = format!("atlas-json-asset-{idx}");
        let elem_id = format!("atlas-json-elem-{idx}");
        let layer_id = format!("atlas-json-layer-{idx}");
        let col = (idx as u32) % cols;
        let row = (idx as u32) / cols;
        assets.push(BitmapAsset { id: asset_id.clone(), width: cw, height: ch, rgba });
        elements.push(Element::Bitmap {
            id: elem_id.clone(),
            asset: asset_id,
            x: col as f32 * cell_w as f32 + (cell_w as f32 - cw as f32) * 0.5,
            y: row as f32 * cell_h as f32 + (cell_h as f32 - ch as f32) * 0.5,
            width: cw as f32,
            height: ch as f32,
        });
        layers.push(Layer { opacity_keys: Vec::new(), blend: "normal".to_owned(), order_keys: Vec::new(), tint: [1.0, 1.0, 1.0], tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
            id: layer_id.clone(),
            name: spec.name.clone(),
            order: idx as i32,
            frames: vec![Some(elem_id); duration as usize],
            transform: Transform::default(),
            opacity: 1.0,
            tween: None,
            mask: None,
            mask_space: "layer".to_owned(),
            mask_keys: Vec::new(),
            binding: None,
            visible: true,
            deformers: Vec::new(),
            secondary: false,
            skin: None,
        });
        source_map.insert(format!("atlas:region:{}", spec.name), layer_id);
        layers_created += 1;
    }

    project.assets = assets;
    project.components[root_index].elements = elements;
    project.components[root_index].layers = layers;
    let f1_ok = layers_created > 0 && placeholder_count == 0;
    let achieved: Vec<&str> = if f1_ok { vec!["F0", "F1", "F3", "F4"] } else { vec!["F0", "F3", "F4"] };
    verify_roundtrip(&project)?;
    Ok(super::ImportAssetResult {
        project,
        report: ImportReport {
            format: format_id.to_owned(),
            format_version: "1".to_owned(),
            achieved_level: super::highest_level(&achieved),
            levels: levels_for(&achieved),
            losses,
            source_map,
            dependencies,
            animations: Vec::new(),
            layers_created,
            parameters_created: 0,
            assets_created: idx_assets_count(layers_created),
            verified_roundtrip: true,
            notes: vec![
                format!("Texture atlas `{}` parsed with {} region(s); each region restored to its untrimmed original canvas (rotated/trim offsets preserved)", atlas.image_path, layers_created),
                "F1 means every region extracted cleanly from a non-placeholder page".to_owned(),
            ],
        },
    })
}

fn idx_assets_count(n: usize) -> usize { n }
