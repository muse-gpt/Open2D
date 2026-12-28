//! Native Aseprite exported JSON importer (sprite sheet + frame metadata).
//!
//! Aseprite's JSON export references a companion sheet image (`meta.image`) and lists
//! each frame's packed rectangle (`frame`), trim placement (`spriteSourceSize`),
//! original canvas (`sourceSize`), duration in milliseconds and optional frame tags.
//! The importer extracts every frame natively from the sheet, restores trimmed offsets,
//! schedules frame durations (reusing the `.aseprite` timeline scheduler) and tags
//! into Open2D `Layer.frames` exposures, `FrameLabel`s, events and animation manifests.
//! No external converter, Aseprite runtime or sheet slicer is used.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::model::{BitmapAsset, Element, FrameLabel, Layer, TimelineEvent, Transform};

use super::import_aseprite::{expand_tag_indices, schedule_frames};
use super::import_json_atlas::decode_still_bytes;
use super::{
    AnimationInfo, ImportAssetRequest, ImportAssetResult, ImportLoss, ImportReport, Open2dError,
    ResourceLoader, add_loss, highest_level, levels_for, new_project, verify_roundtrip,
};

/// Content-based Aseprite JSON detection (never trusts the filename extension).
pub(super) fn is_aseprite_json(value: &Value) -> bool {
    let Some(obj) = value.as_object() else { return false };
    let Some(frames) = obj.get("frames") else { return false };
    let Some(meta) = obj.get("meta").and_then(Value::as_object) else { return false };
    let app_marker = meta.get("app").and_then(Value::as_str).map(|s| s.to_ascii_lowercase().contains("aseprite")).unwrap_or(false);
    if app_marker {
        return true;
    }
    if meta.get("frameTags").and_then(Value::as_array).is_some() || meta.get("layers").and_then(Value::as_array).is_some() {
        return true;
    }
    let first_entry = match frames {
        Value::Array(arr) => arr.first(),
        Value::Object(map) => map.values().next(),
        _ => None,
    };
    let Some(entry) = first_entry.and_then(Value::as_object) else { return false };
    // Aseprite always writes a millisecond `duration`; TexturePacker atlas hash entries do not.
    if entry.get("duration").and_then(Value::as_f64).is_some() {
        // TexturePacker array entries carry `filename` and may carry `duration` in animation
        // exports; Aseprite array/hash entries never carry `filename`.
        return entry.get("filename").is_none();
    }
    false
}

fn parse_direction(raw: Option<&Value>) -> u8 {
    match raw {
        Some(Value::String(s)) => {
            let lower = s.trim().to_ascii_lowercase();
            match lower.as_str() {
                "reverse" => 1,
                "pingpong" => 2,
                "pingpong_reverse" | "pingpongreverse" => 3,
                _ => 0,
            }
        }
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0).min(3) as u8,
        _ => 0,
    }
}

#[derive(Debug, Clone)]
struct JsonFrame {
    name: String,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    rotated: bool,
    src_x: i32,
    src_y: i32,
    source_w: u32,
    source_h: u32,
    duration_ms: u32,
}

#[derive(Debug, Clone)]
struct JsonTag {
    name: String,
    from: usize,
    to: usize,
    direction: u8,
}

fn num_u32(v: Option<&Value>, default: u32) -> u32 {
    v.and_then(Value::as_f64).filter(|n| n.is_finite()).map(|n| n.round().max(0.0) as u32).unwrap_or(default)
}

