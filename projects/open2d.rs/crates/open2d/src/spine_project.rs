//! Recognition and envelope inspection for Spine Editor `.spine` author projects.
//!
//! Modern `.spine` files are a raw-DEFLATE stream wrapping Spine Editor's private, versioned
//! Kryo project payload. The payload is not a runtime skeleton export; this module only verifies
//! the envelope and reads stable header metadata (editor version and skeleton name) without
//! decoding or guessing project geometry.

use data_compression::{CodecLimits, Deflate};

/// Hard cap for the decompressed author-project envelope during probing.
const MAX_UNCOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;

/// Header metadata read from a Spine `.spine` Editor author project envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpineProjectMeta {
    /// Editor version string stored at the start of the decompressed payload (for example `3.8.7`).
    pub editor_version: String,
    /// Skeleton name stored immediately after the version header.
    pub skeleton_name: String,
    /// Size of the raw-DEFLATE `.spine` file.
    pub compressed_bytes: usize,
    /// Size of the decompressed Kryo project payload.
    pub uncompressed_bytes: usize,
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
    Some(SpineProjectMeta {
        editor_version,
        skeleton_name,
        compressed_bytes: bytes.len(),
        uncompressed_bytes: payload.len(),
    })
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

    #[test]
    fn rejects_non_project_and_malformed_envelopes() {
        assert!(inspect_spine_project(b"not a spine project").is_none());
        let mut bad = vec![0x0f, 0xb0, 0x20, 0xb0, 0x20];
        bad.extend_from_slice(b"3.8");
        bad.extend_from_slice(&[0x02, 0x01, 0x01, b'x' | 0x80]);
        assert!(inspect_spine_project(&stored(&bad)).is_none());
    }
}