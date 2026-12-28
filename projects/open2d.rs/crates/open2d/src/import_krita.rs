//! Native Krita `.kra` layered document importer.
//!
//! Reads the ZIP container directly through Boost `data-binary-zip`:
//! `mimetype` = `application/x-krita`, `maindoc.xml` layer tree, and each paint
//! layer's tiled pixel stream (`VERSION 2`, 64x64 tiles, planar BGRA bytes,
//! per-tile `x,y,<compression>,<size>` header with a 1-byte compression flag and
//! native LZF / raw payloads). No external converter or Krita installation is used.
//!
//! Supported: 8-bit RGBA / gray+alpha / alpha paint layers, nested groups (opacity
//! and visibility folded into leaf layers), negative layer offsets, arbitrary tile
//! coordinates (including negative tiles). Unsupported layer types (vector, filter,
//! fill, file, clone, masks) and non-RGBA color spaces are reported as losses;
//! non-RGBA documents can fall back to the embedded `mergedimage.png` preview
//! (never in strict mode).

use std::collections::BTreeMap;

use crate::model::{BitmapAsset, Element, Layer, Transform};

use super::import_zip::{ZipStore, XmlNode};
use super::{
    ImportAssetRequest, ImportAssetResult, ImportReport, Open2dError, ResourceLoader,
    add_loss, highest_level, levels_for, new_project, verify_roundtrip,
};

const KRITA_MIMETYPE: &str = "application/x-krita";
const MAX_KRITA_NODES: usize = 8192;
const MAX_KRITA_DEPTH: usize = 64;
const MAX_LAYER_SIDE: u32 = 65_536;
const MAX_LAYER_PIXELS: u64 = 64 * 1024 * 1024;

/// Returns true when the ZIP carries the Krita `mimetype` marker.
pub(super) fn is_krita_zip(zip: &ZipStore) -> bool {
    zip.read_by_norm("mimetype")
        .map(|bytes| {
            let text = std::str::from_utf8(&bytes).unwrap_or("").trim_matches('\0').trim();
            text == KRITA_MIMETYPE
        })
        .unwrap_or(false)
}

fn maindoc_path(zip: &ZipStore) -> Option<String> {
    if zip.has_norm("maindoc.xml") {
        return Some("maindoc.xml".to_owned());
    }
    let mut hits: Vec<String> = zip
        .norm_keys()
        .into_iter()
        .filter(|k| k.ends_with("/maindoc.xml") && k.matches('/').count() == 1)
        .collect();
    if hits.len() == 1 {
        hits.pop()
    } else {
        None
    }
}

/// Reads the Krita editor/format version from `maindoc.xml` for probes.
pub(super) fn krita_version(zip: &ZipStore) -> String {
    let Some(path) = maindoc_path(zip) else { return "unknown".to_owned() };
    let Some(bytes) = zip.read_by_norm(&path) else { return "unknown".to_owned() };
    let Ok(text) = std::str::from_utf8(&bytes) else { return "unknown".to_owned() };
    let Ok(root) = XmlNode::parse(text) else { return "unknown".to_owned() };
    root.attr("version")
        .or_else(|| root.attr("kritaVersion"))
        .map(str::to_owned)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn attr_ci<'a>(node: &'a XmlNode, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(v) = node.attr(key) {
            return Some(v);
        }
        if let Some((_, v)) = node.attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            return Some(v.as_str());
        }
    }
    None
}

fn attr_u32(node: &XmlNode, keys: &[&str], default: u32) -> u32 {
    attr_ci(node, keys)
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.round().max(0.0) as u32)
        .unwrap_or(default)
}

fn attr_i32(node: &XmlNode, keys: &[&str], default: i32) -> i32 {
    attr_ci(node, keys)
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.round() as i32)
        .unwrap_or(default)
}

fn attr_visible(node: &XmlNode) -> bool {
    match attr_ci(node, &["visible", "visibility"]) {
        None => true,
        Some(v) => {
            let t = v.trim();
            !(t == "0" || t.eq_ignore_ascii_case("false") || t.eq_ignore_ascii_case("hidden"))
        }
    }
}

fn attr_opacity(node: &XmlNode) -> f32 {
    match attr_ci(node, &["opacity"]) {
        None => 1.0,
        Some(v) => {
            let raw = v.trim().parse::<f32>().unwrap_or(255.0);
            // Krita stores 0..255; some authoring tools write 0..1 percentages.
            if raw > 1.0 { (raw / 255.0).clamp(0.0, 1.0) } else { raw.clamp(0.0, 1.0) }
        }
    }
}