fn parse_frames(frames: &Value) -> Result<Vec<JsonFrame>, String> {
    let mut out = Vec::new();
    let mut push_entry = |entry: &Value, hint: &str| -> Result<(), String> {
        let Some(obj) = entry.as_object() else {
            return Err(format!("Aseprite JSON frame `{hint}` is not an object"));
        };
        let Some(frame) = obj.get("frame").and_then(Value::as_object) else {
            return Err(format!("Aseprite JSON frame `{hint}` missing `frame` rectangle"));
        };
        let x = num_u32(frame.get("x"), u32::MAX);
        let y = num_u32(frame.get("y"), u32::MAX);
        let w = num_u32(frame.get("w"), 0);
        let h = num_u32(frame.get("h"), 0);
        if x == u32::MAX || y == u32::MAX || w == 0 || h == 0 {
            return Err(format!("Aseprite JSON frame `{hint}` has invalid rectangle"));
        }
        let rotated = match obj.get("rotated") {
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
            _ => false,
        };
        let ss = obj.get("spriteSourceSize").and_then(Value::as_object);
        let src_x = ss.map(|s| num_u32(s.get("x"), 0) as i32).unwrap_or(0);
        let src_y = ss.map(|s| num_u32(s.get("y"), 0) as i32).unwrap_or(0);
        let ss_w = ss.map(|s| num_u32(s.get("w"), w)).unwrap_or(w);
        let ss_h = ss.map(|s| num_u32(s.get("h"), h)).unwrap_or(h);
        if ss_w != w || ss_h != h {
            return Err(format!(
                "Aseprite JSON frame `{hint}` spriteSourceSize {ss_w}x{ss_h} differs from packed frame {w}x{h}"
            ));
        }
        let source = obj.get("sourceSize").and_then(Value::as_object);
        let source_w = source.map(|s| num_u32(s.get("w"), w)).unwrap_or(w);
        let source_h = source.map(|s| num_u32(s.get("h"), h)).unwrap_or(h);
        let duration_ms = obj.get("duration").and_then(Value::as_f64).filter(|d| d.is_finite() && *d > 0.0).map(|d| d.round() as u32).unwrap_or(100);
        out.push(JsonFrame {
            name: if hint.is_empty() { format!("frame-{}", out.len()) } else { hint.to_owned() },
            x,
            y,
            w,
            h,
            rotated,
            src_x,
            src_y,
            source_w,
            source_h,
            duration_ms,
        });
        Ok(())
    };
    match frames {
        Value::Array(arr) => {
            for (i, entry) in arr.iter().enumerate() {
                let hint = entry.get("filename").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| format!("frame-{i}"));
                push_entry(entry, &hint)?;
            }
        }
        Value::Object(map) => {
            for (key, entry) in map {
                push_entry(entry, key)?;
            }
        }
        _ => return Err("Aseprite JSON `frames` must be an array or object".to_owned()),
    }
    if out.is_empty() {
        return Err("Aseprite JSON contains zero frames".to_owned());
    }
    Ok(out)
}

fn parse_tags(meta: &Value, frame_count: usize) -> Result<Vec<JsonTag>, String> {
    let Some(arr) = meta.get("frameTags").and_then(Value::as_array) else { return Ok(Vec::new()) };
    let mut tags = Vec::new();
    for (i, t) in arr.iter().enumerate() {
        let Some(obj) = t.as_object() else { return Err(format!("Aseprite JSON frameTags[{i}] is not an object")) };
        let name = obj.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let name = if name.is_empty() { format!("tag-{i}") } else { name.to_owned() };
        let from = num_u32(obj.get("from"), 0) as usize;
        let to = num_u32(obj.get("to"), from as u32) as usize;
        if from >= frame_count {
            return Err(format!("Aseprite JSON frameTag `{name}` from {from} exceeds frame count {frame_count}"));
        }
        let to = to.min(frame_count - 1);
        tags.push(JsonTag { name, from, to: to.max(from), direction: parse_direction(obj.get("direction")) });
    }
    Ok(tags)
}

fn read_sheet(loader: &ResourceLoader, main_dir: &str, main_name: &str, meta_image: &str) -> Option<(String, u32, u32, Vec<u8>)> {
    let mut candidates: Vec<String> = Vec::new();
    if !meta_image.trim().is_empty() {
        candidates.push(meta_image.trim().to_owned());
    }
    let stem = main_name.rsplit_once('.').map(|(a, _)| a).unwrap_or(main_name);
    if !stem.is_empty() {
        candidates.push(format!("{stem}.png"));
        candidates.push(format!("{stem}.webp"));
        candidates.push(format!("{stem}.jpg"));
    }
    candidates.dedup();
    for cand in candidates {
        if let Some((path, bytes)) = loader.read_rel(main_dir, &cand) {
            if let Ok((w, h, rgba)) = decode_still_bytes(&bytes) {
                return Some((path, w, h, rgba));
            }
        }
        let bare = cand.rsplit(['/', '\\']).next().unwrap_or(&cand);
        if let Some((path, bytes)) = loader.find_named_file(bare) {
            if let Ok((w, h, rgba)) = decode_still_bytes(&bytes) {
                return Some((path, w, h, rgba));
            }
        }
    }
    None
}

