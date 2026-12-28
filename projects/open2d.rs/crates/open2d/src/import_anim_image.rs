//! Native animated GIF (GIF87a/89a) and APNG decoders producing single-layer `Layer.frames`
//! exposure switching on a composited canvas. No external image/video tools are invoked.

use std::collections::{BTreeMap, HashMap};

use data_checksum::crc32;

use super::import_aseprite::schedule_frames;
use super::import_json_atlas::decode_still_bytes;
use super::{
    add_loss, highest_level, levels_for, new_project, verify_roundtrip, AnimationInfo, BitmapAsset,
    Element, ImportAssetRequest, ImportAssetResult, ImportReport, Layer, ProbeReport, Transform,
    Open2dError,
};

pub(super) fn is_gif_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"))
}

/// Detects an `acTL` chunk before the first `IDAT` in a PNG byte stream (APNG marker).
pub(super) fn is_apng_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 33 || !bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return false;
    }
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        let ctype = &bytes[pos + 4..pos + 8];
        if pos + 12 + len > bytes.len() {
            return false;
        }
        if ctype == b"acTL" {
            return true;
        }
        if ctype == b"IDAT" || ctype == b"IEND" {
            return false;
        }
        pos += 12 + len;
    }
    false
}

struct LeRd<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> LeRd<'a> {
    fn u8(&mut self) -> Result<u8, String> {
        let b = self.d.get(self.p).copied().ok_or_else(|| "unexpected end of GIF data".to_owned())?;
        self.p += 1;
        Ok(b)
    }
    fn u16(&mut self) -> Result<u16, String> {
        let a = self.u8()?;
        let b = self.u8()?;
        Ok(u16::from_le_bytes([a, b]))
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.p + n > self.d.len() {
            return Err("unexpected end of GIF data".to_owned());
        }
        let s = &self.d[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
}

fn read_sub_blocks(rd: &mut LeRd<'_>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let size = rd.u8()? as usize;
        if size == 0 {
            break;
        }
        out.extend_from_slice(rd.bytes(size)?);
        if out.len() > 256 * 1024 * 1024 {
            return Err("GIF sub-block payload exceeds 256MB safety cap".to_owned());
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, Default)]
struct Gce {
    disposal: u8,
    transparent: bool,
    transparent_index: u8,
    delay_cs: u16,
}

/// Classic GIF LZW decompressor (LSB-first variable-width codes, clear/end, KwKwK).
fn lzw_decode(min_code_size: u8, compressed: &[u8], expected_pixels: usize) -> Result<Vec<u8>, String> {
    if min_code_size < 2 || min_code_size > 11 {
        return Err(format!("invalid GIF LZW minimum code size {min_code_size}"));
    }
    let clear_code = 1u16 << min_code_size;
    let end_code = clear_code + 1;

    let mut dict: Vec<Vec<u8>> = Vec::with_capacity(4096);
    let reset_dict = |dict: &mut Vec<Vec<u8>>| {
        dict.clear();
        for i in 0..clear_code as usize {
            dict.push(vec![i as u8]);
        }
        dict.push(Vec::new()); // clear placeholder
        dict.push(Vec::new()); // end placeholder
    };
    reset_dict(&mut dict);

    let mut code_width = (min_code_size + 1) as u32;
    let mut next_code = end_code + 1;
    let mut bit_pos = 0usize;
    let mut prev: Option<Vec<u8>> = None;
    let mut out: Vec<u8> = Vec::with_capacity(expected_pixels);

    loop {
        if bit_pos + (code_width as usize) > compressed.len() * 8 {
            break;
        }
        let mut code = 0u32;
        for i in 0..code_width as usize {
            let byte_idx = (bit_pos + i) / 8;
            let bit_idx = (bit_pos + i) % 8;
            code |= u32::from((compressed[byte_idx] >> bit_idx) & 1) << i;
        }
        bit_pos += code_width as usize;
        let code = code as u16;

        if code == clear_code {
            reset_dict(&mut dict);
            code_width = (min_code_size + 1) as u32;
            next_code = end_code + 1;
            prev = None;
            continue;
        }
        if code == end_code {
            break;
        }

        let entry: Vec<u8> = match &prev {
            None => {
                if code >= clear_code {
                    return Err(format!("first LZW code {code} is not a literal"));
                }
                vec![code as u8]
            }
            Some(prev_vec) => {
                let pidx = code as usize;
                if pidx < next_code as usize {
                    dict[pidx].clone()
                } else if pidx == next_code as usize {
                    let mut special = prev_vec.clone();
                    special.push(prev_vec[0]);
                    special
                } else {
                    return Err(format!("LZW code {code} exceeds dictionary size {next_code}"));
                }
            }
        };

        let remaining = expected_pixels.saturating_sub(out.len());
        out.extend_from_slice(&entry[..entry.len().min(remaining)]);

        if let Some(prev_vec) = &prev {
            if next_code < 4096 {
                let mut new_entry = prev_vec.clone();
                new_entry.push(entry[0]);
                dict.push(new_entry);
                next_code += 1;
                if next_code >= (1u16 << code_width) && code_width < 12 {
                    code_width += 1;
                }
            }
        }
        prev = Some(entry);

        if out.len() >= expected_pixels {
            break;
        }
    }

    if out.len() < expected_pixels {
        return Err(format!("GIF LZW stream decoded {} pixels, expected {expected_pixels}", out.len()));
    }
    Ok(out)
}

fn deinterlace(indices: &mut [u8], w: u32, h: u32) {
    if h <= 1 || w == 0 {
        return;
    }
    let copy = indices.to_vec();
    let mut row = 0u32;
    for &(start, step) in &[(0u32, 8u32), (4, 8), (2, 4), (1, 2)] {
        let mut y = start;
        while y < h {
            let dst_off = (y * w) as usize;
            let src_off = (row * w) as usize;
            indices[dst_off..dst_off + w as usize].copy_from_slice(&copy[src_off..src_off + w as usize]);
            row += 1;
            y += step;
        }
    }
}

struct GifDecoded {
    width: u32,
    height: u32,
    frames_rgba: Vec<Vec<u8>>,
    frame_delays_ms: Vec<u32>,
    loops: bool,
    truncated_stream: bool,
}

fn decode_gif(bytes: &[u8]) -> Result<GifDecoded, String> {
    if !is_gif_bytes(bytes) {
        return Err("not a GIF87a/GIF89a byte stream".to_owned());
    }
    let mut rd = LeRd { d: bytes, p: 6 };
    let width = rd.u16()? as u32;
    let height = rd.u16()? as u32;
    let packed = rd.u8()?;
    let _bg_index = rd.u8()?;
    let _aspect = rd.u8()?;
    if width == 0 || height == 0 {
        return Err("GIF logical screen has zero width or height".to_owned());
    }

    let read_palette = |rd: &mut LeRd<'_>, count: usize| -> Result<Vec<[u8; 4]>, String> {
        let raw = rd.bytes(count * 3)?;
        Ok(raw.chunks_exact(3).map(|c| [c[0], c[1], c[2], 255]).collect())
    };

    let global_palette: Option<Vec<[u8; 4]>> = if packed & 0x80 != 0 {
        Some(read_palette(&mut rd, 1usize << ((packed & 0x07) + 1))?)
    } else {
        None
    };

    let mut gce = Gce { delay_cs: 10, ..Gce::default() };
    let mut loop_netscape: Option<u16> = None;
    let mut frames_rgba: Vec<Vec<u8>> = Vec::new();
    let mut frame_delays_ms: Vec<u32> = Vec::new();
    let mut zero_delay_count = 0usize;

    let mut canvas = vec![0u8; (width * height * 4) as usize];
    let mut pending_disposal = 0u8;
    let mut pending_rect = (0u32, 0u32, 0u32, 0u32);
    let mut restore_snapshot: Vec<u8> = Vec::new();
    let mut truncated_stream = false;

    loop {
        let marker = match rd.u8() {
            Ok(m) => m,
            Err(_) => {
                truncated_stream = true;
                break;
            }
        };
        match marker {
            0x3b => break,
            0x21 => {
                let label = rd.u8()?;
                if label == 0xf9 {
                    let b = read_sub_blocks(&mut rd)?;
                    if b.len() >= 4 {
                        gce = Gce {
                            disposal: (b[0] >> 2) & 0x7,
                            transparent: b[0] & 1 != 0,
                            delay_cs: u16::from_le_bytes([b[1], b[2]]),
                            transparent_index: b[3],
                        };
                    }
                } else if label == 0xff {
                    // Application extension: first sub-block carries the 11-byte application identifier.
                    let id_size = rd.u8()? as usize;
                    let id_bytes = rd.bytes(id_size)?;
                    let rest = read_sub_blocks(&mut rd)?;
                    if (id_bytes == b"NETSCAPE2.0" || id_bytes == b"ANIMEXTS1.0") && rest.len() >= 3 && rest[0] == 1 {
                        loop_netscape = Some(u16::from_le_bytes([rest[1], rest[2]]));
                    }
                } else {
                    let _ = read_sub_blocks(&mut rd)?;
                }
            }
            0x2c => {
                let left = rd.u16()? as u32;
                let top = rd.u16()? as u32;
                let w = rd.u16()? as u32;
                let h = rd.u16()? as u32;
                let ipacked = rd.u8()?;
                if w == 0 || h == 0 {
                    return Err("GIF image descriptor has zero dimensions".to_owned());
                }
                let local_palette;
                let pal = if ipacked & 0x80 != 0 {
                    local_palette = read_palette(&mut rd, 1usize << ((ipacked & 0x07) + 1))?;
                    &local_palette
                } else {
                    match &global_palette {
                        Some(p) => p,
                        None => return Err("GIF frame has neither local nor global color table".to_owned()),
                    }
                };
                let min_code_size = rd.u8()?;
                let comp = read_sub_blocks(&mut rd)?;
                let mut indices = lzw_decode(min_code_size, &comp, (w as usize) * (h as usize))?;
                if ipacked & 0x40 != 0 {
                    deinterlace(&mut indices, w, h);
                }

                // Apply pending disposal of the previous frame before painting this frame.
                match pending_disposal {
                    2 => {
                        let (rx, ry, rw, rh) = pending_rect;
                        for y in ry..(ry + rh).min(height) {
                            for x in rx..(rx + rw).min(width) {
                                let o = ((y * width + x) * 4) as usize;
                                canvas[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
                            }
                        }
                    }
                    3 if !restore_snapshot.is_empty() => {
                        canvas.copy_from_slice(&restore_snapshot);
                    }
                    _ => {}
                }

                if gce.disposal == 3 {
                    restore_snapshot = canvas.clone();
                }

                for y in 0..h {
                    for x in 0..w {
                        let dx = left + x;
                        let dy = top + y;
                        if dx >= width || dy >= height {
                            continue;
                        }
                        let idx = indices[(y * w + x) as usize];
                        if gce.transparent && idx == gce.transparent_index {
                            continue;
                        }
                        let color = pal.get(idx as usize).copied().unwrap_or([0, 0, 0, 255]);
                        let o = ((dy * width + dx) * 4) as usize;
                        canvas[o..o + 4].copy_from_slice(&color);
                    }
                }

                frames_rgba.push(canvas.clone());
                let delay_ms = if gce.delay_cs == 0 {
                    zero_delay_count += 1;
                    100
                } else {
                    u32::from(gce.delay_cs) * 10
                };
                frame_delays_ms.push(delay_ms);

                pending_disposal = gce.disposal;
                pending_rect = (left, top, w, h);
                gce = Gce { delay_cs: 10, ..Gce::default() };
            }
            _ => return Err(format!("unexpected GIF block introducer byte 0x{marker:02x}")),
        }
    }

    if frames_rgba.is_empty() {
        return Err("GIF stream contained no image frames".to_owned());
    }
    let _ = zero_delay_count;
    Ok(GifDecoded {
        width,
        height,
        frames_rgba,
        frame_delays_ms,
        loops: loop_netscape != Some(1),
        truncated_stream,
    })
}

// ---------------- APNG ----------------

struct ApngChunk {
    ctype: [u8; 4],
    data: Vec<u8>,
}

fn parse_png_chunks(bytes: &[u8]) -> Result<Vec<ApngChunk>, String> {
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Err("not a PNG byte stream".to_owned());
    }
    let mut out = Vec::new();
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        if pos + 12 + len > bytes.len() {
            return Err("PNG chunk extends past end of file".to_owned());
        }
        let ctype = [bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]];
        let data = bytes[pos + 8..pos + 8 + len].to_vec();
        out.push(ApngChunk { ctype, data });
        pos += 12 + len;
        if &ctype == b"IEND" {
            break;
        }
    }
    Ok(out)
}

