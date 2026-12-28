//! Recognition and envelope inspection for Spine Editor `.spine` author projects.
//!
//! Modern `.spine` files are a raw-DEFLATE stream wrapping Spine Editor's private, versioned
//! Kryo project payload. The payload is not a runtime skeleton export; this module verifies the
//! envelope, reads stable header metadata (editor version and skeleton name) and natively decodes
//! the 3.8 bone records. Skin/attachment/animation payloads are not decoded here yet.

use data_compression::{CodecLimits, Deflate};

/// Hard cap for the decompressed author-project envelope during probing.
const MAX_UNCOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;

/// Header metadata read from a Spine `.spine` Editor author project envelope.
#[derive(Debug, Clone, PartialEq)]
pub struct SpineProjectMeta {
    /// Editor version string stored at the start of the decompressed payload (for example `3.8.7`).
    pub editor_version: String,
    /// Skeleton name stored immediately after the version header.
    pub skeleton_name: String,
    /// Size of the raw-DEFLATE `.spine` file.
    pub compressed_bytes: usize,
    /// Size of the decompressed Kryo project payload.
    pub uncompressed_bytes: usize,
    /// Bone records decoded natively from the editor payload (empty when decoding failed).
    pub bones: Vec<SpineProjectBone>,
    /// Strict diagnostic when the payload metadata was readable but bone records were not.
    pub bone_decode_error: Option<String>,
}

/// A single native bone record read from a Spine Editor `.spine` project payload.
#[derive(Debug, Clone, PartialEq)]
pub struct SpineProjectBone {
    /// Bone name.
    pub name: String,
    /// Parent bone index (`None` for the root bone, or when a skin-project wire reference is not
    /// yet resolved to an index).
    pub parent: Option<usize>,
    /// Unresolved non-zero wire parent reference from `skin: true` projects.
    pub parent_ref: Option<u32>,
    /// Bone length.
    pub length: f32,
    /// Local X offset.
    pub x: f32,
    /// Local Y offset.
    pub y: f32,
    /// Local rotation in degrees.
    pub rotation: f32,
    /// Local scale X.
    pub scale_x: f32,
    /// Local scale Y.
    pub scale_y: f32,
}