fn crop_frame(sheet_w: u32, sheet_h: u32, sheet: &[u8], f: &JsonFrame) -> Result<Vec<u8>, String> {
    let x_end = f.x.checked_add(f.w).ok_or_else(|| "frame x overflow".to_owned())?;
    let y_end = f.y.checked_add(f.h).ok_or_else(|| "frame y overflow".to_owned())?;
    if x_end > sheet_w || y_end > sheet_h {
        return Err(format!(
            "frame `{}` rect ({},{} {}x{}) exceeds sheet {sheet_w}x{sheet_h}",
            f.name, f.x, f.y, f.w, f.h
        ));
    }
    let row_bytes = (f.w as usize) * 4;
    let mut out = vec![0u8; row_bytes * (f.h as usize)];
    for row in 0..f.h as usize {
        let src = (((f.y as usize + row) * sheet_w as usize) + f.x as usize) * 4;
        let dst = row * row_bytes;
        if src + row_bytes <= sheet.len() {
            out[dst..dst + row_bytes].copy_from_slice(&sheet[src..src + row_bytes]);
        }
    }
    Ok(out)
}

fn placeholder_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut rgba = vec![255u8; (w as usize) * (h as usize) * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 255;
        px[1] = 0;
        px[2] = 255;
        px[3] = 255;
    }
    rgba
}

