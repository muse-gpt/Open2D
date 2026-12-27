//! Native TexturePacker `.plist` (XML property list) texture atlas importer.
//!
//! Supports format 2/3 `{x,y},{w,h}` strings and legacy `x/y/width/height` keys,
//! `rotated`, `sourceSize` and `offset` trim restoration, and texture filename
//! resolution from `textureFileName`, `metadata` or the sibling `.png` file.
//! Region extraction and layer assembly reuse the shared JSON-atlas pipeline.

use std::collections::BTreeMap;

use super::import_json_atlas::{AtlasRegionSpec, JsonAtlasData, import_texture_atlas_data};
use super::{ImportAssetRequest, ImportAssetResult, Open2dError, ResourceLoader};

pub(super) fn is_plist_bytes(bytes: &[u8]) -> bool {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.contains("<plist") && s.contains("<dict") && s.contains("frames"),
        Err(_) => false,
    }
}

#[derive(Debug, Clone)]
enum PVal {
    Str(String),
    Num(f64),
    Bool(bool),
    Dict(BTreeMap<String, PVal>),
    Array(#[allow(dead_code)] Vec<PVal>),
}

impl PVal {
    fn as_num(&self) -> Option<f64> {
        match self {
            PVal::Num(n) => Some(*n),
            PVal::Str(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }
    fn as_bool(&self) -> bool {
        match self {
            PVal::Bool(b) => *b,
            PVal::Str(s) => s.eq_ignore_ascii_case("true") || s == "1",
            PVal::Num(n) => *n != 0.0,
            _ => false,
        }
    }
}

#[derive(Debug)]
enum Tok {
    Open(String),
    Close(String),
    SelfClose(String),
    Text(String),
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn tokenize(xml: &str) -> Result<Vec<Tok>, String> {
    let mut toks = Vec::new();
    let b = xml.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] != b'<' {
            let start = i;
            while i < b.len() && b[i] != b'<' {
                i += 1;
            }
            let t = xml[start..i].trim();
            if !t.is_empty() {
                toks.push(Tok::Text(unescape(t)));
            }
            continue;
        }
        if xml[i..].starts_with("<!--") {
            let end = xml[i + 4..].find("-->").ok_or("Unclosed XML comment in plist")?;
            i += 4 + end + 3;
            continue;
        }
        if xml[i..].starts_with("<![CDATA[") {
            let end = xml[i + 9..].find("]]>").ok_or("Unclosed CDATA in plist")?;
            toks.push(Tok::Text(xml[i + 9..i + 9 + end].to_owned()));
            i += 9 + end + 3;
            continue;
        }
        // Find closing '>' outside quotes.
        let mut j = i + 1;
        let mut quote: Option<u8> = None;
        while j < b.len() {
            let c = b[j];
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == b'"' || c == b'\'' => quote = Some(c),
                None if c == b'>' => break,
                None => {}
            }
            j += 1;
        }
        if j >= b.len() {
            return Err("Unclosed tag in plist XML".to_owned());
        }
        let inner = xml[i + 1..j].trim();
        i = j + 1;
        if inner.starts_with('?') || inner.starts_with('!') {
            continue;
        }
        if let Some(name) = inner.strip_prefix('/') {
            toks.push(Tok::Close(name.trim().to_owned()));
        } else if let Some(name) = inner.strip_suffix('/') {
            let tag = name.split_whitespace().next().unwrap_or("").to_owned();
            toks.push(Tok::SelfClose(tag));
        } else {
            let tag = inner.split_whitespace().next().unwrap_or("").to_owned();
            toks.push(Tok::Open(tag));
        }
    }
    Ok(toks)
}

fn parse_val(toks: &[Tok], pos: &mut usize) -> Result<PVal, String> {
    let open_tag = match toks.get(*pos) {
        Some(Tok::Open(t)) => t.clone(),
        Some(Tok::SelfClose(t)) => {
            *pos += 1;
            return Ok(match t.as_str() {
                "true" => PVal::Bool(true),
                "false" => PVal::Bool(false),
                _ => PVal::Str(String::new()),
            });
        }
        _ => return Err(format!("Expected plist value tag at token {}", *pos)),
    };
    *pos += 1;
    match open_tag.as_str() {
        "dict" => {
            let mut map = BTreeMap::new();
            loop {
                match toks.get(*pos) {
                    Some(Tok::Close(t)) if t == "dict" => {
                        *pos += 1;
                        break;
                    }
                    Some(Tok::Open(t)) if t == "key" => {
                        *pos += 1;
                        let k = match toks.get(*pos) {
                            Some(Tok::Text(s)) => {
                                *pos += 1;
                                s.clone()
                            }
                            _ => String::new(),
                        };
                        if matches!(toks.get(*pos), Some(Tok::Close(t)) if t == "key") {
                            *pos += 1;
                        }
                        let v = parse_val(toks, pos)?;
                        map.insert(k, v);
                    }
                    other => return Err(format!("Unexpected token in plist dict: {other:?}")),
                }
            }
            Ok(PVal::Dict(map))
        }
        "array" => {
            let mut arr = Vec::new();
            loop {
                match toks.get(*pos) {
                    Some(Tok::Close(t)) if t == "array" => {
                        *pos += 1;
                        break;
                    }
                    Some(_) => arr.push(parse_val(toks, pos)?),
                    None => return Err("Unclosed plist array".to_owned()),
                }
            }
            Ok(PVal::Array(arr))
        }
        "true" => {
            if matches!(toks.get(*pos), Some(Tok::Close(t)) if t == "true") {
                *pos += 1;
            }
            Ok(PVal::Bool(true))
        }
        "false" => {
            if matches!(toks.get(*pos), Some(Tok::Close(t)) if t == "false") {
                *pos += 1;
            }
            Ok(PVal::Bool(false))
        }
        "string" | "integer" | "real" => {
            let txt = match toks.get(*pos) {
                Some(Tok::Text(s)) => {
                    *pos += 1;
                    s.clone()
                }
                _ => String::new(),
            };
            if matches!(toks.get(*pos), Some(Tok::Close(t)) if t == &open_tag) {
                *pos += 1;
            }
            if open_tag == "string" {
                Ok(PVal::Str(txt))
            } else {
                Ok(PVal::Num(txt.parse::<f64>().unwrap_or(0.0)))
            }
        }
        other => Err(format!("Unsupported plist tag <{other}>")),
    }
}

fn numbers(s: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() || c == '-' || c == '+' || c == '.' {
            cur.push(c);
        } else if !cur.is_empty() {
            if let Ok(v) = cur.parse::<f64>() {
                out.push(v);
            }
            cur.clear();
        }
    }
    if !cur.is_empty() {
        if let Ok(v) = cur.parse::<f64>() {
            out.push(v);
        }
    }
    out
}