fn is_group_type(nodetype: &str) -> bool {
    matches!(nodetype, "grouplayer" | "group" | "passthroughgroup")
}

fn is_paint_type(nodetype: &str) -> bool {
    nodetype.is_empty() || matches!(nodetype, "paintlayer" | "paint" | "rasterlayer" | "raster")
}

struct RawPaintLayer {
    name: String,
    filename: String,
    opacity: f32,
    visible: bool,
    x: i32,
    y: i32,
    blend: String,
}

fn walk_layers(
    node: &XmlNode,
    group_opacity: f32,
    group_visible: bool,
    depth: usize,
    nodes_seen: &mut usize,
    paint_layers: &mut Vec<RawPaintLayer>,
    skipped_types: &mut BTreeMap<String, usize>,
) -> Result<(), String> {
    if depth > MAX_KRITA_DEPTH {
        return Err("Krita maindoc.xml layer nesting exceeds safety limit".to_owned());
    }
    for child in &node.children {
        *nodes_seen += 1;
        if *nodes_seen > MAX_KRITA_NODES {
            return Err("Krita maindoc.xml node count exceeds safety limit".to_owned());
        }
        let tag = child.tag.to_ascii_lowercase();
        if tag == "layer" || tag == "mask" || tag == "shapelayer" {
            let nodetype = attr_ci(child, &["nodetype", "nodeType", "type"]).unwrap_or("").trim().to_ascii_lowercase();
            let op = group_opacity * attr_opacity(child);
            let vis = group_visible && attr_visible(child);
            if is_group_type(&nodetype) || (tag == "layer" && child.children.iter().any(|c| c.tag.eq_ignore_ascii_case("layer"))) {
                walk_layers(child, op, vis, depth + 1, nodes_seen, paint_layers, skipped_types)?;
                continue;
            }
            if is_paint_type(&nodetype) {
                let filename = attr_ci(child, &["filename", "file"]).unwrap_or("").trim().to_owned();
                let name = attr_ci(child, &["name"]).unwrap_or("").trim().to_owned();
                if filename.is_empty() {
                    *skipped_types.entry("paintlayer-without-filename".to_owned()).or_default() += 1;
                    continue;
                }
                let blend = attr_ci(child, &["compositeOp", "composite-op", "blendmode", "blend"]).unwrap_or("normal").trim().to_owned();
                paint_layers.push(RawPaintLayer {
                    name: if name.is_empty() { filename.clone() } else { name },
                    filename,
                    opacity: op.clamp(0.0, 1.0),
                    visible: vis,
                    x: attr_i32(child, &["x"], 0),
                    y: attr_i32(child, &["y"], 0),
                    blend,
                });
                continue;
            }
            let kind = if nodetype.is_empty() { tag } else { nodetype };
            *skipped_types.entry(kind).or_default() += 1;
            continue;
        }
        if tag == "stack" || tag == "layers" || tag == "image" || tag == "shapes" {
            walk_layers(child, group_opacity, group_visible, depth + 1, nodes_seen, paint_layers, skipped_types)?;
        }
    }
    Ok(())
}

fn read_line<'a>(data: &'a [u8], pos: &mut usize, max_len: usize) -> Result<&'a str, String> {
    let start = *pos;
    let mut end = start;
    while end < data.len() && data[end] != b'\n' {
        end += 1;
        if end - start > max_len {
            return Err("Krita tile stream header line too long".to_owned());
        }
    }
    if end >= data.len() {
        return Err("Krita tile stream truncated inside header line".to_owned());
    }
    *pos = end + 1;
    let mut line = std::str::from_utf8(&data[start..end]).map_err(|_| "Krita tile stream header is not ASCII".to_owned())?;
    line = line.trim_end_matches('\r').trim();
    Ok(line)
}

/// Native liblzf-style decompressor with exact output size and bounds checks.
fn lzf_decompress(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(expected);
    let mut ip = 0usize;
    while ip < input.len() {
        let ctrl = input[ip] as usize;
        ip += 1;
        if ctrl < 32 {
            let len = ctrl + 1;
            if ip + len > input.len() {
                return Err("LZF literal run exceeds input".to_owned());
            }
            if out.len() + len > expected {
                return Err("LZF output exceeds tile size".to_owned());
            }
            out.extend_from_slice(&input[ip..ip + len]);
            ip += len;
        } else {
            let mut len = ctrl >> 5;
            if ip >= input.len() {
                return Err("LZF back-reference missing offset byte".to_owned());
            }
            let mut offset = ((ctrl & 0x1f) << 8) as usize;
            if len == 7 {
                if ip >= input.len() {
                    return Err("LZF extended length missing byte".to_owned());
                }
                len += input[ip] as usize;
                ip += 1;
            }
            if ip >= input.len() {
                return Err("LZF back-reference missing low offset byte".to_owned());
            }
            offset += input[ip] as usize;
            ip += 1;
            len += 2;
            offset += 1;
            if offset > out.len() {
                return Err(format!("LZF back-reference offset {offset} exceeds {} produced bytes", out.len()));
            }
            if out.len() + len > expected {
                return Err("LZF back-reference exceeds tile size".to_owned());
            }
            let mut src = out.len() - offset;
            for _ in 0..len {
                let byte = out[src];
                out.push(byte);
                src += 1;
            }
        }
    }
    if out.len() != expected {
        return Err(format!("LZF decompressed {} bytes, expected {expected}", out.len()));
    }
    Ok(out)
}