pub(super) fn import_aseprite_json(
    value: &Value,
    main_name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let obj = value.as_object().ok_or_else(|| Open2dError::invalid_input("Aseprite JSON root must be an object"))?;
    let meta = obj.get("meta").cloned().unwrap_or(Value::Null);
    let frames = parse_frames(obj.get("frames").ok_or_else(|| Open2dError::invalid_input("Aseprite JSON missing `frames`"))?)
        .map_err(Open2dError::invalid_input)?;
    let tags = parse_tags(&meta, frames.len()).map_err(Open2dError::invalid_input)?;
    let frame_count = frames.len();
    let meta_version = meta.get("version").and_then(Value::as_str).unwrap_or("1").to_owned();
    let meta_image = meta.get("image").and_then(Value::as_str).unwrap_or("").to_owned();
    let meta_layers = meta.get("layers").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);

    let mut losses: Vec<ImportLoss> = Vec::new();
    let mut dependencies: Vec<super::DependencyStatus> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let sheet = read_sheet(loader, main_dir, main_name, &meta_image);
    let (sheet_w, sheet_h, sheet_rgba, sheet_path): (u32, u32, Vec<u8>, String) = match sheet {
        Some((path, w, h, rgba)) => {
            dependencies.push(super::DependencyStatus {
                kind: "texture-page".to_owned(),
                path: path.clone(),
                status: "present".to_owned(),
                detail: format!("Decoded Aseprite sheet image {w}x{h}"),
            });
            (w, h, rgba, path)
        }
        None => {
            if request.strict {
                return Err(Open2dError::invalid_input(format!(
                    "Strict Aseprite JSON import: sheet image `{}` is missing or undecodable",
                    if meta_image.is_empty() { "<meta.image>" } else { meta_image.as_str() }
                )));
            }
            dependencies.push(super::DependencyStatus {
                kind: "texture-page".to_owned(),
                path: meta_image.clone(),
                status: "missing".to_owned(),
                detail: "Aseprite sheet image not found; frames use magenta placeholders".to_owned(),
            });
            add_loss(&mut losses, "aseprite-json-sheet-missing", "Aseprite JSON sheet image", &meta_image, "Companion sheet image missing or undecodable; per-frame 1x1/rectangle magenta placeholders used");
            (0, 0, Vec::new(), meta_image.clone())
        }
    };
    dependencies.push(super::DependencyStatus {
        kind: "source-document".to_owned(),
        path: main_name.to_owned(),
        status: "embedded".to_owned(),
        detail: format!("Aseprite JSON frame/tag metadata parsed ({} frames, {} tags)", frame_count, tags.len()),
    });

    // Select tag (first tag by default, or explicit request.animation).
    let selected_tag_idx: Option<usize> = if !tags.is_empty() {
        if let Some(want) = &request.animation {
            let Some(pos) = tags.iter().position(|t| &t.name == want) else {
                return Err(Open2dError::invalid_input(format!(
                    "Aseprite JSON tag `{want}` not found (available tags: {})",
                    tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")
                )));
            };
            Some(pos)
        } else {
            Some(0)
        }
    } else {
        if let Some(want) = &request.animation {
            return Err(Open2dError::invalid_input(format!(
                "Animation `{want}` requested but Aseprite JSON document has no frameTags"
            )));
        }
        None
    };
    let selected_range = match selected_tag_idx {
        Some(ti) => {
            let t = &tags[ti];
            (t.from, t.to, t.direction)
        }
        None => (0, frame_count - 1, 0),
    };
    let raw_seq_16: Vec<u16> = expand_tag_indices(selected_range.0 as u16, selected_range.1 as u16, selected_range.2, frame_count)
        .into_iter()
        .map(|i| i as u16)
        .collect();
    let raw_seq: Vec<usize> = raw_seq_16.iter().map(|&i| i as usize).collect();
    let seq_ms: Vec<u32> = raw_seq.iter().map(|&i| frames[i].duration_ms).collect();
    let (fps, seq_pos) = schedule_frames(&seq_ms, request.fps, 120);
    let mut source_sequence: Vec<usize> = seq_pos.into_iter().map(|p| raw_seq[p]).collect();
    if let Some(want_frames) = request.duration_frames {
        let target = want_frames.max(1) as usize;
        if target < source_sequence.len() {
            source_sequence.truncate(target);
        } else if target > source_sequence.len() && !source_sequence.is_empty() {
            let base_len = source_sequence.len();
            while source_sequence.len() < target {
                let next = source_sequence[source_sequence.len() % base_len];
                source_sequence.push(next);
            }
        }
    }
    let duration_frames = source_sequence.len().max(1) as u32;

    let animations: Vec<AnimationInfo> = if tags.is_empty() {
        let dur_ms: f64 = frames.iter().map(|f| f.duration_ms as f64).sum();
        vec![AnimationInfo { name: "default".to_owned(), duration_seconds: dur_ms / 1000.0, imported: selected_tag_idx.is_none() }]
    } else {
        tags.iter().enumerate().map(|(i, t)| {
            let seq = expand_tag_indices(t.from as u16, t.to as u16, t.direction, frame_count);
            let dur_ms: f64 = seq.iter().map(|&fi| frames[fi].duration_ms as f64).sum();
            AnimationInfo { name: t.name.clone(), duration_seconds: dur_ms / 1000.0, imported: selected_tag_idx == Some(i) }
        }).collect()
    };

    let stage_w = frames.iter().map(|f| f.source_w).max().unwrap_or(1).max(1);
    let stage_h = frames.iter().map(|f| f.source_h).max().unwrap_or(1).max(1);
    let width = request.width.unwrap_or(stage_w).max(1);
    let height = request.height.unwrap_or(stage_h).max(1);
    let mut project = new_project(main_name, width, height, fps, duration_frames, true)?;
    project.name = main_name.to_owned();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);

    let mut assets: Vec<BitmapAsset> = Vec::new();
    let mut elements: Vec<Element> = Vec::new();
    let mut frame_entries: Vec<Option<String>> = Vec::with_capacity(source_sequence.len());
    let mut extraction_failures = 0usize;
    let mut rotated_skipped = 0usize;
    let mut placeholder_frames = 0usize;

    for (out_idx, &src_idx) in source_sequence.iter().enumerate() {
        let f = &frames[src_idx];
        let rgba_opt: Option<Vec<u8>> = if f.rotated {
            rotated_skipped += 1;
            None
        } else if sheet_rgba.is_empty() {
            Some(placeholder_rgba(f.w, f.h))
        } else {
            match crop_frame(sheet_w, sheet_h, &sheet_rgba, f) {
                Ok(crop) => Some(crop),
                Err(e) => {
                    extraction_failures += 1;
                    add_loss(&mut losses, "aseprite-json-frame-out-of-bounds", "Aseprite JSON frame rectangle", &f.name, format!("Frame extraction failed ({e}); frame omitted"));
                    None
                }
            }
        };
        let Some(rgba) = rgba_opt else {
            frame_entries.push(None);
            continue;
        };
        if sheet_rgba.is_empty() {
            placeholder_frames += 1;
        }
        let asset_id = format!("ase-json-asset-{out_idx}");
        let elem_id = format!("ase-json-elem-{out_idx}");
        assets.push(BitmapAsset { id: asset_id.clone(), width: f.w, height: f.h, rgba });
        elements.push(Element::Bitmap {
            id: elem_id.clone(),
            asset: asset_id,
            x: f.src_x as f32,
            y: f.src_y as f32,
            width: f.w as f32,
            height: f.h as f32,
        });
        frame_entries.push(Some(elem_id));
    }

    if rotated_skipped > 0 {
        add_loss(&mut losses, "aseprite-json-rotated-unsupported", "Aseprite JSON rotated frame", "rotated", format!("{rotated_skipped} frame(s) flagged rotated (not produced by standard Aseprite JSON export); omitted"));
    }
    if meta_layers > 1 {
        add_loss(
            &mut losses,
            "aseprite-json-layers-flattened",
            "Aseprite JSON multi-layer metadata",
            "meta.layers",
            format!("Sheet export flattens {meta_layers} Aseprite layers into one image; metadata layer names are informational only, pixels mapped to a single editable frame layer"),
        );
    }
    if meta_image.is_empty() {
        notes.push("meta.image was absent; sheet resolved from same-stem companion image candidates".to_owned());
    } else {
        notes.push(format!("Sheet image resolved from `{}` ({sheet_path})", meta_image));
    }

    let (ordered_layer, tags_clean):
        (Layer, bool) = (
        Layer {
            opacity_keys: Vec::new(),
            blend: "normal".to_owned(),
            order_keys: Vec::new(),
            tint: [1.0, 1.0, 1.0],
            tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
            id: "ase-json-layer-0".to_owned(),
            name: "sprites".to_owned(),
            order: 0,
            frames: frame_entries,
            transform: Transform::default(),
            opacity: 1.0,
            tween: None,
            mask: None,
            mask_space: "layer".to_owned(),
            mask_keys: Vec::new(),
            binding: None,
            visible: true,
            deformers: Vec::new(),
            secondary: true,
            skin: None,
        },
        extraction_failures == 0 && placeholder_frames == 0 && rotated_skipped == 0,
    );

    // Labels for tags within the selected range and tag-start timeline events.
    for t in &tags {
        if t.from >= selected_range.0 && t.to <= selected_range.1 {
            let rel = t.from.saturating_sub(selected_range.0);
            if rel < source_sequence.len() {
                project.components[root_index].labels.push(FrameLabel { name: t.name.clone(), frame: rel as u32 });
            }
        }
    }
    for (tag_idx, t) in tags.iter().enumerate() {
        if t.from >= selected_range.0 {
            let out_frame = source_sequence.iter().position(|&s| s == t.from).unwrap_or(0) as u32;
            project.components[root_index].events.push(TimelineEvent {
                id: format!("ase-json-tag-event-{tag_idx}"),
                name: format!("tag:{}", t.name),
                frame: out_frame,
                payload: None,
            });
        }
    }

    let layers_created = 1usize;
    let assets_created = assets.len();
    project.assets = assets;
    project.components[root_index].elements = elements;
    project.components[root_index].layers = vec![ordered_layer];
    let mut source_map = BTreeMap::new();
    source_map.insert("aseprite-json:layer:sprites".to_owned(), "ase-json-layer-0".to_owned());
    for (i, f) in frames.iter().enumerate() {
        source_map.insert(format!("aseprite-json:frame:{i}:{}", f.name), "ase-json-layer-0".to_owned());
    }
    verify_roundtrip(&project)?;

    let f1_ok = tags_clean && assets_created > 0;
    if request.strict && !f1_ok {
        return Err(Open2dError::invalid_input(format!(
            "Strict Aseprite JSON import: frame extraction incomplete ({} out-of-bounds, {} placeholder, {} rotated)",
            extraction_failures, placeholder_frames, rotated_skipped
        )));
    }
    let mut achieved: Vec<&str> = vec!["F0"];
    if f1_ok {
        achieved.push("F1");
    }
    if f1_ok && duration_frames > 1 {
        achieved.push("F2");
    }
    achieved.push("F3");
    achieved.push("F4");
    notes.push(format!(
        "Aseprite JSON export `{}` {}: {frame_count} source frame(s), {duration_frames} Open2D frame(s) at {fps} fps via Layer.frames exposure switching; trimmed offsets restored from spriteSourceSize",
        main_name, meta_version
    ));
    notes.push("F2 (frame exposure switching) is scoped to timeline playback of the baked frame sequence; F3 covers the editable frame layer".to_owned());
    notes.push("Aseprite JSON is a flattened sheet export; per-layer separation lives in `.aseprite` binary imports".to_owned());

    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: "aseprite-json".to_owned(),
            format_version: meta_version,
            achieved_level: highest_level(&achieved).to_owned(),
            levels: levels_for(&achieved),
            losses,
            source_map,
            dependencies,
            animations,
            layers_created,
            parameters_created: 0,
            assets_created,
            verified_roundtrip: true,
            notes,
        },
    })
}