/// Inspects bytes as a Spine Editor `.spine` project by content (ignoring the file extension).
///
/// Returns `None` when the bytes are not a raw-DEFLATE stream with the `.spine` header layout.
pub fn inspect_spine_project(bytes: &[u8]) -> Option<SpineProjectMeta> {
    if bytes.len() < 8 {
        return None;
    }
    let facts = Deflate::decode(bytes, CodecLimits::new().with_max_output_bytes(MAX_UNCOMPRESSED_BYTES)).ok()?;
    let payload = facts.value;
    if payload.len() < 12 || payload[1..5] != [0xb0, 0x20, 0xb0, 0x20] {
        return None;
    }
    let (editor_version, version_end) = read_version(&payload, 5)?;
    let marker = [0x02, 0x01, 0x01];
    let window_end = (version_end + 20).min(payload.len());
    let marker_pos = payload[version_end..window_end]
        .windows(marker.len())
        .position(|window| window == marker)?
        + version_end;
    let skeleton_name = read_high_bit_string(&payload, marker_pos + marker.len())?;
    let (bones, bone_decode_error) = match parse_bone_records(&payload) {
        Ok(bones) => (bones, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    Some(SpineProjectMeta {
        editor_version,
        skeleton_name,
        compressed_bytes: bytes.len(),
        uncompressed_bytes: payload.len(),
        bones,
        bone_decode_error,
    })
}

const BONE_RECORD_HEADER: [u8; 7] = [0x0c, 0x01, 0x1a, 0x00, 0x04, 0x01, 0x01];

/// Decodes the contiguous 3.8 bone records at the start of a fresh Spine Editor project payload.
///
/// Each bone is `header + high-bit-terminated name + tagged fields + 0x7e 0x00 tail`. The parent
/// field (tag `0x03`) references earlier bones as `8 + 4 * bone_index + shift` (`0` is the root
/// parent), where `shift` rises by a few units when extra project strings are allocated before a
/// bone. The strict reference check both proves the decode and rejects guessed alignments.
/// Projects that interleave extra payload sections or use additional field tags here are
/// rejected instead of misparsed.
pub fn parse_bone_records(payload: &[u8]) -> Result<Vec<SpineProjectBone>, String> {
    if payload.windows(5).any(|window| window == [0x1f, 0x0f, 0x01, 0x01, 0x22]) {
        return parse_skin_interleaved_bone_records(payload);
    }
    let start = payload
        .windows(BONE_RECORD_HEADER.len())
        .position(|window| window == BONE_RECORD_HEADER)
        .ok_or_else(|| "bone record header not found".to_owned())?;
    let mut cursor = start;
    let mut bones: Vec<SpineProjectBone> = Vec::new();
    loop {
        if payload.get(cursor..cursor + BONE_RECORD_HEADER.len()) != Some(&BONE_RECORD_HEADER) {
            break;
        }
        let mut reader = Reader::new(payload, cursor + BONE_RECORD_HEADER.len());
        let name = reader.read_high_bit_string()?;
        if name.is_empty() {
            return Err(format!("bone #{} has an empty name", bones.len()));
        }
        let mut bone = SpineProjectBone {
            name,
            parent: None,
            parent_ref: None,
            length: 0.0,
            x: 0.0,
            y: 0.0,
            rotation: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
        };
        let mut parent_ref = 0u32;
        loop {
            let tag = reader.read_u8("bone field tag")?;
            match tag {
                0x7e => {
                    let _ = reader.read_varint("bone trailing flag")?;
                    break;
                }
                0x02 => {
                    let _ = reader.read_varint("bone visibility flag")?;
                }
                0x03 => {
                    parent_ref = reader.read_varint("bone parent reference")?;
                }
                0x04..=0x0e | 0x17..=0x1a => {
                    let value = reader.read_f32_be("bone float field")?;
                    match tag {
                        0x09 => bone.length = value,
                        0x0a => bone.x = value,
                        0x0b => bone.y = value,
                        0x0c => bone.rotation = value,
                        0x0d => bone.scale_x = value,
                        0x0e => bone.scale_y = value,
                        _ => {}
                    }
                }
                0x11 => {
                    let _ = reader.read_bytes(6, "bone color")?;
                }
                0x1b => {
                    let value = reader.read_varint("bone flag bitfield")?;
                    if value == 1 {
                        let _ = reader.read_u8("bone transform mode")?;
                    }
                }
                0x1d | 0x1e => {
                    let _ = reader.read_u8("bone flag")?;
                }
                0x1c => {
                    // Icon string table entry: index plus inline UTF-8 on first use.
                    let _ = reader.read_varint("bone icon reference")?;
                    if reader.peek().is_some_and(|byte| (0x20..=0x7e).contains(&byte)) {
                        let icon = reader.read_high_bit_string()?;
                        if icon.is_empty() {
                            return Err(format!("bone #{} has an empty icon name", bones.len()));
                        }
                    }
                }
                0x1f => {
                    let _ = reader.read_bytes(3, "bone icon transform")?;
                }
                other => {
                    return Err(format!(
                        "bone #{} has unsupported field tag 0x{other:02x} at offset {}",
                        bones.len(),
                        reader.offset().saturating_sub(1)
                    ));
                }
            }
        }
        if parent_ref != 0 {
            // Wire refs follow `8 + 4 * index + shift`; rare extra project strings raise the shift by up
            // to a few units. Pick the smallest valid shift that maps onto an earlier bone.
            let mut resolved = None;
            for shift in 0u32..=8 {
                let base = 8u32.saturating_add(shift);
                if parent_ref < base || (parent_ref - base) % 4 != 0 {
                    continue;
                }
                let parent_index = ((parent_ref - base) / 4) as usize;
                if parent_index > 0 && shift < 2 {
                    continue;
                }
                if parent_index < bones.len() {
                    resolved = Some(parent_index);
                    break;
                }
            }
            let Some(parent_index) = resolved else {
                return Err(format!(
                    "bone #{} has invalid parent reference {parent_ref}",
                    bones.len()
                ));
            };
            bone.parent = Some(parent_index);
        } else if !bones.is_empty() {
            return Err(format!("bone #{} (non-root) has no parent", bones.len()));
        }
        bones.push(bone);
        cursor = reader.offset();
    }
    if bones.is_empty() {
        return Err("no complete bone records decoded".to_owned());
    }
    if bones[0].name != "root" || bones[0].parent.is_some() {
        return Err("first bone record is not the parentless root bone".to_owned());
    }
    Ok(bones)
}

/// Decodes `skin: true` 3.8 projects where skin/attachment objects are interleaved between bones.
///
/// The wire format reuses short name entries (`04 01 01 name ...`, LIFO) for bones whose names
/// were already written earlier, and places fully named records only for first occurrences.
/// Parent indices derived from omitted refs follow payload order; explicit Kryo refs in these
/// projects use a wider reference table and are preserved as `parent_ref` until resolved.
fn parse_skin_interleaved_bone_records(payload: &[u8]) -> Result<Vec<SpineProjectBone>, String> {
    let mut tails: Vec<(usize, usize)> = Vec::new();
    let mut index = 0usize;
    while index + 5 <= payload.len() {
        if payload[index..index + 5] == [0x1f, 0x0f, 0x01, 0x00, 0x7e] && index + 6 <= payload.len() {
            tails.push((index, index + 6));
            index += 6;
            continue;
        }
        if payload[index..index + 5] == [0x1f, 0x0f, 0x01, 0x01, 0x22]
            && index + 8 <= payload.len()
            && (payload[index + 6..index + 8] == [0x7e, 0x00] || payload[index + 6..index + 8] == [0x08, 0x00])
        {
            tails.push((index, index + 8));
            index += 8;
            continue;
        }
        index += 1;
    }
    if tails.is_empty() {
        return Err("skin project has no bone tail markers".to_owned());
    }
    let mut bones = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut region_start = 0usize;
    for (tail_start, tail_end) in tails {
        if tail_start < region_start {
            continue;
        }
        let region = &payload[region_start..tail_start];
        let short_entries = find_short_bone_entries(region, region_start);
        let full_headers = find_all(region, &BONE_RECORD_HEADER);
        let full_candidate = full_headers
            .iter()
            .rev()
            .find(|pos| parse_bone_range(payload, region_start + **pos, tail_start, bones.len()).is_ok());
        let entry_candidate = short_entries
            .iter()
            .rev()
            .find(|(pos, _)| parse_bone_range(payload, region_start + *pos, tail_start, bones.len()).is_ok());
        let (mut start, used_short) = if let Some(pos) = full_candidate {
            for (_, name) in &short_entries {
                names.push(name.to_owned());
            }
            (region_start + *pos, false)
        } else if let Some((pos, _)) = entry_candidate {
            for (_, name) in short_entries.iter().take_while(|(p, _)| p != pos) {
                names.push(name.to_owned());
            }
            (region_start + *pos, true)
        } else {
            let marker = [0x04, 0x00, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x00];
            let pos = find_all(region, &marker).last().copied().unwrap_or(0);
            (region_start + pos, false)
        };
        if start < region_start {
            start = region_start;
        }
        let (name, mut bone) = parse_bone_range(payload, start, tail_start, bones.len())?;
        let name = if let Some(name) = name {
            name
        } else if used_short || start != 0 {
            names.pop().ok_or_else(|| format!("bone #{} has no available short name", bones.len()))?
        } else {
            return Err(format!("bone #{} has no decodable name", bones.len()));
        };
        bone.name = name;
        bones.push(bone);
        region_start = tail_end;
    }
    if bones.is_empty() {
        return Err("no skin-project bone records decoded".to_owned());
    }
    Ok(bones)
}

fn find_all(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return Vec::new();
    }
    haystack
        .windows(needle.len())
        .enumerate()
        .filter_map(|(offset, window)| (window == needle).then_some(offset))
        .collect()
}

fn find_short_bone_entries(region: &[u8], base: usize) -> Vec<(usize, String)> {
    let mut entries = Vec::new();
    for pos in find_all(region, &[0x04, 0x01, 0x01]) {
        let mut reader = Reader::new(region, pos + 3);
        let Ok(name) = reader.read_high_bit_string() else {
            continue;
        };
        let after = reader.offset();
        if name.is_empty() || name.len() > 80 {
            continue;
        }
        if region.get(after..after + 3) == Some(&[0x02, 0x01, 0x03][..]) {
            entries.push((pos, name));
        }
    }
    let _ = base;
    entries
}

fn parse_bone_range(
    payload: &[u8],
    start: usize,
    tail: usize,
    bone_index: usize,
) -> Result<(Option<String>, SpineProjectBone), String> {
    if start >= tail || tail > payload.len() {
        return Err(format!("bone #{bone_index} has invalid record range"));
    }
    let mut reader = Reader::new(payload, start);
    let name = if payload.get(start..start + 3) == Some(&[0x04, 0x01, 0x01][..]) {
        reader.offset = start + 3;
        Some(reader.read_high_bit_string()?.to_owned())
    } else if payload.get(start..start + 7) == Some(&BONE_RECORD_HEADER[..]) {
        reader.offset = start + 7;
        Some(reader.read_high_bit_string()?.to_owned())
    } else {
        reader.offset = start;
        None
    };
    let mut bone = SpineProjectBone {
        name: name.clone().unwrap_or_default(),
        parent: None,
        parent_ref: None,
        length: 0.0,
        x: 0.0,
        y: 0.0,
        rotation: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
    };
    let mut parent_ref = 0u32;
    while reader.offset() < tail {
        let offset = reader.offset();
        let tag = reader.read_u8("bone field tag")?;
        match tag {
            0x02 => {
                let _ = reader.read_varint("bone visibility flag")?;
            }
            0x03 => {
                parent_ref = reader.read_varint("bone parent reference")?;
            }
            0x04..=0x0e | 0x17..=0x1a => {
                let value = reader.read_f32_be("bone float field")?;
                match tag {
                    0x09 => bone.length = value,
                    0x0a => bone.x = value,
                    0x0b => bone.y = value,
                    0x0c => bone.rotation = value,
                    0x0d => bone.scale_x = value,
                    0x0e => bone.scale_y = value,
                    _ => {}
                }
            }
            0x11 => {
                let _ = reader.read_bytes(6, "bone color")?;
            }
            0x1b => {
                let value = reader.read_varint("bone flag bitfield")?;
                if value == 1 {
                    let _ = reader.read_u8("bone transform mode")?;
                }
            }
            0x1d | 0x1e => {
                let _ = reader.read_u8("bone flag")?;
            }
            0x1c => {
                let _ = reader.read_varint("bone icon reference")?;
                if reader.peek().is_some_and(|byte| (0x20..=0x7e).contains(&byte)) {
                    let _ = reader.read_high_bit_string()?;
                }
            }
            0x1f => {
                let _ = reader.read_bytes(3, "bone icon transform")?;
            }
            other => {
                return Err(format!(
                    "bone #{bone_index} has unsupported field tag 0x{other:02x} at offset {offset}"
                ));
            }
        }
    }
    if reader.offset() != tail {
        return Err(format!(
            "bone #{bone_index} record ended at {} instead of {tail}",
            reader.offset()
        ));
    }
    if parent_ref == 0 {
        if bone_index > 0 { bone.parent = Some(bone_index - 1); }
    } else {
        bone.parent_ref = Some(parent_ref);
    }
    Ok((name, bone))
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], offset: usize) -> Self {
        Self { bytes, offset }
    }

    fn offset(&self) -> usize {
        self.offset
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.offset).copied()
    }

    fn read_u8(&mut self, label: &str) -> Result<u8, String> {
        let value = self
            .bytes
            .get(self.offset)
            .copied()
            .ok_or_else(|| format!("unexpected end of payload while reading {label} at {}", self.offset))?;
        self.offset += 1;
        Ok(value)
    }

    fn read_bytes(&mut self, count: usize, label: &str) -> Result<&'a [u8], String> {
        let end = self
            .offset
            .checked_add(count)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| format!("unexpected end of payload while reading {label} at {}", self.offset))?;
        let slice = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    fn read_varint(&mut self, label: &str) -> Result<u32, String> {
        let mut value = 0u32;
        let mut shift = 0u32;
        loop {
            let byte = self.read_u8(label)?;
            if shift >= 32 || (shift == 28 && byte & 0x7f > 0x0f) {
                return Err(format!("varint overflow while reading {label} at {}", self.offset - 1));
            }
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
        }
    }

    fn read_f32_be(&mut self, label: &str) -> Result<f32, String> {
        let raw = self.read_bytes(4, label)?;
        Ok(f32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn read_high_bit_string(&mut self) -> Result<String, String> {
        let first = self.read_u8("high-bit string")?;
        if first & 0x80 != 0 {
            // Counted form: low 7 bits are `utf8_char_count + 1`; `0x80` alone is the empty string.
            let code = usize::from(first & 0x7f);
            if code == 0 {
                return Ok(String::new());
            }
            let char_count = code - 1;
            let mut raw = Vec::new();
            for _ in 0..char_count {
                let lead = self.read_u8("counted UTF-8 lead byte")?;
                let width = match lead {
                    0x00..=0x7f => 1,
                    0xc0..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf7 => 4,
                    _ => return Err(format!("invalid UTF-8 lead byte 0x{lead:02x}")),
                };
                raw.push(lead);
                for _ in 1..width {
                    raw.push(self.read_u8("counted UTF-8 continuation byte")?);
                }
            }
            return String::from_utf8(raw).map_err(|error| format!("invalid counted UTF-8 string: {error}"));
        }
        // ASCII form: bytes are literal ASCII and the last byte carries the high-bit terminator.
        let mut raw = vec![first];
        if raw.len() > 1024 {
            return Err("high-bit string exceeds 1024 bytes".to_owned());
        }
        for _ in 0..1024 {
            let byte = self.read_u8("high-bit string")?;
            raw.push(byte & 0x7f);
            if byte & 0x80 != 0 {
                return String::from_utf8(raw).map_err(|error| format!("invalid UTF-8 string: {error}"));
            }
        }
        Err("high-bit string exceeds 1024 bytes".to_owned())
    }
}

fn read_version(payload: &[u8], start: usize) -> Option<(String, usize)> {
    let mut end = start;
    while end < payload.len() && (payload[end].is_ascii_digit() || payload[end] == b'.') {
        end += 1;
    }
    let text = std::str::from_utf8(&payload[start..end]).ok()?;
    if text.len() < 3 || !text.contains('.') || text.starts_with('.') || text.ends_with('.') {
        return None;
    }
    let segments: Vec<&str> = text.split('.').collect();
    if segments.len() < 3 || segments.iter().any(|segment| segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    Some((text.to_owned(), end))
}

fn read_high_bit_string(payload: &[u8], start: usize) -> Option<String> {
    let first = *payload.get(start)?;
    if first & 0x80 != 0 {
        let code = usize::from(first & 0x7f);
        if code == 0 {
            return None;
        }
        let char_count = code - 1;
        let mut cursor = start + 1;
        let mut raw = Vec::new();
        for _ in 0..char_count {
            let lead = *payload.get(cursor)?;
            cursor += 1;
            let width = match lead {
                0x00..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => return None,
            };
            raw.push(lead);
            let tail = payload.get(cursor..cursor + width - 1)?;
            raw.extend_from_slice(tail);
            cursor += width - 1;
        }
        let text = String::from_utf8(raw).ok()?;
        return (!text.trim().is_empty()).then_some(text);
    }
    let mut raw = Vec::new();
    let mut terminated = false;
    for &byte in payload.get(start..)?.iter().take(128) {
        let value = byte & 0x7f;
        if value == 0 || value < 0x20 {
            return None;
        }
        raw.push(value);
        if byte & 0x80 != 0 {
            terminated = true;
            break;
        }
    }
    if !terminated {
        return None;
    }
    let text = String::from_utf8(raw).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0x01];
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(&(!(payload.len() as u16)).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn inspects_editor_version_and_skeleton_name_from_envelope() {
        let mut payload = vec![0x0f, 0xb0, 0x20, 0xb0, 0x20];
        payload.extend_from_slice(b"3.8.7");
        payload.extend_from_slice(&[0x02, 0x01, 0x01]);
        payload.extend_from_slice(b"c072_0");
        payload.push(b'0' | 0x80);
        payload.extend_from_slice(&[0x02, 0x01, 0x03, 0x01, 0x05, b'D', b':', b'\\', b'x', b'y']);
        let compressed = stored(&payload);
        let meta = inspect_spine_project(&compressed).expect("envelope recognized");
        assert_eq!(meta.editor_version, "3.8.7");
        assert_eq!(meta.skeleton_name, "c072_00");
        assert_eq!(meta.compressed_bytes, compressed.len());
        assert_eq!(meta.uncompressed_bytes, payload.len());
    }

    fn inspect_envelope_bytes(payload: &[u8]) -> Vec<u8> {
        stored(payload)
    }

    fn push_high_bit_string(out: &mut Vec<u8>, text: &str) {
        let bytes = text.as_bytes();
        let char_count = text.chars().count();
        // Single-character ASCII and non-ASCII strings use the counted form; longer ASCII
        // strings mark the final byte with the high bit instead.
        if char_count == 0 {
            out.push(0x80);
        } else if text.is_ascii() && char_count > 1 {
            let mut bytes = bytes.to_vec();
            if let Some(last) = bytes.last_mut() {
                *last |= 0x80;
            }
            out.extend_from_slice(&bytes);
        } else {
            out.push(0x80 | u8::try_from(char_count + 1).expect("short test name"));
            out.extend_from_slice(bytes);
        }
    }

    fn push_bone(out: &mut Vec<u8>, name: &str, parent_ref: u8, x: f32, rotation: f32, trailing_flag: u8) {
        out.extend_from_slice(&BONE_RECORD_HEADER);
        push_high_bit_string(out, name);
        out.extend_from_slice(&[0x02, 0x01, 0x03, parent_ref]);
        out.extend_from_slice(&[0x0a]);
        out.extend_from_slice(&x.to_be_bytes());
        out.extend_from_slice(&[0x0c]);
        out.extend_from_slice(&rotation.to_be_bytes());
        out.extend_from_slice(&[0x0d]);
        out.extend_from_slice(&1.0f32.to_be_bytes());
        out.extend_from_slice(&[0x0e]);
        out.extend_from_slice(&1.0f32.to_be_bytes());
        out.extend_from_slice(&[0x11, 0x1e, 0x01, 0x9b, 0x9b, 0x9b, 0xff]);
        out.extend_from_slice(&[
            0x1b, 0x0b, 0x1c, 0x0c, 0x1d, 0x00, 0x1e, 0x01, 0x1f, 0x0f, 0x01, 0x00, 0x7e,
            trailing_flag,
        ]);
    }

    #[test]
    fn decodes_bone_records_with_strict_parent_references() {
        let mut payload = vec![0x0f, 0xb0, 0x20, 0xb0, 0x20];
        payload.extend_from_slice(b"3.8.7");
        payload.extend_from_slice(&[0x02, 0x01, 0x01]);
        push_high_bit_string(&mut payload, "c090_00");
        push_bone(&mut payload, "root", 0x00, 0.0, 0.0, 0x01);
        push_bone(&mut payload, "뼈", 0x08, 12.5, 30.0, 0x00);
        push_bone(&mut payload, "3", 0x08, -4.0, 0.0, 0x00);
        let compressed = inspect_envelope_bytes(&payload);
        let meta = inspect_spine_project(&compressed).expect("envelope recognized");
        assert_eq!(meta.bones.len(), 3);
        assert_eq!(meta.bone_decode_error, None);
        assert_eq!(meta.bones[0].name, "root");
        assert_eq!(meta.bones[0].parent, None);
        assert_eq!(meta.bones[1].name, "뼈");
        assert_eq!(meta.bones[1].parent, Some(0));
        assert_eq!(meta.bones[1].x, 12.5);
        assert_eq!(meta.bones[1].rotation, 30.0);
        assert_eq!(meta.bones[2].name, "3");
        assert_eq!(meta.bones[2].parent, Some(0));
        assert_eq!(meta.bones[2].x, -4.0);
    }

    #[test]
    fn decodes_skin_interleaved_bone_tail_variant_with_parent_ref() {
        let mut payload = vec![0x0f, 0xb0, 0x20, 0xb0, 0x20];
        payload.extend_from_slice(b"3.8.7");
        payload.extend_from_slice(&[0x02, 0x01, 0x01]);
        push_high_bit_string(&mut payload, "c091_00");
        // Root regular skin bone with the 0x22 tail variant.
        payload.extend_from_slice(&BONE_RECORD_HEADER);
        push_high_bit_string(&mut payload, "root");
        payload.extend_from_slice(&[0x02, 0x01, 0x03, 0x00, 0x0a]);
        payload.extend_from_slice(&0.0f32.to_be_bytes());
        payload.extend_from_slice(&[0x1f, 0x0f, 0x01, 0x01, 0x22, 0x01, 0x08, 0x00]);
        // Short record carrying an unresolved non-zero Kryo parent ref (33).
        payload.extend_from_slice(&BONE_RECORD_HEADER);
        push_high_bit_string(&mut payload, "body");
        payload.extend_from_slice(&[0x02, 0x01, 0x03, 33, 0x0a]);
        payload.extend_from_slice(&12.0f32.to_be_bytes());
        payload.extend_from_slice(&[0x1f, 0x0f, 0x01, 0x01, 0x22, 0x00, 0x7e, 0x00]);
        let meta = inspect_spine_project(&stored(&payload)).expect("skin envelope recognized");
        assert_eq!(meta.bone_decode_error, None);
        assert_eq!(meta.bones.len(), 2);
        assert_eq!(meta.bones[0].name, "root");
        assert_eq!(meta.bones[0].parent, None);
        assert_eq!(meta.bones[1].name, "body");
        assert_eq!(meta.bones[1].parent, None);
        assert_eq!(meta.bones[1].parent_ref, Some(33));
        assert_eq!(meta.bones[1].x, 12.0);
    }

    #[test]
    fn rejects_non_project_and_malformed_envelopes() {
        assert!(inspect_spine_project(b"not a spine project").is_none());
        let mut bad = vec![0x0f, 0xb0, 0x20, 0xb0, 0x20];
        bad.extend_from_slice(b"3.8");
        bad.extend_from_slice(&[0x02, 0x01, 0x01, b'x' | 0x80]);
        assert!(inspect_spine_project(&stored(&bad)).is_none());
    }
}