struct DecodedTileFile {
    tile_w: u32,
    tile_h: u32,
    pixel_size: u32,
    tiles: Vec<(i32, i32, Vec<u8>)>,
}

fn parse_tile_stream(bytes: &[u8]) -> Result<DecodedTileFile, String> {
    let mut pos = 0usize;
    let mut version: Option<u32> = None;
    let mut tile_w: Option<u32> = None;
    let mut tile_h: Option<u32> = None;
    let mut pixel_size: Option<u32> = None;
    let mut tile_count: Option<usize> = None;
    loop {
        if pos >= bytes.len() {
            return Err("Krita tile stream ended before DATA header".to_owned());
        }
        let line = read_line(bytes, &mut pos, 80)?;
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("");
        let value = parts.next();
        match key {
            "VERSION" => {
                let v = value.and_then(|s| s.parse::<u32>().ok()).ok_or_else(|| "Krita tile VERSION header malformed".to_owned())?;
                version = Some(v);
            }
            "TILEWIDTH" => tile_w = value.and_then(|s| s.parse::<u32>().ok()),
            "TILEHEIGHT" => tile_h = value.and_then(|s| s.parse::<u32>().ok()),
            "PIXELSIZE" => pixel_size = value.and_then(|s| s.parse::<u32>().ok()),
            "TILESNUMBER" => tile_count = value.and_then(|s| s.parse::<usize>().ok()),
            "DATA" => {
                if let Some(v) = value {
                    tile_count = v.parse::<usize>().ok();
                }
                break;
            }
            other => return Err(format!("Unexpected Krita tile header field `{other}`")),
        }
    }
    if let Some(v) = version && v != 2 {
        return Err(format!("Krita tile stream VERSION {v} is not supported (only VERSION 2)"));
    }
    let tw = tile_w.ok_or_else(|| "Krita tile stream missing TILEWIDTH".to_owned())?;
    let th = tile_h.ok_or_else(|| "Krita tile stream missing TILEHEIGHT".to_owned())?;
    let ps = pixel_size.ok_or_else(|| "Krita tile stream missing PIXELSIZE".to_owned())?;
    if tw == 0 || th == 0 || tw > 1024 || th > 1024 {
        return Err(format!("Krita tile dimensions {tw}x{th} out of supported range"));
    }
    if !matches!(ps, 1 | 2 | 4) {
        return Err(format!("Krita tile PIXELSIZE {ps} is not an 8-bit RGBA/gray format supported by this importer"));
    }
    let raw_len = (tw as usize) * (th as usize) * (ps as usize);
    let mut tiles = Vec::new();
    let limit = tile_count.unwrap_or(usize::MAX);
    while tiles.len() < limit && pos < bytes.len() {
        let line = read_line(bytes, &mut pos, 64)?;
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split(',').collect();
        if fields.len() != 4 {
            return Err(format!("Malformed Krita tile header `{line}`"));
        }
        let x = fields[0].trim().parse::<i32>().map_err(|_| format!("Malformed Krita tile x in `{line}`"))?;
        let y = fields[1].trim().parse::<i32>().map_err(|_| format!("Malformed Krita tile y in `{line}`"))?;
        let comp = fields[2].trim().to_ascii_uppercase();
        let size = fields[3].trim().parse::<usize>().map_err(|_| format!("Malformed Krita tile size in `{line}`"))?;
        if pos + size > bytes.len() {
            return Err(format!("Krita tile ({x},{y}) payload truncated: need {size} bytes"));
        }
        let payload = &bytes[pos..pos + size];
        pos += size;
        let raw = decode_tile_payload(payload, &comp, raw_len)?;
        tiles.push((x, y, raw));
    }
    if let Some(expected) = tile_count && tiles.len() != expected {
        return Err(format!("Krita layer declared {expected} tiles but stream contained only {}", tiles.len()));
    }
    Ok(DecodedTileFile { tile_w: tw, tile_h: th, pixel_size: ps, tiles })
}

