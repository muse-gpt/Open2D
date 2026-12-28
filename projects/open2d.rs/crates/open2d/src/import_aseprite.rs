//! Native Aseprite `.ase` / `.aseprite` importer (layout per official ase-file-specs).
//!
//! Layers become independent editable Open2D layers (group visibility/opacity folded into
//! children, NOTE.5 z-index order), FrameTags become animations/labels, and frames map to
//! native `Layer.frames` exposure switching. No external converter is used.

use std::collections::BTreeMap;

use data_compression::{CodecLimits, Zlib};

use crate::FrameLabel;
use super::{
    add_loss, highest_level, levels_for, new_project, verify_roundtrip, AnimationInfo, BitmapAsset,
    Element, ImportAssetRequest, ImportAssetResult, ImportReport, Layer, ProbeReport,
    TimelineEvent, Transform, Open2dError,
};

const ASE_MAGIC: u16 = 0xA5E0;

fn ok<T>(r: Result<T, String>) -> Result<T, Open2dError> {
    r.map_err(Open2dError::invalid_input)
}

const FRAME_MAGIC: u16 = 0xF1FA;

/// Content-based recognition by header magic (`0xA5E0` at byte 4).
pub(super) fn is_aseprite_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 128 && u16::from_le_bytes([bytes[4], bytes[5]]) == ASE_MAGIC
}