pub(super) fn parse_plist_atlas(text: &str) -> Result<JsonAtlasData, String> {
    let toks = tokenize(text)?;
    // Locate the root <dict> (after optional <plist> open tag).
    let mut pos = 0usize;
    while pos < toks.len() {
        if matches!(&toks[pos], Tok::Open(t) if t == "dict") {
            break;
        }
        pos += 1;
    }
    if pos >= toks.len() {
        return Err("Plist XML contains no <dict> root".to_owned());
    }
    let root = parse_val(&toks, &mut pos)?;
    let PVal::Dict(root_map) = root else { return Err("Plist root is not a dict".to_owned()) };
    let Some(PVal::Dict(frames)) = root_map.get("frames") else {
        return Err("Plist dict has no `frames` dict (not a texture atlas plist)".to_owned());
    };

    let mut regions = Vec::new();
    for (name, fval) in frames {
        let PVal::Dict(fd) = fval else { continue };
        let (x, y, w, h) = if let Some(PVal::Str(fs)) = fd.get("frame") {
            let nums = numbers(fs);
            if nums.len() >= 4 {
                (nums[0].max(0.0) as u32, nums[1].max(0.0) as u32, nums[2].max(0.0) as u32, nums[3].max(0.0) as u32)
            } else {
                continue;
            }
        } else {
            let x = fd.get("x").and_then(PVal::as_num).unwrap_or(0.0).max(0.0) as u32;
            let y = fd.get("y").and_then(PVal::as_num).unwrap_or(0.0).max(0.0) as u32;
            let w = fd.get("width").and_then(PVal::as_num).unwrap_or(0.0).max(0.0) as u32;
            let h = fd.get("height").and_then(PVal::as_num).unwrap_or(0.0).max(0.0) as u32;
            (x, y, w, h)
        };
        if w == 0 || h == 0 {
            continue;
        }
        let rotated = fd.get("rotated").map(PVal::as_bool).unwrap_or(false);
        let up_w = if rotated { h } else { w };
        let up_h = if rotated { w } else { h };
        let (sw, sh) = if let Some(PVal::Str(ss)) = fd.get("sourceSize") {
            let n = numbers(ss);
            if n.len() >= 2 && n[0] > 0.0 && n[1] > 0.0 { (n[0] as u32, n[1] as u32) } else { (up_w, up_h) }
        } else {
            (up_w, up_h)
        };
        let (ox, oy) = if let Some(PVal::Str(os)) = fd.get("offset") {
            let n = numbers(os);
            if n.len() >= 2 { (n[0] as f32, n[1] as f32) } else { (0.0, 0.0) }
        } else {
            (0.0, 0.0)
        };
        let offset_x = if rotated {
            ((sw as f32 - up_w as f32) * 0.5 + oy).round().max(0.0) as i32
        } else {
            ((sw as f32 - up_w as f32) * 0.5 + ox).round().max(0.0) as i32
        };
        let offset_y = if rotated {
            ((sh as f32 - up_h as f32) * 0.5 + ox).round().max(0.0) as i32
        } else {
            ((sh as f32 - up_h as f32) * 0.5 + oy).round().max(0.0) as i32
        };
        regions.push(AtlasRegionSpec {
            name: name.clone(),
            x,
            y,
            packed_w: w,
            packed_h: h,
            rotated,
            frame_w: sw.max(up_w),
            frame_h: sh.max(up_h),
            offset_x: offset_x.min(sw.saturating_sub(up_w) as i32).max(0),
            offset_y: offset_y.min(sh.saturating_sub(up_h) as i32).max(0),
        });
    }
    if regions.is_empty() {
        return Err("Plist `frames` dict contains no valid sprite frames".to_owned());
    }

    let mut image_path = root_map.get("textureFileName").and_then(|v| match v {
        PVal::Str(s) => Some(s.clone()),
        _ => None,
    });
    if image_path.is_none() {
        if let Some(PVal::Dict(meta)) = root_map.get("metadata") {
            image_path = meta.get("textureFileName").or_else(|| meta.get("realTextureFileName")).and_then(|v| match v {
                PVal::Str(s) => Some(s.clone()),
                _ => None,
            });
        }
    }
    Ok(JsonAtlasData { image_path: image_path.unwrap_or_default(), regions })
}

pub(super) fn import_plist_atlas(
    bytes: &[u8],
    main_name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let text = std::str::from_utf8(bytes).map_err(|e| Open2dError::invalid_input(format!("Plist XML is not UTF-8: {e}")))?;
    let mut atlas = parse_plist_atlas(text).map_err(Open2dError::invalid_input)?;
    if atlas.image_path.trim().is_empty() {
        // Fallback to sibling page with same stem and .png extension.
        let stem = main_name.rsplit_once('.').map(|(s, _)| s).unwrap_or(main_name);
        let base = stem.rsplit(['/', '\\']).next().unwrap_or(stem);
        atlas.image_path = format!("{base}.png");
    } else if atlas.image_path.contains('/') || atlas.image_path.contains('\\') {
        // Keep relative path as declared; loader also resolves by bare filename.
    }
    import_texture_atlas_data(&atlas, main_name, main_dir, "plist-atlas", loader, request)
}