fn decode_tile_payload(payload: &[u8], comp: &str, raw_len: usize) -> Result<Vec<u8>, String> {
    // Standard VERSION 2 layout: payload begins with a 1-byte compression flag
    // (0 = stored raw, 1 = LZF), followed by `size - 1` bytes. Some older writers
    // omit the flag for NONE tiles and store exactly `raw_len` bytes.
    if comp == "NONE" && payload.len() == raw_len {
        return Ok(payload.to_vec());
    }
    if payload.len() == raw_len + 1 {
        return match payload[0] {
            0 => Ok(payload[1..].to_vec()),
            1 => lzf_decompress(&payload[1..], raw_len),
            flag => Err(format!("Unknown Krita tile compression flag {flag}")),
        };
    }
    if comp == "LZF" && payload.len() != raw_len + 1 {
        if payload.first() == Some(&1) {
            return lzf_decompress(&payload[1..], raw_len);
        }
        return lzf_decompress(payload, raw_len);
    }
    Err(format!("Krita tile payload {comp} length {} does not match expected {raw_len} (+1 flag)", payload.len()))
}

fn planar_to_rgba(raw: &[u8], pixel_size: u32, pixel_count: usize) -> Vec<u8> {
    let mut rgba = vec![0u8; pixel_count * 4];
    match pixel_size {
        4 => {
            // Krita RGBA tiles are stored as byte planes in B, G, R, A order.
            let (b_plane, rest) = raw.split_at(pixel_count);
            let (g_plane, rest) = rest.split_at(pixel_count);
            let (r_plane, a_plane) = rest.split_at(pixel_count);
            for i in 0..pixel_count {
                let o = i * 4;
                rgba[o] = r_plane[i];
                rgba[o + 1] = g_plane[i];
                rgba[o + 2] = b_plane[i];
                rgba[o + 3] = a_plane[i];
            }
        }
        2 => {
            let (gray, alpha) = raw.split_at(pixel_count);
            for i in 0..pixel_count {
                let o = i * 4;
                rgba[o] = gray[i];
                rgba[o + 1] = gray[i];
                rgba[o + 2] = gray[i];
                rgba[o + 3] = alpha[i];
            }
        }
        _ => {
            for i in 0..pixel_count {
                let o = i * 4;
                rgba[o] = 255;
                rgba[o + 1] = 255;
                rgba[o + 2] = 255;
                rgba[o + 3] = raw[i];
            }
        }
    }
    rgba
}

fn default_pixel_rgba(raw: &[u8], pixel_size: u32) -> Option<[u8; 4]> {
    match (pixel_size, raw.len()) {
        (4, 4) => Some([raw[2], raw[1], raw[0], raw[3]]),
        (2, 2) => Some([raw[0], raw[0], raw[0], raw[1]]),
        (1, 1) => Some([255, 255, 255, raw[0]]),
        _ => None,
    }
}

fn candidate_layer_paths(maindoc: &str, image_name: &str, filename: &str) -> Vec<String> {
    let prefix = maindoc.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    let fname = filename.replace('\\', "/");
    let fname = fname.trim_start_matches('/');
    let mut out = Vec::new();
    out.push(format!("{prefix}{image_name}/layers/{fname}"));
    out.push(format!("{prefix}{fname}"));
    out.push(format!("{image_name}/layers/{fname}"));
    out.push(format!("layers/{fname}"));
    out.push(fname.to_owned());
    out
}

fn read_layer_member(zip: &ZipStore, maindoc: &str, image_name: &str, filename: &str) -> Option<(String, Vec<u8>)> {
    for cand in candidate_layer_paths(maindoc, image_name, filename) {
        let Some(norm) = super::normalize_rel(&cand) else { continue };
        if let Some(bytes) = zip.read_exact_norm(&norm) {
            return Some(bytes);
        }
        if let Some(bytes) = zip.read_by_norm(&cand) {
            let key = zip.find_member(&cand).map(|i| zip.norm_key(i)).unwrap_or(cand);
            return Some((key, bytes));
        }
    }
    let bare = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    zip.read_named(bare)
}

fn read_default_pixel(zip: &ZipStore, layer_member: &str) -> Option<Vec<u8>> {
    for cand in [format!("{layer_member}.defaultpixel"), format!("{layer_member}#defaultpixel")] {
        if let Some(bytes) = zip.read_exact_norm(&cand).map(|(_, b)| b) {
            return Some(bytes);
        }
        if let Some(bytes) = zip.read_by_norm(&cand) {
            return Some(bytes);
        }
    }
    None
}