fn png_chunk_bytes(ctype: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 12);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(ctype);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(ctype);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    out
}

fn build_single_frame_png(
    ihdr: &[u8],
    w: u32,
    h: u32,
    plte: Option<&[u8]>,
    trns: Option<&[u8]>,
    idat_payload: &[u8],
) -> Vec<u8> {
    let mut new_ihdr = ihdr.to_vec();
    new_ihdr[0..4].copy_from_slice(&w.to_be_bytes());
    new_ihdr[4..8].copy_from_slice(&h.to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    out.extend_from_slice(&png_chunk_bytes(b"IHDR", &new_ihdr));
    if let Some(p) = plte {
        out.extend_from_slice(&png_chunk_bytes(b"PLTE", p));
    }
    if let Some(t) = trns {
        out.extend_from_slice(&png_chunk_bytes(b"tRNS", t));
    }
    out.extend_from_slice(&png_chunk_bytes(b"IDAT", idat_payload));
    out.extend_from_slice(&png_chunk_bytes(b"IEND", &[]));
    out
}

struct ApngDecoded {
    width: u32,
    height: u32,
    frames_rgba: Vec<Vec<u8>>,
    frame_delays_ms: Vec<u32>,
    loops: bool,
}

fn blend_over(canvas: &mut [u8], dst_off: usize, src: &[u8]) {
    let sa = f32::from(src[3]) / 255.0;
    let da = f32::from(canvas[dst_off + 3]) / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-6 {
        canvas[dst_off..dst_off + 4].copy_from_slice(&[0, 0, 0, 0]);
        return;
    }
    for c in 0..3 {
        let sc = f32::from(src[c]);
        let dc = f32::from(canvas[dst_off + c]);
        let oc = (sc * sa + dc * da * (1.0 - sa)) / out_a;
        canvas[dst_off + c] = oc.round().clamp(0.0, 255.0) as u8;
    }
    canvas[dst_off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

fn decode_apng(bytes: &[u8]) -> Result<ApngDecoded, String> {
    let chunks = parse_png_chunks(bytes)?;
    let mut ihdr: Option<Vec<u8>> = None;
    let mut plte: Option<Vec<u8>> = None;
    let mut trns: Option<Vec<u8>> = None;
    let mut actl: Option<(u32, u32)> = None;

    struct FrameUnit {
        w: u32,
        h: u32,
        x: u32,
        y: u32,
        delay_num: u16,
        delay_den: u16,
        dispose_op: u8,
        blend_op: u8,
        compressed: Vec<u8>,
    }
    let mut units: Vec<FrameUnit> = Vec::new();
    let mut cur: Option<FrameUnit> = None;
    let mut saw_idat = false;
    let mut idat_part_of_anim = false;

    for ch in &chunks {
        match &ch.ctype {
            b"IHDR" => {
                if ch.data.len() < 13 {
                    return Err("APNG IHDR chunk too short".to_owned());
                }
                ihdr = Some(ch.data.clone());
            }
            b"PLTE" => plte = Some(ch.data.clone()),
            b"tRNS" => trns = Some(ch.data.clone()),
            b"acTL" => {
                if ch.data.len() >= 8 {
                    let nf = u32::from_be_bytes([ch.data[0], ch.data[1], ch.data[2], ch.data[3]]);
                    let np = u32::from_be_bytes([ch.data[4], ch.data[5], ch.data[6], ch.data[7]]);
                    actl = Some((nf, np));
                }
            }
            b"fcTL" => {
                if ch.data.len() < 26 {
                    return Err("APNG fcTL chunk too short".to_owned());
                }
                if let Some(prev) = cur.take() {
                    units.push(prev);
                }
                if !saw_idat {
                    idat_part_of_anim = true;
                }
                let w = u32::from_be_bytes([ch.data[4], ch.data[5], ch.data[6], ch.data[7]]);
                let h = u32::from_be_bytes([ch.data[8], ch.data[9], ch.data[10], ch.data[11]]);
                let x = u32::from_be_bytes([ch.data[12], ch.data[13], ch.data[14], ch.data[15]]);
                let y = u32::from_be_bytes([ch.data[16], ch.data[17], ch.data[18], ch.data[19]]);
                let dn = u16::from_be_bytes([ch.data[20], ch.data[21]]);
                let dd = u16::from_be_bytes([ch.data[22], ch.data[23]]);
                let disp = ch.data[24];
                let blend = ch.data[25];
                cur = Some(FrameUnit { w, h, x, y, delay_num: dn, delay_den: dd, dispose_op: disp, blend_op: blend, compressed: Vec::new() });
            }
            b"IDAT" => {
                saw_idat = true;
                if idat_part_of_anim {
                    if let Some(u) = cur.as_mut() {
                        u.compressed.extend_from_slice(&ch.data);
                    }
                }
            }
            b"fdAT" => {
                if ch.data.len() >= 4 {
                    if let Some(u) = cur.as_mut() {
                        u.compressed.extend_from_slice(&ch.data[4..]);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(last) = cur.take() {
        units.push(last);
    }

    let ihdr = ihdr.ok_or_else(|| "APNG missing IHDR".to_owned())?;
    let Some((declared_frames, plays)) = actl else {
        return Err("PNG has no acTL chunk (use png format for static PNG)".to_owned());
    };
    let _ = declared_frames;
    if units.is_empty() {
        return Err("APNG acTL present but no fcTL animation frames found".to_owned());
    }

    let width = u32::from_be_bytes([ihdr[0], ihdr[1], ihdr[2], ihdr[3]]);
    let height = u32::from_be_bytes([ihdr[4], ihdr[5], ihdr[6], ihdr[7]]);
    if width == 0 || height == 0 {
        return Err("APNG IHDR canvas has zero dimensions".to_owned());
    }

    let mut canvas = vec![0u8; (width * height * 4) as usize];
    let mut frames_rgba = Vec::with_capacity(units.len());
    let mut frame_delays_ms = Vec::with_capacity(units.len());
    let mut prev_dispose = 0u8;
    let mut prev_rect = (0u32, 0u32, 0u32, 0u32);
    let mut prev_snapshot = Vec::new();

    for (i, u) in units.iter().enumerate() {
        if u.compressed.is_empty() {
            return Err(format!("APNG frame {i} has empty compressed data"));
        }
        let single_png = build_single_frame_png(&ihdr, u.w, u.h, plte.as_deref(), trns.as_deref(), &u.compressed);
        let (dec_w, dec_h, rgba) = decode_still_bytes(&single_png).map_err(|e| format!("APNG frame {i} PNG decode failed: {e}"))?;
        if dec_w != u.w || dec_h != u.h {
            return Err(format!("APNG frame {i} decoded size {dec_w}x{dec_h} != fcTL {}x{}", u.w, u.h));
        }

        // Apply previous frame disposal.
        match prev_dispose {
            1 => {
                let (rx, ry, rw, rh) = prev_rect;
                for yy in ry..(ry + rh).min(height) {
                    for xx in rx..(rx + rw).min(width) {
                        let o = ((yy * width + xx) * 4) as usize;
                        canvas[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
                    }
                }
            }
            2 if !prev_snapshot.is_empty() => canvas.copy_from_slice(&prev_snapshot),
            _ => {}
        }

        if u.dispose_op == 2 {
            prev_snapshot = canvas.clone();
        }

        if u.x + u.w > width || u.y + u.h > height {
            return Err(format!("APNG frame {i} bounds {}+{}x{}+{} exceed canvas {}x{}", u.x, u.y, u.w, u.h, width, height));
        }

        for yy in 0..u.h {
            for xx in 0..u.w {
                let so = ((yy * u.w + xx) * 4) as usize;
                let dst_o = (((u.y + yy) * width + (u.x + xx)) * 4) as usize;
                if u.blend_op == 0 {
                    canvas[dst_o..dst_o + 4].copy_from_slice(&rgba[so..so + 4]);
                } else {
                    blend_over(&mut canvas, dst_o, &rgba[so..so + 4]);
                }
            }
        }

        frames_rgba.push(canvas.clone());
        let den = if u.delay_den == 0 { 100u32 } else { u32::from(u.delay_den) };
        let delay_ms = ((u32::from(u.delay_num) * 1000) + den / 2) / den;
        frame_delays_ms.push(delay_ms.max(1));

        prev_dispose = u.dispose_op;
        prev_rect = (u.x, u.y, u.w, u.h);
    }

    Ok(ApngDecoded { width, height, frames_rgba, frame_delays_ms, loops: plays != 1 })
}

fn frames_to_project(
    width: u32,
    height: u32,
    frames_rgba: Vec<Vec<u8>>,
    delays_ms: Vec<u32>,
    loops: bool,
    format_id: &str,
    format_version: String,
    name: &str,
    probe: &ProbeReport,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let source_count = frames_rgba.len();
    let (fps, seq) = schedule_frames(&delays_ms, request.fps, 120);
    let mut picked_frames: Vec<Vec<u8>> = seq.iter().map(|&i| frames_rgba[i].clone()).collect();

    if let Some(want) = request.duration_frames {
        let want = want.max(1) as usize;
        if picked_frames.len() > want {
            picked_frames.truncate(want);
        } else if !picked_frames.is_empty() {
            let base = picked_frames.len();
            while picked_frames.len() < want {
                let next = picked_frames[picked_frames.len() % base].clone();
                picked_frames.push(next);
            }
        }
    }
    let duration_frames = picked_frames.len().max(1) as u32;

    let mut project = new_project(name, request.width.unwrap_or(width).max(1), request.height.unwrap_or(height).max(1), fps, duration_frames, loops)
        .map_err(|e| e)?;
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);

    // Deduplicate identical frame bitmaps by FNV-1a content hash to save memory.
    let mut hash_to_asset: HashMap<u64, String> = HashMap::new();
    let mut elem_ids: Vec<String> = Vec::with_capacity(picked_frames.len());
    for (i, rgba) in picked_frames.into_iter().enumerate() {
        let mut h = 0xcbf29ce484222325u64;
        for &b in &rgba {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= (rgba.len() as u64).wrapping_mul(0x9e3779b97f4a7c15);
        let asset_id = if let Some(existing) = hash_to_asset.get(&h) {
            existing.clone()
        } else {
            let aid = format!("{format_id}-asset-{i}");
            project.assets.push(BitmapAsset { id: aid.clone(), width, height, rgba });
            hash_to_asset.insert(h, aid.clone());
            aid
        };
        let eid = format!("{format_id}-elem-{i}");
        project.components[root_index].elements.push(Element::Bitmap {
            id: eid.clone(),
            asset: asset_id,
            x: 0.0,
            y: 0.0,
            width: width as f32,
            height: height as f32,
        });
        elem_ids.push(eid);
    }
    let frames: Vec<Option<String>> = elem_ids.into_iter().map(Some).collect();
    let layer_id = format!("{format_id}-layer-0");
    let layer_name = std::path::Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| name.to_owned());
    project.components[root_index].layers.push(Layer { opacity_keys: Vec::new(), blend: "normal".to_owned(), order_keys: Vec::new(), tint: [1.0, 1.0, 1.0], tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
        id: layer_id,
        name: if layer_name.is_empty() { format_id.to_owned() } else { layer_name },
        order: 0,
        frames,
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
    });

    verify_roundtrip(&project)?;

    let avg_ms = if delays_ms.is_empty() { 100.0 } else { delays_ms.iter().map(|&d| f64::from(d)).sum::<f64>() / delays_ms.len() as f64 };
    let losses = Vec::new();
    let mut notes = vec![
        format!("Composited {source_count} source frame(s) ({width}x{height} canvas, avg frame delay {avg_ms:.1} ms) into one editable Layer with native Layer.frames exposure switching"),
        format!("Mapped onto {duration_frames} Open2D frames at {fps} fps; frame disposal/blend already applied in composited pixels so later frames over-paint earlier ones cleanly"),
    ];
    if format_id == "gif" {
        notes.push("GIF disposal method BACKGROUND is cleared to transparent (alpha 0) so composited frames overlay cleanly on arbitrary stage backgrounds".to_owned());
    }

    let mut achieved: Vec<&str> = vec!["F0", "F1"];
    if duration_frames > 1 {
        achieved.push("F2");
    }
    achieved.push("F3");
    achieved.push("F4");
    let levels = levels_for(&achieved);
    let achieved_level = highest_level(&achieved).to_owned();

    let assets_created = project.assets.len();
    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: format_id.to_owned(),
            format_version: if probe.format_version.is_empty() { format_version } else { probe.format_version.clone() },
            achieved_level,
            levels,
            losses,
            source_map: BTreeMap::new(),
            dependencies: vec![super::DependencyStatus {
                kind: "source-image".to_owned(),
                path: name.to_owned(),
                status: "embedded".to_owned(),
                detail: "Decoded natively and composited into full-canvas frame bitmaps".to_owned(),
            }],
            animations: vec![AnimationInfo { name: "animation".to_owned(), duration_seconds: f64::from(duration_frames) / f64::from(fps.max(1)), imported: true }],
            layers_created: 1,
            parameters_created: 0,
            assets_created,
            verified_roundtrip: true,
            notes,
        },
    })
}

pub(super) fn import_gif(bytes: &[u8], name: &str, probe: &ProbeReport, request: &ImportAssetRequest) -> Result<ImportAssetResult, Open2dError> {
    let dec = decode_gif(bytes).map_err(Open2dError::invalid_input)?;
    let mut res = frames_to_project(dec.width, dec.height, dec.frames_rgba, dec.frame_delays_ms, dec.loops, "gif", "GIF89a/87a".to_owned(), name, probe, request)?;
    if dec.truncated_stream {
        add_loss(&mut res.report.losses, "gif-truncated-stream", "GIF trailer", name, "Stream ended before 0x3B trailer byte after decoding available frames");
    }
    Ok(res)
}

pub(super) fn import_apng(bytes: &[u8], name: &str, probe: &ProbeReport, request: &ImportAssetRequest) -> Result<ImportAssetResult, Open2dError> {
    let dec = decode_apng(bytes).map_err(Open2dError::invalid_input)?;
    frames_to_project(dec.width, dec.height, dec.frames_rgba, dec.frame_delays_ms, dec.loops, "apng", "1.0".to_owned(), name, probe, request)
}