struct Rd<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Rd<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos.checked_add(n).filter(|end| *end <= self.data.len()).is_none() {
            return Err(format!("Aseprite structure truncated at byte {} (need {n} more bytes)", self.pos));
        }
        let out = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    fn skip(&mut self, n: usize) -> Result<(), String> {
        self.take(n).map(|_| ())
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn i16(&mut self) -> Result<i16, String> {
        let b = self.take(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn string(&mut self) -> Result<String, String> {
        let len = self.u16()? as usize;
        let raw = self.take(len)?;
        String::from_utf8(raw.to_vec()).map_err(|e| format!("Aseprite string is not valid UTF-8: {e}"))
    }
}

#[derive(Clone, Debug)]
struct AseLayer {
    flags: u16,
    kind: u16,
    child_level: u16,
    blend_mode: u16,
    opacity: u8,
    name: String,
    tileset_id: u32,
    parent_group: Option<usize>,
}

impl AseLayer {
    fn is_group(&self) -> bool {
        self.kind == 1
    }
}

#[derive(Clone, Debug)]
struct Tileset {
    tile_w: u32,
    tile_h: u32,
    num_tiles: u32,
    empty_id_zero: bool,
    rgba: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
enum CelContent {
    Pixels { w: u32, h: u32, raw: Vec<u8> },
    Linked { frame: u16 },
    Tilemap { w_tiles: u32, h_tiles: u32, masks: [u32; 4], words: Vec<u8> },
}

#[derive(Clone, Debug)]
struct RawCel {
    x: i32,
    y: i32,
    opacity: u8,
    z_index: i32,
    precise: Option<(f32, f32)>,
    content: CelContent,
}

#[derive(Debug)]
struct AseTag {
    from: u16,
    to: u16,
    direction: u8,
    name: String,
}

fn inflate_exact(payload: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let limit = expected.saturating_add(4096).max(65536) as u64;
    let facts = Zlib::decode(payload, CodecLimits::new().with_max_output_bytes(limit))
        .map_err(|e| format!("zlib inflate failed: {e}"))?;
    let out = facts.value;
    if out.len() != expected {
        return Err(format!("zlib inflated {} bytes but expected {expected}", out.len()));
    }
    Ok(out)
}

/// Returns true if any `0x2019` palette chunk exists anywhere in the file.
fn file_has_new_palette(data: &[u8], frame_count: u16) -> bool {
    let mut pos = 128usize;
    for _ in 0..frame_count {
        if pos + 16 > data.len() {
            return false;
        }
        let fsize = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let magic = u16::from_le_bytes([data[pos + 4], data[pos + 5]]);
        if magic != FRAME_MAGIC || fsize < 16 || pos + fsize > data.len() {
            return false;
        }
        let old_count = u16::from_le_bytes([data[pos + 6], data[pos + 7]]) as u32;
        let new_count = u32::from_le_bytes([data[pos + 12], data[pos + 13], data[pos + 14], data[pos + 15]]);
        let count = if new_count == 0 { old_count } else { new_count } as usize;
        let mut cpos = pos + 16;
        for _ in 0..count {
            if cpos + 6 > pos + fsize {
                return false;
            }
            let csize = u32::from_le_bytes([data[cpos], data[cpos + 1], data[cpos + 2], data[cpos + 3]]) as usize;
            let ctype = u16::from_le_bytes([data[cpos + 4], data[cpos + 5]]);
            if ctype == 0x2019 {
                return true;
            }
            if csize < 6 || cpos + csize > pos + fsize {
                return false;
            }
            cpos += csize;
        }
        pos += fsize;
    }
    false
}

fn apply_old_palette(rd: &mut Rd<'_>, six_bit: bool, palette: &mut Vec<[u8; 4]>) -> Result<(), String> {
    let packets = rd.u16()? as usize;
    let mut cursor = 0usize;
    for _ in 0..packets {
        let skip = rd.u8()? as usize;
        let raw_count = rd.u8()?;
        let count = if raw_count == 0 { 256usize } else { raw_count as usize };
        cursor += skip;
        for i in 0..count {
            let r = rd.u8()?;
            let g = rd.u8()?;
            let b = rd.u8()?;
            let rgb = if six_bit {
                [((r as u16 * 255) / 63) as u8, ((g as u16 * 255) / 63) as u8, ((b as u16 * 255) / 63) as u8]
            } else {
                [r, g, b]
            };
            if cursor + i >= palette.len() {
                palette.resize(cursor + i + 1, [0, 0, 0, 255]);
            }
            palette[cursor + i] = [rgb[0], rgb[1], rgb[2], 255];
        }
        cursor += count;
    }
    Ok(())
}

fn decode_pixels_to_rgba(
    raw: &[u8],
    w: u32,
    h: u32,
    depth: u16,
    palette: &[[u8; 4]],
    transparent_index: u8,
    is_background: bool,
) -> Result<Vec<u8>, String> {
    let count = (w as usize).saturating_mul(h as usize);
    let mut out = vec![0u8; count * 4];
    match depth {
        32 => {
            if raw.len() != count * 4 {
                return Err(format!("RGBA cel expected {} bytes, got {}", count * 4, raw.len()));
            }
            out.copy_from_slice(raw);
        }
        16 => {
            if raw.len() != count * 2 {
                return Err(format!("Grayscale cel expected {} bytes, got {}", count * 2, raw.len()));
            }
            for (i, pair) in raw.chunks_exact(2).enumerate() {
                let g = pair[0];
                out[i * 4] = g;
                out[i * 4 + 1] = g;
                out[i * 4 + 2] = g;
                out[i * 4 + 3] = pair[1];
            }
        }
        8 => {
            if raw.len() != count {
                return Err(format!("Indexed cel expected {count} bytes, got {}", raw.len()));
            }
            for (i, &idx) in raw.iter().enumerate() {
                let idx_usize = idx as usize;
                let mut color = palette.get(idx_usize).copied().unwrap_or([0, 0, 0, 255]);
                if !is_background && idx == transparent_index {
                    color[3] = 0;
                }
                out[i * 4..i * 4 + 4].copy_from_slice(&color);
            }
        }
        other => return Err(format!("Unsupported Aseprite color depth {other} bpp")),
    }
    Ok(out)
}

struct ResolvedCel {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    content_key: (usize, usize),
}

#[allow(clippy::too_many_arguments)]
fn resolve_cel(
    frame: usize,
    layer_index: usize,
    cels: &[BTreeMap<usize, RawCel>],
    layers: &[AseLayer],
    tilesets: &BTreeMap<u32, Tileset>,
    depth: u16,
    palette_per_frame: &[Vec<[u8; 4]>],
    transparent_index: u8,
    visiting: &mut Vec<(usize, usize)>,
) -> Result<Option<ResolvedCel>, String> {
    let Some(cel) = cels.get(frame).and_then(|m| m.get(&layer_index)) else {
        return Ok(None);
    };
    if visiting.contains(&(frame, layer_index)) {
        return Err(format!("Aseprite linked cel cycle at frame {frame} layer {layer_index}"));
    }
    visiting.push((frame, layer_index));
    let result = match &cel.content {
        CelContent::Pixels { w, h, raw } => {
            let layer = &layers[layer_index];
            let pal = palette_per_frame.get(frame).map(Vec::as_slice).unwrap_or(&[]);
            let rgba = decode_pixels_to_rgba(raw, *w, *h, depth, pal, transparent_index, layer.flags & 8 != 0)?;
            Ok(Some(ResolvedCel { w: *w, h: *h, rgba, content_key: (frame, layer_index) }))
        }
        CelContent::Linked { frame: target } => {
            let src = resolve_cel(*target as usize, layer_index, cels, layers, tilesets, depth, palette_per_frame, transparent_index, visiting)?;
            Ok(src.map(|s| ResolvedCel { w: s.w, h: s.h, rgba: s.rgba, content_key: s.content_key }))
        }
        CelContent::Tilemap { w_tiles, h_tiles, masks, words } => {
            let layer = &layers[layer_index];
            let Some(ts) = tilesets.get(&layer.tileset_id) else {
                visiting.pop();
                return Err(format!("Tilemap layer `{}` references unknown tileset id {}", layer.name, layer.tileset_id));
            };
            let Some(ts_rgba) = &ts.rgba else {
                visiting.pop();
                return Err(format!("Tilemap layer `{}` references an external-only tileset {} that is not embedded", layer.name, layer.tileset_id));
            };
            if *w_tiles > 0 && *h_tiles > 0 {
                let full_w = w_tiles * ts.tile_w;
                let full_h = h_tiles * ts.tile_h;
                if full_w > 65535 || full_h > 65535 {
                    visiting.pop();
                    return Err("Tilemap cel pixel bounds too large".to_owned());
                }
                let mut canvas = vec![0u8; (full_w * full_h * 4) as usize];
                let [id_mask, x_mask, y_mask, diag_mask] = *masks;
                let _diag_allowed = diag_mask != 0;
                for ty in 0..*h_tiles {
                    for tx in 0..*w_tiles {
                        let cell_idx = (ty * w_tiles + tx) as usize;
                        let off = cell_idx * 4;
                        if off + 4 > words.len() {
                            break;
                        }
                        let word = u32::from_le_bytes([words[off], words[off + 1], words[off + 2], words[off + 3]]);
                        let tile_id = word & id_mask;
                        let is_empty = if ts.empty_id_zero { tile_id == 0 } else { tile_id == u32::MAX || tile_id == 0 && id_mask == 0 };
                        if is_empty || tile_id >= ts.num_tiles {
                            continue;
                        }
                        let tw = ts.tile_w;
                        let th = ts.tile_h;
                        if tw == 0 || th == 0 {
                            continue;
                        }
                        for py in 0..th {
                            for px in 0..tw {
                                let u_pre = if word & x_mask != 0 { tw - 1 - px } else { px };
                                let v_pre = if word & y_mask != 0 { th - 1 - py } else { py };
                                let is_diag = word & diag_mask != 0;
                                let (sx, sy) = if is_diag { (v_pre, u_pre) } else { (u_pre, v_pre) };
                                let src_x = sx;
                                let src_y = tile_id * th + sy;
                                let sidx = ((src_y * tw + src_x) * 4) as usize;
                                let dx = tx * tw + px;
                                let dy = ty * th + py;
                                let didx = ((dy * full_w + dx) * 4) as usize;
                                if sidx + 4 <= ts_rgba.len() {
                                    canvas[didx..didx + 4].copy_from_slice(&ts_rgba[sidx..sidx + 4]);
                                }
                            }
                        }
                    }
                }
                Ok(Some(ResolvedCel { w: full_w, h: full_h, rgba: canvas, content_key: (frame, layer_index) }))
            } else {
                Ok(None)
            }
        }
    };
    visiting.pop();
    result
}

/// Expands a FrameTag `[from, to]` according to loop direction (excluding duplicate endpoints in ping-pong).
pub(super) fn expand_tag_indices(from: u16, to: u16, direction: u8, frame_count: usize) -> Vec<usize> {
    let hi = (to as usize).min(frame_count.saturating_sub(1));
    let lo = (from as usize).min(hi);
    let forward: Vec<usize> = (lo..=hi).collect();
    match direction {
        0 => forward,
        1 => forward.into_iter().rev().collect(),
        2 => {
            let mut out = forward.clone();
            if hi.saturating_sub(lo) >= 2 {
                for i in (lo + 1..hi).rev() {
                    out.push(i);
                }
            } else if hi.saturating_sub(lo) == 1 {
                // 2-frame ping-pong [a, b] plays as [a, b] once per cycle without extra endpoints.
            }
            out
        }
        3 => {
            let mut out: Vec<usize> = forward.into_iter().rev().collect();
            if hi.saturating_sub(lo) >= 2 {
                for i in lo + 1..hi {
                    out.push(i);
                }
            }
            out
        }
        _ => forward,
    }
}

/// Schedules a sequence of source frame durations (ms) onto an integer-fps frame timeline.
/// Returns `(fps, source_indices_per_output_frame)`.
pub(crate) fn schedule_frames(durations_ms: &[u32], request_fps: Option<u32>, max_fps: u32) -> (u32, Vec<usize>) {
    if durations_ms.is_empty() {
        return (request_fps.unwrap_or(24).clamp(1, max_fps), vec![0]);
    }
    let gcd = durations_ms.iter().fold(0u32, |a, &b| gcd_u32(a, b));
    if request_fps.is_none() && gcd >= 1 {
        if gcd == 1000 {
            let out: Vec<usize> = durations_ms.iter().enumerate().map(|(i, _)| i).collect();
            return (1, out);
        }
        if gcd < 1000 && 1000 % gcd == 0 {
            let fps = 1000 / gcd;
            if fps >= 1 && fps <= max_fps {
                let mut out = Vec::new();
                for (i, &d) in durations_ms.iter().enumerate() {
                    let reps = (d / gcd).max(1) as usize;
                    out.extend(std::iter::repeat_n(i, reps));
                }
                return (fps, out);
            }
        }
    }
    let fps = request_fps.unwrap_or(24).clamp(1, max_fps);
    let total_ms: f64 = durations_ms.iter().map(|&d| d.max(1) as f64).sum();
    let out_count = ((total_ms * fps as f64 / 1000.0).round() as usize).max(1);
    let mut out = Vec::with_capacity(out_count);
    for f in 0..out_count {
        let t = (f as f64 + 0.5) * total_ms / out_count as f64;
        let mut acc = 0.0;
        let mut chosen = durations_ms.len() - 1;
        for (i, &d) in durations_ms.iter().enumerate() {
            acc += d.max(1) as f64;
            if t < acc {
                chosen = i;
                break;
            }
        }
        out.push(chosen);
    }
    (fps, out)
}

fn gcd_u32(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

pub(super) fn import_aseprite(
    bytes: &[u8],
    name: &str,
    probe: &ProbeReport,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    if !is_aseprite_bytes(bytes) {
        return Err(Open2dError::invalid_input("Not an Aseprite file (expected 0xA5E0 header magic)"));
    }
    let declared_size = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end = declared_size.min(bytes.len()).max(128).min(bytes.len());
    let data = &bytes[..end];
    let mut hr = Rd::new(data);
    ok(hr.skip(4))?;
    let magic = ok(hr.u16())?;
    if magic != ASE_MAGIC {
        return Err(Open2dError::invalid_input("Aseprite magic mismatch"));
    }
    let frame_count = ok(hr.u16())? as usize;
    let sprite_w = ok(hr.u16())? as u32;
    let sprite_h = ok(hr.u16())? as u32;
    let depth = ok(hr.u16())?;
    let header_flags = ok(hr.u32())?;
    let speed_ms = ok(hr.u16())? as u32;
    ok(hr.skip(8))?; // two zero DWORDs
    let transparent_index = ok(hr.u8())?;
    ok(hr.skip(3))?;
    let num_colors = ok(hr.u16())? as usize;
    ok(hr.skip(8))?; // pixel ratio + grid pos
    ok(hr.skip(4))?; // grid w/h
    ok(hr.skip(84))?; // future header bytes -> offset 128
    if !matches!(depth, 32 | 16 | 8) {
        return Err(Open2dError::invalid_input(format!("Unsupported Aseprite color depth {depth} (expected 32, 16 or 8)")));
    }
    if frame_count == 0 || sprite_w == 0 || sprite_h == 0 {
        return Err(Open2dError::invalid_input("Aseprite file declares zero frames or zero canvas size"));
    }

    let has_new_palette = file_has_new_palette(data, frame_count as u16);
    let initial_pal_len = if num_colors == 0 { 256 } else { num_colors.max(256) };
    let mut palette: Vec<[u8; 4]> = vec![[0, 0, 0, 255]; initial_pal_len];
    let mut palette_per_frame: Vec<Vec<[u8; 4]>> = Vec::with_capacity(frame_count);
    let mut layers: Vec<AseLayer> = Vec::new();
    let mut tilesets: BTreeMap<u32, Tileset> = BTreeMap::new();
    let mut tags: Vec<AseTag> = Vec::new();
    let mut cels: Vec<BTreeMap<usize, RawCel>> = vec![BTreeMap::new(); frame_count];
    let mut durations_ms = vec![speed_ms.max(10); frame_count];
    let mut cursor_frame = 128usize;
    let mut saw_any_new_palette = false;

    for f in 0..frame_count {
        if cursor_frame + 16 > data.len() {
            return Err(Open2dError::invalid_input(format!("Aseprite frame {f} header is truncated")));
        }
        let mut fr = Rd::new(&data[cursor_frame..]);
        let frame_bytes = ok(fr.u32())? as usize;
        let fmagic = ok(fr.u16())?;
        if fmagic != FRAME_MAGIC || frame_bytes < 16 || cursor_frame + frame_bytes > data.len() {
            return Err(Open2dError::invalid_input(format!("Aseprite frame {f} header magic/size invalid")));
        }
        let old_chunks = ok(fr.u16())? as u32;
        let dur = ok(fr.u16())? as u32;
        ok(fr.skip(2))?;
        let new_chunks = ok(fr.u32())?;
        durations_ms[f] = if dur > 0 { dur } else if speed_ms > 0 { speed_ms } else { 100 };
        let chunk_count = if new_chunks == 0 { old_chunks } else { new_chunks } as usize;

        let fslice = &data[cursor_frame..cursor_frame + frame_bytes];
        let mut cr = Rd::new(&fslice[16..]);
        let mut frame_has_new_pal = false;
        let mut last_cel_key: Option<usize> = None;

        for _ in 0..chunk_count {
            let csize = ok(cr.u32())? as usize;
            let ctype = ok(cr.u16())?;
            if csize < 6 {
                return Err(Open2dError::invalid_input(format!("Aseprite chunk size {csize} smaller than 6 at frame {f}")));
            }
            let payload_len = csize - 6;
            let payload = ok(cr.take(payload_len))?;
            let mut pr = Rd::new(payload);
            match ctype {
                0x2004 => {
                    let flags = pr.u16().map_err(Open2dError::invalid_input)?;
                    let kind = pr.u16().map_err(Open2dError::invalid_input)?;
                    let child_level = pr.u16().map_err(Open2dError::invalid_input)?;
                    pr.skip(4).map_err(Open2dError::invalid_input)?;
                    let blend_mode = pr.u16().map_err(Open2dError::invalid_input)?;
                    let opacity = pr.u8().map_err(Open2dError::invalid_input)?;
                    pr.skip(3).map_err(Open2dError::invalid_input)?;
                    let lname = pr.string().map_err(Open2dError::invalid_input)?;
                    let tileset_id = if kind == 2 { pr.u32().unwrap_or(0) } else { 0 };
                    layers.push(AseLayer { flags, kind, child_level, blend_mode, opacity, name: lname, tileset_id, parent_group: None });
                }
                0x2005 => {
                    let layer_index = pr.u16().map_err(Open2dError::invalid_input)? as usize;
                    let x = pr.i16().map_err(Open2dError::invalid_input)? as i32;
                    let y = pr.i16().map_err(Open2dError::invalid_input)? as i32;
                    let opacity = pr.u8().map_err(Open2dError::invalid_input)?;
                    let cel_type = pr.u16().map_err(Open2dError::invalid_input)?;
                    let z_index = pr.i16().map_err(Open2dError::invalid_input)? as i32;
                    pr.skip(5).map_err(Open2dError::invalid_input)?;
                    let content = match cel_type {
                        0 => {
                            let w = pr.u16().map_err(Open2dError::invalid_input)? as u32;
                            let h = pr.u16().map_err(Open2dError::invalid_input)? as u32;
                            let raw = pr.take((w * h * (depth as u32 / 8)) as usize).map_err(Open2dError::invalid_input)?.to_vec();
                            CelContent::Pixels { w, h, raw }
                        }
                        1 => CelContent::Linked { frame: pr.u16().map_err(Open2dError::invalid_input)? },
                        2 => {
                            let w = pr.u16().map_err(Open2dError::invalid_input)? as u32;
                            let h = pr.u16().map_err(Open2dError::invalid_input)? as u32;
                            let expected = (w as usize) * (h as usize) * (depth as usize / 8);
                            let inflated = inflate_exact(pr.data.get(pr.pos..).unwrap_or(&[]), expected).map_err(Open2dError::invalid_input)?;
                            CelContent::Pixels { w, h, raw: inflated }
                        }
                        3 => {
                            let w_tiles = pr.u16().map_err(Open2dError::invalid_input)? as u32;
                            let h_tiles = pr.u16().map_err(Open2dError::invalid_input)? as u32;
                            let bits = pr.u16().map_err(Open2dError::invalid_input)?;
                            let id_mask = pr.u32().map_err(Open2dError::invalid_input)?;
                            let x_mask = pr.u32().map_err(Open2dError::invalid_input)?;
                            let y_mask = pr.u32().map_err(Open2dError::invalid_input)?;
                            let diag_mask = pr.u32().map_err(Open2dError::invalid_input)?;
                            pr.skip(10).map_err(Open2dError::invalid_input)?;
                            if bits != 32 {
                                return Err(Open2dError::invalid_input(format!("Unsupported tilemap bits_per_tile {bits} (expected 32)")));
                            }
                            let expected = (w_tiles as usize) * (h_tiles as usize) * 4;
                            let words = inflate_exact(pr.data.get(pr.pos..).unwrap_or(&[]), expected).map_err(Open2dError::invalid_input)?;
                            CelContent::Tilemap { w_tiles, h_tiles, masks: [id_mask, x_mask, y_mask, diag_mask], words }
                        }
                        other => {
                            if request.strict {
                                return Err(Open2dError::invalid_input(format!("Aseprite cel type {other} unsupported (strict)")));
                            }
                            last_cel_key = None;
                            continue;
                        }
                    };
                    if let Some(map) = cels.get_mut(f) {
                        map.insert(layer_index, RawCel { x, y, opacity, z_index, precise: None, content });
                        last_cel_key = Some(layer_index);
                    }
                }
                0x2006 => {
                    let flags = pr.u32().unwrap_or(0);
                    if flags & 1 != 0 {
                        let x = i32::from_le_bytes(pr.take(4).unwrap_or(&[0; 4]).try_into().unwrap_or([0; 4])) as f32 / 65536.0;
                        let y = i32::from_le_bytes(pr.take(4).unwrap_or(&[0; 4]).try_into().unwrap_or([0; 4])) as f32 / 65536.0;
                        let w = i32::from_le_bytes(pr.take(4).unwrap_or(&[0; 4]).try_into().unwrap_or([0; 4])) as f32 / 65536.0;
                        let h = i32::from_le_bytes(pr.take(4).unwrap_or(&[0; 4]).try_into().unwrap_or([0; 4])) as f32 / 65536.0;
                        if let Some(key) = last_cel_key {
                            if let Some(cel) = cels.get_mut(f).and_then(|m| m.get_mut(&key)) {
                                cel.precise = Some((w.max(1.0), h.max(1.0)));
                            }
                        }
                        let _ = (x, y);
                    }
                }
                0x2018 => {
                    let count = pr.u16().unwrap_or(0) as usize;
                    pr.skip(8).ok();
                    for _ in 0..count {
                        let from = pr.u16().unwrap_or(0);
                        let to = pr.u16().unwrap_or(0);
                        let direction = pr.u8().unwrap_or(0);
                        pr.skip(8).ok(); // repeat u16 + 6 reserved bytes
                        pr.skip(4).ok(); // rgb 3 bytes + extra byte
                        let tname = pr.string().unwrap_or_else(|_| format!("tag-{}", tags.len()));
                        tags.push(AseTag { from, to, direction, name: tname });
                    }
                }
                0x2019 => {
                    saw_any_new_palette = true;
                    frame_has_new_pal = true;
                    let new_size = pr.u32().unwrap_or(0) as usize;
                    let first = pr.u32().unwrap_or(0) as usize;
                    let last = pr.u32().unwrap_or(0) as usize;
                    pr.skip(8).ok();
                    if palette.len() < new_size {
                        palette.resize(new_size.max(initial_pal_len), [0, 0, 0, 255]);
                    }
                    if last >= first && new_size > 0 {
                        let count = last - first + 1;
                        for i in 0..count {
                            let flags = pr.u16().unwrap_or(0);
                            let r = pr.u8().unwrap_or(0);
                            let g = pr.u8().unwrap_or(0);
                            let b = pr.u8().unwrap_or(0);
                            let a = pr.u8().unwrap_or(255);
                            if flags & 1 != 0 {
                                let _ = pr.string();
                            }
                            let idx = first + i;
                            if idx >= palette.len() {
                                palette.resize(idx + 1, [0, 0, 0, 255]);
                            }
                            palette[idx] = [r, g, b, a];
                        }
                    }
                }
                0x0004 | 0x0011 => {
                    if !has_new_palette && !saw_any_new_palette && !frame_has_new_pal {
                        apply_old_palette(&mut pr, ctype == 0x0011, &mut palette).map_err(Open2dError::invalid_input)?;
                    }
                }
                0x2023 => {
                    let id = pr.u32().unwrap_or(0);
                    let flags = pr.u32().unwrap_or(0);
                    let num_tiles = pr.u32().unwrap_or(0);
                    let tile_w = pr.u16().unwrap_or(1) as u32;
                    let tile_h = pr.u16().unwrap_or(1) as u32;
                    pr.skip(2).ok(); // base index (UI only)
                    pr.skip(14).ok();
                    let _ts_name = pr.string().unwrap_or_default();
                    if flags & 1 != 0 {
                        pr.skip(8).ok();
                    }
                    let rgba = if flags & 2 != 0 {
                        let dlen = pr.u32().unwrap_or(0) as usize;
                        let comp = pr.take(dlen.min(pr.remaining())).unwrap_or(&[]);
                        let expected = (tile_w as usize) * (tile_h as usize) * (num_tiles as usize) * (depth as usize / 8);
                        match inflate_exact(comp, expected).and_then(|raw| decode_pixels_to_rgba(&raw, tile_w, tile_h * num_tiles, depth, &palette, transparent_index, true)) {
                            Ok(rgba) => Some(rgba),
                            Err(_) => None,
                        }
                    } else {
                        None
                    };
                    tilesets.insert(id, Tileset { tile_w, tile_h, num_tiles, empty_id_zero: flags & 4 != 0, rgba });
                }
                _ => {}
            }
        }

        palette_per_frame.push(palette.clone());
        cursor_frame += frame_bytes;
    }

    // Build layer tree parent links and verify child levels.
    let mut group_stack: Vec<(u16, usize)> = Vec::new();
    for i in 0..layers.len() {
        let level = layers[i].child_level;
        while let Some(&(lvl, _)) = group_stack.last() {
            if lvl >= level {
                group_stack.pop();
            } else {
                break;
            }
        }
        layers[i].parent_group = group_stack.last().map(|&(_, idx)| idx);
        if layers[i].is_group() {
            group_stack.push((level, i));
        }
    }

    let effective_opacity = |mut idx: usize| -> f32 {
        let mut factor = 1.0f32;
        loop {
            let l = &layers[idx];
            let own = if l.is_group() {
                if header_flags & 2 != 0 { l.opacity } else { 255 }
            } else if header_flags & 1 != 0 {
                l.opacity
            } else {
                255
            };
            factor *= f32::from(own) / 255.0;
            match l.parent_group {
                Some(p) => idx = p,
                None => break,
            }
        }
        factor.clamp(0.0, 1.0)
    };
    let effective_visible = |mut idx: usize| -> bool {
        loop {
            if layers[idx].flags & 1 == 0 {
                return false;
            }
            match layers[idx].parent_group {
                Some(p) => idx = p,
                None => return true,
            }
        }
    };

    // Select tag / full range according to request.animation.
    let losses: Vec<super::ImportLoss> = Vec::new();
    let selected_tag_idx: Option<usize> = if !tags.is_empty() {
        if let Some(want) = &request.animation {
            let found = tags.iter().position(|t| &t.name == want);
            let Some(pos) = found else {
                return Err(Open2dError::invalid_input(format!(
                    "Aseprite tag `{}` not found (available tags: {})",
                    want,
                    tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")
                )));
            };
            Some(pos)
        } else {
            Some(0)
        }
    } else {
        if request.animation.is_some() {
            return Err(Open2dError::invalid_input(format!(
                "Animation `{}` requested but Aseprite document has no FrameTags", request.animation.as_deref().unwrap_or("")
            )));
        }
        None
    };

    let selected_range: (usize, usize, u8) = match selected_tag_idx {
        Some(ti) => {
            let t = &tags[ti];
            let from = (t.from as usize).min(frame_count - 1);
            let to = (t.to as usize).min(frame_count - 1).max(from);
            (from, to, t.direction)
        }
        None => (0, frame_count - 1, 0),
    };
    let raw_seq = expand_tag_indices(selected_range.0 as u16, selected_range.1 as u16, selected_range.2, frame_count);
    let seq_ms: Vec<u32> = raw_seq.iter().map(|&i| durations_ms[i]).collect();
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
        let dur_ms: f64 = durations_ms.iter().map(|&d| d as f64).sum();
        vec![AnimationInfo { name: "default".to_owned(), duration_seconds: dur_ms / 1000.0, imported: selected_tag_idx.is_none() }]
    } else {
        tags.iter().enumerate().map(|(i, t)| {
            let seq = expand_tag_indices(t.from, t.to, t.direction, frame_count);
            let dur_ms: f64 = seq.iter().map(|&fi| durations_ms[fi] as f64).sum();
            AnimationInfo { name: t.name.clone(), duration_seconds: dur_ms / 1000.0, imported: selected_tag_idx == Some(i) }
        }).collect()
    };

    // Order layers back-to-front per NOTE.5 using first selected source frame z_index.
    let first_src = source_sequence.first().copied().unwrap_or(0);
    let mut ordered_layer_indices: Vec<usize> = (0..layers.len()).filter(|&li| !layers[li].is_group()).collect();
    let sort_key = |li: usize, src_frame: usize| -> (i64, i64) {
        let z = cels.get(src_frame).and_then(|m| m.get(&li)).map(|c| c.z_index as i64).unwrap_or(0);
        (li as i64 + z, z)
    };
    ordered_layer_indices.sort_by_key(|&li| sort_key(li, first_src));
    let mut z_index_dynamic = false;
    for f in &source_sequence {
        for &li in &ordered_layer_indices {
            let z = cels.get(*f).and_then(|m| m.get(&li)).map(|c| c.z_index).unwrap_or(0);
            if z != 0 {
                z_index_dynamic = true;
            }
        }
    }
    let _ = z_index_dynamic;

    let mut project = new_project(name, request.width.unwrap_or(sprite_w).max(1), request.height.unwrap_or(sprite_h).max(1), fps, duration_frames, true)
        .map_err(|e| e)?;
    project.name = name.to_owned();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);

    // Precompute frame label positions for tags (labels placed at source frame position inside selected range when possible).
    for t in &tags {
        if t.from as usize >= selected_range.0 && t.to as usize <= selected_range.1 {
            let rel = (t.from as usize).saturating_sub(selected_range.0);
            if rel < source_sequence.len() {
                project.components[root_index].labels.push(FrameLabel { name: t.name.clone(), frame: rel as u32 });
            }
        }
    }

    let mut report = ImportReport {
        format: "aseprite".to_owned(),
        format_version: probe.format_version.clone(),
        achieved_level: "F0".to_owned(),
        levels: levels_for(&["F0"]),
        losses: Vec::new(),
        source_map: BTreeMap::new(),
        dependencies: vec![super::DependencyStatus {
            kind: "source-document".to_owned(),
            path: name.to_owned(),
            status: "embedded".to_owned(),
            detail: "All layer cels, palettes and tilesets decoded from embedded chunks".to_owned(),
        }],
        animations,
        layers_created: 0,
        parameters_created: 0,
        assets_created: 0,
        verified_roundtrip: false,
        notes: Vec::new(),
    };
    report.losses = losses;

    let mut asset_cache: BTreeMap<(usize, usize, u8, u32, u32), String> = BTreeMap::new();
    let mut unrestored_layers = 0usize;
    let mut missing_palette_used = false;
    let mut blended_layers = 0usize;
    let mut cel_opacity_baked = 0usize;
    let mut precise_scaled = 0usize;
    let mut order_counter: i32 = 0;

    // Palette presence check for indexed mode: if indexed and every palette entry is [0,0,0,255] except transparent, note it.
    if depth == 8 && palette.iter().all(|c| c[0] == 0 && c[1] == 0 && c[2] == 0) {
        missing_palette_used = true;
    }

    for &li in &ordered_layer_indices {
        let layer_meta = layers[li].clone();
        if layer_meta.blend_mode != 0 {
            blended_layers += 1;
        }
        let mut frame_entries: Vec<Option<String>> = Vec::with_capacity(duration_frames as usize);
        let mut layer_failed = false;

        for &src_f in &source_sequence {
            let resolved = resolve_cel(src_f, li, &cels, &layers, &tilesets, depth, &palette_per_frame, transparent_index, &mut Vec::new());
            match resolved {
                Ok(Some(res)) => {
                    let Some(cel_meta) = cels.get(src_f).and_then(|m| m.get(&li)).cloned() else {
                        frame_entries.push(None);
                        continue;
                    };
                    let mut rgba = res.rgba.clone();
                    if cel_meta.opacity < 255 {
                        cel_opacity_baked += 1;
                        for px in rgba.chunks_exact_mut(4) {
                            px[3] = ((u32::from(px[3]) * u32::from(cel_meta.opacity) + 127) / 255) as u8;
                        }
                    }
                    let (dw, dh) = cel_meta.precise.map(|(w, h)| (w.max(1.0), h.max(1.0))).unwrap_or((res.w as f32, res.h as f32));
                    if cel_meta.precise.is_some() {
                        precise_scaled += 1;
                    }
                    let key = (res.content_key.0, res.content_key.1, cel_meta.opacity, res.w, res.h);
                    let asset_id = if let Some(existing) = asset_cache.get(&key) {
                        existing.clone()
                    } else {
                        let aid = format!("ase-asset-{}", project.assets.len());
                        project.assets.push(BitmapAsset { id: aid.clone(), width: res.w, height: res.h, rgba });
                        asset_cache.insert(key, aid.clone());
                        aid
                    };
                    let elem_id = format!("ase-elem-{li}-{}", frame_entries.len());
                    project.components[root_index].elements.push(Element::Bitmap {
                        id: elem_id.clone(),
                        asset: asset_id,
                        x: cel_meta.x as f32,
                        y: cel_meta.y as f32,
                        width: dw,
                        height: dh,
                    });
                    frame_entries.push(Some(elem_id));
                }
                Ok(None) => frame_entries.push(None),
                Err(_) => {
                    layer_failed = true;
                    frame_entries.push(None);
                }
            }
        }

        let has_any_cel = cels.iter().any(|m| m.contains_key(&li));
        if !has_any_cel {
            // Remove any elements pushed for empty layer (none should exist since has_any_cel false).
            continue;
        }
        if !has_any_cel || frame_entries.iter().all(Option::is_none) {
            // Layer has no visible pixels in selected range; keep it only if it has cels in other frames (still editable).
            if !has_any_cel {
                continue;
            }
        }

        let visible = effective_visible(li);
        if layer_failed && visible {
            unrestored_layers += 1;
            add_loss(
                &mut report.losses,
                "aseprite-cel-unrestored",
                "Aseprite cel decode",
                &layer_meta.name,
                format!("Layer `{}` had cels that could not be decoded (tileset missing or link error); omitted failing frames", layer_meta.name),
            );
        }

        let layer_id = format!("ase-layer-{order_counter}");
        report.source_map.insert(format!("aseprite:layer:{li}"), layer_id.clone());
        report.source_map.insert(format!("aseprite:layer-name:{}", layer_meta.name), layer_id.clone());

        project.components[root_index].layers.push(Layer { opacity_keys: Vec::new(), blend: "normal".to_owned(), order_keys: Vec::new(), tint: [1.0, 1.0, 1.0], tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
            id: layer_id,
            name: if layer_meta.name.is_empty() { format!("Layer {li}") } else { layer_meta.name.clone() },
            order: order_counter,
            frames: frame_entries,
            transform: Transform::default(),
            opacity: effective_opacity(li),
            tween: None,
            mask: None,
            mask_space: "layer".to_owned(),
            mask_keys: Vec::new(),
            binding: None,
            visible,
            deformers: Vec::new(),
            secondary: true,
            skin: None,
        });
        order_counter += 1;
    }
    let group_count = layers.iter().filter(|l| l.is_group()).count();
    if group_count > 0 {
        add_loss(
            &mut report.losses,
            "aseprite-groups-flattened",
            "Aseprite group hierarchy",
            "groups",
            format!("{group_count} group folders flattened to flat layers; group visibility and opacity folded into children"),
        );
    }
    if blended_layers > 0 {
        add_loss(
            &mut report.losses,
            "blend-mode-normalized",
            "Aseprite blend mode",
            "layers",
            format!("{blended_layers} layer(s) use non-normal blend mode; approximated by Open2D normal alpha compositing"),
        );
    }
    if cel_opacity_baked > 0 {
        report.notes.push(format!("{cel_opacity_baked} cel(s) with per-cel opacity had that opacity multiplied into RGBA alpha channel"));
    }
    if precise_scaled > 0 {
        report.notes.push(format!("{precise_scaled} cel(s) carry precise bounds (Cel Extra) and are placed/scaled using those dimensions"));
    }
    if z_index_dynamic {
        report.notes.push("Non-zero per-cel z-index detected: static layer order sorted by first selected frame NOTE.5 key (layerIndex + zIndex); later frame z-index deviations are approximated".to_owned());
    }

    // Tilemap strict check: ensure external-only tilesets surfaced cleanly even when `resolve_cel` succeeded partially.
    for l in &layers {
        if l.kind == 2 && l.flags & 1 != 0 {
            match tilesets.get(&l.tileset_id).and_then(|t| t.rgba.as_ref()) {
                Some(_) => {}
                None => {
                    if request.strict {
                        return Err(Open2dError::invalid_input(format!(
                            "Aseprite tilemap layer `{}` tileset {} is not embedded (strict mode)", l.name, l.tileset_id
                        )));
                    }
                    add_loss(&mut report.losses, "aseprite-tileset-external-missing", "Aseprite tileset", &l.name, format!("Tileset {} is external or failed to decode; tilemap pixels not fully restored", l.tileset_id));
                    unrestored_layers += 1;
                }
            }
        }
    }

    // Map tags to frame events at their start frame (all tags become labels where in scope, plus an animation info list).
    for (tag_idx, t) in tags.iter().enumerate() {
        if t.from as usize >= selected_range.0 {
            let start_src_frame = t.from as usize;
            let out_frame = source_sequence.iter().position(|&s| s == start_src_frame).unwrap_or(0) as u32;
            project.components[root_index].events.push(TimelineEvent {
                id: format!("ase-tag-event-{tag_idx}"),
                name: format!("tag:{}", t.name),
                frame: out_frame,
                payload: None,
            });
        }
    }

    let root_layers = project.components[root_index].layers.len();
    report.layers_created = root_layers;
    report.assets_created = project.assets.len();

    if root_layers == 0 {
        if request.strict {
            return Err(Open2dError::invalid_input("Aseprite document contains no pixel-bearing layers to import"));
        }
        add_loss(&mut report.losses, "aseprite-no-pixel-layers", "Aseprite layers", name, "No non-group layer had any cel in the file");
    }
    if missing_palette_used && depth == 8 {
        if request.strict {
            return Err(Open2dError::invalid_input("Aseprite indexed image has no embedded color palette (strict mode)"));
        }
        add_loss(&mut report.losses, "aseprite-missing-palette", "Aseprite palette", "palette", "Indexed sprite has no non-black palette entries; indices mapped against default palette");
    }

    let f1_ok = root_layers > 0 && unrestored_layers == 0;
    if request.strict && !f1_ok {
        return Err(Open2dError::invalid_input(format!(
            "Aseprite F1 static restoration incomplete ({unrestored_layers} unrestored layer(s)); strict mode refuses partial import"
        )));
    }
    let mut achieved: Vec<&str> = vec!["F0"];
    if f1_ok {
        achieved.push("F1");
    }
    if duration_frames > 1 {
        achieved.push("F2");
    }
    achieved.push("F3");
    achieved.push("F4");
    report.achieved_level = highest_level(&achieved).to_owned();
    report.levels = levels_for(&achieved);
    report.notes.push(format!("Aseprite {depth} bpp, source canvas {sprite_w}x{sprite_h}, {frame_count} source frames; Open2D layer order is bottom-to-top (`order` ascending)"));
    report.notes.push(format!("Selected range frames {}..={} (loop dir {}), mapped to {duration_frames} Open2D frames at {fps} fps via native Layer.frames exposure switching; tags are listed in animations and labels", selected_range.0, selected_range.1, selected_range.2));
    report.notes.push("F2 (frame exposure switching) is scoped to timeline playback of the baked frame sequence; F3 covers independent editable layers".to_owned());
    if missing_palette_used {
        report.notes.push("Warning: indexed document palette appeared empty/default".to_owned());
    }

    verify_roundtrip(&project)?;
    report.verified_roundtrip = true;
    Ok(ImportAssetResult { project, report })
}