fn image_color_space_supported(root: &XmlNode) -> bool {
    let raw = attr_ci(root, &["colorspacename", "colorspace", "colorSpace"]).unwrap_or("").trim().to_ascii_uppercase();
    if raw.is_empty() {
        return true;
    }
    if raw.contains("CMYK") || raw.contains("LAB") || raw.contains("XYZ") || raw.contains("YCB") || raw.contains("YCBCR") || raw.contains("HSV") || raw.contains("HSL") || raw.contains("XYZ") {
        return false;
    }
    true
}

fn merge_loss_note(skipped: &BTreeMap<String, usize>, losses: &mut Vec<super::ImportLoss>, source: &str) {
    if skipped.is_empty() {
        return;
    }
    let detail = skipped
        .iter()
        .map(|(k, v)| format!("{k} x{v}"))
        .collect::<Vec<_>>()
        .join(", ");
    add_loss(
        losses,
        "krita-layer-type-unsupported",
        "Krita non-raster layer/mask",
        source,
        format!("Skipped unsupported layer/mask node types ({detail}); raster paint layers remain editable"),
    );
}

fn fallback_merged(
    zip: &ZipStore,
    main_name: &str,
    request: &ImportAssetRequest,
    reason: &str,
    format_version: &str,
) -> Result<ImportAssetResult, Open2dError> {
    if request.strict {
        return Err(Open2dError::invalid_input(format!(
            "Strict Krita import refused: {reason}"
        )));
    }
    let merged = zip
        .read_by_norm("mergedimage.png")
        .or_else(|| zip.read_named("mergedimage.png").map(|(_, bytes)| bytes))
        .ok_or_else(|| Open2dError::invalid_input(format!("Krita document cannot be decoded natively ({reason}) and has no mergedimage.png fallback")))?;
    let (w, h, rgba) = super::decode_png_rgba(&merged)
        .map_err(|e| Open2dError::invalid_input(format!("Krita mergedimage.png decode failed: {e}")))?;
    let width = request.width.unwrap_or(w).max(1);
    let height = request.height.unwrap_or(h).max(1);
    let fps = request.fps.unwrap_or(24).clamp(1, 120);
    let duration = request.duration_frames.unwrap_or(1).max(1);
    let mut project = new_project(main_name, width, height, fps, duration, false)?;
    project.name = main_name.to_owned();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    project.assets.push(BitmapAsset { id: "kra-asset-merged".to_owned(), width: w, height: h, rgba });
    project.components[root_index].elements.push(Element::Bitmap {
        id: "kra-elem-merged".to_owned(),
        asset: "kra-asset-merged".to_owned(),
        x: 0.0,
        y: 0.0,
        width: w as f32,
        height: h as f32,
    });
    let mut losses = Vec::new();
    add_loss(
        &mut losses,
        "kra-merged-preview-fallback",
        "Krita native raster layers",
        main_name,
        format!("{reason}; imported embedded mergedimage.png as a single flattened preview layer (not editable layers)"),
    );
    let mut source_map = BTreeMap::new();
    source_map.insert("krita:merged-preview".to_owned(), "kra-layer-merged".to_owned());
    project.components[root_index].layers.push(Layer {
        opacity_keys: Vec::new(),
        blend: "normal".to_owned(),
        order_keys: Vec::new(),
        tint: [1.0, 1.0, 1.0],
        tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
        id: "kra-layer-merged".to_owned(),
        name: "merged-preview".to_owned(),
        order: 0,
        frames: vec![Some("kra-elem-merged".to_owned()); duration as usize],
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
    verify_roundtrip(&project)?;
    let achieved = ["F0"];
    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: "krita".to_owned(),
            format_version: format_version.to_owned(),
            achieved_level: highest_level(&achieved).to_owned(),
            levels: levels_for(&achieved),
            losses,
            source_map,
            dependencies: vec![super::DependencyStatus {
                kind: "source-archive".to_owned(),
                path: main_name.to_owned(),
                status: "merged-preview".to_owned(),
                detail: "Embedded mergedimage.png decoded natively; tile layers not mapped".to_owned(),
            }],
            animations: Vec::new(),
            layers_created: 1,
            parameters_created: 0,
            assets_created: 1,
            verified_roundtrip: true,
            notes: vec![format!("Krita merged preview fallback ({reason}); F0 only, preview is not an editable layer decomposition")],
        },
    })
}

pub(super) fn import_krita(
    loader: &ResourceLoader,
    main_name: &str,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let Some(zip) = &loader.zip else {
        return Err(Open2dError::invalid_input("Krita `.kra` import requires a ZIP container with application/x-krita mimetype"));
    };
    if !is_krita_zip(zip) {
        return Err(Open2dError::invalid_input("Krita import requires `mimetype` member equal to application/x-krita"));
    }
    let maindoc = maindoc_path(zip).ok_or_else(|| Open2dError::invalid_input("Krita archive is missing maindoc.xml"))?;
    let maindoc_bytes = zip.read_by_norm(&maindoc).ok_or_else(|| Open2dError::invalid_input("Failed to decode Krita maindoc.xml member"))?;
    let maindoc_text = std::str::from_utf8(&maindoc_bytes).map_err(|e| Open2dError::invalid_input(format!("Krita maindoc.xml is not UTF-8: {e}")))?;
    let root = XmlNode::parse(maindoc_text).map_err(|e| Open2dError::invalid_input(format!("Krita maindoc.xml parse failed: {e}")))?;
    if !root.tag.eq_ignore_ascii_case("image") {
        return Err(Open2dError::invalid_input(format!("Krita maindoc.xml root must be `<image>`, found `<{}>`", root.tag)));
    }
    let format_version = root
        .attr("version")
        .or_else(|| root.attr("kritaVersion"))
        .unwrap_or("unknown")
        .to_owned();
    let doc_w = attr_u32(&root, &["width"], 0);
    let doc_h = attr_u32(&root, &["height"], 0);
    let image_name = attr_ci(&root, &["name"]).unwrap_or("").trim().to_owned();

    let mut losses: Vec<super::ImportLoss> = Vec::new();
    if !image_color_space_supported(&root) {
        let cs = attr_ci(&root, &["colorspacename", "colorspace"]).unwrap_or("unknown");
        return fallback_merged(zip, main_name, request, &format!("color space `{cs}` is not RGBA/gray 8-bit"), &format_version);
    }

    let mut paint_layers: Vec<RawPaintLayer> = Vec::new();
    let mut skipped_types: BTreeMap<String, usize> = BTreeMap::new();
    let mut nodes_seen = 0usize;
    walk_layers(&root, 1.0, true, 0, &mut nodes_seen, &mut paint_layers, &mut skipped_types)
        .map_err(Open2dError::invalid_input)?;
    merge_loss_note(&skipped_types, &mut losses, main_name);

    let mut assets: Vec<BitmapAsset> = Vec::new();
    let mut elements: Vec<Element> = Vec::new();
    let mut layers: Vec<Layer> = Vec::new();
    let mut source_map: BTreeMap<String, String> = BTreeMap::new();
    let dependencies: Vec<super::DependencyStatus> = vec![super::DependencyStatus {
        kind: "source-archive".to_owned(),
        path: main_name.to_owned(),
        status: "embedded".to_owned(),
        detail: format!("Krita maindoc.xml (`{maindoc}`) node tree and paint-layer tile streams decoded natively via Boost ZIP and native LZF/planar decoding"),
    }];
    let mut notes: Vec<String> = vec![
        "Krita maindoc layer order is topmost first; Open2D `order` is ascending bottom-to-top and group opacity/visibility is folded into leaf paint layers".to_owned(),
        "Krita VERSION 2 paint-layer tiles decoded natively (planar BGRA / gray+alpha / alpha, raw or LZF), including negative/off-canvas tile coordinates".to_owned(),
    ];
    let mut decoded_layers = 0usize;
    let mut empty_layers = 0usize;
    let mut blend_normalized = 0usize;
    let mut skipped_missing = 0usize;
    let mut tile_count_total = 0usize;

    // Document order is topmost first; iterate in reverse so bottom layers get lower `order`.
    for src_rank in (0..paint_layers.len()).rev() {
        let src = &paint_layers[src_rank];
        let Some((member_path, tile_bytes)) = read_layer_member(zip, &maindoc, &image_name, &src.filename) else {
            if request.strict {
                return Err(Open2dError::invalid_input(format!("Strict Krita import: layer `{}` file `{}` missing from archive", src.name, src.filename)));
            }
            skipped_missing += 1;
            add_loss(&mut losses, "kra-layer-file-missing", "Krita paint layer tile file", &src.name, format!("Layer file `{}` not found in archive; layer skipped", src.filename));
            continue;
        };
        let parsed = match parse_tile_stream(&tile_bytes) {
            Ok(p) => p,
            Err(e) => {
                if request.strict {
                    return Err(Open2dError::invalid_input(format!("Strict Krita import: layer `{}` tile stream invalid: {e}", src.name)));
                }
                skipped_missing += 1;
                add_loss(&mut losses, "kra-layer-decode-failed", "Krita paint layer tile stream", &src.name, format!("Tile stream decode failed ({e}); layer skipped"));
                continue;
            }
        };
        if parsed.tiles.is_empty() {
            empty_layers += 1;
            continue;
        }
        let tw = parsed.tile_w as i32;
        let th = parsed.tile_h as i32;
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        for (tx, ty, _) in &parsed.tiles {
            min_x = min_x.min(*tx);
            min_y = min_y.min(*ty);
            max_x = max_x.max(tx + tw);
            max_y = max_y.max(ty + th);
        }
        let w = (max_x - min_x) as u64;
        let h = (max_y - min_y) as u64;
        if w == 0 || h == 0 || w > MAX_LAYER_SIDE as u64 || h > MAX_LAYER_SIDE as u64 || w * h > MAX_LAYER_PIXELS {
            return Err(Open2dError::invalid_input(format!(
                "Krita layer `{}` tile extent {w}x{h} exceeds importer safety bounds", src.name
            )));
        }
        let (bw, bh) = (w as u32, h as u32);
        let pixel_count = parsed.tile_w as usize * parsed.tile_h as usize;
        let background = read_default_pixel(zip, &member_path)
            .and_then(|raw| default_pixel_rgba(&raw, parsed.pixel_size));
        let mut rgba = vec![0u8; (bw as usize) * (bh as usize) * 4];
        if let Some(bg) = background {
            for px in rgba.chunks_exact_mut(4) {
                px.copy_from_slice(&bg);
            }
        }
        for (tx, ty, raw) in &parsed.tiles {
            tile_count_total += 1;
            let tile_rgba = planar_to_rgba(raw, parsed.pixel_size, pixel_count);
            let dst_origin_x = (src.x + *tx - min_x) as i64;
            let dst_origin_y = (src.y + *ty - min_y) as i64;
            for row in 0..parsed.tile_h {
                let dy = dst_origin_y + row as i64;
                if dy < 0 || dy >= bh as i64 {
                    continue;
                }
                for col in 0..parsed.tile_w {
                    let dx = dst_origin_x + col as i64;
                    if dx < 0 || dx >= bw as i64 {
                        continue;
                    }
                    let s = ((row * parsed.tile_w + col) * 4) as usize;
                    let d = ((dy as u32 * bw + dx as u32) * 4) as usize;
                    if s + 4 <= tile_rgba.len() && d + 4 <= rgba.len() {
                        rgba[d..d + 4].copy_from_slice(&tile_rgba[s..s + 4]);
                    }
                }
            }
        }
        // Crop the tile extent to the document canvas. Krita stores full rounded
        // tile blocks (for example 64x64 for an 8x8 document) and clips them to the
        // image rectangle when rendering; keeping the padding transparent inside a
        // larger bitmap would bleed into the canvas edge under bilinear filtering.
        let full_stage_x = src.x as i64 + min_x as i64;
        let full_stage_y = src.y as i64 + min_y as i64;
        let (elem_x, elem_y, cw, ch, rgba) = if doc_w > 0 && doc_h > 0 {
            let x0 = full_stage_x.max(0);
            let y0 = full_stage_y.max(0);
            let x1 = (full_stage_x + bw as i64).min(doc_w as i64);
            let y1 = (full_stage_y + bh as i64).min(doc_h as i64);
            if x1 <= x0 || y1 <= y0 {
                empty_layers += 1;
                continue;
            }
            let cw = (x1 - x0) as u32;
            let ch = (y1 - y0) as u32;
            let mut cropped = vec![0u8; cw as usize * ch as usize * 4];
            for row in 0..ch {
                let sy = (y0 - full_stage_y + row as i64) as usize;
                for col in 0..cw {
                    let sx = (x0 - full_stage_x + col as i64) as usize;
                    let s = (sy * bw as usize + sx) * 4;
                    let d = ((row * cw + col) * 4) as usize;
                    cropped[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
                }
            }
            (x0, y0, cw, ch, cropped)
        } else {
            (full_stage_x, full_stage_y, bw, bh, rgba)
        };
        let blend = src.blend.trim();
        let blend_norm = blend.to_ascii_lowercase();
        if !blend_norm.is_empty() && !matches!(blend_norm.as_str(), "normal" | "svg:src-over" | "over") {
            blend_normalized += 1;
            add_loss(&mut losses, "blend-mode-normalized", "Krita compositeOp", &src.name, format!("Source blend mode `{blend}` approximated by Open2D normal alpha compositing"));
        }
        let idx = decoded_layers;
        let asset_id = format!("kra-asset-{idx}");
        let elem_id = format!("kra-elem-{idx}");
        let layer_id = format!("kra-layer-{idx}");
        let stage_x = elem_x as f32;
        let stage_y = elem_y as f32;
        assets.push(BitmapAsset { id: asset_id.clone(), width: cw, height: ch, rgba });
        elements.push(Element::Bitmap {
            id: elem_id.clone(),
            asset: asset_id,
            x: stage_x,
            y: stage_y,
            width: cw as f32,
            height: ch as f32,
        });
        let mut frames = vec![Some(elem_id); request.duration_frames.unwrap_or(1).max(1) as usize];
        if frames.is_empty() {
            frames.push(None);
        }
        layers.push(Layer {
            opacity_keys: Vec::new(),
            blend: "normal".to_owned(),
            order_keys: Vec::new(),
            tint: [1.0, 1.0, 1.0],
            tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
            id: layer_id.clone(),
            name: src.name.clone(),
            order: decoded_layers as i32,
            frames,
            transform: Transform::default(),
            opacity: src.opacity.clamp(0.0, 1.0),
            tween: None,
            mask: None,
            mask_space: "layer".to_owned(),
            mask_keys: Vec::new(),
            binding: None,
            visible: src.visible,
            deformers: Vec::new(),
            secondary: false,
            skin: None,
        });
        source_map.insert(format!("krita:layer:{src_rank}:{}", src.name), layer_id);
        decoded_layers += 1;
    }

    if decoded_layers == 0 {
        if skipped_missing > 0 || empty_layers == 0 {
            return fallback_merged(
                zip,
                main_name,
                request,
                "archive contains no decodable raster paint layer tiles",
                &format_version,
            );
        }
        if request.strict {
            return Err(Open2dError::invalid_input("Strict Krita import: archive contains only empty paint layers"));
        }
        add_loss(&mut losses, "kra-no-pixel-layers", "Krita paint layers", main_name, "All paint layers contained zero tiles; empty project created");
    }
    if empty_layers > 0 {
        notes.push(format!("Skipped {empty_layers} empty paint layer(s) without tiles"));
    }
    if skipped_missing > 0 {
        notes.push(format!("Skipped {skipped_missing} tile layer(s) that were missing or undecodable"));
    }
    if blend_normalized > 0 {
        notes.push(format!("Normalized {blend_normalized} non-normal Krita blend mode(s) to normal compositing"));
    }

    let content_w = (doc_w > 0).then_some(doc_w)
        .or_else(|| elements.iter().map(|e| match e {
            Element::Bitmap { x, width, .. } => (*x + *width).max(0.0) as u32,
            _ => 0,
        }).max())
        .unwrap_or(64)
        .max(1);
    let content_h = (doc_h > 0).then_some(doc_h)
        .or_else(|| elements.iter().map(|e| match e {
            Element::Bitmap { y, height, .. } => (*y + *height).max(0.0) as u32,
            _ => 0,
        }).max())
        .unwrap_or(64)
        .max(1);
    let width = request.width.unwrap_or(content_w).max(1);
    let height = request.height.unwrap_or(content_h).max(1);
    let fps = request.fps.unwrap_or(24).clamp(1, 120);
    let duration = request.duration_frames.unwrap_or(1).max(1);
    let mut project = new_project(main_name, width, height, fps, duration, false)?;
    project.name = main_name.to_owned();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    let layers_created = layers.len();
    let assets_created = assets.len();
    project.assets = assets;
    project.components[root_index].elements = elements;
    project.components[root_index].layers = layers;
    verify_roundtrip(&project)?;

    let f1_ok = layers_created > 0 && skipped_missing == 0;
    if request.strict && !f1_ok {
        return Err(Open2dError::invalid_input("Strict Krita import: native raster restoration incomplete"));
    }
    let mut achieved: Vec<&str> = vec!["F0"];
    if f1_ok {
        achieved.push("F1");
    }
    achieved.push("F3");
    achieved.push("F4");
    notes.push(format!(
        "Decoded {layers_created} paint layer(s) / {tile_count_total} tile(s) at {}x{} into editable Open2D layers (F1 raster layers, F3 editable layers, F4 save/reopen/evaluate). No external converter or Krita runtime used",
        doc_w, doc_h
    ));
    notes.push("F2 is not claimed: Krita animation frames beyond the saved layer state are outside this static layered importer".to_owned());

    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: "krita".to_owned(),
            format_version,
            achieved_level: highest_level(&achieved).to_owned(),
            levels: levels_for(&achieved),
            losses,
            source_map,
            dependencies,
            animations: Vec::new(),
            layers_created,
            parameters_created: 0,
            assets_created,
            verified_roundtrip: true,
            notes,
        },
    })
}
