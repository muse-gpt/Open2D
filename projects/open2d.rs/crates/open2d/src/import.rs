//! Native third-party 2D asset import (PSD/PSB, Spine JSON/`.skel`/`.atlas`, Live2D JSON family).
//!
//! Formats are identified by content (magic bytes, JSON contract fields, Spine binary
//! header), never by filename extension alone. Conversion produces an ordinary editable
//! [`Project`] (layers, bitmap assets, skeleton skinning, parameter tracks) plus a
//! structured [`ImportReport`] with honest F0–F5 levels, explicit losses, source
//! mappings, dependency status and animation manifests.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use data_binary_psd::PsdDecodeOptions;
use data_binary_spine::{parse as parse_skel, probe_version as probe_skel_version};
use data_text_live2d::{
    Cdi3, classify_live2d_json, parse_cdi3, parse_exp3, parse_model3, parse_motion3,
    parse_motionsync3, parse_physics3, parse_pose3, parse_userdata3,
};
use data_text_spine::model::{SpineAttachment, SpineMesh};
use data_text_spine::{AtlasPage, AtlasRegion, SpineAtlas, SpineSkeleton, parse_atlas};
use geometry::Affine2;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::model::{
    BitmapAsset, DarkKey, Element, FrameLabel, Layer, LayerDeformer, Mask, MaskKey, MeshDef, MeshDeformKey, MeshVertex, OpacityKey, OrderKey, ParametricDef,
    ParameterDef, ParameterTrack, ParameterTrackKey, Project, ProjectCreateOptions, TintKey, TimelineEvent,
    TrackInterpolation, Transform,
};
use crate::skeleton::{BoneDef, BoneWeight, SkeletonDef, SkeletonPoseKey};
use crate::spine_bake::{self, BakedDeformTrack, BakedPose, SpineRuntime};
use crate::spine_project;
use crate::{Open2dError, evaluate};

#[path = "import_json_atlas.rs"]
pub(crate) mod import_json_atlas;
#[path = "import_zip.rs"]
pub(crate) mod import_zip;
#[path = "import_db.rs"]
pub(crate) mod import_db;
#[path = "import_aseprite.rs"]
pub(crate) mod import_aseprite;
#[path = "import_anim_image.rs"]
pub(crate) mod import_anim_image;
#[path = "import_scml.rs"]
pub(crate) mod import_scml;
#[path = "import_plist.rs"]
pub(crate) mod import_plist;
#[path = "import_svg.rs"]
pub(crate) mod import_svg;
#[path = "import_krita.rs"]
pub(crate) mod import_krita;
#[path = "import_aseprite_json.rs"]
pub(crate) mod import_aseprite_json;
#[path = "import_lottie.rs"]
pub(crate) mod import_lottie;

use import_json_atlas::{
    import_texture_atlas_data, parse_json_atlas_value, parse_starling_xml,
};
use import_zip::ZipStore;

/// Input request shared by `project.importAsset`, `asset.probe` and the Rust API.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportAssetRequest {
    /// Filesystem path of the main asset; companion resources are resolved inside its directory, plus bounded direct
    /// ancestor directories for nested `.spine` editor projects whose runtime export sits one level above (no recursive traversal).
    #[serde(default)]
    pub path: Option<String>,
    /// Logical name of the main asset when passing in-memory bytes (also used for relative resource keys).
    #[serde(default)]
    pub name: Option<String>,
    /// Main file bytes encoded in standard or URL-safe base64 (padding optional).
    #[serde(default)]
    pub bytes_base64: Option<String>,
    /// Optional in-memory companion resources (`relative/path` -> base64), consulted before the filesystem.
    #[serde(default)]
    pub resources_base64: BTreeMap<String, String>,
    /// Strict mode: missing required textures/dependencies or unsupported target fails atomically with `Err` (never returns a half-converted project).
    #[serde(default)]
    pub strict: bool,
    /// Explicit `.atlas` path (relative to the main file's directory or root-relative key) for Spine imports.
    #[serde(default)]
    pub atlas_path: Option<String>,
    /// Member path inside a `.zip` (or `.ora`) bundle to import as the main asset; when omitted, a main asset is auto-selected from indexed entries without bulk-extracting the archive.
    #[serde(default)]
    pub entry: Option<String>,
    /// Spine animation name to bake onto the main component timeline (default: first animation).
    #[serde(default)]
    pub animation: Option<String>,
    /// Spine: when `animation` is omitted, bake every animation clip into one component timeline,
    /// concatenated in parsed skeleton order with `FrameLabel`s marking each clip; ignored when `animation` is set.
    #[serde(default)]
    pub all_animations: bool,
    /// Spine: import only the skeleton's static setup pose as a single-frame component (official
    /// setup-pose state); cannot be combined with `animation`, `allAnimations` or `durationFrames`.
    #[serde(default)]
    pub setup_pose: bool,
    /// Spine named skin to activate (default: the most complete skin by setup attachment coverage).
    #[serde(default)]
    pub skin: Option<String>,
    /// Spine named skins to bake as switchable layer variants (initial skin is `skin`, else the first entry).
    #[serde(default)]
    pub skins: Option<Vec<String>>,
    /// Target frame rate (default: Spine/Live2D source fps or 24 for PSD, 30 otherwise).
    #[serde(default)]
    pub fps: Option<u32>,
    /// Target duration in frames (default: derived from selected animation/motion duration).
    #[serde(default)]
    pub duration_frames: Option<u32>,
    /// Target canvas width override.
    #[serde(default)]
    pub width: Option<u32>,
    /// Target canvas height override.
    #[serde(default)]
    pub height: Option<u32>,
}

/// Content-based format probe result (never trusts the filename extension).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    /// Canonical format id, e.g. `psd`, `psb`, `spine-json`, `spine-skel`, `live2d-motion3`, `live2d-moc3`, `dragonbones-json`.
    pub format: String,
    /// Version string reported by the format (or `"unknown"`).
    pub format_version: String,
    /// Format family (`psd`, `spine`, `live2d`, `dragonbones`, `image`, `open2d`, `unknown`).
    pub family: String,
    /// Whether the bytes were positively recognized by magic/header/contract fields.
    pub confident: bool,
    /// Human-readable evidence and support scope note.
    pub detail: String,
}

/// One explicit loss, approximation or normalization applied during import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportLoss {
    /// Machine-readable loss category (e.g. `blend-mode-normalized`, `non-uniform-scale`, `deform-timeline-unmapped`).
    pub code: String,
    /// Source feature affected.
    pub feature: String,
    /// Source object locator (layer/bone/slot/curve name or path).
    pub source: String,
    /// Precise explanation of what Open2D did instead.
    pub detail: String,
}

/// Status of one F0–F5 acceptance level for this import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelReport {
    /// Level identifier (`F0`..`F5`).
    pub level: String,
    /// `achieved` or `not-achieved` for this import result.
    pub status: String,
    /// Level definition note (per-level scope caveats are listed in `ImportReport.notes` and `losses`).
    pub note: String,
}

/// Dependency presence status for external files referenced by the source asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyStatus {
    /// Dependency kind (`moc3`, `texture`, `motion3:Idle`, `atlas`, `texture-page`, `spine-atlas`, ...).
    pub kind: String,
    /// Source path of the dependency.
    pub path: String,
    /// `present`, `missing`, `embedded` or `not-imported`.
    pub status: String,
    /// Additional note (e.g. whether its content was parsed or only located).
    pub detail: String,
}

/// Animation manifest entry discovered in the source asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationInfo {
    /// Animation / motion group name.
    pub name: String,
    /// Duration in seconds (`0` when a motion group aggregates multiple files).
    pub duration_seconds: f64,
    /// Whether this animation was baked onto the imported main component timeline.
    pub imported: bool,
}

/// Structured report accompanying every imported project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    /// Canonical format id (`psd`, `psb`, `spine-json`, `spine-skel`, `spine-atlas`, `live2d-model3`, ...).
    pub format: String,
    /// Source format version string.
    pub format_version: String,
    /// Highest honest level claimed for the primary converted result (see `levels` for non-contiguous per-level detail).
    pub achieved_level: String,
    /// Per-level status for all six levels F0–F5.
    pub levels: Vec<LevelReport>,
    /// All losses, approximations and deliberately unimplemented source features.
    pub losses: Vec<ImportLoss>,
    /// Mapping from source locator (`psd:layer:0`, `spine:bone:root`, `live2d:param:ParamAngleX`) to Open2D id.
    pub source_map: BTreeMap<String, String>,
    /// External resource dependencies and presence status.
    pub dependencies: Vec<DependencyStatus>,
    /// All animations/motions discovered in source and which one was imported.
    pub animations: Vec<AnimationInfo>,
    /// Number of Open2D layers created on the root component.
    pub layers_created: usize,
    /// Number of parametric parameters created on the root component.
    pub parameters_created: usize,
    /// Number of bitmap assets embedded in the project.
    pub assets_created: usize,
    /// True when `Project.save` -> `Project.open` -> `evaluate` round-trip succeeded inside the importer.
    pub verified_roundtrip: bool,
    /// Additional coordinate mapping, origin placement and interpretation notes (including level scope caveats).
    pub notes: Vec<String>,
}

/// Result of importing one asset: a fresh editable project and its structured report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportAssetResult {
    /// Imported project (`open-2d.contract/v0`).
    pub project: Project,
    /// Honest level, loss, mapping and dependency report.
    pub report: ImportReport,
}

// ---------------------------------------------------------------------------
// Base64 (self-contained, no extra dependency)
// ---------------------------------------------------------------------------

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

fn decode_base64(text: &str) -> Result<Vec<u8>, Open2dError> {
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for byte in text.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let value = base64_value(byte)
            .ok_or_else(|| Open2dError::invalid_input(format!("invalid base64 byte 0x{byte:02x}")))?;
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

/// Encodes bytes as standard padded base64 (useful for hosts and tests building requests).
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let v = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((v >> 18) & 63) as usize] as char);
        out.push(TABLE[((v >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((v >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(v & 63) as usize] as char } else { '=' });
    }
    out
}

// ---------------------------------------------------------------------------
// Resource resolution (in-memory map first, then confined filesystem root)
// ---------------------------------------------------------------------------

struct ResourceLoader {
    root: Option<PathBuf>,
    resources: BTreeMap<String, Vec<u8>>,
    zip: Option<ZipStore>,
    zip_label: Option<String>,
}

impl ResourceLoader {
    fn new(request: &ImportAssetRequest) -> Result<Self, Open2dError> {
        let mut resources = BTreeMap::new();
        for (key, encoded) in &request.resources_base64 {
            let norm = normalize_rel(key).ok_or_else(|| {
                Open2dError::invalid_input(format!("resource key `{key}` escapes or is absolute"))
            })?;
            resources.insert(norm, decode_base64(encoded)?);
        }
        let mut zip: Option<ZipStore> = None;
        let mut zip_label: Option<String> = None;
        let root = match &request.path {
            Some(path) => {
                let canonical = std::fs::canonicalize(path).map_err(|error| {
                    Open2dError::invalid_input(format!("cannot canonicalize import path `{path}`: {error}"))
                })?;
                let is_file = canonical.is_file();
                let parent = if is_file { canonical.parent().map(Path::to_path_buf).unwrap_or_else(|| canonical.clone()) } else { canonical.clone() };
                if is_file
                    && let Ok(head) = std::fs::read(&canonical)
                    && import_zip::is_zip_magic(&head)
                {
                    let z = ZipStore::open(head)?;
                    zip_label = canonical.file_name().map(|s| s.to_string_lossy().into_owned());
                    zip = Some(z);
                    // A selected ZIP is a self-contained resource view: never let sibling files or
                    // folders in the archive's parent directory shadow or fill in missing members.
                    None
                } else {
                    Some(parent)
                }
            }
            None => None,
        };
        if zip.is_none()
            && let Some(encoded) = &request.bytes_base64
        {
            let bytes = decode_base64(encoded)?;
            if import_zip::is_zip_magic(&bytes) {
                zip_label = request.name.clone().or_else(|| Some("bundle.zip".to_owned()));
                zip = Some(ZipStore::open(bytes)?);
            }
        }
        Ok(Self { root, resources, zip, zip_label })
    }

    fn read_main(&self, request: &ImportAssetRequest) -> Result<(String, Vec<u8>, String), Open2dError> {
        if let Some(zip) = &self.zip {
            let key = if let Some(want) = &request.entry {
                if want.trim().is_empty() {
                    return Err(Open2dError::invalid_input("Import `entry` cannot be empty"));
                }
                zip.find_member(want).map(|idx| zip.norm_key(idx)).ok_or_else(|| {
                    Open2dError::invalid_input(format!("ZIP archive `{}` does not contain requested `entry` `{want}`", self.zip_label.as_deref().unwrap_or("bundle")))
                })?
            } else {
                pick_zip_main_entry(zip).ok_or_else(|| {
                    let spine_note = zip.norm_keys().into_iter()
                        .find(|key| key.to_ascii_lowercase().ends_with(".spine"))
                        .and_then(|key| zip.read_by_norm(&key).and_then(|bytes| spine_project::inspect_spine_project(&bytes)))
                        .map(|meta| format!(
                            "; found `.spine` editor author project (editor {}, skeleton `{}`, {} -> {} bytes) — export to Spine JSON or `.skel` in Spine Editor to import",
                            meta.editor_version, meta.skeleton_name, meta.compressed_bytes, meta.uncompressed_bytes
                        ))
                        .unwrap_or_default();
                    Open2dError::invalid_input(format!("ZIP archive `{}` contains no importable 2D asset member (supports Spine/DragonBones/PSD/ORA/still images inside ZIP; `.spine` editor project files are not runtime assets{spine_note})", self.zip_label.as_deref().unwrap_or("bundle")))
                })?
            };
            let bytes = zip.read_exact_norm(&key).map(|(_, b)| b).ok_or_else(|| {
                Open2dError::invalid_input(format!("Failed to decode ZIP member `{key}` (encrypted, unsafe path or exceeds decompression budget)"))
            })?;
            let dir = key.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
            let name = key.rsplit('/').next().unwrap_or(&key).to_owned();
            return Ok((name, bytes, dir));
        }
        if let Some(path) = &request.path {
            let meta = std::fs::metadata(path).map_err(|error| {
                Open2dError::invalid_input(format!("cannot stat import path `{path}`: {error}"))
            })?;
            if meta.is_dir() {
                return Err(Open2dError::invalid_input(format!("import path `{path}` is a directory, expected a file")));
            }
            let bytes = std::fs::read(path).map_err(|error| {
                Open2dError::invalid_input(format!("cannot read import file `{path}`: {error}"))
            })?;
            let name = Path::new(path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "asset".to_owned());
            return Ok((name, bytes, String::new()));
        }
        if let Some(encoded) = &request.bytes_base64 {
            let bytes = decode_base64(encoded)?;
            let name = request.name.clone().unwrap_or_else(|| "asset".to_owned());
            let dir = main_dir_rel(&name);
            return Ok((name, bytes, dir));
        }
        Err(Open2dError::invalid_input("importAsset requires `path` or (`name` + `bytesBase64`)"))
    }

    /// Resolves `rel` relative to `base_rel` (a root-relative directory path), confined to root.
    fn read_rel(&self, base_rel: &str, rel: &str) -> Option<(String, Vec<u8>)> {
        if rel.trim().is_empty() {
            return None;
        }
        let norm = resolve_under(base_rel, rel)?;
        if let Some(bytes) = self.resources.get(&norm) {
            return Some((norm, bytes.clone()));
        }
        if let Some(rel_only) = normalize_rel(rel)
            && let Some(bytes) = self.resources.get(&rel_only)
        {
            return Some((rel_only, bytes.clone()));
        }
        if let Some(root) = &self.root {
            let full = root.join(&norm);
            if full.is_file()
                && let Ok(bytes) = std::fs::read(&full)
            {
                return Some((norm, bytes));
            }
        }
        if let Some(zip) = &self.zip {
            if let Some(hit) = zip.read_exact_norm(&norm) {
                return Some(hit);
            }
            if let Some(rel_norm) = normalize_rel(rel)
                && let Some(hit) = zip.read_exact_norm(&rel_norm)
            {
                return Some(hit);
            }
        }
        None
    }

    /// Resolves `rel` under `base_rel`, preferring an exact path and then a unique ASCII
    /// case-insensitive match in in-memory resources, disk, or ZIP members. Spine exports made on
    /// Windows commonly mix letter case between the export stem, `.atlas`, and atlas page PNGs
    /// (`C072_00.SKEL` / `c072_00.png`), while ZIP member names remain case-sensitive. Ambiguous
    /// case-fold duplicates are rejected rather than guessed.
    fn read_rel_casefold(&self, base_rel: &str, rel: &str) -> Option<(String, Vec<u8>)> {
        if let Some(hit) = self.read_rel(base_rel, rel) {
            return Some(hit);
        }
        let norm = resolve_under(base_rel, rel)?;
        let wanted = norm.to_ascii_lowercase();
        let resource_hits: Vec<&String> = self.resources.keys().filter(|k| k.to_ascii_lowercase() == wanted).collect();
        if resource_hits.len() == 1 {
            let key = resource_hits[0];
            return self.resources.get(key).cloned().map(|bytes| (key.clone(), bytes));
        }
        if !resource_hits.is_empty() {
            return None;
        }
        if let Some(root) = &self.root {
            let (parent, file) = norm.rsplit_once('/').unwrap_or(("", norm.as_str()));
            let dir = if parent.is_empty() { root.clone() } else { root.join(parent) };
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut hits = Vec::new();
                for entry in entries.flatten() {
                    if entry.file_type().map(|ft| ft.is_file()).unwrap_or(false)
                        && entry.file_name().to_string_lossy().eq_ignore_ascii_case(file)
                    {
                        hits.push(entry.path());
                    }
                }
                if hits.len() == 1
                    && let Ok(bytes) = std::fs::read(&hits[0])
                {
                    let hit_rel = hits[0]
                        .strip_prefix(root)
                        .ok()
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or(norm.clone());
                    return Some((hit_rel, bytes));
                }
                if !hits.is_empty() {
                    return None;
                }
            }
        }
        if let Some(zip) = &self.zip {
            let mut keys: Vec<String> = zip.norm_keys().into_iter().filter(|k| k.to_ascii_lowercase() == wanted).collect();
            if keys.len() == 1 {
                let key = keys.remove(0);
                if let Some(hit) = zip.read_exact_norm(&key) {
                    return Some(hit);
                }
            }
        }
        None
    }

    fn exists_rel(&self, base_rel: &str, rel: &str) -> bool {
        self.read_rel(base_rel, rel).is_some()
    }

    /// Bounded filename lookup for companion textures that live outside the atlas directory
    /// (e.g. `<ch>/char.atlas` referencing `0目录/char.png`). Never escapes via `..` or absolute paths:
    /// `bare` must be a plain file name; disk traversal is depth- and budget-limited and skips symlinks.
    fn find_named_file(&self, file_name: &str) -> Option<(String, Vec<u8>)> {
        let bare = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
        if bare.is_empty() || bare == "." || bare == ".." || bare.contains(':') {
            return None;
        }
        for (k, v) in &self.resources {
            if k.rsplit('/').next() == Some(bare) {
                return Some((k.clone(), v.clone()));
            }
        }
        if let Some(zip) = &self.zip
            && let Some(hit) = zip.read_named(bare)
        {
            return Some(hit);
        }
        let root = self.root.as_ref()?;
        if let Some(hit) = find_named_under_dir(root, bare, 4) {
            return Some(hit);
        }
        if let Some(parent) = root.parent()
            && parent.parent().is_some()
        {
            if let Some(hit) = find_named_under_dir(parent, bare, 2) {
                return Some(hit);
            }
        }
        if let Some(hit) = find_named_under_dir_casefold(root, bare, 4) {
            return Some(hit);
        }
        if let Some(parent) = root.parent()
            && parent.parent().is_some()
            && let Some(hit) = find_named_under_dir_casefold(parent, bare, 2)
        {
            return Some(hit);
        }
        // Case-insensitive basename fallback for Windows-authored packages opened from ZIP or
        // in-memory resources (`C072_00.PNG` referenced as `c072_00.png`). Unique match only.
        let mut folded = self
            .resources
            .iter()
            .filter(|(k, _)| k.rsplit('/').next().is_some_and(|name| name.eq_ignore_ascii_case(bare)));
        if let Some((key, bytes)) = folded.next() {
            return folded.next().is_none().then(|| (key.clone(), bytes.clone()));
        }
        if let Some(zip) = &self.zip {
            let keys: Vec<String> = zip
                .norm_keys()
                .into_iter()
                .filter(|k| k.rsplit('/').next().is_some_and(|name| name.eq_ignore_ascii_case(bare)))
                .collect();
            if keys.len() == 1 {
                return zip.read_exact_norm(&keys[0]);
            }
        }
        None
    }

    /// Lists candidate companion files ending in `suffix` (bounded size/count) as `(norm_path, parent_dir, bytes)`.
    fn find_files_with_suffix(&self, suffix: &str, max_bytes: u64) -> Vec<(String, String, Vec<u8>)> {
        let mut out: Vec<(String, String, Vec<u8>)> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (k, v) in &self.resources {
            if k.ends_with(suffix) && (v.len() as u64) <= max_bytes {
                let dir = k.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
                seen.insert(k.clone());
                out.push((k.clone(), dir, v.clone()));
            }
        }
        if let Some(zip) = &self.zip {
            for key in zip.norm_keys() {
                if out.len() >= 512 { break; }
                if !key.ends_with(suffix) || seen.contains(&key) { continue; }
                if let Some(idx) = zip.find_member(&key)
                    && zip.member_uncompressed_size(idx) > max_bytes
                { continue; }
                if let Some((norm, bytes)) = zip.read_exact_norm(&key) {
                    let dir = norm.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
                    seen.insert(norm.clone());
                    out.push((norm, dir, bytes));
                }
            }
        }
        if let Some(root) = &self.root {
            let mut queue = std::collections::VecDeque::new();
            queue.push_back((root.clone(), 0usize));
            let mut visited = 0usize;
            while let Some((dir, depth)) = queue.pop_front() {
                if visited > 8000 || out.len() >= 512 { break; }
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                for entry in entries {
                    visited += 1;
                    if visited > 8000 || out.len() >= 512 { break; }
                    let Ok(entry) = entry else { continue };
                    let Ok(ft) = entry.file_type() else { continue };
                    if ft.is_symlink() { continue; }
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if ft.is_dir() {
                        if depth < 5 && !name.starts_with('.') && name != "node_modules" && name != "target" {
                            queue.push_back((entry.path(), depth + 1));
                        }
                    } else if ft.is_file() && name.ends_with(suffix) {
                        let full = entry.path();
                        let rel = full.strip_prefix(root).ok().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or(name.clone());
                        if seen.contains(&rel) { continue; }
                        if let Ok(meta) = entry.metadata()
                            && meta.len() <= max_bytes
                            && let Ok(bytes) = std::fs::read(&full)
                        {
                            let dir_s = rel.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
                            seen.insert(rel.clone());
                            out.push((rel, dir_s, bytes));
                        }
                    }
                }
            }
        }
        out
    }

    /// Creates a view rooted at an on-disk companion directory for project imports whose
    /// runtime export lives in an ancestor folder of the selected `.spine` file.
    fn rebased_disk_root(&self, root: PathBuf) -> Self {
        Self {
            root: Some(root),
            resources: self.resources.clone(),
            zip: None,
            zip_label: None,
        }
    }

    /// Lists bare file names directly inside `dir_rel` (in-memory resources, ZIP members, and disk).
    fn list_sibling_names(&self, dir_rel: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let norm_dir = dir_rel.trim_matches('/');
        for k in self.resources.keys() {
            let parent = k.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
            if parent == norm_dir {
                if let Some(b) = k.rsplit('/').next() { out.insert(b.to_owned()); }
            }
        }
        if let Some(zip) = &self.zip {
            for k in zip.norm_keys() {
                let parent = k.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                if parent == norm_dir {
                    if let Some(b) = k.rsplit('/').next() { out.insert(b.to_owned()); }
                }
            }
        }
        if let Some(root) = &self.root {
            let dir = if norm_dir.is_empty() { root.clone() } else { root.join(norm_dir) };
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    if entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                        out.insert(entry.file_name().to_string_lossy().into_owned());
                    }
                }
            }
        }
        out
    }

    /// Lists direct child directory names inside `dir_rel` (in-memory resources, ZIP members, and disk).
    fn list_child_dirs(&self, dir_rel: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let norm_dir = dir_rel.trim_matches('/');
        let prefix = if norm_dir.is_empty() { String::new() } else { format!("{norm_dir}/") };
        let mut collect = |key: &str| {
            let Some(rest) = key.strip_prefix(&prefix) else { return };
            if let Some((child, _)) = rest.split_once('/') {
                out.insert(child.to_owned());
            }
        };
        for k in self.resources.keys() {
            collect(k);
        }
        if let Some(zip) = &self.zip {
            for k in zip.norm_keys() {
                collect(&k);
            }
        }
        if let Some(root) = &self.root {
            let dir = if norm_dir.is_empty() { root.clone() } else { root.join(norm_dir) };
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let Ok(ft) = entry.file_type() else { continue };
                    if ft.is_symlink() || !ft.is_dir() { continue; }
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || name == "node_modules" || name == "target" {
                        continue;
                    }
                    out.insert(name);
                }
            }
        }
        out
    }
}

fn find_named_under_dir(start: &std::path::Path, bare: &str, max_depth: usize) -> Option<(String, Vec<u8>)> {
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((start.to_path_buf(), 0usize));
    let mut visited_dirs = 0usize;
    let mut visited_entries = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        visited_dirs += 1;
        if visited_dirs > 600 {
            return None;
        }
        let entries = std::fs::read_dir(&dir).ok()?;
        let mut subdirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries {
            visited_entries += 1;
            if visited_entries > 12000 {
                return None;
            }
            let Ok(entry) = entry else { continue };
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_dir() {
                if depth < max_depth && !name.starts_with('.') && name != "node_modules" && name != "target" {
                    subdirs.push(entry.path());
                }
            } else if ft.is_file() && name == bare {
                files.push(entry.path());
            }
        }
        files.sort();
        if let Some(found) = files.into_iter().next()
            && let Ok(bytes) = std::fs::read(&found)
        {
            return Some((found.to_string_lossy().replace('\\', "/"), bytes));
        }
        subdirs.sort();
        for sd in subdirs {
            queue.push_back((sd, depth + 1));
        }
    }
    None
}

/// Bounded recursive disk lookup for an ASCII case-insensitive basename. Unlike the exact lookup
/// above, multiple case-fold matches are ambiguous and return `None` rather than guessing the
/// first file. Used only after exact path/dir lookups fail (Windows-authored packages).
fn find_named_under_dir_casefold(start: &std::path::Path, bare: &str, max_depth: usize) -> Option<(String, Vec<u8>)> {
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((start.to_path_buf(), 0usize));
    let mut visited_dirs = 0usize;
    let mut visited_entries = 0usize;
    let mut found: Option<PathBuf> = None;
    while let Some((dir, depth)) = queue.pop_front() {
        visited_dirs += 1;
        if visited_dirs > 600 {
            return None;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut subdirs = Vec::new();
        for entry in entries {
            visited_entries += 1;
            if visited_entries > 12000 {
                return None;
            }
            let Ok(entry) = entry else { continue };
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_dir() {
                if depth < max_depth && !name.starts_with('.') && name != "node_modules" && name != "target" {
                    subdirs.push(entry.path());
                }
            } else if ft.is_file() && name.eq_ignore_ascii_case(bare) {
                if found.is_some() {
                    return None;
                }
                found = Some(entry.path());
            }
        }
        subdirs.sort();
        for sd in subdirs {
            queue.push_back((sd, depth + 1));
        }
    }
    let found = found?;
    let bytes = std::fs::read(&found).ok()?;
    Some((found.to_string_lossy().replace('\\', "/"), bytes))
}

fn normalize_rel(path: &str) -> Option<String> {
    resolve_under("", path)
}

fn resolve_under(base_rel: &str, rel: &str) -> Option<String> {
    if rel.starts_with('/') || rel.starts_with('\\') {
        return None;
    }
    let bytes = rel.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        return None;
    }
    let mut stack: Vec<String> = Vec::new();
    for part in base_rel.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            stack.pop()?;
        } else {
            stack.push(part.to_owned());
        }
    }
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            stack.pop()?;
        } else {
            stack.push(part.to_owned());
        }
    }
    Some(stack.join("/"))
}

fn main_dir_rel(name: &str) -> String {
    normalize_rel(name)
        .map(|n| n.rsplit_once('/').map(|(dir, _)| dir.to_owned()).unwrap_or_default())
        .unwrap_or_default()
}

fn replace_extension(name: &str, new_ext: &str) -> String {
    let dir = name.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    let base = name.rsplit_once('/').map(|(_, b)| b).unwrap_or(name);
    let mut stem = base;
    loop {
        let lower = stem.to_ascii_lowercase();
        let Some(suffix) = [".bytes", ".txt", ".json", ".skel"].into_iter().find(|suffix| lower.ends_with(suffix)) else {
            break;
        };
        stem = &stem[..stem.len() - suffix.len()];
    }
    format!("{dir}{stem}.{new_ext}")
}

// ---------------------------------------------------------------------------
// Content probing
// ---------------------------------------------------------------------------

fn spine_group(version: &str) -> &'static str {
    for group in ["3.5", "3.6", "3.7", "3.8", "4.0", "4.1", "4.2"] {
        if version.starts_with(group) {
            return match group {
                "3.5" => "3.5",
                "3.6" => "3.6",
                "3.7" => "3.7",
                "3.8" => "3.8",
                "4.0" => "4.0",
                "4.1" => "4.1",
                _ => "4.2",
            };
        }
    }
    "unknown"
}

fn spine_json_probe_report(value: &Value) -> Option<ProbeReport> {
    let is_spine = value.get("skeleton").and_then(Value::as_object).is_some()
        && (value.get("bones").is_some() || value.get("slots").is_some());
    if !is_spine {
        return None;
    }
    let version = value
        .get("skeleton")
        .and_then(|s| s.get("spine"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let group = spine_group(&version);
    Some(ProbeReport {
        format: "spine-json".to_owned(),
        format_version: version,
        family: "spine".to_owned(),
        confident: true,
        detail: format!("Spine JSON skeleton (`skeleton` + bones/slots), version group {group}"),
    })
}

fn probe_bytes(bytes: &[u8], name: &str) -> ProbeReport {
    probe_bytes_inner(bytes, name, 0)
}

/// Picks the archive's single `.spine` author project when it has a matching runtime companion
/// export (same file stem or header skeleton name, valid supported `.skel` or parseable Spine
/// JSON) anywhere in the ZIP. Multi-project archives stay ambiguous and keep the generic selection.
fn zip_spine_project_entry(zip: &ZipStore, keys: &[String]) -> Option<String> {
    let projects: Vec<&String> = keys
        .iter()
        .filter(|key| {
            let lower = key.to_ascii_lowercase();
            let base = lower.rsplit('/').next().unwrap_or(&lower);
            !base.starts_with('.') && !lower.contains("__macosx/") && base.ends_with(".spine")
        })
        .collect();
    if projects.len() != 1 {
        return None;
    }
    let project_key = projects[0];
    let bytes = zip.read_by_norm(project_key)?;
    let meta = spine_project::inspect_spine_project(&bytes)?;
    let stem = spine_project_companion_stem(project_key).to_ascii_lowercase();
    let skeleton = meta.skeleton_name.trim();
    let skeleton_lower = if skeleton.is_empty() || skeleton == "." || skeleton == ".." || skeleton.contains(['/', '\\', ':', '\0']) {
        String::new()
    } else {
        skeleton.to_ascii_lowercase()
    };
    let matches_stem = |base: &str, wanted: &str| {
        !wanted.is_empty()
            && [".skel", ".skel.bytes", ".json", ".json.txt"]
                .iter()
                .any(|suffix| base.len() == wanted.len() + suffix.len() && base.starts_with(wanted) && base.ends_with(suffix))
    };
    let parent_dir = |key: &str| key.rsplit_once('/').map(|(dir, _)| dir.to_owned()).unwrap_or_default();
    let current_dir = parent_dir(project_key);
    // All archive directory prefixes, used to derive the same bounded ZIP companion scopes as
    // `spine_project_companion_scopes` (current/ancestors, descendants, sibling export roots).
    let mut all_dirs: BTreeSet<String> = BTreeSet::new();
    all_dirs.insert(String::new());
    for key in keys {
        let mut dir = parent_dir(key);
        loop {
            all_dirs.insert(dir.clone());
            if dir.is_empty() {
                break;
            }
            dir = parent_dir(&dir);
        }
    }
    let mut scope_dirs: BTreeSet<String> = BTreeSet::new();
    let add_descendants = |root: &str, max_depth: usize, set: &mut BTreeSet<String>| {
        let prefix = if root.is_empty() { String::new() } else { format!("{root}/") };
        for dir in &all_dirs {
            if dir.is_empty() {
                continue;
            }
            let rel = match dir.strip_prefix(&prefix) {
                Some(rest) if !rest.is_empty() => rest,
                _ => continue,
            };
            if rel.split('/').count() <= max_depth {
                set.insert(dir.clone());
            }
        }
    };
    scope_dirs.insert(current_dir.clone());
    let mut ancestor = current_dir.clone();
    for _ in 0..3 {
        if ancestor.is_empty() {
            break;
        }
        let parent = parent_dir(&ancestor);
        ancestor = parent;
        scope_dirs.insert(ancestor.clone());
    }
    add_descendants(&current_dir, 3, &mut scope_dirs);
    let mut ancestor = current_dir.clone();
    let mut branch = ancestor.rsplit('/').next().unwrap_or("").to_owned();
    let mut depth = 0usize;
    loop {
        if ancestor.is_empty() {
            break;
        }
        let parent = parent_dir(&ancestor);
        ancestor = parent;
        depth += 1;
        if depth > 2 {
            break;
        }
        let prefix = if ancestor.is_empty() { String::new() } else { format!("{ancestor}/") };
        for dir in &all_dirs {
            let Some(rel) = dir.strip_prefix(&prefix) else { continue };
            if rel.is_empty() || rel.contains('/') || rel == branch {
                continue;
            }
            let sibling = if ancestor.is_empty() { rel.to_owned() } else { format!("{ancestor}/{rel}") };
            scope_dirs.insert(sibling.clone());
            add_descendants(&sibling, 2, &mut scope_dirs);
        }
        branch = ancestor.rsplit('/').next().unwrap_or("").to_owned();
    }
    // Same-stem / header-skeleton-name companion anywhere inside the bounded scopes wins.
    // If such a candidate exists but is malformed, keep it authoritative and never guess another rig.
    let mut any_same_stem_candidate = false;
    for key in keys {
        let lower = key.to_ascii_lowercase();
        let base = lower.rsplit('/').next().unwrap_or(&lower);
        if lower.contains("__macosx/") || base.ends_with(".spine") {
            continue;
        }
        if !matches_stem(base, &stem) && !matches_stem(base, &skeleton_lower) {
            continue;
        }
        if !scope_dirs.contains(&parent_dir(key)) {
            continue;
        }
        any_same_stem_candidate = true;
        let Some(candidate_bytes) = zip.read_by_norm(key) else { continue };
        if base.ends_with(".skel") || base.ends_with(".skel.bytes") {
            if let Some(version) = probe_skel_version(&candidate_bytes)
                && matches!(spine_group(&version), "3.7" | "4.0" | "4.1" | "4.2")
            {
                return Some(project_key.clone());
            }
        } else if (base.ends_with(".json") || base.ends_with(".json.txt"))
            && let Ok(text) = decode_spine_json_text(&candidate_bytes)
            && data_text_spine::json::parse_json(&text).is_ok()
        {
            return Some(project_key.clone());
        }
    }
    if any_same_stem_candidate {
        return None;
    }
    // Differently named export: only when every bounded scope together holds exactly one Spine
    // export stem, mirroring `load_spine_project_companion`'s unique-export fallback. Binary
    // stems count from their file header; JSON counts only when it parses as Spine JSON.
    let mut export_stems: BTreeSet<String> = BTreeSet::new();
    let mut valid_export = false;
    for key in keys {
        let lower = key.to_ascii_lowercase();
        let base = lower.rsplit('/').next().unwrap_or(&lower);
        if lower.contains("__macosx/") || base.starts_with('.') || base.ends_with(".spine") {
            continue;
        }
        if !scope_dirs.contains(&parent_dir(key)) {
            continue;
        }
        let Some(export_stem) = base
            .strip_suffix(".skel.bytes")
            .or_else(|| base.strip_suffix(".skel"))
            .or_else(|| base.strip_suffix(".json.txt"))
            .or_else(|| base.strip_suffix(".json"))
        else {
            continue;
        };
        let is_binary = base.ends_with(".skel") || base.ends_with(".skel.bytes");
        let Some(candidate_bytes) = zip.read_by_norm(key) else { continue };
        if is_binary {
            export_stems.insert(export_stem.to_owned());
            if let Some(version) = probe_skel_version(&candidate_bytes)
                && matches!(spine_group(&version), "3.7" | "4.0" | "4.1" | "4.2")
            {
                valid_export = true;
            }
        } else if let Ok(text) = decode_spine_json_text(&candidate_bytes)
            && data_text_spine::json::parse_json(&text).is_ok()
        {
            export_stems.insert(export_stem.to_owned());
            valid_export = true;
        }
    }
    if export_stems.len() == 1 && valid_export {
        return Some(project_key.clone());
    }
    None
}

fn pick_zip_main_entry(zip: &ZipStore) -> Option<String> {
    let keys = zip.norm_keys();
    if let Some(project_key) = zip_spine_project_entry(zip, &keys) {
        return Some(project_key);
    }
    // Auto-detect ORA `stack.xml` is handled by caller; pick best runtime asset entry.
    let mut scored: Vec<(u32, usize, String)> = Vec::new();
    for key in &keys {
        let lower = key.to_ascii_lowercase();
        let base = lower.rsplit('/').next().unwrap_or(&lower);
        if base.starts_with('.') || lower.contains("__macosx/") { continue; }
        if base.ends_with(".spine") || base.ends_with(".exe") || base.ends_with(".dll") { continue; }
        let depth_pen = (key.matches('/').count() as u32).min(10);
        let score = if base.ends_with(".skel") || base.ends_with(".skel.bytes") {
            20
        } else if base.ends_with(".ora") {
            5
        } else if base.ends_with("_ske.json") || base.ends_with("_ske.json.txt") {
            15
        } else if base.ends_with(".json") || base.ends_with(".json.txt") {
            let logical = base.strip_suffix(".txt").unwrap_or(base);
            if logical.ends_with("_tex.json") || logical.ends_with("_atlas.json")
                || logical.ends_with(".model3.json") || logical.ends_with(".motion3.json")
                || logical.ends_with(".exp3.json") || logical.ends_with(".cdi3.json")
                || logical.ends_with(".physics3.json") || logical.ends_with(".pose3.json")
                || logical.ends_with(".userdata3.json") || logical.ends_with(".motionsync3.json")
                || logical.ends_with("textureatlas.json")
            {
                95
            } else {
                50
            }
        } else if base.ends_with(".aseprite") || base.ends_with(".ase") {
            55
        } else if base.ends_with(".scml") {
            54
        } else if base.ends_with(".plist") {
            51
        } else if base.ends_with(".psd") || base.ends_with(".psb") {
            60
        } else if base.ends_with(".atlas") || base.ends_with(".atlas.txt") {
            85
        } else if base.ends_with(".png") || base.ends_with(".jpg") || base.ends_with(".jpeg") || base.ends_with(".bmp") {
            100
        } else {
            continue;
        };
        // Penalize deep texture/animation folders slightly so root/character JSON wins ties.
        let final_score = score + depth_pen;
        scored.push((final_score, key.len(), key.clone()));
    }
    scored.sort();

    // Inspect top JSON candidates by content to identify Spine JSON / DragonBones JSON accurately.
    let inspect_keys: Vec<(u32, String)> = scored.iter()
        .filter(|(score, _, k)| {
            let lower = k.to_ascii_lowercase();
            *score < 100 && (lower.ends_with(".json") || lower.ends_with(".json.txt"))
        })
        .take(40)
        .map(|(score, _, k)| (*score, k.clone()))
        .collect();
    let mut content_ranked: Vec<(u32, usize, String)> = Vec::new();
    for (_, key) in &inspect_keys {
        let Some(bytes) = zip.read_by_norm(key) else { continue };
        let probe = probe_bytes_inner(&bytes, key, 2);
        let content_rank = match probe.format.as_str() {
            "spine-json" => 10,
            "dragonbones-json" => 14,
            "live2d-model3" => 40,
            "open2d-project" | "texture-atlas-json" => continue,
            _ => continue,
        };
        let rank = content_rank + (key.matches('/').count() as u32).min(5);
        content_ranked.push((rank, key.len(), key.clone()));
    }
    content_ranked.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    if let Some(best) = content_ranked.into_iter().next() {
        // Derived Spine JSON (e.g. converted from `.skel` by a third-party tool) can carry
        // wrong attachment scales. When the same skeleton's supported `.skel` sits next to it
        // (same hash), the official runtime binary is the authoritative export.
        if let Some(skel_key) = same_skeleton_supported_skel(zip, &keys, &best.2) {
            return Some(skel_key);
        }
        return Some(best.2);
    }
    // No inspectable skeleton JSON matched: prefer named non-JSON assets (.skel/.ora/.psd), then first candidate.
    scored.iter().find(|(score, _, k)| {
        let lower = k.to_ascii_lowercase();
        *score < 100 && !lower.ends_with(".json") && !lower.ends_with(".json.txt")
    })
        .cloned()
        .or_else(|| scored.first().cloned())
        .map(|(_, _, k)| k)
}

fn same_skeleton_supported_skel(zip: &ZipStore, keys: &[String], json_key: &str) -> Option<String> {
    let json_bytes = zip.read_by_norm(json_key)?;
    let json_value: Value = serde_json::from_slice(&json_bytes).ok()?;
    let json_hash = json_value.get("skeleton")?.get("hash")?.as_str()?.trim().to_owned();
    if json_hash.is_empty() {
        return None;
    }
    let json_lower = json_key.to_ascii_lowercase();
    let base_json = json_lower.rsplit('/').next()?;
    let json_stem = base_json.strip_suffix(".json.txt").or_else(|| base_json.strip_suffix(".json"))?;
    let json_parent = json_key.rsplit_once('/').map(|(parent, _)| parent).unwrap_or("");
    let mut best: Option<(u8, usize, String)> = None;
    for key in keys {
        let lower = key.to_ascii_lowercase();
        let base = lower.rsplit('/').next().unwrap_or(&lower);
        let Some(stem) = base.strip_suffix(".skel.bytes").or_else(|| base.strip_suffix(".skel")) else {
            continue;
        };
        if stem != json_stem {
            continue;
        }
        let Some(bytes) = zip.read_by_norm(key) else { continue };
        let Some(version) = probe_skel_version(&bytes) else { continue };
        if !matches!(spine_group(&version), "3.7" | "4.0" | "4.1" | "4.2") {
            continue;
        }
        let Ok(skel) = parse_skel(&bytes) else { continue };
        if !spine_binary_hash_matches(&bytes, &version, &skel.hash, &json_hash) {
            continue;
        }
        let parent = key.rsplit_once('/').map(|(parent, _)| parent).unwrap_or("");
        let same_dir_rank = if parent == json_parent { 0 } else { 1 };
        let candidate_rank = (same_dir_rank, key.len(), key.clone());
        let better = match &best {
            Some((r0, r1, rk)) => (candidate_rank.0, candidate_rank.1, candidate_rank.2.as_str()) < (*r0, *r1, rk.as_str()),
            None => true,
        };
        if better {
            best = Some(candidate_rank);
        }
    }
    best.map(|(_, _, key)| key)
}

/// Compares a parsed `.skel` skeleton hash against the JSON `skeleton.hash` string.
///
/// Spine 3.x stores the same text hash in both exports. Spine 4.x stores two big-endian u32
/// hash words in the binary header while the JSON export stores the same 8 bytes as unpadded
/// base64 (for example binary `29d974c5 527d7423` <-> JSON `Kdl0xVJ9dCM`). The parser's
/// formatting of 4.x hash words is not the JSON encoding, so compare the raw header bytes.
fn spine_binary_hash_matches(bytes: &[u8], version: &str, parsed_hash: &str, json_hash: &str) -> bool {
    if parsed_hash.trim() == json_hash {
        return true;
    }
    if !version.starts_with("4.") || bytes.len() < 8 {
        return false;
    }
    let Ok(decoded) = decode_base64(json_hash) else { return false };
    if decoded.len() != 8 || bytes[..8] != decoded[..] {
        return false;
    }
    true
}

fn probe_zip_bytes(bytes: &[u8]) -> ProbeReport {
    let Ok(zip) = ZipStore::open(bytes.to_vec()) else {
        return ProbeReport {
            format: "zip-bundle".to_owned(),
            format_version: "unknown".to_owned(),
            family: "archive".to_owned(),
            confident: false,
            detail: "ZIP signature present but central directory could not be indexed".to_owned(),
        };
    };
    if zip.find_ora_stack_xml().is_some() {
        return ProbeReport {
            format: "ora".to_owned(),
            format_version: "0.0.1".to_owned(),
            family: "ora".to_owned(),
            confident: true,
            detail: "OpenRaster layered document detected inside ZIP archive (`stack.xml` present)".to_owned(),
        };
    }
    if import_krita::is_krita_zip(&zip) {
        let ver = import_krita::krita_version(&zip);
        return ProbeReport {
            format: "krita".to_owned(),
            format_version: ver.clone(),
            family: "krita".to_owned(),
            confident: true,
            detail: format!("Krita `.kra` layered document detected (`mimetype`=application/x-krita, maindoc version {ver}); native tile/LZF paint-layer importer"),
        };
    }
    if let Some(ver) = import_lottie::is_dotlottie_zip(&zip) {
        return ProbeReport {
            format: "dotlottie".to_owned(),
            format_version: ver,
            family: "lottie".to_owned(),
            confident: true,
            detail: "dotLottie bundle detected (`manifest.json` + `animations/*.json` in ZIP)".to_owned(),
        };
    }
    if let Some(key) = pick_zip_main_entry(&zip)
        && let Some(mbytes) = zip.read_by_norm(&key)
    {
        let inner = probe_bytes_inner(&mbytes, &key, 1);
        if inner.confident {
            return ProbeReport {
                format: inner.format,
                format_version: inner.format_version,
                family: inner.family,
                confident: true,
                detail: format!("ZIP bundle member `{key}`: {}", inner.detail),
            };
        }
    }
    ProbeReport {
        format: "zip-bundle".to_owned(),
        format_version: "zip".to_owned(),
        family: "archive".to_owned(),
        confident: true,
        detail: format!("ZIP bundle indexed ({} file members); pass `entry` to select a specific member", zip.norm_keys().len()),
    }
}

fn probe_bytes_inner(bytes: &[u8], name: &str, depth: u32) -> ProbeReport {
    if import_zip::is_zip_magic(bytes) {
        if depth == 0 {
            return probe_zip_bytes(bytes);
        }
        return ProbeReport {
            format: "zip-bundle".to_owned(),
            format_version: "zip".to_owned(),
            family: "archive".to_owned(),
            confident: true,
            detail: "Nested ZIP archive".to_owned(),
        };
    }
    if bytes.len() >= 26 && bytes.starts_with(b"8BPS") {
        let version = u16::from_be_bytes([bytes[4], bytes[5]]);
        if version == 1 || version == 2 {
            let format = if version == 2 { "psb" } else { "psd" };
            return ProbeReport {
                format: format.to_owned(),
                format_version: version.to_string(),
                family: "psd".to_owned(),
                confident: true,
                detail: format!("8BPS signature, version {version} ({format} layered document)"),
            };
        }
    }
    if import_anim_image::is_gif_bytes(bytes) {
        let ver = std::str::from_utf8(&bytes[3..6]).unwrap_or("89a").to_owned();
        return ProbeReport {
            format: "gif".to_owned(),
            format_version: ver,
            family: "gif".to_owned(),
            confident: true,
            detail: format!("GIF87a/GIF89a header signature ({name})"),
        };
    }
    if import_aseprite::is_aseprite_bytes(bytes) {
        let w = u16::from_le_bytes([bytes[8], bytes[9]]);
        let h = u16::from_le_bytes([bytes[10], bytes[11]]);
        let depth = u16::from_le_bytes([bytes[12], bytes[13]]);
        return ProbeReport {
            format: "aseprite".to_owned(),
            format_version: "1".to_owned(),
            family: "aseprite".to_owned(),
            confident: true,
            detail: format!("Aseprite header magic 0xA5E0 ({w}x{h}, {depth} bpp layered sprite); recognized by content, ignoring extension `{name}`"),
        };
    }
    if import_anim_image::is_apng_bytes(bytes) {
        return ProbeReport {
            format: "apng".to_owned(),
            format_version: "1.0".to_owned(),
            family: "apng".to_owned(),
            confident: true,
            detail: "PNG stream contains acTL animation control chunk (Animated PNG)".to_owned(),
        };
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return ProbeReport {
            format: "png".to_owned(),
            format_version: "1".to_owned(),
            family: "image".to_owned(),
            confident: true,
            detail: "PNG signature".to_owned(),
        };
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return ProbeReport {
            format: "jpeg".to_owned(),
            format_version: "1".to_owned(),
            family: "image".to_owned(),
            confident: true,
            detail: "JPEG SOI/APP marker".to_owned(),
        };
    }
    if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        return ProbeReport {
            format: "bmp".to_owned(),
            format_version: "windows-bmp".to_owned(),
            family: "image".to_owned(),
            confident: true,
            detail: "BMP bitmap `BM` file header signature".to_owned(),
        };
    }
    if bytes.starts_with(b"MOC3") {
        let version_byte = bytes.get(4).copied();
        return ProbeReport {
            format: "live2d-moc3".to_owned(),
            format_version: version_byte.map(|b| format!("moc3-byte-{b}")).unwrap_or_else(|| "moc3".to_owned()),
            family: "live2d".to_owned(),
            confident: true,
            detail: "MOC3 binary signature (compiled runtime model; F0 recognition in batch 1)".to_owned(),
        };
    }

    if (bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]))
        && let Ok(text) = decode_spine_json_text(bytes)
        && let Ok(value) = serde_json::from_str::<Value>(text.trim())
        && let Some(report) = spine_json_probe_report(&value)
    {
        return report;
    }

    if let Ok(text) = std::str::from_utf8(bytes) {
        let trimmed = text.trim_start_matches('\u{feff}').trim();
        if trimmed.starts_with('{')
            && let Ok(value) = serde_json::from_str::<Value>(trimmed)
        {
            if let Some(report) = spine_json_probe_report(&value) {
                return report;
            }
            let schema = value.get("schema").and_then(Value::as_str).unwrap_or("");
            if schema.starts_with("open-2d") {
                return ProbeReport {
                    format: "open2d-project".to_owned(),
                    format_version: schema.to_owned(),
                    family: "open2d".to_owned(),
                    confident: true,
                    detail: "Already a native Open2D project JSON; open it with Project.open".to_owned(),
                };
            }
            if let Some(kind) = classify_live2d_json(&value) {
                return ProbeReport {
                    format: format!("live2d-{kind}"),
                    format_version: value.get("Version").and_then(Value::as_f64).map(|v| v.to_string()).unwrap_or_else(|| "3".to_owned()),
                    family: "live2d".to_owned(),
                    confident: true,
                    detail: format!("Live2D Cubism public JSON family: {kind}"),
                };
            }
            if value.get("armature").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false) {
                let ver = value.get("version").map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())).unwrap_or_else(|| "5.x".to_owned());
                return ProbeReport {
                    format: "dragonbones-json".to_owned(),
                    format_version: ver,
                    family: "dragonbones".to_owned(),
                    confident: true,
                    detail: "DragonBones JSON armature detected (`armature` array); native armature/mesh/timeline importer enabled".to_owned(),
                };
            }
            if import_aseprite_json::is_aseprite_json(&value) {
                let version = value
                    .get("meta")
                    .and_then(|m| m.get("version"))
                    .and_then(Value::as_str)
                    .unwrap_or("1")
                    .to_owned();
                return ProbeReport {
                    format: "aseprite-json".to_owned(),
                    format_version: version.clone(),
                    family: "aseprite".to_owned(),
                    confident: true,
                    detail: format!("Aseprite exported sheet JSON detected (`frames` + `meta`, version {version}); native frame/tag timeline importer"),
                };
            }
            if import_lottie::looks_like_lottie(&value) {
                let version = import_lottie::lottie_version(&value);
                return ProbeReport {
                    format: "lottie".to_owned(),
                    format_version: version.clone(),
                    family: "lottie".to_owned(),
                    confident: true,
                    detail: format!("Lottie animation JSON detected (`layers` + `fr` + `w`/`h`/`ip`/`op`, v{version}); native evaluator + Boost media-svg rasterization"),
                };
            }
            if import_json_atlas::is_json_atlas(&value) {
                return ProbeReport {
                    format: "texture-atlas-json".to_owned(),
                    format_version: "1".to_owned(),
                    family: "texture-atlas".to_owned(),
                    confident: true,
                    detail: "Texture atlas JSON detected (`SubTexture` / `textureAtlas` / TexturePacker `frames`)".to_owned(),
                };
            }
        }
        if (trimmed.starts_with('<') || trimmed.starts_with("<?xml")) && import_scml::is_scml_bytes(bytes) {
            return ProbeReport {
                format: "spriter-scml".to_owned(),
                format_version: "1.0".to_owned(),
                family: "spriter".to_owned(),
                confident: true,
                detail: "Spriter SCML `<spriter_data>` skeletal animation XML detected".to_owned(),
            };
        }
        if (trimmed.starts_with('<') || trimmed.starts_with("<?xml")) && import_plist::is_plist_bytes(bytes) {
            return ProbeReport {
                format: "plist-atlas".to_owned(),
                format_version: "1.0".to_owned(),
                family: "texture-atlas".to_owned(),
                confident: true,
                detail: "TexturePacker XML plist (`<plist>` with `frames` dict) detected".to_owned(),
            };
        }
        if (trimmed.starts_with('<') || trimmed.starts_with("<?xml")) && import_svg::is_svg_bytes(bytes) {
            return ProbeReport {
                format: "svg".to_owned(),
                format_version: "1.1".to_owned(),
                family: "svg".to_owned(),
                confident: true,
                detail: "SVG vector document (`<svg>` root) detected; layered native media-svg import".to_owned(),
            };
        }
        if (trimmed.starts_with('<') || trimmed.starts_with("<?xml"))
            && let Some(Ok(atlas)) = parse_starling_xml(trimmed)
            && !atlas.regions.is_empty()
        {
            return ProbeReport {
                format: "starling-atlas".to_owned(),
                format_version: "starling".to_owned(),
                family: "texture-atlas".to_owned(),
                confident: true,
                detail: format!("Starling/Sparrow XML `<TextureAtlas>` detected with {} SubTexture regions", atlas.regions.len()),
            };
        }
        if looks_like_spine_atlas(trimmed) {
            return ProbeReport {
                format: "spine-atlas".to_owned(),
                format_version: "atlas1".to_owned(),
                family: "spine".to_owned(),
                confident: true,
                detail: "Spine `.atlas` page/region text layout detected".to_owned(),
            };
        }
    }

    if let Some(meta) = spine_project::inspect_spine_project(bytes) {
        return ProbeReport {
            format: "spine-project".to_owned(),
            format_version: meta.editor_version.clone(),
            family: "spine".to_owned(),
            confident: true,
            detail: format!(
                "Spine Editor `.spine` author project (raw-DEFLATE Kryo payload; editor {}, skeleton `{}`, {} compressed -> {} decompressed bytes). Native 3.8 bone records decoded: {}{}. Skin/attachment/animation decoding is not yet native; importAsset currently resolves a sibling/ZIP-companion runtime export (`.skel`/`.json` + `.atlas` + PNGs) for full rendering",
                meta.editor_version,
                meta.skeleton_name,
                meta.compressed_bytes,
                meta.uncompressed_bytes,
                meta.bones.len(),
                meta.bone_decode_error
                    .as_ref()
                    .map(|error| format!(" (bone decode failed: {error})"))
                    .unwrap_or_default()
            ),
        };
    }

    if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b
        && let Some(value) = import_lottie::gunzip_lottie(bytes)
    {
        let version = import_lottie::lottie_version(&value);
        return ProbeReport {
            format: "tgs".to_owned(),
            format_version: version.clone(),
            family: "lottie".to_owned(),
            confident: true,
            detail: format!("gzip-compressed Lottie JSON (Telegram animated sticker `.tgs`), Lottie v{version}; decompressed natively with Boost data-compression"),
        };
    }

    if let Some(version) = probe_skel_version(bytes) {
        let group = spine_group(&version);
        let supported = matches!(group, "3.7" | "4.0" | "4.1" | "4.2");
        return ProbeReport {
            format: "spine-skel".to_owned(),
            format_version: version.clone(),
            family: "spine".to_owned(),
            confident: true,
            detail: if supported {
                format!("Spine binary header version {version} (supported group {group}; recognized by header, ignoring extension `{name}`)")
            } else {
                format!("Spine binary header version {version} (group {group}; `.skel` binary parser supports 3.7/4.0/4.1/4.2, F0 only for {group})")
            },
        };
    }

    ProbeReport {
        format: "unknown".to_owned(),
        format_version: "unknown".to_owned(),
        family: "unknown".to_owned(),
        confident: false,
        detail: format!("Content of `{name}` matched none of PSD/PSB, PNG/JPEG, Spine JSON/`.skel`/`.atlas`, Live2D JSON/`.moc3` or DragonBones JSON"),
    }
}

fn looks_like_spine_atlas(text: &str) -> bool {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() || trimmed.starts_with('{') || trimmed.starts_with('[') {
        return false;
    }
    let mut lines = trimmed.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(first) = lines.next() else { return false };
    if first.contains(':') {
        return false;
    }
    let rest: Vec<&str> = lines.take(12).collect();
    rest.iter().any(|l| l.starts_with("size:"))
        || rest.iter().any(|l| l.starts_with("format:") || l.starts_with("filter:"))
        || (rest.iter().filter(|l| l.contains(':')).count() >= 2
            && rest.iter().any(|l| l.starts_with("bounds:") || l.starts_with("offsets:") || l.starts_with("xy:") || l.starts_with("rotate:") || l.starts_with("pma:")))
}

/// Probes an asset from disk or in-memory bytes purely by content.
pub fn probe_asset(request: &ImportAssetRequest) -> Result<ProbeReport, Open2dError> {
    let loader = ResourceLoader::new(request)?;
    if let Some(zip) = &loader.zip {
        if request.entry.is_none() && import_krita::is_krita_zip(zip) {
            let ver = import_krita::krita_version(zip);
            return Ok(ProbeReport {
                format: "krita".to_owned(),
                format_version: ver.clone(),
                family: "krita".to_owned(),
                confident: true,
                detail: format!("Krita `.kra` inside `{}` (mimetype=application/x-krita, maindoc version {ver})", loader.zip_label.as_deref().unwrap_or("bundle")),
            });
        }
        if request.entry.is_none()
            && let Some(ver) = import_lottie::is_dotlottie_zip(zip)
        {
            return Ok(ProbeReport {
                format: "dotlottie".to_owned(),
                format_version: ver,
                family: "lottie".to_owned(),
                confident: true,
                detail: format!("dotLottie bundle inside `{}` (`manifest.json` + `animations/*.json`)", loader.zip_label.as_deref().unwrap_or("bundle")),
            });
        }
        if request.entry.is_none() && zip.find_ora_stack_xml().is_some() {
            return Ok(ProbeReport {
                format: "ora".to_owned(),
                format_version: "0.0.1".to_owned(),
                family: "ora".to_owned(),
                confident: true,
                detail: format!("OpenRaster layered document inside `{}` (`stack.xml` present)", loader.zip_label.as_deref().unwrap_or("bundle")),
            });
        }
        let (name, bytes, _) = loader.read_main(request)?;
        let mut inner = probe_bytes(&bytes, &name);
        inner.detail = format!("ZIP member `{name}` (from `{}`): {}", loader.zip_label.as_deref().unwrap_or("bundle"), inner.detail);
        return Ok(inner);
    }
    let (name, bytes, _) = loader.read_main(request)?;
    Ok(probe_bytes(&bytes, &name))
}

// ---------------------------------------------------------------------------
// Level helpers & round-trip verification
// ---------------------------------------------------------------------------

fn levels_for(achieved: &[&str]) -> Vec<LevelReport> {
    let all = [
        ("F0", "格式识别、版本分组与依赖/动画清单"),
        ("F1", "静态图层、像素、网格几何与贴图还原"),
        ("F2", "原生骨骼或参数轨道表演（作用域见 notes/losses，不含外部专有运行时几何）"),
        ("F3", "可编辑 Open2D 图层、部件、骨骼网格与参数轨道"),
        ("F4", "Open2D 工程保存重开并逐帧求值闭环（本进程自验）"),
        ("F5", "交换交付回原播放器/引擎复验（本批不做，绝不声明）"),
    ];
    all.into_iter()
        .map(|(level, note)| LevelReport {
            level: level.to_owned(),
            status: if achieved.contains(&level) { "achieved" } else { "not-achieved" }.to_owned(),
            note: note.to_owned(),
        })
        .collect()
}

fn highest_level(achieved: &[&str]) -> String {
    ["F4", "F3", "F2", "F1", "F0"]
        .into_iter()
        .find(|l| achieved.contains(l))
        .unwrap_or("F0")
        .to_owned()
}

fn verify_roundtrip(project: &Project) -> Result<(), Open2dError> {
    let json = project.save()?;
    let reopened = Project::open(&json)?;
    evaluate(&reopened, 0)?;
    if reopened.duration_frames > 1 {
        evaluate(&reopened, reopened.duration_frames / 2)?;
        evaluate(&reopened, reopened.duration_frames - 1)?;
    }
    Ok(())
}

fn new_project(name: &str, width: u32, height: u32, fps: u32, duration_frames: u32, loops: bool) -> Result<Project, Open2dError> {
    Project::create(ProjectCreateOptions {
        name: name.to_owned(),
        width: width.max(1),
        height: height.max(1),
        fps: fps.clamp(1, 120),
        duration_frames: duration_frames.max(1),
        loops,
    })
}

fn add_loss(losses: &mut Vec<ImportLoss>, code: &str, feature: &str, source: &str, detail: impl Into<String>) {
    losses.push(ImportLoss {
        code: code.to_owned(),
        feature: feature.to_owned(),
        source: source.to_owned(),
        detail: detail.into(),
    });
}

fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), Open2dError> {
    let decoded = media_image::decode_png(bytes, media_image::DecodeLimits::pixel_budget(64 * 1024 * 1024))
        .map_err(|error| Open2dError::invalid_input(format!("PNG texture decode failed: {error}")))?;
    Ok((decoded.bitmap.width, decoded.bitmap.height, decoded.bitmap.rgba))
}

fn unpremultiply_rgba(rgba: &mut [u8]) {
    for pixel in rgba.chunks_exact_mut(4) {
        let a = u32::from(pixel[3]);
        if a > 0 && a < 255 {
            for c in &mut pixel[0..3] {
                *c = ((u32::from(*c) * 255).div_ceil(a)).min(255) as u8;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Imports a third-party 2D asset by content into a fresh editable Open2D [`Project`].
///
/// Never mutates an existing project: failures return `Err` before any result is produced,
/// so strict mode is inherently atomic.
pub fn import_asset(request: &ImportAssetRequest) -> Result<ImportAssetResult, Open2dError> {
    let loader = ResourceLoader::new(request)?;
    if let Some(zip) = &loader.zip {
        if request.entry.is_none() && import_krita::is_krita_zip(zip) {
            let mut res = import_krita::import_krita(&loader, loader.zip_label.as_deref().unwrap_or("image.kra"), request)?;
            res.report.notes.push(format!(
                "Krita document read directly from ZIP `{}` via central-directory indexing (layers/tile streams decoded on demand)",
                loader.zip_label.as_deref().unwrap_or("bundle")
            ));
            return Ok(res);
        }
        if request.entry.is_none()
            && let Some(_ver) = import_lottie::is_dotlottie_zip(zip)
        {
            let mut res = import_lottie::import_dotlottie(&loader, request)?;
            res.report.dependencies.push(DependencyStatus {
                kind: "source-archive".to_owned(),
                path: loader.zip_label.clone().unwrap_or_else(|| "animation.lottie".to_owned()),
                status: "embedded-member-imported".to_owned(),
                detail: "dotLottie bundle read directly from ZIP central directory without extraction".to_owned(),
            });
            return Ok(res);
        }
        if request.entry.is_none() && zip.find_ora_stack_xml().is_some() {
            let mut ora_res = import_zip::import_ora(&loader, loader.zip_label.as_deref().unwrap_or("openraster.ora"), request)?;
            ora_res.report.notes.push(format!("OpenRaster document read directly from ZIP `{}` without disk extraction", loader.zip_label.as_deref().unwrap_or("bundle")));
            return Ok(ora_res);
        }
    }
    let (name, bytes, main_dir) = loader.read_main(request)?;
    let probe = probe_bytes(&bytes, &name);
    let from_zip_note = loader.zip.as_ref().map(|zip| {
        let dir_part = if main_dir.is_empty() { String::new() } else { format!("{main_dir}/") };
        let member_key = format!("{dir_part}{name}");
        DependencyStatus {
            kind: "source-archive".to_owned(),
            path: loader.zip_label.clone().unwrap_or_else(|| "bundle.zip".to_owned()),
            status: "embedded-member-imported".to_owned(),
            detail: format!("Main asset imported from ZIP member `{member_key}` (members decompressed on demand from central directory; {} accessible file members)", zip.norm_keys().len()),
        }
    });
    let result = match probe.format.as_str() {
        "psd" | "psb" => import_psd(&bytes, &name, &probe, request),
        "png" => {
            if let Some(seq) = try_import_png_sequence(&bytes, &name, &main_dir, &loader, request)? {
                Ok(seq)
            } else {
                import_still_image(&bytes, &name, &probe, request)
            }
        }
        "jpeg" | "bmp" => import_still_image(&bytes, &name, &probe, request),
        "spine-project" => import_spine_project(&bytes, &name, &main_dir, &loader, &probe, request),
        "spine-json" => {
            let text = decode_spine_json_text(&bytes)?;
            let skel = data_text_spine::json::parse_json(&text)
                .map_err(|error| Open2dError::invalid_input(format!("Spine JSON parse failed: {error}")))?;
            import_spine(skel, &name, &main_dir, "spine-json", &loader, request, &[])
        }
        "spine-skel" => {
            let group = spine_group(&probe.format_version);
            if !matches!(group, "3.7" | "4.0" | "4.1" | "4.2") {
                if request.strict {
                    return Err(Open2dError::invalid_input(format!(
                        "Spine `.skel` version {} (group {group}) is not supported by the 3.7/4.0/4.1/4.2 binary parser",
                        probe.format_version
                    )));
                }
                let mut project = new_project(&name, request.width.unwrap_or(1024), request.height.unwrap_or(1024), request.fps.unwrap_or(30), 1, false)?;
                project.name = name.clone();
                let mut losses = Vec::new();
                add_loss(
                    &mut losses,
                    "spine-binary-version-unsupported",
                    "Spine binary 3.x",
                    &probe.format_version,
                    format!("Version group {group} identified by content; batch 1 native `.skel` parser supports 3.7/4.0/4.1/4.2. Use Spine JSON export or upgrade."),
                );
                let achieved = ["F0"];
                return Ok(ImportAssetResult {
                    project,
                    report: ImportReport {
                        format: "spine-skel".to_owned(),
                        format_version: probe.format_version,
                        achieved_level: "F0".to_owned(),
                        levels: levels_for(&achieved),
                        losses,
                        source_map: BTreeMap::new(),
                        dependencies: Vec::new(),
                        animations: Vec::new(),
                        layers_created: 0,
                        parameters_created: 0,
                        assets_created: 0,
                        verified_roundtrip: false,
                        notes: vec![format!("Spine binary version group {group}; F0 recognition only")],
                    },
                });
            }
            let skel = parse_skel(&bytes)
                .map_err(|error| Open2dError::invalid_input(format!("Spine `.skel` parse failed (group {group}): {error}")))?;
            import_spine(skel, &name, &main_dir, "spine-skel", &loader, request, &[])
        }
        "spine-atlas" => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|error| Open2dError::invalid_input(format!("Spine atlas is not UTF-8: {error}")))?;
            import_standalone_atlas(text, &name, &main_dir, &loader, request)
        }
        "live2d-model3" => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|error| Open2dError::invalid_input(format!("model3.json is not UTF-8: {error}")))?;
            import_live2d_model3(text, &name, &main_dir, &loader, request)
        }
        "live2d-moc3" => import_live2d_moc3(&bytes, &name, request),
        format if format.starts_with("live2d-") => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|error| Open2dError::invalid_input(format!("Live2D JSON is not UTF-8: {error}")))?;
            let kind = format.strip_prefix("live2d-").unwrap_or("unknown");
            import_live2d_sidecar(kind, text, &name, request)
        }
        "aseprite" => import_aseprite::import_aseprite(&bytes, &name, &probe, request),
        "gif" => import_anim_image::import_gif(&bytes, &name, &probe, request),
        "apng" => import_anim_image::import_apng(&bytes, &name, &probe, request),
        "dragonbones-json" => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|error| Open2dError::invalid_input(format!("DragonBones JSON is not UTF-8: {error}")))?;
            let val: Value = serde_json::from_str(text)
                .map_err(|error| Open2dError::invalid_input(format!("DragonBones JSON parse failed: {error}")))?;
            import_db::import_dragonbones(&val, &name, &main_dir, &loader, request)
        }
        "texture-atlas-json" => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|error| Open2dError::invalid_input(format!("Texture atlas JSON is not UTF-8: {error}")))?;
            let val: Value = serde_json::from_str(text)
                .map_err(|error| Open2dError::invalid_input(format!("Texture atlas JSON parse failed: {error}")))?;
            match parse_json_atlas_value(&val) {
                Some(Ok(atlas)) => import_texture_atlas_data(&atlas, &name, &main_dir, "texture-atlas-json", &loader, request),
                Some(Err(e)) => Err(Open2dError::invalid_input(format!("Texture atlas JSON region error: {e}"))),
                None => Err(Open2dError::invalid_input("Texture atlas JSON has no valid SubTexture/frame regions")),
            }
        }
        "spriter-scml" => import_scml::import_scml(&bytes, &name, &main_dir, &loader, request),
        "plist-atlas" => import_plist::import_plist_atlas(&bytes, &name, &main_dir, &loader, request),
        "svg" => import_svg::import_svg(&bytes, &name, &main_dir, &loader, request),
        "krita" => import_krita::import_krita(&loader, &name, request),
        "dotlottie" => import_lottie::import_dotlottie(&loader, request),
        "aseprite-json" => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|error| Open2dError::invalid_input(format!("Aseprite JSON is not UTF-8: {error}")))?;
            let val: Value = serde_json::from_str(text.trim_start_matches('\u{feff}').trim())
                .map_err(|error| Open2dError::invalid_input(format!("Aseprite JSON parse failed: {error}")))?;
            import_aseprite_json::import_aseprite_json(&val, &name, &main_dir, &loader, request)
        }
        "lottie" => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|error| Open2dError::invalid_input(format!("Lottie JSON is not UTF-8: {error}")))?;
            let val: Value = serde_json::from_str(text.trim_start_matches('\u{feff}').trim())
                .map_err(|error| Open2dError::invalid_input(format!("Lottie JSON parse failed: {error}")))?;
            import_lottie::import_lottie_value(&val, "lottie", &probe.format_version, &name, &main_dir, &loader, request, Vec::new(), Vec::new())
        }
        "tgs" => {
            let val = import_lottie::gunzip_lottie(&bytes).ok_or_else(|| {
                Open2dError::invalid_input("gzip content is not a Lottie animation JSON (`.tgs`)")
            })?;
            let version = import_lottie::lottie_version(&val);
            import_lottie::import_lottie_value(
                &val,
                "tgs",
                &version,
                &name,
                &main_dir,
                &loader,
                request,
                vec!["Telegram animated sticker (`.tgs`): gzip payload decompressed natively with Boost `data-compression` and parsed as Lottie JSON".to_owned()],
                Vec::new(),
            )
        }
        "starling-atlas" => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|error| Open2dError::invalid_input(format!("Starling XML is not UTF-8: {error}")))?;
            match parse_starling_xml(text) {
                Some(Ok(atlas)) => import_texture_atlas_data(&atlas, &name, &main_dir, "starling-atlas", &loader, request),
                Some(Err(e)) => Err(Open2dError::invalid_input(format!("Starling XML parse failed: {e}"))),
                None => Err(Open2dError::invalid_input("Not a Starling `<TextureAtlas>` XML document")),
            }
        }
        "ora" => {
            if loader.zip.is_some() {
                import_zip::import_ora(&loader, &name, request)
            } else if import_zip::is_zip_magic(&bytes) {
                let owned_loader = ResourceLoader { root: None, resources: BTreeMap::new(), zip: Some(ZipStore::open(bytes.clone())?), zip_label: Some(name.clone()) };
                import_zip::import_ora(&owned_loader, &name, request)
            } else {
                Err(Open2dError::invalid_input("ORA OpenRaster document must be a ZIP container with stack.xml"))
            }
        }
        "open2d-project" => Err(Open2dError::invalid_input(
            "Input is already a native Open2D project JSON; use Project.open() instead of importAsset()",
        )),
        other => Err(Open2dError::invalid_input(format!(
            "Unsupported or unrecognized content for `{name}` (detected `{other}`). Supported: PSD/PSB, PNG/JPEG/BMP stills, PNG sequences, GIF/APNG animations, Aseprite `.aseprite`/`.ase` and Aseprite JSON sheets, Krita `.kra`, Lottie JSON / dotLottie `.lottie` / Telegram `.tgs`, Spine JSON/`.skel` (3.5/3.6/3.7/4.0/4.1/4.2) & `.atlas`, DragonBones JSON armatures, Spriter `.scml`, ORA OpenRaster, Starling/Sparrow XML & TexturePacker JSON/plist texture atlases, SVG (layered native media-svg), Live2D JSON family, and `.zip` asset bundles containing them. Extension is ignored."
        ))),
    };
    let mut result = result?;
    if let Some(dep) = from_zip_note {
        if result.report.format != "ora" {
            result.report.dependencies.push(dep);
        }
        result.report.notes.push("ZIP bundle main asset imported via Boost `data-binary-zip` central-directory index with lazy per-member decompression (no full-archive extraction to disk); pass `entry` to import a different member".to_owned());
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// PSD / PSB import
// ---------------------------------------------------------------------------

fn ancestor_opacity(layers: &[data_binary_psd::PsdLayer], mut parent: Option<usize>) -> f32 {
    let mut factor = 1.0_f32;
    while let Some(index) = parent {
        if let Some(group) = layers.get(index) {
            factor *= f32::from(group.opacity) / 255.0;
            parent = group.parent;
        } else {
            break;
        }
    }
    factor
}

fn import_psd(bytes: &[u8], name: &str, probe: &ProbeReport, request: &ImportAssetRequest) -> Result<ImportAssetResult, Open2dError> {
    let doc = data_binary_psd::parse(
        bytes,
        &PsdDecodeOptions { decode_composite: false, ..PsdDecodeOptions::default() },
    )
    .map_err(|error| Open2dError::invalid_input(format!("PSD/PSB parse failed: {error}")))?;
    let width = request.width.unwrap_or(doc.width).max(1);
    let height = request.height.unwrap_or(doc.height).max(1);
    let fps = request.fps.unwrap_or(24).clamp(1, 120);
    let duration_frames = request.duration_frames.unwrap_or(1).max(1);
    let mut project = new_project(name, width, height, fps, duration_frames, false)?;
    project.name = name.to_owned();

    let mut report = ImportReport {
        format: probe.format.clone(),
        format_version: probe.format_version.clone(),
        achieved_level: "F4".to_owned(),
        levels: levels_for(&["F0", "F1", "F3", "F4"]),
        losses: Vec::new(),
        source_map: BTreeMap::new(),
        dependencies: vec![DependencyStatus {
            kind: "source-document".to_owned(),
            path: name.to_owned(),
            status: "embedded".to_owned(),
            detail: "Layer pixels and masks decoded natively and embedded as RGBA bitmap assets".to_owned(),
        }],
        animations: Vec::new(),
        layers_created: 0,
        parameters_created: 0,
        assets_created: 0,
        verified_roundtrip: false,
        notes: vec![format!("PSD/PSB layer order is bottom-to-top (Open2D `order` ascending), canvas {}x{}, depth {} bit, colorMode {}", doc.width, doc.height, doc.depth, doc.color_mode)],
    };

    let mut order_counter = 0i32;
    let mut group_count = 0usize;
    let mut mask_baked_count = 0usize;
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);

    for (i, layer) in doc.layers.iter().enumerate() {
        if layer.is_group {
            group_count += 1;
            continue;
        }
        let Some(pixels) = &layer.pixels else { continue };
        if layer.width == 0 || layer.height == 0 {
            continue;
        }
        let mask_active = layer.mask.is_some() && !layer.mask_disabled;
        let rgba = if mask_active {
            mask_baked_count += 1;
            layer.masked_rgba().unwrap_or_else(|| pixels.rgba.clone())
        } else {
            pixels.rgba.clone()
        };
        if rgba.len() != (layer.width as usize) * (layer.height as usize) * 4 {
            return Err(Open2dError::internal(format!("PSD layer {} decoded RGBA length mismatch", layer.index)));
        }
        let group_opacity = ancestor_opacity(&doc.layers, layer.parent);
        let opacity = (f32::from(layer.opacity) / 255.0 * group_opacity).clamp(0.0, 1.0);
        let visible = doc.effective_visible(i);

        let layer_id = format!("psd-layer-{}", order_counter);
        let elem_id = format!("psd-elem-{}", order_counter);
        let asset_id = format!("psd-asset-{}", order_counter);
        let blend = layer.blend_mode.trim();

        if !blend.is_empty() && blend != "norm" {
            add_loss(
                &mut report.losses,
                "blend-mode-normalized",
                "PSD blend mode",
                &layer.name,
                format!("Source blend key `{}` approximated by Open2D normal alpha compositing", layer.blend_mode),
            );
        }
        if layer.clipping {
            add_loss(
                &mut report.losses,
                "clipping-mask-flattened",
                "PSD clipping mask",
                &layer.name,
                "Clipping mask relationship is not mapped to Open2D Mask; layer alpha preserved",
            );
        }
        if mask_active {
            add_loss(
                &mut report.losses,
                "layer-mask-baked",
                "PSD user layer mask",
                &layer.name,
                "User mask multiplied into layer alpha (baked to RGBA), mask no longer separately editable",
            );
        }

        let frames = vec![Some(elem_id.clone()); duration_frames as usize];
        report.source_map.insert(format!("psd:layer:{}", layer.index), layer_id.clone());
        report.source_map.insert(format!("psd:layer-name:{}", layer.name), layer_id.clone());

        project.assets.push(BitmapAsset {
            id: asset_id.clone(),
            width: layer.width,
            height: layer.height,
            rgba,
        });
        project.components[root_index].elements.push(Element::Bitmap {
            id: elem_id.clone(),
            asset: asset_id,
            x: layer.left as f32,
            y: layer.top as f32,
            width: layer.width as f32,
            height: layer.height as f32,
        });
        project.components[root_index].layers.push(Layer { opacity_keys: Vec::new(), blend: "normal".to_owned(), order_keys: Vec::new(), tint: [1.0, 1.0, 1.0], tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
            id: layer_id,
            name: layer.name.clone(),
            order: order_counter,
            frames,
            transform: Transform::default(),
            opacity,
            tween: None,
            mask: None,
            mask_space: "layer".to_owned(),
            mask_keys: Vec::new(),
            binding: None,
            visible,
            deformers: Vec::new(),
            secondary: false,
            skin: None,
        });
        order_counter += 1;
    }

    if group_count > 0 {
        add_loss(
            &mut report.losses,
            "psd-groups-flattened",
            "PSD group hierarchy",
            "groups",
            format!("{group_count} group folders flattened to flat layers; group visibility and opacity folded into children"),
        );
    }
    if mask_baked_count > 0 {
        report.notes.push(format!("{mask_baked_count} user layer mask(s) baked to alpha at import time"));
    }
    let root_layers = project.components[root_index].layers.len();
    if root_layers == 0 {
        if request.strict {
            return Err(Open2dError::invalid_input("PSD contains no renderable pixel layers"));
        }
        add_loss(&mut report.losses, "psd-no-visible-pixels", "PSD pixels", name, "No non-group pixel layer had non-empty pixels");
    }

    report.layers_created = root_layers;
    report.assets_created = project.assets.len();
    verify_roundtrip(&project)?;
    report.verified_roundtrip = true;
    Ok(ImportAssetResult { project, report })
}

// ---------------------------------------------------------------------------
// Single still image import
// ---------------------------------------------------------------------------

fn import_still_image(bytes: &[u8], name: &str, probe: &ProbeReport, request: &ImportAssetRequest) -> Result<ImportAssetResult, Open2dError> {
    let (w, h, rgba) = import_json_atlas::decode_still_bytes(bytes)
        .map_err(Open2dError::invalid_input)?;
    let width = request.width.unwrap_or(w).max(1);
    let height = request.height.unwrap_or(h).max(1);
    let fps = request.fps.unwrap_or(24).clamp(1, 120);
    let duration_frames = request.duration_frames.unwrap_or(1).max(1);
    let mut project = new_project(name, width, height, fps, duration_frames, false)?;
    project.name = name.to_owned();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    project.assets.push(BitmapAsset { id: "img-asset-0".to_owned(), width: w, height: h, rgba });
    project.components[root_index].elements.push(Element::Bitmap {
        id: "img-elem-0".to_owned(),
        asset: "img-asset-0".to_owned(),
        x: 0.0,
        y: 0.0,
        width: w as f32,
        height: h as f32,
    });
    project.components[root_index].layers.push(Layer { opacity_keys: Vec::new(), blend: "normal".to_owned(), order_keys: Vec::new(), tint: [1.0, 1.0, 1.0], tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
        id: "img-layer-0".to_owned(),
        name: name.to_owned(),
        order: 0,
        frames: vec![Some("img-elem-0".to_owned()); duration_frames as usize],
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
    let mut source_map = BTreeMap::new();
    source_map.insert(format!("image:{name}"), "img-layer-0".to_owned());
    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: probe.format.clone(),
            format_version: probe.format_version.clone(),
            achieved_level: "F4".to_owned(),
            levels: levels_for(&["F0", "F1", "F3", "F4"]),
            losses: Vec::new(),
            source_map,
            dependencies: Vec::new(),
            animations: Vec::new(),
            layers_created: 1,
            parameters_created: 0,
            assets_created: 1,
            verified_roundtrip: true,
            notes: vec![format!("Decoded still image {}x{} placed at canvas origin (0,0)", w, h)],
        },
    })
}

fn split_png_sequence_stem(stem: &str) -> Option<(&str, &str)> {
    let bytes = stem.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1].is_ascii_digit() {
        end -= 1;
    }
    if end == bytes.len() {
        return None;
    }
    let digits = &stem[end..];
    let prefix = &stem[..end];
    if digits.len() > 9 {
        return None;
    }
    Some((prefix, digits))
}

fn try_import_png_sequence(
    main_bytes: &[u8],
    name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<Option<ImportAssetResult>, Open2dError> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = base.strip_suffix(".png").or_else(|| base.strip_suffix(".PNG")).unwrap_or(base);
    let Some((prefix, digits)) = split_png_sequence_stem(stem) else { return Ok(None); };
    let digit_len = digits.len();

    let mut found: Vec<(u32, String)> = Vec::new();
    for fname in loader.list_sibling_names(main_dir) {
        let lower = fname.to_ascii_lowercase();
        if !lower.ends_with(".png") { continue; }
        let fstem = &fname[..fname.len() - 4];
        if !fstem.starts_with(prefix) { continue; }
        let mid = &fstem[prefix.len()..];
        if mid.len() != digit_len || mid.is_empty() || !mid.bytes().all(|b| b.is_ascii_digit()) { continue; }
        if let Ok(num) = mid.parse::<u32>() {
            found.push((num, fname));
        }
    }
    found.sort_by_key(|(n, _)| *n);
    found.dedup_by_key(|(n, _)| *n);
    if found.len() < 2 {
        return Ok(None);
    }

    // Include the requested main bytes if it is not already present by exact name (e.g. bytesBase64 with custom name).
    let mut frames_data: Vec<(String, u32, u32, Vec<u8>)> = Vec::new();
    let mut skipped = 0usize;
    for (num, fname) in &found {
        let loaded = if fname == base {
            Some((fname.clone(), main_bytes.to_vec()))
        } else {
            loader.read_rel(main_dir, fname)
        };
        let Some((_, bytes)) = loaded else {
            skipped += 1;
            continue;
        };
        let Ok((w, h, rgba)) = decode_png_rgba(&bytes) else {
            if request.strict {
                return Err(Open2dError::invalid_input(format!("Strict PNG sequence import: frame `{fname}` failed PNG decode")));
            }
            skipped += 1;
            continue;
        };
        let _ = num;
        frames_data.push((fname.clone(), w, h, rgba));
    }
    if frames_data.len() < 2 {
        return Ok(None);
    }

    let max_w = frames_data.iter().map(|(_, w, _, _)| *w).max().unwrap_or(64);
    let max_h = frames_data.iter().map(|(_, _, h, _)| *h).max().unwrap_or(64);
    let width = request.width.unwrap_or(max_w).max(1);
    let height = request.height.unwrap_or(max_h).max(1);
    let fps = request.fps.unwrap_or(24).clamp(1, 120);
    let n_frames = frames_data.len();
    let duration_frames = request.duration_frames.unwrap_or(n_frames as u32).max(1);
    let mut project = new_project(name, width, height, fps, duration_frames, true)?;
    project.name = name.to_owned();

    let mut assets = Vec::with_capacity(n_frames);
    let mut elements = Vec::with_capacity(n_frames);
    let mut elem_ids = Vec::with_capacity(n_frames);
    for (i, (_fname, w, h, rgba)) in frames_data.iter().enumerate() {
        let aid = format!("seq-asset-{i}");
        let eid = format!("seq-elem-{i}");
        assets.push(BitmapAsset { id: aid.clone(), width: *w, height: *h, rgba: rgba.clone() });
        elements.push(Element::Bitmap {
            id: eid.clone(),
            asset: aid,
            x: 0.0,
            y: 0.0,
            width: *w as f32,
            height: *h as f32,
        });
        elem_ids.push(eid);
    }
    let frames: Vec<Option<String>> = (0..duration_frames)
        .map(|f| Some(elem_ids[(f as usize) % n_frames].clone()))
        .collect();
    let layer = Layer { opacity_keys: Vec::new(), blend: "normal".to_owned(), order_keys: Vec::new(), tint: [1.0, 1.0, 1.0], tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
        id: "seq-layer-0".to_owned(),
        name: format!("{prefix}sequence ({} frames)", n_frames),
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
        secondary: false,
        skin: None,
    };
    project.assets = assets;
    project.components[0].elements = elements;
    project.components[0].layers = vec![layer];

    let seq_nums: Vec<u32> = found.iter().map(|(n, _)| *n).collect();
    let min_seq = *seq_nums.first().unwrap_or(&0);
    let max_seq = *seq_nums.last().unwrap_or(&0);
    let missing_nums = (max_seq - min_seq + 1).saturating_sub(seq_nums.len() as u32);

    verify_roundtrip(&project)?;
    let mut source_map = BTreeMap::new();
    for (i, (fname, _, _, _)) in frames_data.iter().enumerate() {
        source_map.insert(format!("png-sequence:frame:{fname}"), elem_ids[i].clone());
    }
    source_map.insert("png-sequence:layer".to_owned(), "seq-layer-0".to_owned());
    Ok(Some(ImportAssetResult {
        project,
        report: ImportReport {
            format: "png".to_owned(),
            format_version: "png-sequence".to_owned(),
            achieved_level: "F4".to_owned(),
            levels: levels_for(&["F0", "F1", "F3", "F4"]),
            losses: Vec::new(),
            source_map,
            dependencies: Vec::new(),
            animations: Vec::new(),
            layers_created: 1,
            parameters_created: 0,
            assets_created: n_frames,
            verified_roundtrip: true,
            notes: vec![
                format!("PNG sequence frame animation (T1-Seq): filename pattern `^{}([0-9]{{{digit_len}}})\\.png$`, frame index range {min_seq}..={max_seq}, {n_frames} consecutive frames decoded (missing index slots: {missing_nums}, unreadable skipped: {skipped}), loop span {duration_frames} frames in a single Layer.frames track", regex_escape_simple(prefix)),
            ],
        },
    }))
}

fn regex_escape_simple(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if matches!(ch, '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn import_standalone_atlas(
    text: &str,
    name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let atlas = parse_atlas(text).map_err(|error| Open2dError::invalid_input(format!("Spine `.atlas` parse failed: {error}")))?;
    let mut pages_rgba: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    let mut dependencies = Vec::new();
    let mut losses = Vec::new();
    for page in &atlas.pages {
        let loaded = load_atlas_page_bytes(loader, main_dir, &page.name, main_dir, &[]);
        match loaded {
            Some((_, bytes)) => {
                let (w, h, mut rgba) = decode_png_rgba(&bytes)?;
                if page.pma {
                    unpremultiply_rgba(&mut rgba);
                }
                dependencies.push(DependencyStatus {
                    kind: "texture-page".to_owned(),
                    path: page.name.clone(),
                    status: "present".to_owned(),
                    detail: format!("Decoded PNG page {w}x{h}"),
                });
                pages_rgba.push((w, h, rgba));
            }
            None => {
                if request.strict {
                    return Err(Open2dError::invalid_input(format!("Missing atlas page PNG `{}`", page.name)));
                }
                dependencies.push(DependencyStatus {
                    kind: "texture-page".to_owned(),
                    path: page.name.clone(),
                    status: "missing".to_owned(),
                    detail: "Page texture missing; regions skipped".to_owned(),
                });
                add_loss(&mut losses, "atlas-page-missing", "Spine atlas page", &page.name, "Missing page PNG");
                pages_rgba.push((0, 0, Vec::new()));
            }
        }
    }

    let total_regions: usize = atlas.pages.iter().map(|p| p.regions.len()).sum();
    let cols = ((total_regions.max(1) as f32).sqrt().ceil() as u32).max(1);
    let cell_w = atlas.pages.iter().flat_map(|p| p.regions.iter().map(|r| r.width)).max().unwrap_or(64).max(64) + 16;
    let cell_h = atlas.pages.iter().flat_map(|p| p.regions.iter().map(|r| r.height)).max().unwrap_or(64).max(64) + 16;
    let rows = (total_regions.max(1) as u32).div_ceil(cols);
    let width = request.width.unwrap_or(cols * cell_w).max(64);
    let height = request.height.unwrap_or(rows * cell_h).max(64);
    let fps = request.fps.unwrap_or(24).clamp(1, 120);
    let mut project = new_project(name, width, height, fps, 1, false)?;
    project.name = name.to_owned();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    let mut source_map = BTreeMap::new();
    let mut idx = 0usize;
    for (p_idx, page) in atlas.pages.iter().enumerate() {
        let (pw, ph, rgba) = &pages_rgba[p_idx];
        for region in &page.regions {
            let mut rgba_asset = region.extract_upright(rgba, *pw, *ph).unwrap_or_default();
            if rgba_asset.len() != (region.width as usize) * (region.height as usize) * 4 {
                rgba_asset = vec![255, 0, 255, 255];
            }
            let asset_id = format!("atlas-asset-{idx}");
            let elem_id = format!("atlas-elem-{idx}");
            let layer_id = format!("atlas-layer-{idx}");
            project.assets.push(BitmapAsset { id: asset_id.clone(), width: region.width, height: region.height, rgba: rgba_asset });
            let col = (idx as u32) % cols;
            let row = (idx as u32) / cols;
            project.components[root_index].elements.push(Element::Bitmap {
                id: elem_id.clone(),
                asset: asset_id,
                x: (col * cell_w + 8) as f32,
                y: (row * cell_h + 8) as f32,
                width: region.width as f32,
                height: region.height as f32,
            });
            project.components[root_index].layers.push(Layer { opacity_keys: Vec::new(), blend: "normal".to_owned(), order_keys: Vec::new(), tint: [1.0, 1.0, 1.0], tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
                id: layer_id.clone(),
                name: region.name.clone(),
                order: idx as i32,
                frames: vec![Some(elem_id.clone())],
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
            source_map.insert(format!("spine-atlas:region:{}", region.name), layer_id);
            idx += 1;
        }
    }
    verify_roundtrip(&project)?;
    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: "spine-atlas".to_owned(),
            format_version: "atlas1".to_owned(),
            achieved_level: "F4".to_owned(),
            levels: levels_for(&["F0", "F1", "F3", "F4"]),
            losses,
            source_map,
            dependencies,
            animations: Vec::new(),
            layers_created: idx,
            parameters_created: 0,
            assets_created: idx,
            verified_roundtrip: true,
            notes: vec!["Standalone `.atlas` imported as upright region sprite sheets arranged in a grid".to_owned()],
        },
    })
}

fn load_atlas_page_bytes(loader: &ResourceLoader, atlas_dir: &str, page_name: &str, main_dir: &str, fallback_dirs: &[String]) -> Option<(String, Vec<u8>)> {
    let tail = page_name.rsplit('/').next().unwrap_or(page_name);
    // Walk the atlas directory's ancestors first: packages (e.g. Spine exports) often keep the
    // atlas in a nested export subfolder while the page PNG sits in the package folder above it.
    // Trying ancestors before a global basename lookup prevents an unrelated same-named preview
    // image elsewhere in the archive (e.g. one `0目录/<name>.png` preview per character) from
    // shadowing the real atlas page. Project-side fallback directories (e.g. PNGs kept beside the
    // `.spine` author project while the atlas came from a sibling export folder) are searched next
    // so unrelated same-basename previews elsewhere can never win over the project's own page.
    let mut dirs: Vec<String> = Vec::new();
    let mut bases: Vec<&str> = vec![atlas_dir, main_dir];
    bases.extend(fallback_dirs.iter().map(String::as_str));
    for base in bases {
        let mut dir = base.to_owned();
        while !dir.is_empty() {
            if !dirs.contains(&dir) {
                dirs.push(dir.clone());
            }
            dir = dir.rsplit_once('/').map(|(parent, _)| parent.to_owned()).unwrap_or_default();
        }
    }
    dirs.push(String::new());
    for dir in &dirs {
        if let Some(hit) = loader.read_rel_casefold(dir, page_name) {
            return Some(hit);
        }
    }
    for dir in &dirs {
        if let Some(hit) = loader.read_rel_casefold(dir, tail) {
            return Some(hit);
        }
    }
    loader.find_named_file(tail)
}

// ---------------------------------------------------------------------------
// Spine skeleton import (JSON + .skel + .atlas)
// ---------------------------------------------------------------------------

struct LoadedAtlas {
    atlas: SpineAtlas,
    page_textures: BTreeMap<String, (u32, u32, Vec<u8>)>,
}

fn spine_atlas_candidate_display(candidate: &str, key: &str) -> String {
    let actual = key.rsplit('/').next().unwrap_or(key);
    if candidate == actual {
        return candidate.to_owned();
    }
    match candidate.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{actual}"),
        None => actual.to_owned(),
    }
}

fn load_spine_atlas(
    main_name: &str,
    main_dir: &str,
    fallback_dirs: &[String],
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
    report_losses: &mut Vec<ImportLoss>,
    dependencies: &mut Vec<DependencyStatus>,
    notes: &mut Vec<String>,
) -> Result<Option<LoadedAtlas>, Open2dError> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(explicit) = &request.atlas_path {
        candidates.push(explicit.clone());
    } else {
        let atlas_name = replace_extension(main_name, "atlas");
        candidates.push(atlas_name.clone());
        candidates.push(format!("{atlas_name}.txt"));
        if let Some((dir, bare)) = main_name.rsplit_once('/') {
            let dir_candidate = replace_extension(&format!("{dir}/{bare}"), "atlas");
            candidates.push(dir_candidate.clone());
            candidates.push(format!("{dir_candidate}.txt"));
        }
        candidates.push("skeleton.atlas".to_owned());
        candidates.push("skeleton.atlas.txt".to_owned());
    }

    let mut found: Option<(String, String, Vec<u8>)> = None;
    let mut unique_sibling_atlas = false;
    let mut project_fallback_atlas = false;
    for candidate in &candidates {
        if let Some((key, bytes)) = loader.read_rel_casefold(main_dir, candidate) {
            let display = spine_atlas_candidate_display(candidate, &key);
            found = Some((display, key, bytes));
            break;
        }
    }
    // An explicit `atlasPath` is documented relative to the main input file's directory (the
    // `.spine` project directory for project imports) or as a root-relative key. When the runtime
    // companion export lives in a sibling/child folder, `main_dir` above is that export folder, so
    // also resolve the same explicit path against the project-side fallback directories and the
    // loader root without ever substituting a different atlas name.
    if found.is_none()
        && let Some(explicit) = &request.atlas_path
    {
        for fallback_dir in fallback_dirs {
            if fallback_dir == main_dir {
                continue;
            }
            if let Some((key, bytes)) = loader.read_rel_casefold(fallback_dir, explicit) {
                let display = spine_atlas_candidate_display(explicit, &key);
                found = Some((display, key, bytes));
                project_fallback_atlas = true;
                break;
            }
        }
        if found.is_none()
            && let Some((key, bytes)) = loader.read_rel_casefold("", explicit)
        {
            let display = spine_atlas_candidate_display(explicit, &key);
            project_fallback_atlas = fallback_dirs.iter().any(|dir| {
                dir != main_dir && (key == *dir || key.starts_with(&format!("{dir}/")))
            });
            found = Some((display, key, bytes));
        }
    }
    // Renamed runtime skeleton exports often keep the original atlas filename (`rig.atlas` beside
    // `hero.skel`). Only when all name-derived candidates miss and the export folder has exactly
    // one `.atlas`/`.atlas.txt` do we adopt it, so multiple unrelated atlases are never guessed.
    if found.is_none()
        && request.atlas_path.is_none()
    {
        let atlases: Vec<String> = loader
            .list_sibling_names(main_dir)
            .into_iter()
            .filter(|sibling| {
                let lower = sibling.to_ascii_lowercase();
                lower.ends_with(".atlas") || lower.ends_with(".atlas.txt")
            })
            .collect();
        if atlases.len() == 1
            && let Some((key, bytes)) = loader.read_rel(main_dir, &atlases[0])
        {
            found = Some((atlases[0].clone(), key, bytes));
            unique_sibling_atlas = true;
        }
    }
    // Some projects keep `.atlas` and its page PNGs beside the `.spine` author project while the
    // runtime `.skel`/`.json` is exported into `export/` or a sibling export folder. Only after the
    // companion export folder (including its own unique-atlas rule) yields nothing do we try the
    // project-side directories, still by atlas name first and then a single-atlas rule.
    if found.is_none()
        && request.atlas_path.is_none()
    {
        for fallback_dir in fallback_dirs {
            if fallback_dir == main_dir {
                continue;
            }
            for candidate in &candidates {
                if let Some((key, bytes)) = loader.read_rel_casefold(fallback_dir, candidate) {
                    let display = spine_atlas_candidate_display(candidate, &key);
                    found = Some((display, key, bytes));
                    project_fallback_atlas = true;
                    break;
                }
            }
            if found.is_some() {
                break;
            }
            let atlases: Vec<String> = loader
                .list_sibling_names(fallback_dir)
                .into_iter()
                .filter(|sibling| {
                    let lower = sibling.to_ascii_lowercase();
                    lower.ends_with(".atlas") || lower.ends_with(".atlas.txt")
                })
                .collect();
            if atlases.len() == 1
                && let Some((key, bytes)) = loader.read_rel(fallback_dir, &atlases[0])
            {
                found = Some((atlases[0].clone(), key, bytes));
                unique_sibling_atlas = true;
                project_fallback_atlas = true;
                break;
            }
        }
    }
    let Some((used_rel, used_key, atlas_bytes)) = found else {
        dependencies.push(DependencyStatus {
            kind: "spine-atlas".to_owned(),
            path: candidates.first().cloned().unwrap_or_else(|| "skeleton.atlas".to_owned()),
            status: "missing".to_owned(),
            detail: "No `.atlas` file found in resource set".to_owned(),
        });
        if request.strict {
            return Err(Open2dError::invalid_input("Spine import requires `.atlas` (not found); pass `atlasPath` or provide it in `resourcesBase64`"));
        }
        add_loss(report_losses, "spine-atlas-missing", "Spine atlas", main_name, "No `.atlas` texture atlas found; slots requiring textures use placeholder magenta and are reported");
        return Ok(None);
    };
    let text = std::str::from_utf8(&atlas_bytes)
        .map_err(|error| Open2dError::invalid_input(format!("Atlas `{used_rel}` is not UTF-8: {error}")))?;
    let atlas = parse_atlas(text).map_err(|error| Open2dError::invalid_input(format!("Spine `.atlas` parse failed for `{used_rel}`: {error}")))?;
    let atlas_dir = main_dir_rel(&used_key);
    dependencies.push(DependencyStatus {
        kind: "spine-atlas".to_owned(),
        path: used_rel.clone(),
        status: "present".to_owned(),
        detail: format!("Parsed {} page(s)", atlas.pages.len()),
    });
    if unique_sibling_atlas && project_fallback_atlas {
        notes.push(format!("Spine atlas `{used_rel}` located via the only `.atlas`/`.atlas.txt` file beside the `.spine` project (the companion export folder has none; filename differs from the skeleton stem)"));
    } else if project_fallback_atlas {
        notes.push(format!("Spine atlas `{used_rel}` was not in the companion export folder; resolved beside the `.spine` author project instead"));
    } else if unique_sibling_atlas {
        notes.push(format!("Spine atlas `{used_rel}` located via the only `.atlas`/`.atlas.txt` file in the export folder (filename differs from the skeleton stem)"));
    }

    let mut page_textures: BTreeMap<String, (u32, u32, Vec<u8>)> = BTreeMap::new();
    for page in &atlas.pages {
        let loaded = load_atlas_page_bytes(loader, &atlas_dir, &page.name, main_dir, fallback_dirs);
        match loaded {
            Some((page_key, bytes)) => {
                let (w, h, mut rgba) = decode_png_rgba(&bytes)?;
                if page.pma {
                    unpremultiply_rgba(&mut rgba);
                    notes.push(format!("Atlas page `{}` declared pma=true; pixels unpremultiplied to straight RGBA for Open2D", page.name));
                }
                if w == 0 || h == 0 {
                    return Err(Open2dError::invalid_input(format!("Atlas page `{page_key}` has zero dimensions")));
                }
                if !page_key.ends_with(&page.name) || page_key != page.name {
                    notes.push(format!("Atlas page `{}` located via package companion lookup at `{page_key}`", page.name));
                }
                dependencies.push(DependencyStatus {
                    kind: "texture-page".to_owned(),
                    path: page_key.clone(),
                    status: "present".to_owned(),
                    detail: format!("Decoded {w}x{h} RGBA PNG"),
                });
                page_textures.insert(page.name.clone(), (w, h, rgba));
            }
            None => {
                dependencies.push(DependencyStatus {
                    kind: "texture-page".to_owned(),
                    path: page.name.clone(),
                    status: "missing".to_owned(),
                    detail: "Referenced atlas page PNG not found in resources".to_owned(),
                });
                if request.strict {
                    return Err(Open2dError::invalid_input(format!("Missing Spine atlas page texture `{}` in strict mode", page.name)));
                }
                add_loss(report_losses, "atlas-page-missing", "Spine atlas page", &page.name, "Texture page missing; slots referencing its regions use placeholder texture");
            }
        }
    }
    Ok(Some(LoadedAtlas { atlas, page_textures }))
}

/// Resolves an atlas region for a Spine attachment path/key: exact name first, then an
/// unambiguous fallback (same trailing path component or one path being a directory suffix of
/// the other). Ambiguous basenames are rejected instead of silently taking the first region.
fn resolve_spine_region<'a>(atlas: &'a SpineAtlas, wanted: &[&str]) -> Option<(&'a AtlasPage, &'a AtlasRegion)> {
    for want in wanted {
        for page in &atlas.pages {
            if let Some(region) = page.regions.iter().find(|r| r.name == *want) {
                return Some((page, region));
            }
        }
    }
    let mut candidates: Vec<(&AtlasPage, &AtlasRegion)> = Vec::new();
    for want in wanted {
        if want.is_empty() {
            continue;
        }
        let tail = want.rsplit('/').next().unwrap_or(want);
        for page in &atlas.pages {
            for region in &page.regions {
                let region_tail = region.name.rsplit('/').next().unwrap_or(region.name.as_str());
                let suffix = region.name.ends_with(&format!("/{want}")) || want.ends_with(&format!("/{}", region.name));
                if (tail == region_tail || suffix) && !candidates.iter().any(|(p, r)| p.name == page.name && r.name == region.name) {
                    candidates.push((page, region));
                }
            }
        }
        if candidates.len() > 1 {
            return None;
        }
    }
    if candidates.len() == 1 {
        candidates.pop()
    } else {
        None
    }
}

fn placeholder_asset(id: &str) -> BitmapAsset {
    BitmapAsset { id: id.to_owned(), width: 1, height: 1, rgba: vec![255, 0, 255, 255] }
}

fn unique_name(base: &str, used: &mut BTreeSet<String>) -> String {
    let base = if base.is_empty() { "item" } else { base };
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base}_{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

fn uniform_scale(sx: f32, sy: f32) -> f32 {
    let sx = if sx.is_finite() { sx } else { 1.0 };
    let sy = if sy.is_finite() { sy } else { 1.0 };
    let s = (sx.abs() + sy.abs()) * 0.5;
    if s.is_finite() && s.abs() > 1e-4 { s } else { 1.0 }
}

fn sanitize_id(text: &str) -> String {
    let cleaned: String = text.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if cleaned.is_empty() { "item".to_owned() } else { cleaned }
}

fn find_attachment_in_skins<'a>(skel: &'a SpineSkeleton, slot_index: usize, key: &str) -> Option<&'a SpineAttachment> {
    skel.find_attachment(None, slot_index, key)
        .or_else(|| skel.skins.iter().find_map(|skin| skin.find(slot_index, key)))
}

fn select_spine_skin(skel: &SpineSkeleton, requested: Option<&str>) -> Result<Option<usize>, Open2dError> {
    if let Some(wanted) = requested {
        return skel.skins.iter().position(|skin| skin.name == wanted).map(Some).ok_or_else(|| {
            Open2dError::invalid_input_candidates(
                format!("Spine skin `{wanted}` not found"),
                skel.skins.iter().map(|skin| skin.name.clone()).collect(),
            )
        });
    }
    if skel.skins.is_empty() {
        return Ok(None);
    }
    if skel.skins.len() == 1 {
        return Ok(Some(0));
    }
    Ok(skel.skins
        .iter()
        .enumerate()
        .max_by_key(|(index, skin)| {
            let setup_hits = skel.slots.iter().enumerate().filter(|(slot_i, slot)| {
                slot.attachment.as_deref().map(|key| skin.find(*slot_i, key).is_some()).unwrap_or(false)
            }).count();
            let mut drawable = 0usize;
            let mut total = 0usize;
            for attachments in skin.slots.values() {
                for attachment in attachments.values() {
                    total += 1;
                    if matches!(attachment, SpineAttachment::Region { .. } | SpineAttachment::Mesh(_)) {
                        drawable += 1;
                    }
                }
            }
            (setup_hits, drawable, total, std::cmp::Reverse(*index))
        })
        .map(|(index, _)| index))
}

#[allow(clippy::too_many_arguments)]
fn push_mesh_layer(
    elements: &mut Vec<Element>,
    layers: &mut Vec<Layer>,
    layer_id: &str,
    elem_id: &str,
    asset_id: &str,
    slot_name: &str,
    slot_keys: &[Option<String>],
    key: &str,
    duration_frames: u32,
    mesh_def: &MeshDef,
    weights: &[Vec<BoneWeight>],
    alpha: f32,
    draw_rank: usize,
    sub_index: i32,
    opacity_keys: Vec<OpacityKey>,
    blend: String,
    order_keys: Vec<OrderKey>,
    tint: [f32; 3],
    tint_keys: Vec<TintKey>,
    dark: [f32; 3],
    dark_keys: Vec<DarkKey>,
    deform_keys: Option<Vec<MeshDeformKey>>,
) {
    let frames: Vec<Option<String>> = (0..duration_frames as usize)
        .map(|f| {
            if slot_keys.get(f).and_then(|k| k.as_deref()) == Some(key) {
                Some(elem_id.to_owned())
            } else {
                None
            }
        })
        .collect();
    elements.push(Element::Bitmap {
        id: elem_id.to_owned(),
        asset: asset_id.to_owned(),
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    });
    let mut full_weights = weights.to_vec();
    if full_weights.len() < mesh_def.vertices.len() {
        full_weights.resize(mesh_def.vertices.len(), Vec::new());
    }
    let mut deformers = vec![LayerDeformer::Mesh { mesh: mesh_def.clone() }];
    if let Some(keys) = deform_keys
        && !keys.is_empty()
        && keys.iter().all(|k| k.offsets.len() == mesh_def.vertices.len())
    {
        deformers.push(LayerDeformer::Deform { keys });
    }
    deformers.push(LayerDeformer::Skin { weights: full_weights });
    layers.push(Layer {
        id: layer_id.to_owned(),
        name: format!("{slot_name} ({key})"),
        order: draw_rank as i32 * 256 + sub_index,
        frames,
        transform: Transform::default(),
        opacity: alpha,
        opacity_keys,
        blend,
        order_keys,
        tint,
        tint_keys,
        dark,
        dark_keys,
        tween: None,
        mask: None,
        mask_space: "layer".to_owned(),
        mask_keys: Vec::new(),
        binding: None,
        visible: true,
        deformers,
        secondary: false,
        skin: None,
    });
}

fn mesh_geometry_and_weights(
    m: &SpineMesh,
    slot_bone: usize,
    rest_world: &[Affine2],
    bone_ids: &[String],
    slot_name: &str,
    losses: &mut Vec<ImportLoss>,
) -> Option<(MeshDef, Vec<Vec<BoneWeight>>)> {
    let v_count = m.vertices.vertex_count.max(m.vertex_count);
    let mut rest = Vec::with_capacity(v_count);
    let mut weights: Vec<Vec<BoneWeight>> = Vec::with_capacity(v_count);
    if !m.vertices.weighted {
        let xy = m.vertices.unweighted_xy();
        if xy.len() < v_count {
            add_loss(losses, "spine-mesh-vertex-mismatch", "Spine Mesh vertices", &format!("{slot_name}/{}", m.name), format!("Expected {v_count} unweighted vertices but got {}", xy.len()));
            return None;
        }
        for item in xy.iter().take(v_count) {
            rest.push(rest_world[slot_bone].apply([item[0], -item[1]]));
            weights.push(vec![BoneWeight { bone: bone_ids[slot_bone].clone(), weight: 1.0 }]);
        }
    } else {
        let mut b_cursor = 0usize;
        let mut f_cursor = 0usize;
        for _ in 0..v_count {
            if b_cursor >= m.vertices.bones.len() {
                return None;
            }
            let bc = m.vertices.bones[b_cursor];
            b_cursor += 1;
            let mut acc = [0.0_f32, 0.0_f32];
            let mut total_w = 0.0_f32;
            let mut local_weights: Vec<BoneWeight> = Vec::new();
            for _ in 0..bc {
                let bi = match m.vertices.bones.get(b_cursor).copied() {
                    Some(b) => b,
                    None => break,
                };
                b_cursor += 1;
                let px = m.vertices.vertices.get(f_cursor).copied().unwrap_or(0.0);
                let py = m.vertices.vertices.get(f_cursor + 1).copied().unwrap_or(0.0);
                let w = m.vertices.vertices.get(f_cursor + 2).copied().unwrap_or(0.0);
                f_cursor += 3;
                if bi >= rest_world.len() || !w.is_finite() || w <= 0.0 {
                    continue;
                }
                let world_pt = rest_world[bi].apply([px, -py]);
                acc[0] += world_pt[0] * w;
                acc[1] += world_pt[1] * w;
                total_w += w;
                local_weights.push(BoneWeight { bone: bone_ids[bi].clone(), weight: w });
            }
            if total_w > 1e-8 {
                rest.push([acc[0] / total_w, acc[1] / total_w]);
                for bw in &mut local_weights {
                    bw.weight /= total_w;
                }
                weights.push(local_weights);
            } else {
                rest.push(rest_world[slot_bone].apply([0.0, 0.0]));
                weights.push(vec![BoneWeight { bone: bone_ids[slot_bone].clone(), weight: 1.0 }]);
                add_loss(losses, "spine-zero-weight-vertex", "Spine weighted vertex", slot_name, "Vertex weights summed to zero; bound 100% to slot bone");
            }
        }
    }
    // Spine regionUVs are relative to the untrimmed original image; our BitmapAsset is
    // `place_in_original_canvas` (originalWidth x originalHeight), so regionUVs map directly.
    let mut vertices = Vec::with_capacity(v_count);
    for i in 0..v_count {
        let u = m.uvs.get(2 * i).copied().unwrap_or(0.0);
        let v = m.uvs.get(2 * i + 1).copied().unwrap_or(0.0);
        vertices.push(MeshVertex { rest: rest[i], uv: [u, v] });
    }
    // Third-party Spine JSON -> skel converters sometimes emit `count`-sized runs of zero indices
    // (or repeated/zero-area triples) for empty hull-only meshes. Prune invalid triples instead of
    // failing the whole skeleton or building degenerate LBS triangles.
    let v_len = vertices.len() as u32;
    let raw_tri_count = m.triangles.len() / 3;
    let mut triangles: Vec<[u32; 3]> = Vec::with_capacity(raw_tri_count);
    for c in m.triangles.chunks_exact(3) {
        let (a, b, d) = (c[0], c[1], c[2]);
        if a >= v_len || b >= v_len || d >= v_len || a == b || b == d || a == d {
            continue;
        }
        // deform.rs validate_mesh checks cross product of rest positions with EPSILON = 1e-6.
        let (ra, rb, rd) = (vertices[a as usize].rest, vertices[b as usize].rest, vertices[d as usize].rest);
        let cross = (rb[0] - ra[0]) * (rd[1] - ra[1]) - (rb[1] - ra[1]) * (rd[0] - ra[0]);
        if !cross.is_finite() || cross.abs() <= 1e-6 {
            continue;
        }
        triangles.push([a, b, d]);
    }
    let pruned = raw_tri_count.saturating_sub(triangles.len());
    if triangles.is_empty() {
        add_loss(losses, "spine-mesh-empty-triangles", "Spine Mesh attachment", &format!("{slot_name}/{}", m.name), format!("Mesh has 0 usable triangles (source triples: {raw_tri_count}, all empty/degenerate/out-of-bounds); skipped non-renderable mesh layer"));
        return None;
    }
    if pruned > 0 {
        add_loss(losses, "spine-mesh-degenerate-triangles", "Spine Mesh triangles", &format!("{slot_name}/{}", m.name), format!("Pruned {pruned} degenerate/out-of-bounds triangle(s) out of {raw_tri_count}; retained {} valid triangles", triangles.len()));
    }
    Some((MeshDef { vertices, triangles }, weights))
}

/// Evaluates one Spine clipping attachment polygon in Open2D stage coordinates for a frame.
/// Unweighted vertices bind to the clipping slot bone; weighted vertices use official LBS weights.
fn clipping_polygon_open(
    vertices: &data_text_spine::model::SpineVertices,
    slot_bone: usize,
    frame_world: &[Affine2],
    deform_offsets: &[(f32, f32)],
) -> Option<Vec<[f32; 2]>> {
    let mut points = Vec::with_capacity(vertices.vertex_count);
    if !vertices.weighted {
        let xy = vertices.unweighted_xy();
        if xy.len() < vertices.vertex_count {
            return None;
        }
        let slot_world = frame_world.get(slot_bone)?;
        for (i, item) in xy.iter().take(vertices.vertex_count).enumerate() {
            let (dx, dy) = deform_offsets.get(i).copied().unwrap_or((0.0, 0.0));
            points.push(slot_world.apply([item[0] + dx, -(item[1] + dy)]));
        }
    } else {
        let mut b_cursor = 0usize;
        let mut f_cursor = 0usize;
        let mut pair_cursor = 0usize;
        for _ in 0..vertices.vertex_count {
            let bone_count = *vertices.bones.get(b_cursor)?;
            b_cursor += 1;
            let mut acc = [0.0_f32, 0.0_f32];
            let mut total_w = 0.0_f32;
            for _ in 0..bone_count {
                let bi = *vertices.bones.get(b_cursor)?;
                b_cursor += 1;
                let px = *vertices.vertices.get(f_cursor)?;
                let py = *vertices.vertices.get(f_cursor + 1)?;
                let w = *vertices.vertices.get(f_cursor + 2)?;
                f_cursor += 3;
                let (dx, dy) = deform_offsets.get(pair_cursor).copied().unwrap_or((0.0, 0.0));
                pair_cursor += 1;
                if !w.is_finite() || w <= 0.0 {
                    continue;
                }
                let world_pt = frame_world.get(bi)?.apply([px + dx, -(py + dy)]);
                acc[0] += world_pt[0] * w;
                acc[1] += world_pt[1] * w;
                total_w += w;
            }
            if total_w <= 1e-8 {
                return None;
            }
            points.push([acc[0] / total_w, acc[1] / total_w]);
        }
    }
    if points.len() < 3 || points.iter().flatten().any(|value| !value.is_finite()) {
        return None;
    }
    Some(points)
}

fn clipping_polygon_differs(a: &[[f32; 2]], b: &[[f32; 2]]) -> bool {
    a.len() != b.len()
        || a.iter()
            .zip(b)
            .any(|(p, q)| (p[0] - q[0]).abs() > 1e-3 || (p[1] - q[1]).abs() > 1e-3)
}

/// Attempts to recover attachment pixels from a standalone region PNG when the atlas page or
/// region cannot be used. Returns `(width, height, rgba, note)` and records a loss naming the source.
fn try_loose_region_texture(
    loader: &ResourceLoader,
    region: Option<&data_text_spine::atlas::AtlasRegion>,
    texture_path: &str,
    key: &str,
    slot_name: &str,
    losses: &mut Vec<ImportLoss>,
) -> Option<(u32, u32, Vec<u8>)> {
    let strip_png = |s: &str| s.strip_suffix(".png").unwrap_or(s).to_owned();
    let base_tp = strip_png(texture_path);
    let base_key = strip_png(key);
    let mut candidates = Vec::new();
    for cand in [format!("{base_tp}.png"), format!("{base_key}.png")] {
        if let Some(tail) = cand.rsplit('/').next() {
            if !tail.is_empty() && !candidates.contains(&tail.to_owned()) {
                candidates.push(tail.to_owned());
            }
        }
    }
    for cand_file in candidates {
        let Some((found_path, bytes)) = loader.find_named_file(&cand_file) else { continue };
        let Ok((lw, lh, rgba)) = decode_png_rgba(&bytes) else { continue };
        if lw == 0 || lh == 0 {
            continue;
        }
        if let Some(region) = region {
            let ow = region.original_width.max(region.width);
            let oh = region.original_height.max(region.height);
            if lw == ow && lh == oh {
                add_loss(losses, "spine-texture-from-loose-region", "Spine loose region PNG", slot_name, format!("Atlas page/region unavailable; used standalone `{found_path}` ({lw}x{lh}, already original-canvas size) for `{key}`"));
                return Some((ow, oh, rgba));
            }
            if lw == region.width && lh == region.height {
                let canvas = region.place_in_original_canvas(&rgba);
                if canvas.len() == (ow as usize) * (oh as usize) * 4 {
                    add_loss(losses, "spine-texture-from-loose-region", "Spine loose region PNG", slot_name, format!("Atlas page/region unavailable; placed standalone `{found_path}` ({lw}x{lh}) into {ow}x{oh} original canvas for `{key}`"));
                    return Some((ow, oh, canvas));
                }
            }
        } else if base_key != base_tp || texture_path == key {
            // Without atlas region metadata, only accept a file named exactly after the attachment key
            // so an arbitrary unrelated PNG cannot masquerade as a restored texture.
            if lw <= 8192 && lh <= 8192 {
                add_loss(losses, "spine-texture-from-loose-region-untrimmed", "Spine loose region PNG", slot_name, format!("Region `{texture_path}` missing from atlas; used standalone `{found_path}` ({lw}x{lh}) directly without original-canvas trim offsets"));
                return Some((lw, lh, rgba));
            }
        }
    }
    None
}

fn import_spine(
    skel: SpineSkeleton,
    main_name: &str,
    main_dir: &str,
    format_id: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
    fallback_atlas_dirs: &[String],
) -> Result<ImportAssetResult, Open2dError> {
    let version = if skel.version.is_empty() { "unknown".to_owned() } else { skel.version.clone() };
    let group = spine_group(&version);
    if group == "unknown" {
        if request.strict {
            return Err(Open2dError::invalid_input(format!("Spine version `{version}` not recognized into 3.5–3.8 or 4.0–4.2 groups")));
        }
    }

    let width = request.width.unwrap_or_else(|| {
        if skel.width > 0.0 && skel.width.is_finite() { (skel.width.ceil() as u32).max(64) } else { 1024 }
    }).max(16);
    let height = request.height.unwrap_or_else(|| {
        if skel.height > 0.0 && skel.height.is_finite() { (skel.height.ceil() as u32).max(64) } else { 1024 }
    }).max(16);
    let fps = request.fps.unwrap_or_else(|| if skel.fps > 0.0 && skel.fps.is_finite() { skel.fps.round() as u32 } else { 30 }).clamp(1, 120);

    if request.setup_pose && (request.animation.is_some() || request.all_animations || request.duration_frames.is_some()) {
        return Err(Open2dError::invalid_input(
            "Spine import `setupPose` imports only the static setup pose (1 frame) and cannot be combined with `animation`, `allAnimations` or `durationFrames`",
        ));
    }

    let selected_anim: Option<&data_text_spine::model::SpineAnimation> = if request.setup_pose {
        None
    } else {
        match &request.animation {
            Some(wanted) => Some(skel.animation(wanted).ok_or_else(|| {
                Open2dError::invalid_input_candidates(
                    format!("Spine animation `{wanted}` not found"),
                    skel.animations.iter().map(|a| a.name.clone()).collect(),
                )
            })?),
            None if !request.all_animations => skel.animations.first(),
            None => None,
        }
    };
    if request.all_animations && request.animation.is_none() && request.duration_frames.is_some() {
        return Err(Open2dError::invalid_input(
            "Spine import `durationFrames` cannot be combined with `allAnimations`; the concatenated clip timeline length is derived from the source animations",
        ));
    }

    struct ClipSpan<'a> {
        index: usize,
        anim: &'a data_text_spine::model::SpineAnimation,
        start: u32,
        frames: u32,
    }
    let setup_pose_anim = data_text_spine::model::SpineAnimation { name: "Setup Pose".to_owned(), ..Default::default() };
    let mut spans: Vec<ClipSpan<'_>> = Vec::new();
    if request.setup_pose {
        spans.push(ClipSpan { index: 0, anim: &setup_pose_anim, start: 0, frames: 1 });
    } else if let Some(anim) = selected_anim {
        let index = skel.animations.iter().position(|a| std::ptr::eq(a, anim)).unwrap_or(0);
        let frames = request.duration_frames.unwrap_or_else(|| ((anim.duration().max(0.0) * fps as f32).ceil() as u32) + 1).max(1);
        spans.push(ClipSpan { index, anim, start: 0, frames });
    } else if request.all_animations {
        let mut cursor = 0u32;
        for (index, anim) in skel.animations.iter().enumerate() {
            let frames = (((anim.duration().max(0.0) * fps as f32).ceil() as u32) + 1).max(1);
            spans.push(ClipSpan { index, anim, start: cursor, frames });
            cursor = cursor.saturating_add(frames);
        }
    }
    let duration_frames = spans.iter().map(|span| span.frames).sum::<u32>().max(1);
    let loops = !spans.is_empty() && !request.setup_pose;
    let mut frame_clip: Vec<Option<usize>> = vec![None; duration_frames as usize];
    for (span_index, span) in spans.iter().enumerate() {
        for frame in span.start..span.start.saturating_add(span.frames).min(duration_frames) {
            frame_clip[frame as usize] = Some(span_index);
        }
    }
    let frame_time = |frame: u32| -> Option<usize> {
        frame_clip.get(frame as usize).copied().flatten()
    };
    let mut project = new_project(main_name, width, height, fps, duration_frames, loops)?;
    project.name = main_name.to_owned();

    let mut losses = Vec::new();
    let mut dependencies = Vec::new();
    let mut notes = vec![
        format!("Spine version `{version}` (group `{group}`) imported from {format_id}; content-identified regardless of extension"),
        String::new(),
        "Pivots are zero so bone-art local space equals bone local space; Skin deformer rest vertices are in component setup coordinates (equivalent to official Spine LBS)".to_owned(),
    ];

    let atlas_bundle = load_spine_atlas(main_name, main_dir, fallback_atlas_dirs, loader, request, &mut losses, &mut dependencies, &mut notes)?;
    let mut region_asset_cache: BTreeMap<(String, String), String> = BTreeMap::new();

    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    let mut used_ids = BTreeSet::new();
    let mut bone_ids: Vec<String> = Vec::with_capacity(skel.bones.len());
    for (i, bone) in skel.bones.iter().enumerate() {
        let base = if bone.name.is_empty() { format!("bone-{i}") } else { bone.name.clone() };
        bone_ids.push(unique_name(&base, &mut used_ids));
    }

    // Screen coordinates map spine (x, y) -> (origin_x + x, origin_y - y). Center the Spine header
    // bounding box [skel.x, skel.x + width] x [skel.y, skel.y + height] inside the canvas so heads
    // and feet do not clip out of the default frame (Spine header y is the bbox bottom in spine space).
    let (origin_x, origin_y) = if skel.width.is_finite() && skel.height.is_finite() && skel.width > 0.0 && skel.height > 0.0 && skel.x.is_finite() && skel.y.is_finite() {
        (
            // Center the declared Spine header bbox horizontally (many exports place the skeleton
            // bbox at positive x with `skel.x = 0`; ignoring `skel.x + width/2` shifted setup pose
            // out of the right edge, e.g. real `C_STREGA_LAURA`).
            width as f32 * 0.5 - skel.x - skel.width * 0.5,
            height as f32 * 0.5 + skel.y + skel.height * 0.5,
        )
    } else {
        (width as f32 * 0.5, height as f32 * 0.75)
    };
    notes[1] = format!("Coordinate map: Spine (x, y, rotation) -> Open2D (x + originX, -y + originY, -rotation); origin=({origin_x}, {origin_y})");
    // Exact Spine runtime evaluation: setup pose with IK/Transform constraints and transformMode
    // inheritance solved once for rest placement, then every timeline frame.
    let origin = [f64::from(origin_x), f64::from(origin_y)];
    let mut runtime = SpineRuntime::new(&skel);
    let rest_worlds = runtime.setup_worlds();
    let BakedPose { locals: rest_locals, local_affines: rest_affines } =
        runtime.bake_current_pose(&rest_worlds, origin, &bone_ids);
    let rest_world: Vec<Affine2> = rest_worlds
        .iter()
        .map(|world| spine_bake::world_to_open(world, origin))
        .collect();

    // Surface atlas page PNG vs declared `size:` mismatches explicitly (e.g. wrong thumbnail copied next to atlas).
    if let Some(bundle) = &atlas_bundle {
        for page in &bundle.atlas.pages {
            if let (Some(size), Some(tex)) = (page.size, bundle.page_textures.get(&page.name)) {
                let (sw, sh) = (size[0], size[1]);
                let (pw, ph) = (tex.0, tex.1);
                if sw != pw || sh != ph {
                    add_loss(&mut losses, "atlas-page-size-mismatch", "Spine atlas page size", &page.name, format!("Decoded page PNG is {pw}x{ph} but atlas declares size {sw}x{sh}; out-of-bounds regions will not extract"));
                }
            }
        }
    }

    let mut skeleton_bones: Vec<BoneDef> = Vec::with_capacity(skel.bones.len());
    let mut source_map: BTreeMap<String, String> = BTreeMap::new();
    let mut affine_bone_count = 0usize;
    for (i, bone) in skel.bones.iter().enumerate() {
        let id = bone_ids[i].clone();
        let rest = rest_locals.get(&id).copied().unwrap_or_default();
        let rest_affine = rest_affines.get(&id).copied();
        if rest_affine.is_some() {
            affine_bone_count += 1;
        }
        skeleton_bones.push(BoneDef {
            id: id.clone(),
            parent: bone.parent.filter(|p| *p < skel.bones.len()).map(|p| bone_ids[p].clone()),
            rest,
            pivot: [0.0, 0.0],
            rest_affine,
        });
        source_map.insert(format!("spine:bone:{}", bone.name), id);
    }
    let constraint_note = format!(
        "Spine runtime baked per frame: {} IK + {} Transform + {} Path constraints solved in official update-cache order; transformMode inheritance, per-axis/negative scale and shear are exact; {affine_bone_count} setup bone(s) use exact local affine overrides where uniform Transform cannot represent them",
        skel.ik_constraints.len(),
        skel.transform_constraints.len(),
        skel.path_constraints.len()
    );
    notes.push(constraint_note);
    if skel.bones.iter().any(|b| b.skin_required)
        || skel.ik_constraints.iter().any(|c| c.skin_required)
        || skel.transform_constraints.iter().any(|c| c.skin_required)
    {
        notes.push("Spine skinRequired bones/constraints are treated as active (Open2D skeleton evaluates a single skin)".to_owned());
    }

    if !skel.physics_constraints.is_empty() {
        add_loss(&mut losses, "spine-physics-not-simulated", "Spine Physics constraints", "skeleton", format!("{} Physics constraints parsed in source model but not simulated (no secondary dynamics)", skel.physics_constraints.len()));
    }
    let setup_dark_slots = skel.slots.iter().filter(|slot| slot.dark_color.is_some()).count();

    let slot_count = skel.slots.len();
    let slot_origin_opacity: Vec<f32> = skel.slots.iter().map(|slot| slot.color[3]).collect();
    let slot_origin_tint: Vec<[f32; 3]> = skel
        .slots
        .iter()
        .map(|slot| [slot.color[0].clamp(0.0, 1.0), slot.color[1].clamp(0.0, 1.0), slot.color[2].clamp(0.0, 1.0)])
        .collect();
    let slot_origin_dark: Vec<[f32; 3]> = skel
        .slots
        .iter()
        .map(|slot| slot.dark_color.unwrap_or([0.0, 0.0, 0.0]).map(|channel| channel.clamp(0.0, 1.0)))
        .collect();
    let mut slot_alpha_table: Vec<Vec<f32>> = (0..slot_count)
        .map(|s| vec![slot_origin_opacity[s]; duration_frames as usize])
        .collect();
    let mut slot_tint_table: Vec<Vec<[f32; 3]>> = (0..slot_count)
        .map(|s| vec![slot_origin_tint[s]; duration_frames as usize])
        .collect();
    let mut slot_dark_table: Vec<Vec<[f32; 3]>> = (0..slot_count)
        .map(|s| vec![slot_origin_dark[s]; duration_frames as usize])
        .collect();
    let mut slot_rank_table: Vec<Vec<usize>> = (0..slot_count)
        .map(|s| vec![s; duration_frames as usize])
        .collect();
    // One active skin per project by default; `skins` bakes several named skins as switchable
    // layer variants. Attachment keys explicitly named by animation timelines may still resolve
    // from other skins so cross-skin animation overlays stay drawable.
    let mut requested_skin_indices: Option<Vec<usize>> = None;
    if let Some(names) = &request.skins {
        if names.is_empty() {
            return Err(Open2dError::invalid_input("Spine `skins` list must not be empty"));
        }
        let mut resolved: Vec<usize> = Vec::new();
        for wanted in names {
            let idx = skel.skins.iter().position(|skin| &skin.name == wanted).ok_or_else(|| {
                Open2dError::invalid_input_candidates(
                    format!("Spine skin `{wanted}` not found"),
                    skel.skins.iter().map(|skin| skin.name.clone()).collect(),
                )
            })?;
            if !resolved.contains(&idx) {
                resolved.push(idx);
            }
        }
        requested_skin_indices = Some(resolved);
    }
    let multi_skin = requested_skin_indices.as_ref().is_some_and(|indices| indices.len() > 1);
    let selected_skin_idx = if let Some(indices) = requested_skin_indices.as_ref() {
        if let Some(wanted) = request.skin.as_deref() {
            let idx = skel.skins.iter().position(|skin| skin.name == wanted).ok_or_else(|| {
                Open2dError::invalid_input_candidates(
                    format!("Spine skin `{wanted}` not found"),
                    skel.skins.iter().map(|skin| skin.name.clone()).collect(),
                )
            })?;
            if !indices.contains(&idx) {
                let candidates = indices.iter().map(|&i| skel.skins[i].name.clone()).collect();
                return Err(Open2dError::invalid_input_candidates(
                    format!("Spine skin `{wanted}` is not listed in `skins`"),
                    candidates,
                ));
            }
            Some(idx)
        }
        else {
            Some(indices[0])
        }
    }
    else {
        select_spine_skin(&skel, request.skin.as_deref())?
    };
    let skin_indices: Vec<Option<usize>> = if multi_skin {
        let indices = requested_skin_indices.as_ref().expect("multi-skin indices");
        let initial = selected_skin_idx.expect("multi-skin initial");
        let mut ordered = vec![initial];
        for &idx in indices {
            if idx != initial {
                ordered.push(idx);
            }
        }
        ordered.into_iter().map(Some).collect()
    }
    else {
        vec![selected_skin_idx]
    };
    let active_skin_name = selected_skin_idx.map(|si| skel.skins[si].name.as_str());
    if let Some(si) = selected_skin_idx {
        if skel.skins.len() > 1 || request.skin.is_some() || request.skins.is_some() {
            let skin = &skel.skins[si];
            let setup_hits = skel.slots.iter().enumerate().filter(|(slot_i, slot)| {
                slot.attachment.as_deref().map(|key| skin.find(*slot_i, key).is_some()).unwrap_or(false)
            }).count();
            let selection_mode = if request.skin.is_some() || request.skins.is_some() { "selected by request" } else { "selected as most complete" };
            if multi_skin {
                let variant_names: Vec<String> = skin_indices
                    .iter()
                    .flatten()
                    .map(|&i| format!("`{}`", skel.skins[i].name))
                    .collect();
                notes.push(format!(
                    "Spine skins: {} defined; {} imported as switchable layer variants ({}) with initial skin `{}` ({selection_mode} for initial, {setup_hits} setup attachment(s) resolved; animation-named keys may fall back to other skins)",
                    skel.skins.len(),
                    skin_indices.len(),
                    variant_names.join(", "),
                    skin.name
                ));
            }
            else {
                notes.push(format!(
                    "Spine skins: {} defined; active skin `{}` {selection_mode} ({setup_hits} setup attachment(s) resolved, animation-named keys may fall back to other skins)",
                    skel.skins.len(),
                    skin.name
                ));
            }
        }
    }
    let mut pose_keys: Vec<SkeletonPoseKey> = Vec::new();
    let mut deform_tracks: Vec<BakedDeformTrack> = Vec::new();
    let mut frame_worlds_open: Vec<Vec<Affine2>> = vec![rest_world.clone(); duration_frames as usize];
    if !spans.is_empty() {
        let mut two_color_timelines = 0usize;
        for span in &spans {
            let anim = span.anim;
            if !anim.physics_timelines.is_empty() {
                add_loss(&mut losses, "constraint-timeline-unmapped", "Spine constraint timelines", &anim.name, format!("physics={} timeline(s) not evaluated on Open2D skeleton (IK/Transform/Path timelines are baked)", anim.physics_timelines.len()));
            }
            if !anim.sequence_timelines.is_empty() {
                add_loss(&mut losses, "sequence-timeline-unmapped", "Spine sequence timelines", &anim.name, format!("{} sequence frame timelines not mapped in batch 1", anim.sequence_timelines.len()));
            }
            two_color_timelines += spine_bake::count_two_color_timelines(anim);
        }
        if setup_dark_slots > 0 || two_color_timelines > 0 {
            notes.push(format!(
                "Spine two-color tint: {setup_dark_slots} setup dark slot(s) and {two_color_timelines} two-color timeline(s) baked as light/dark pairs; layers evaluate `tex * light + (1 - tex) * dark`"
            ));
        }
        for frame in 0..duration_frames {
            let Some(span_index) = frame_time(frame) else { continue };
            let span = &spans[span_index];
            let anim = span.anim;
            let local_frame = frame - span.start;
            let time = local_frame as f32 / fps as f32;
            let worlds = runtime.frame_worlds(anim, time);
            frame_worlds_open[frame as usize] = worlds
                .iter()
                .map(|world| spine_bake::world_to_open(world, origin))
                .collect();
            let BakedPose { locals, local_affines } = runtime.bake_current_pose(&worlds, origin, &bone_ids);
            pose_keys.push(SkeletonPoseKey {
                frame,
                name: if local_frame == 0 { Some(anim.name.clone()) } else { None },
                locals,
                local_affines,
            });
            let ranks = spine_bake::slot_ranks_at(&skel, Some(anim), time);
            for s in 0..slot_count {
                slot_alpha_table[s][frame as usize] = spine_bake::slot_alpha_at(&skel, Some(anim), s, time);
                slot_tint_table[s][frame as usize] = spine_bake::slot_tint_at(&skel, Some(anim), s, time);
                slot_dark_table[s][frame as usize] = spine_bake::slot_dark_at(&skel, Some(anim), s, time);
                slot_rank_table[s][frame as usize] = ranks.get(s).copied().unwrap_or(s);
            }
        }
        let mut merged_deform: BTreeMap<(usize, String), Vec<MeshDeformKey>> = BTreeMap::new();
        let mut total_resolved = 0usize;
        let mut total_timelines = 0usize;
        for span in &spans {
            let anim = span.anim;
            let span_frames = if spans.len() == 1 { duration_frames } else { span.frames };
            let outcome = spine_bake::bake_deform_tracks(
                &skel,
                anim,
                &rest_world,
                fps as f32,
                span_frames,
                active_skin_name,
            );
            total_timelines += anim.deform_timelines.len();
            let mut span_tracks: BTreeMap<(usize, String), Vec<MeshDeformKey>> = BTreeMap::new();
            for track in outcome.tracks {
                let keys: Vec<MeshDeformKey> = track
                    .keys
                    .into_iter()
                    .map(|key| MeshDeformKey { frame: key.frame.saturating_add(span.start), offsets: key.offsets })
                    .collect();
                span_tracks.insert((track.slot_index, track.attachment_name), keys);
            }
            total_resolved += span_tracks.len();
            // Reset deformations from the previous clip at the clip boundary unless this clip's
            // own track already supplies a key on its first frame.
            for (key, keys) in span_tracks.iter() {
                if span.start > 0
                    && let Some(prev) = merged_deform.get(key).and_then(|keys| keys.last())
                    && prev.offsets.iter().any(|offset| offset[0].abs() > 1e-4 || offset[1].abs() > 1e-4)
                    && keys.first().map(|key| key.frame).unwrap_or(u32::MAX) > span.start
                {
                    let zeros = vec![[0.0f32, 0.0f32]; prev.offsets.len()];
                    merged_deform.entry(key.clone()).or_default().push(MeshDeformKey { frame: span.start, offsets: zeros });
                }
            }
            if span.start > 0 {
                let pending: Vec<(usize, String)> = merged_deform
                    .iter()
                    .filter(|(key, keys)| {
                        !span_tracks.contains_key(*key)
                            && keys.last().is_some_and(|last| last.offsets.iter().any(|offset| offset[0].abs() > 1e-4 || offset[1].abs() > 1e-4))
                    })
                    .map(|(key, _)| key.clone())
                    .collect();
                for key in pending {
                    if let Some(keys) = merged_deform.get_mut(&key)
                        && let Some(prev) = keys.last()
                    {
                        let zeros = vec![[0.0f32, 0.0f32]; prev.offsets.len()];
                        keys.push(MeshDeformKey { frame: span.start, offsets: zeros });
                    }
                }
            }
            for (key, keys) in span_tracks {
                merged_deform.entry(key).or_default().extend(keys);
            }
            if outcome.unresolved > 0 {
                add_loss(&mut losses, "deform-timeline-unmapped", "Spine deform timelines", &anim.name, format!("{} of {} deform timeline(s) target non-mesh attachments or unresolved skin entries; no FFD track emitted for them", outcome.unresolved, anim.deform_timelines.len()));
            }
            if outcome.static_tracks > 0 {
                notes.push(format!("Spine FFD: {} deform timeline(s) resolved to mesh attachments but produced no vertex displacement on the sampled {fps} fps frame grid (transient keys shorter than one frame or zero offsets)", outcome.static_tracks));
            }
        }
        deform_tracks = merged_deform
            .into_iter()
            .map(|((slot_index, attachment_name), keys)| BakedDeformTrack { slot_index, attachment_name, keys })
            .collect();
        if total_resolved > 0 {
            notes.push(format!("Spine FFD: {total_resolved} mesh deform track(s) baked from {total_timelines} deform timeline(s) into `deform` layer deformers (offsets mapped through rest bone transforms into component space; keys concatenated and zero-reset across clip boundaries)"));
        }
    }
    let deform_lookup: BTreeMap<(usize, String), Vec<MeshDeformKey>> = deform_tracks
        .into_iter()
        .map(|track| ((track.slot_index, track.attachment_name), track.keys))
        .collect();

    let mut animated_attachment_keys: BTreeSet<(usize, String)> = BTreeSet::new();
    for span in &spans {
        for tl in &span.anim.slot_timelines {
            if tl.kind == "attachment" {
                for key in tl.attachment_names.iter().flatten() {
                    animated_attachment_keys.insert((tl.slot_index, key.clone()));
                }
            }
        }
    }
    // Static draw order = setup slot order; dynamic draw-order keys are emitted per layer below.
    let draw_rank: Vec<usize> = (0..skel.slots.len()).collect();

    let mut elements: Vec<Element> = Vec::new();
    let mut layers: Vec<Layer> = Vec::new();
    let mut tex_counter = 0usize;
    let mut non_normal_blend_layers = 0usize;
    let mut unsupported_blend_slots = 0usize;
    let mut clipping_deform_tracks = 0usize;
    for (skin_position, selected_skin_idx) in skin_indices.iter().copied().enumerate() {
        let skin_tag: Option<String> = if multi_skin {
            selected_skin_idx.map(|si| skel.skins[si].name.clone())
        }
        else {
            None
        };
        let mut spine_layer_slots: Vec<(usize, String, usize)> = Vec::new();
        let mut frame_keys: Vec<Vec<Option<String>>> = vec![Vec::new(); skel.slots.len()];
    for (s_idx, slot) in skel.slots.iter().enumerate() {
        let selected_skin = selected_skin_idx.map(|si| &skel.skins[si]);
        let setup_active: Option<String> = slot.attachment.as_ref().and_then(|key| {
            match selected_skin {
                Some(skin) => skin.find(s_idx, key).is_some().then(|| key.clone()),
                None => Some(key.clone()),
            }
        });
        let mut keys = Vec::with_capacity(duration_frames as usize);
        for frame in 0..duration_frames {
            let mut active = setup_active.clone();
            if let Some(span_index) = frame_time(frame) {
                let span = &spans[span_index];
                let anim = span.anim;
                let time = (frame - span.start) as f32 / fps as f32;
                for tl in &anim.slot_timelines {
                    if tl.slot_index == s_idx && tl.kind == "attachment" {
                        let mut chosen: Option<&Option<String>> = None;
                        for (fi, frame_def) in tl.frames.iter().enumerate() {
                            if frame_def.time <= time + 1e-5 {
                                chosen = tl.attachment_names.get(fi);
                            } else {
                                break;
                            }
                        }
                        active = chosen.cloned().unwrap_or_else(|| setup_active.clone());
                    }
                }
            }
            keys.push(active);
        }
        frame_keys[s_idx] = keys;
    }

    // Static draw order = setup slot order; dynamic draw-order keys are emitted per layer below.
    for s_idx in 0..skel.slots.len() {
        let slot = &skel.slots[s_idx];
        let slot_blend = match slot.blend_mode.trim().to_ascii_lowercase().as_str() {
            "" | "normal" => "normal".to_owned(),
            "additive" | "add" => "add".to_owned(),
            "multiply" => "multiply".to_owned(),
            "screen" => "screen".to_owned(),
            other => {
                unsupported_blend_slots += 1;
                add_loss(&mut losses, "blend-mode-normalized", "Spine slot blend mode", &slot.name, format!("Slot blend mode `{other}` is not mapped to an Open2D layer blend; composited as normal source-over"));
                "normal".to_owned()
            }
        };
        let mut unique_keys: Vec<String> = Vec::new();
        for k in frame_keys[s_idx].iter().flatten() {
            if !unique_keys.contains(k) {
                unique_keys.push(k.clone());
            }
        }
        if unique_keys.is_empty() {
            continue;
        }
        let mut sub_index = 0i32;
        let selected_skin = selected_skin_idx.map(|si| &skel.skins[si]);
        for key in &unique_keys {
            let attachment = match selected_skin {
                Some(skin) => skin.find(s_idx, key).or_else(|| {
                    if animated_attachment_keys.contains(&(s_idx, key.clone())) {
                        find_attachment_in_skins(&skel, s_idx, key)
                    } else {
                        None
                    }
                }),
                None => find_attachment_in_skins(&skel, s_idx, key),
            };
            let Some(attachment) = attachment else {
                add_loss(&mut losses, "spine-missing-attachment", "Spine attachment key", &format!("{} / {key}", slot.name), "Attachment key not found in the active skin (animation-named keys may fall back to other skins)");
                continue;
            };
            if matches!(attachment, SpineAttachment::Path { .. }) && skel.path_constraints.iter().any(|pc| pc.target_slot == s_idx) {
                continue;
            }
            let base_layer_id = if multi_skin {
                format!(
                    "spine-{}-{}-{}",
                    sanitize_id(skin_tag.as_deref().unwrap_or("skin")),
                    sanitize_id(&slot.name),
                    sanitize_id(key)
                )
            }
            else {
                format!("spine-{}-{}", sanitize_id(&slot.name), sanitize_id(key))
            };
            let layer_id = unique_name(&base_layer_id, &mut used_ids);
            let elem_id = format!("{layer_id}-elem");

            let (mesh_def, weights, texture_path, display_alpha) = match attachment {
                SpineAttachment::Region { path, rotation, x, y, scale_x, scale_y, width: rw, height: rh, color, .. } => {
                    let corners_local: [[f32; 2]; 4] = [
                        [-rw * 0.5 * scale_x, -rh * 0.5 * scale_y],
                        [rw * 0.5 * scale_x, -rh * 0.5 * scale_y],
                        [rw * 0.5 * scale_x, rh * 0.5 * scale_y],
                        [-rw * 0.5 * scale_x, rh * 0.5 * scale_y],
                    ];
                    let rad = rotation.to_radians();
                    let (sin, cos) = rad.sin_cos();
                    let mut rest_pts = Vec::with_capacity(4);
                    for [cx, cy] in corners_local {
                        let lx = cx * cos - cy * sin + x;
                        let ly = cx * sin + cy * cos + y;
                        rest_pts.push(rest_world[slot.bone].apply([lx, -ly]));
                    }
                    let mesh = MeshDef {
                        // BitmapAsset/UV meshes use top-left UV origin (v = 0 is the top row),
                        // while Spine region quad vertices are ordered bottom-left -> bottom-right
                        // -> top-right -> top-left in component space (y down). Map the bottom edge
                        // to v = 1 so region art is not rendered upside down.
                        vertices: rest_pts
                            .into_iter()
                            .zip([[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]])
                            .map(|(rest, uv)| MeshVertex { rest, uv })
                            .collect(),
                        triangles: vec![[0, 1, 2], [0, 2, 3]],
                    };
                    let weights = vec![vec![BoneWeight { bone: bone_ids[slot.bone].clone(), weight: 1.0 }]; 4];
                    let alpha = color[3] * slot.color[3];
                    (mesh, weights, path.clone(), alpha.clamp(0.0, 1.0))
                }
                SpineAttachment::Mesh(m) => {
                    match mesh_geometry_and_weights(m, slot.bone, &rest_world, &bone_ids, &slot.name, &mut losses) {
                        Some((mesh, weights)) => {
                            (mesh, weights, m.path.clone(), (m.color[3] * slot.color[3]).clamp(0.0, 1.0))
                        }
                        None => continue,
                    }
                }
                SpineAttachment::Clipping { end_slot, vertices, .. } => {
                    if end_slot.is_some_and(|end| end > s_idx && end < skel.slots.len()) && vertices.vertex_count >= 3 {
                        continue;
                    }
                    add_loss(&mut losses, "spine-clipping-invalid", "Spine clipping attachment", &format!("{} / {key}", slot.name), "Clipping attachment has no valid end slot or fewer than 3 vertices; skipped");
                    continue;
                }
                other => {
                    let kind = match other {
                        SpineAttachment::BoundingBox { .. } => "bounding-box",
                        SpineAttachment::Path { .. } => "path",
                        SpineAttachment::Point { .. } => "point",
                        _ => "other",
                    };
                    add_loss(&mut losses, "spine-non-renderable-attachment", "Spine non-mesh attachment", &format!("{} / {key}", slot.name), format!("Attachment type `{kind}` is collision/bounds/path/point metadata and not a drawable bitmap in Spine either; skipped visual layer"));
                    continue;
                }
            };
            let att_alpha = match attachment {
                SpineAttachment::Region { color, .. } => color[3],
                SpineAttachment::Mesh(m) => m.color[3],
                _ => 1.0,
            };
            let att_tint = match attachment {
                SpineAttachment::Region { color, .. } => [color[0], color[1], color[2]],
                SpineAttachment::Mesh(m) => [m.color[0], m.color[1], m.color[2]],
                _ => [1.0, 1.0, 1.0],
            };
            let display_tint = [
                (att_tint[0] * slot_origin_tint[s_idx][0]).clamp(0.0, 1.0),
                (att_tint[1] * slot_origin_tint[s_idx][1]).clamp(0.0, 1.0),
                (att_tint[2] * slot_origin_tint[s_idx][2]).clamp(0.0, 1.0),
            ];
            let display_dark = slot_origin_dark[s_idx];
            // Per-frame slot alpha (attachment alpha x animated slot alpha) -> layer opacity keys.
            let mut opacity_keys: Vec<OpacityKey> = Vec::new();
            let mut order_keys: Vec<OrderKey> = Vec::new();
            let mut tint_keys: Vec<TintKey> = Vec::new();
            let mut dark_keys: Vec<DarkKey> = Vec::new();
            if !spans.is_empty() {
                let static_opacity = display_alpha.clamp(0.0, 1.0);
                let effective: Vec<f32> = (0..duration_frames as usize)
                    .map(|f| (att_alpha * slot_alpha_table[s_idx][f]).clamp(0.0, 1.0))
                    .collect();
                if effective.iter().any(|v| (v - static_opacity).abs() > 1e-4) {
                    let mut prev: Option<f32> = None;
                    for (f, &value) in effective.iter().enumerate() {
                        if prev.is_none_or(|last| (value - last).abs() > 1e-4) {
                            opacity_keys.push(OpacityKey { frame: f as u32, opacity: value });
                            prev = Some(value);
                        }
                    }
                }
                let effective_tint: Vec<[f32; 3]> = (0..duration_frames as usize)
                    .map(|f| {
                        let slot_tint = slot_tint_table[s_idx][f];
                        [
                            (att_tint[0] * slot_tint[0]).clamp(0.0, 1.0),
                            (att_tint[1] * slot_tint[1]).clamp(0.0, 1.0),
                            (att_tint[2] * slot_tint[2]).clamp(0.0, 1.0),
                        ]
                    })
                    .collect();
                let tint_differs = |a: [f32; 3], b: [f32; 3]| {
                    (a[0] - b[0]).abs() > 1e-4 || (a[1] - b[1]).abs() > 1e-4 || (a[2] - b[2]).abs() > 1e-4
                };
                if effective_tint.iter().any(|v| tint_differs(*v, display_tint)) {
                    let mut prev: Option<[f32; 3]> = None;
                    for (f, &value) in effective_tint.iter().enumerate() {
                        if prev.is_none_or(|last| tint_differs(value, last)) {
                            tint_keys.push(TintKey { frame: f as u32, tint: value });
                            prev = Some(value);
                        }
                    }
                }
                let effective_dark: Vec<[f32; 3]> = (0..duration_frames as usize)
                    .map(|f| slot_dark_table[s_idx][f])
                    .collect();
                if effective_dark.iter().any(|v| tint_differs(*v, display_dark)) {
                    let mut prev: Option<[f32; 3]> = None;
                    for (f, &value) in effective_dark.iter().enumerate() {
                        if prev.is_none_or(|last| tint_differs(value, last)) {
                            dark_keys.push(DarkKey { frame: f as u32, dark: value });
                            prev = Some(value);
                        }
                    }
                }
                let orders: Vec<i32> = (0..duration_frames as usize)
                    .map(|f| slot_rank_table[s_idx][f] as i32 * 256 + sub_index)
                    .collect();
                let static_order = draw_rank[s_idx] as i32 * 256 + sub_index;
                if orders.iter().any(|&value| value != static_order) {
                    let mut prev: Option<i32> = None;
                    for (f, &value) in orders.iter().enumerate() {
                        if prev != Some(value) {
                            order_keys.push(OrderKey { frame: f as u32, order: value });
                            prev = Some(value);
                        }
                    }
                }
            }
            let deform_keys = deform_lookup.get(&(s_idx, key.clone())).cloned();
            // Spine skin attachments may rename an attachment key (`face1`) while `name` (`00/face`)
            // points at the atlas region. The JSON parser stores the key in `path` when no explicit
            // `path` exists, so include the attachment name before falling back to the key.
            let attachment_region_name = match attachment {
                SpineAttachment::Region { name, .. } => name.clone(),
                SpineAttachment::Mesh(m) => m.name.clone(),
                _ => key.clone(),
            };
            let mut region_candidates: Vec<&str> = Vec::new();
            for c in [texture_path.as_str(), attachment_region_name.as_str(), key.as_str()] {
                if !c.is_empty() && !region_candidates.contains(&c) {
                    region_candidates.push(c);
                }
            }

            let mut loose_hit: Option<(u32, u32, Vec<u8>)> = None;
            let asset_id: String;
            if let Some(bundle) = &atlas_bundle {
                let found_region = resolve_spine_region(&bundle.atlas, &region_candidates);
                if let Some((page, region)) = found_region {
                    let cache_key = (page.name.clone(), region.name.clone());
                    if let Some(existing_id) = region_asset_cache.get(&cache_key) {
                        asset_id = existing_id.clone();
                    } else {
                        let mut canvas_opt: Option<Vec<u8>> = None;
                        if let Some((pw, ph, rgba)) = bundle.page_textures.get(&page.name)
                            && let Some(upright) = region.extract_upright(rgba, *pw, *ph)
                        {
                            let c = region.place_in_original_canvas(&upright);
                            let ow = region.original_width.max(region.width);
                            let oh = region.original_height.max(region.height);
                            if c.len() == (ow as usize) * (oh as usize) * 4 {
                                canvas_opt = Some(c);
                            }
                        }
                        if let Some(canvas_rgba) = canvas_opt {
                            let ow = region.original_width.max(region.width);
                            let oh = region.original_height.max(region.height);
                            let new_id = format!("spine-tex-{tex_counter}");
                            tex_counter += 1;
                            project.assets.push(BitmapAsset { id: new_id.clone(), width: ow, height: oh, rgba: canvas_rgba });
                            region_asset_cache.insert(cache_key, new_id.clone());
                            asset_id = new_id;
                        } else if let Some((lw, lh, lrgba)) = try_loose_region_texture(loader, Some(region), &texture_path, key, &slot.name, &mut losses) {
                            loose_hit = Some((lw, lh, lrgba));
                            asset_id = String::new();
                        } else {
                            asset_id = format!("spine-tex-{tex_counter}");
                            tex_counter += 1;
                            project.assets.push(placeholder_asset(&asset_id));
                            add_loss(&mut losses, "placeholder-texture", "Spine attachment texture", &format!("{} / {key}", slot.name), format!("Region `{}` could not be extracted from atlas page `{}` and no matching loose PNG found; used 1x1 magenta placeholder", region.name, page.name));
                        }
                    }
                } else {
                    if let Some((lw, lh, lrgba)) = try_loose_region_texture(loader, None, &texture_path, key, &slot.name, &mut losses) {
                        loose_hit = Some((lw, lh, lrgba));
                        asset_id = String::new();
                    } else {
                        if request.strict {
                            return Err(Open2dError::invalid_input(format!("Strict Spine import: attachment `{key}` texture region `{texture_path}` missing from atlas")));
                        }
                        dependencies.push(DependencyStatus {
                            kind: "spine-region".to_owned(),
                            path: texture_path.clone(),
                            status: "missing".to_owned(),
                            detail: format!("Region `{texture_path}` for attachment `{key}` not found in atlas"),
                        });
                        add_loss(&mut losses, "placeholder-texture", "Spine attachment region", &format!("{} / {key}", slot.name), format!("Region `{texture_path}` missing from atlas; used 1x1 magenta placeholder"));
                        asset_id = format!("spine-tex-{tex_counter}");
                        tex_counter += 1;
                        project.assets.push(placeholder_asset(&asset_id));
                    }
                }
            } else {
                if let Some((lw, lh, lrgba)) = try_loose_region_texture(loader, None, &texture_path, key, &slot.name, &mut losses) {
                    loose_hit = Some((lw, lh, lrgba));
                    asset_id = String::new();
                } else {
                    add_loss(&mut losses, "placeholder-texture", "Spine attachment texture", &format!("{} / {key}", slot.name), format!("No atlas available for region `{texture_path}`; used 1x1 magenta placeholder"));
                    asset_id = format!("spine-tex-{tex_counter}");
                    tex_counter += 1;
                    project.assets.push(placeholder_asset(&asset_id));
                }
            }
            let asset_id = match loose_hit {
                Some((lw, lh, lrgba)) => {
                    let new_id = format!("spine-tex-{tex_counter}");
                    tex_counter += 1;
                    project.assets.push(BitmapAsset { id: new_id.clone(), width: lw, height: lh, rgba: lrgba });
                    new_id
                }
                None => asset_id,
            };

            push_mesh_layer(
                &mut elements,
                &mut layers,
                &layer_id,
                &elem_id,
                &asset_id,
                &slot.name,
                &frame_keys[s_idx],
                key,
                duration_frames,
                &mesh_def,
                &weights,
                display_alpha,
                draw_rank[s_idx],
                sub_index,
                opacity_keys,
                slot_blend.clone(),
                order_keys,
                display_tint,
                tint_keys,
                display_dark,
                dark_keys,
                deform_keys,
            );
            if slot_blend != "normal" {
                non_normal_blend_layers += 1;
            }
            if let Some(layer) = layers.last_mut() {
                layer.skin = skin_tag.clone();
            }
            if let Some(layer_idx) = layers.len().checked_sub(1) {
                spine_layer_slots.push((s_idx, key.clone(), layer_idx));
            }
            if multi_skin {
                let skin_label = skin_tag.as_deref().unwrap_or("skin");
                source_map.insert(format!("spine:attachment:{skin_label}:{}:{key}", slot.name), layer_id.clone());
                source_map.entry(format!("spine:slot:{skin_label}:{}", slot.name)).or_insert_with(|| layer_id);
            }
            else {
                source_map.insert(format!("spine:attachment:{}:{}", slot.name, key), layer_id.clone());
                source_map.entry(format!("spine:slot:{}", slot.name)).or_insert_with(|| layer_id);
            }
            sub_index += 1;
        }
    }

    // Bake active Spine clipping attachments into per-frame stage-space polygon masks on every
    // layer whose slot falls inside a clipping range. Clipping slot itself draws nothing.
    if !spine_layer_slots.is_empty() && !skel.slots.is_empty() {
        let mut frame_clips: Vec<Vec<(usize, usize, Vec<[f32; 2]>)>> = vec![Vec::new(); duration_frames as usize];
        let mut clipping_slot_keys: BTreeSet<(usize, String)> = BTreeSet::new();
        let selected_skin = selected_skin_idx.map(|si| &skel.skins[si]);
        for s_idx in 0..slot_count {
            for f in 0..duration_frames as usize {
                let Some(key) = frame_keys[s_idx][f].as_deref() else { continue };
                let attachment = match selected_skin {
                    Some(skin) => skin.find(s_idx, key).or_else(|| {
                        if animated_attachment_keys.contains(&(s_idx, key.to_owned())) {
                            find_attachment_in_skins(&skel, s_idx, key)
                        } else {
                            None
                        }
                    }),
                    None => find_attachment_in_skins(&skel, s_idx, key),
                };
                if let Some(SpineAttachment::Clipping { end_slot: Some(end), vertices, .. }) = attachment
                    && *end > s_idx
                    && *end < slot_count
                {
                    let deform_offsets = frame_time(f as u32)
                        .map(|span_index| {
                            let span = &spans[span_index];
                            spine_bake::clipping_deform_offsets(
                                &skel,
                                span.anim,
                                s_idx,
                                key,
                                active_skin_name,
                                vertices,
                                (f as u32 - span.start) as f32 / fps as f32,
                            )
                        })
                        .unwrap_or_default();
                    if let Some(points) = clipping_polygon_open(vertices, skel.slots[s_idx].bone, &frame_worlds_open[f], &deform_offsets) {
                        frame_clips[f].push((s_idx, *end, points));
                        clipping_slot_keys.insert((s_idx, key.to_owned()));
                    }
                }
            }
        }
        let stage_full_polygon: Vec<[f32; 2]> = vec![
            [-1.0, -1.0],
            [width as f32 + 1.0, -1.0],
            [width as f32 + 1.0, height as f32 + 1.0],
            [-1.0, height as f32 + 1.0],
        ];
        let mut clipped_layer_count = 0usize;
        for (s_idx, _key, layer_idx) in spine_layer_slots {
            let mut frame_masks: Vec<Option<Vec<[f32; 2]>>> = Vec::with_capacity(duration_frames as usize);
            let mut any_clipped = false;
            for f in 0..duration_frames as usize {
                let active = frame_clips[f]
                    .iter()
                    .filter(|(clip_slot, end_slot, _)| *clip_slot < s_idx && s_idx <= *end_slot)
                    .max_by_key(|(clip_slot, _, _)| *clip_slot);
                if active.is_some() {
                    any_clipped = true;
                }
                frame_masks.push(active.map(|(_, _, points)| points.clone()));
            }
            if !any_clipped {
                continue;
            }
            clipped_layer_count += 1;
            let first = frame_masks[0].clone().unwrap_or_else(|| stage_full_polygon.clone());
            let needs_keys = frame_masks.iter().any(|mask| {
                let points = mask.clone().unwrap_or_else(|| stage_full_polygon.clone());
                clipping_polygon_differs(&points, &first)
            });
            let mut mask_keys: Vec<MaskKey> = Vec::new();
            if needs_keys {
                let mut prev: Option<Vec<[f32; 2]>> = None;
                for (f, mask) in frame_masks.iter().enumerate() {
                    let points = mask.clone().unwrap_or_else(|| stage_full_polygon.clone());
                    if prev.as_ref().is_none_or(|last| clipping_polygon_differs(last, &points)) {
                        mask_keys.push(MaskKey { frame: f as u32, points: points.clone() });
                        prev = Some(points);
                    }
                }
            }
            let layer = &mut layers[layer_idx];
            layer.mask = Some(Mask::Polygon { points: first });
            layer.mask_space = "stage".to_owned();
            layer.mask_keys = mask_keys;
        }
        if clipped_layer_count > 0 || !clipping_slot_keys.is_empty() {
            let note_prefix = if multi_skin {
                format!("Spine clipping (skin `{}`): ", skin_tag.as_deref().unwrap_or(""))
            }
            else {
                "Spine clipping: ".to_owned()
            };
            notes.push(format!(
                "{note_prefix}{} active clipping attachment(s) baked into stage-space polygon masks on {} layer(s)",
                clipping_slot_keys.len(),
                clipped_layer_count
            ));
        }
        for span in &spans {
            let anim = span.anim;
            clipping_deform_tracks += anim
                .deform_timelines
                .iter()
                .filter(|tl| {
                    let skin_name = if tl.skin_name.is_empty() { None } else { Some(tl.skin_name.as_str()) };
                    matches!(
                        skel.find_attachment(skin_name, tl.slot_index, &tl.attachment_name),
                        Some(SpineAttachment::Clipping { .. })
                    )
                })
                .count();
        }
        if clipping_deform_tracks > 0 && skin_position == 0 {
            notes.push(format!(
                "Spine clipping deform: {clipping_deform_tracks} deform timeline(s) applied to clipping polygon vertices per frame"
            ));
        }
    }
    }

    if non_normal_blend_layers > 0 || unsupported_blend_slots > 0 {
        notes.push(format!("Spine slot blend modes: {non_normal_blend_layers} layer(s) use add/multiply/screen compositing; {} unsupported slot blend(s) normalized to normal", unsupported_blend_slots));
    }
    let mut events = Vec::new();
    let mut events_truncated = 0usize;
    for span in &spans {
        let anim = span.anim;
        for (ei, ev) in anim.events.iter().enumerate() {
            let local_frame = (ev.time.max(0.0) * fps as f32).round() as u32;
            let frame = span.start.saturating_add(local_frame);
            if local_frame >= span.frames || frame >= duration_frames {
                events_truncated += 1;
                continue;
            }
            let event_id = if spans.len() == 1 {
                format!("spine-ev-{ei}")
            } else {
                format!("spine-ev-{}-{ei}", span.index)
            };
            events.push(TimelineEvent {
                id: event_id.clone(),
                name: ev.event_name.clone(),
                frame,
                payload: Some(json!({
                    "intValue": ev.int_value,
                    "floatValue": ev.float_value,
                    "stringValue": ev.string_value,
                    "volume": ev.volume,
                    "balance": ev.balance,
                    "animation": anim.name,
                })),
            });
            source_map.insert(format!("spine:event:{}:{}", anim.name, ev.event_name), event_id.clone());
            source_map.entry(format!("spine:event:{}", ev.event_name)).or_insert(event_id);
        }
    }
    if events_truncated > 0 {
        notes.push(format!("Skipped {events_truncated} Spine event marker(s) outside the sampled clip frame ranges ({duration_frames} total frames)"));
    }
    let mut labels = Vec::new();
    if spans.len() > 1 || (request.all_animations && request.animation.is_none() && !spans.is_empty()) {
        for span in &spans {
            labels.push(FrameLabel { name: span.anim.name.clone(), frame: span.start });
            source_map.insert(format!("spine:animation:{}", span.anim.name), format!("frames:{}..{}", span.start, span.start.saturating_add(span.frames)));
        }
        if spans.len() > 1 {
            let clip_summary: Vec<String> = spans
                .iter()
                .map(|span| format!("`{}` frames {}..{}", span.anim.name, span.start, span.start.saturating_add(span.frames)))
                .collect();
            notes.push(format!(
                "Spine multi-animation clips: {} animation(s) concatenated on one component timeline with FrameLabel clip ranges at {fps} fps: {}",
                spans.len(),
                clip_summary.join(", ")
            ));
        }
    }

    let root_comp = &mut project.components[root_index];
    root_comp.elements = elements;
    root_comp.layers = layers;
    root_comp.skeleton = Some(SkeletonDef {
        bones: skeleton_bones,
        attach_points: Vec::new(),
        pose_keys,
        weights: None,
    });
    root_comp.events = events;
    root_comp.labels = labels;

    verify_roundtrip(&project)?;
    let mut achieved: Vec<&str> = vec!["F0"];
    let placeholder_count = losses.iter().filter(|l| l.code == "placeholder-texture").count();
    if !project.components[root_index].layers.is_empty() && placeholder_count == 0 {
        achieved.push("F1");
        let pose_approx = losses.iter().any(|l| matches!(l.code.as_str(), "spine-physics-not-simulated" | "constraint-timeline-unmapped" | "deform-timeline-unmapped"));
        if pose_approx {
            notes.push("F1 scope: drawable layers have non-placeholder textures and render cleanly; IK/Transform/Path constraints, transformMode inheritance, shear, per-axis/reflected scale, slot alpha, slot RGB tint (light + dark two-color tint `tex * light + (1 - tex) * dark`), draw order and FFD deform are baked per frame, while Physics constraints and unresolved deform timelines are not represented (see those loss codes)".to_owned());
        }
    } else if !project.components[root_index].layers.is_empty() {
        notes.push(format!("F1 static pixel restoration not claimed: {placeholder_count} layer(s) still use 1x1 magenta placeholder textures (see placeholder-texture losses); F4 roundtrip refers to the emitted Open2D project, not missing source pixels"));
    }
    if !spans.is_empty() && !request.setup_pose {
        achieved.push("F2");
    }
    achieved.push("F3");
    achieved.push("F4");
    let achieved_level = highest_level(&achieved);
    if request.setup_pose {
        notes.push("Spine setup pose: baked static setup pose at frame 0 (1 frame); source animations are not sampled, F2 marked not-achieved".to_owned());
    } else if spans.is_empty() {
        notes.push("No Spine animations present: achieved static restoration + editable rig (F1/F3/F4), F2 marked not-achieved".to_owned());
    }

    let animations: Vec<AnimationInfo> = skel.animations.iter().enumerate().map(|(index, a)| AnimationInfo {
        name: a.name.clone(),
        duration_seconds: f64::from(a.duration()),
        imported: !request.setup_pose && spans.iter().any(|span| span.index == index),
    }).collect();

    let layer_count = project.components[root_index].layers.len();
    let assets_len = project.assets.len();
    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: format_id.to_owned(),
            format_version: version,
            achieved_level,
            levels: levels_for(&achieved),
            losses,
            source_map,
            dependencies,
            animations,
            layers_created: layer_count,
            parameters_created: 0,
            assets_created: assets_len,
            verified_roundtrip: true,
            notes,
        },
    })
}

// ---------------------------------------------------------------------------
// Live2D JSON & moc3 import
// ---------------------------------------------------------------------------

fn live2d_base(name: &str, format_id: &str, version: &str, fps: u32, duration_frames: u32, request: &ImportAssetRequest) -> Result<(Project, ImportReport), Open2dError> {
    let width = request.width.unwrap_or(1024).max(16);
    let height = request.height.unwrap_or(1024).max(16);
    let project = new_project(name, width, height, fps, duration_frames, false)?;
    let report = ImportReport {
        format: format_id.to_owned(),
        format_version: version.to_owned(),
        achieved_level: "F0".to_owned(),
        levels: levels_for(&["F0"]),
        losses: Vec::new(),
        source_map: BTreeMap::new(),
        dependencies: Vec::new(),
        animations: Vec::new(),
        layers_created: 0,
        parameters_created: 0,
        assets_created: 0,
        verified_roundtrip: false,
        notes: Vec::new(),
    };
    Ok((project, report))
}

fn finish_live2d(project: &mut Project, report: &mut ImportReport) -> Result<(), Open2dError> {
    verify_roundtrip(project)?;
    report.verified_roundtrip = true;
    Ok(())
}

fn register_cdi3_parameters(cdi: &Cdi3, project: &mut Project, report: &mut ImportReport) {
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    for param in &cdi.parameters {
        if project.components[root_index]
            .parametric
            .as_ref()
            .map(|p| p.parameters.iter().any(|q| q.id == param.id))
            .unwrap_or(false)
        {
            continue;
        }
        project.components[root_index]
            .parametric
            .get_or_insert_with(ParametricDef::default)
            .parameters
            .push(ParameterDef { id: param.id.clone(), min: -30.0, max: 30.0, neutral: 0.0 });
        report.source_map.insert(format!("live2d:param:{}", param.id), param.id.clone());
    }
    report.parameters_created = project.components[root_index].parametric.as_ref().map(|p| p.parameters.len()).unwrap_or(0);
}

fn import_live2d_model3(
    text: &str,
    name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let model = parse_model3(text).map_err(|error| Open2dError::invalid_input(format!("Live2D model3 parse failed: {error}")))?;
    if request.strict {
        return Err(Open2dError::invalid_input(
            "Live2D `.model3.json` strict geometry import is not available in batch 1: `.moc3` compiled ArtMesh geometry requires the batch 2 Cubism native bridge (non-strict mode returns F0 dependency/manifest report)",
        ));
    }
    let fps = request.fps.unwrap_or(30).clamp(1, 120);
    let (mut project, mut report) = live2d_base(name, "live2d-model3", "model3", fps, request.duration_frames.unwrap_or(1), request)?;

    let deps = model.dependencies();
    let moc_missing = model.file_references.moc.as_deref().map(|moc| !loader.exists_rel(main_dir, moc)).unwrap_or(true);
    if moc_missing {
        add_loss(&mut report.losses, "moc3-missing", "Live2D `.moc3` model", model.file_references.moc.as_deref().unwrap_or("<none>"), "Referenced `.moc3` file is missing from resources/disk");
    }
    for (kind, path) in &deps {
        let present = loader.exists_rel(main_dir, path);
        report.dependencies.push(DependencyStatus {
            kind: kind.clone(),
            path: path.clone(),
            status: if present { "present".to_owned() } else { "missing".to_owned() },
            detail: if present { "Located and readable".to_owned() } else { "Referenced file not found in resources".to_owned() },
        });
        if present && path.ends_with("cdi3.json")
            && let Some((_, cdi_bytes)) = loader.read_rel(main_dir, path)
            && let Ok(cdi_text) = std::str::from_utf8(&cdi_bytes)
            && let Ok(cdi) = parse_cdi3(cdi_text)
        {
            register_cdi3_parameters(&cdi, &mut project, &mut report);
        }
    }

    report.animations = model
        .animation_names()
        .into_iter()
        .map(|name| AnimationInfo { name, duration_seconds: 0.0, imported: false })
        .collect();

    add_loss(
        &mut report.losses,
        "moc3-geometry-not-imported",
        "Live2D compiled ArtMesh geometry and runtime deformers",
        model.file_references.moc.as_deref().unwrap_or("moc3"),
        "`.moc3` is a compiled runtime binary without a public authoring spec; batch 1 deliberately does NOT fabricate ArtMeshes. ArtMesh/Drawable/Deformer geometry and physics simulation are routed via the Cubism SDK native bridge evaluation (see doc 55).",
    );
    report.achieved_level = "F0".to_owned();
    report.levels = levels_for(&["F0"]);
    report.notes.push("`.model3.json` manifest, `.moc3`/texture/motion/sidecar dependencies, parameter display names (cdi3 when present) and motion group manifest extracted natively; achieved F0 only (F2/F3/F4 for Live2D model explicitly NOT claimed).".to_owned());
    finish_live2d(&mut project, &mut report)?;
    Ok(ImportAssetResult { project, report })
}

fn spine_json_text(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Decodes Spine JSON text, accepting UTF-8 (with or without its BOM) and BOM-marked UTF-16
/// little/big endian exports. Official exports are UTF-8, but Windows-authored/editor tooling can
/// re-save `.json` as UTF-16 with a BOM; rejecting it made an otherwise valid companion runtime
/// export look unusable.
fn decode_spine_json_text(bytes: &[u8]) -> Result<Cow<'_, str>, Open2dError> {
    if bytes.starts_with(&[0x00, 0x00, 0xfe, 0xff]) || bytes.starts_with(&[0xff, 0xfe, 0x00, 0x00]) {
        return Err(Open2dError::invalid_input("Spine JSON is UTF-32; only UTF-8 and BOM-marked UTF-16 are supported"));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        if rest.len() % 2 != 0 {
            return Err(Open2dError::invalid_input("Spine JSON UTF-16LE payload has an odd byte count"));
        }
        let units: Vec<u16> = rest.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        let text = String::from_utf16(&units)
            .map_err(|error| Open2dError::invalid_input(format!("Spine JSON UTF-16LE decode failed: {error}")))?;
        return Ok(Cow::Owned(spine_json_text(&text).to_owned()));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        if rest.len() % 2 != 0 {
            return Err(Open2dError::invalid_input("Spine JSON UTF-16BE payload has an odd byte count"));
        }
        let units: Vec<u16> = rest.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
        let text = String::from_utf16(&units)
            .map_err(|error| Open2dError::invalid_input(format!("Spine JSON UTF-16BE decode failed: {error}")))?;
        return Ok(Cow::Owned(spine_json_text(&text).to_owned()));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|error| Open2dError::invalid_input(format!("Spine JSON is not UTF-8 or BOM-marked UTF-16: {error}")))?;
    Ok(Cow::Borrowed(spine_json_text(text)))
}

fn spine_project_companion_stem(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    if base.len() >= 6 && base.to_ascii_lowercase().ends_with(".spine") {
        base[..base.len() - 6].to_owned()
    } else {
        base.to_owned()
    }
}

fn ordered_spine_companion_candidates(siblings: &BTreeSet<String>, stem: &str) -> Vec<String> {
    let lookup: BTreeMap<String, String> = siblings
        .iter()
        .map(|sibling| (sibling.to_ascii_lowercase(), sibling.clone()))
        .collect();
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for suffix in ["skel", "skel.bytes", "json", "json.txt"] {
        let wanted = format!("{stem}.{suffix}").to_ascii_lowercase();
        if let Some(actual) = lookup.get(&wanted)
            && seen.insert(actual.clone())
        {
            out.push(actual.clone());
        }
    }
    out
}

#[derive(Clone)]
struct SpineProjectCompanionScope {
    /// Base directory for `ResourceLoader` lookups (archive/resource-relative; empty for a disk rebase).
    base_dir: String,
    /// Display prefix relative to the `.spine` directory, e.g. `../`.
    label_prefix: String,
    /// When set, the companion directory is on disk above the selected `.spine` file's folder.
    disk_root: Option<PathBuf>,
}

fn list_disk_child_dirs(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() || !ft.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name == "target" {
                continue;
            }
            out.push(name);
        }
    }
    out.sort();
    out
}

fn spine_project_companion_scopes(main_dir: &str, loader: &ResourceLoader) -> Vec<SpineProjectCompanionScope> {
    let current = main_dir.trim_matches('/').to_owned();
    let mut scopes = vec![SpineProjectCompanionScope {
        base_dir: current.clone(),
        label_prefix: String::new(),
        disk_root: None,
    }];
    // Virtual ancestors inside in-memory resources or a ZIP archive (bounded to 3 levels).
    let mut dir = current.clone();
    let mut depth = 0usize;
    while let Some((parent, _)) = dir.rsplit_once('/') {
        dir = parent.to_owned();
        depth += 1;
        if depth > 3 {
            break;
        }
        scopes.push(SpineProjectCompanionScope {
            base_dir: dir.clone(),
            label_prefix: "../".repeat(depth),
            disk_root: None,
        });
    }
    // A path-selected `.spine` file is rooted at its own folder on disk. Archives commonly nest the
    // author project one level below its official runtime export (`.skel`/`.json` + `.atlas` + page PNG),
    // so inspect only the direct ancestor directories (bounded, no recursion, no symlink following).
    if loader.zip.is_none()
        && let Some(root) = &loader.root
    {
        let mut dir = root.clone();
        for depth in 1..=3 {
            let Some(parent) = dir.parent() else {
                break;
            };
            dir = parent.to_path_buf();
            scopes.push(SpineProjectCompanionScope {
                base_dir: String::new(),
                label_prefix: "../".repeat(depth),
                disk_root: Some(dir.clone()),
            });
        }
    }
    // Spine Editor projects often keep the `.spine` author file at the project root while exporting
    // runtime files into a child directory such as `export/`. Search only bounded descendant folders
    // (3 levels) and only accept a same-stem export there; richer current/ancestor fallbacks stay first.
    let mut queue: std::collections::VecDeque<(String, String, usize)> =
        std::collections::VecDeque::from([(current.clone(), String::new(), 0usize)]);
    while let Some((base_dir, label_prefix, depth)) = queue.pop_front() {
        if depth >= 3 {
            continue;
        }
        for child in loader.list_child_dirs(&base_dir) {
            let child_base = if base_dir.is_empty() { child.clone() } else { format!("{base_dir}/{child}") };
            let child_prefix = format!("{label_prefix}{child}/");
            scopes.push(SpineProjectCompanionScope {
                base_dir: child_base.clone(),
                label_prefix: child_prefix.clone(),
                disk_root: None,
            });
            queue.push_back((child_base, child_prefix, depth + 1));
        }
    }
    // Project folders are often siblings of their export folder (`project/hero.spine` next to
    // `exports/hero.skel`). Scan only direct child folders of up to 2 ancestor levels (bounded, no
    // recursion) and skip the branch that leads back to the `.spine` file. Keeping this close to
    // the project avoids pairing with an unrelated same-stem rig in a distant workspace folder.
    // Same-stem exports win; differently named exports only use the global single-export fallback.
    let mut ancestor = current.clone();
    let mut branch = current.rsplit('/').next().unwrap_or("").to_owned();
    let mut depth = 0usize;
    loop {
        if ancestor.is_empty() {
            break;
        }
        let parent = ancestor.rsplit_once('/').map(|(parent, _)| parent.to_owned()).unwrap_or_default();
        ancestor = parent;
        depth += 1;
        if depth > 2 {
            break;
        }
        for sibling in loader.list_child_dirs(&ancestor) {
            if sibling == branch {
                continue;
            }
            let base_dir = if ancestor.is_empty() { sibling.clone() } else { format!("{ancestor}/{sibling}") };
            let prefix = format!("{}{}/", "../".repeat(depth), sibling);
            scopes.push(SpineProjectCompanionScope {
                base_dir: base_dir.clone(),
                label_prefix: prefix.clone(),
                disk_root: None,
            });
            // Export roots often wrap each exported character in nested folders:
            // `exports/hero/hero.skel` or `exports/mobile/hero/hero.skel` next to `project/hero/hero.spine`.
            // Inspect up to two nested levels inside the sibling root.
            let mut nested_queue: std::collections::VecDeque<(String, String, usize)> =
                std::collections::VecDeque::from([(base_dir, prefix, 0usize)]);
            while let Some((nested_base, nested_prefix, nested_depth)) = nested_queue.pop_front() {
                if nested_depth >= 2 {
                    continue;
                }
                for nested in loader.list_child_dirs(&nested_base) {
                    let child_base = format!("{nested_base}/{nested}");
                    let child_prefix = format!("{nested_prefix}{nested}/");
                    scopes.push(SpineProjectCompanionScope {
                        base_dir: child_base.clone(),
                        label_prefix: child_prefix.clone(),
                        disk_root: None,
                    });
                    nested_queue.push_back((child_base, child_prefix, nested_depth + 1));
                }
            }
        }
        branch = ancestor.rsplit('/').next().unwrap_or("").to_owned();
    }
    if loader.zip.is_none()
        && let Some(root) = &loader.root
    {
        let mut dir = root.clone();
        let mut branch_name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        for depth in 1..=2 {
            let Some(parent) = dir.parent() else {
                break;
            };
            dir = parent.to_path_buf();
            for sibling in list_disk_child_dirs(&dir) {
                if sibling == branch_name {
                    continue;
                }
                let sibling_root = dir.join(&sibling);
                let prefix = format!("{}{}/", "../".repeat(depth), sibling);
                scopes.push(SpineProjectCompanionScope {
                    base_dir: String::new(),
                    label_prefix: prefix.clone(),
                    disk_root: Some(sibling_root.clone()),
                });
                // Up to two bounded nested levels inside the sibling export folder
                // (`exports/mobile/hero/hero.skel` next to `project/hero/hero.spine`).
                let mut nested_queue: std::collections::VecDeque<(PathBuf, String, usize)> =
                    std::collections::VecDeque::from([(sibling_root.clone(), prefix.clone(), 0usize)]);
                while let Some((nested_root, nested_prefix, nested_depth)) = nested_queue.pop_front() {
                    if nested_depth >= 2 {
                        continue;
                    }
                    for nested in list_disk_child_dirs(&nested_root) {
                        let child_root = nested_root.join(&nested);
                        let child_prefix = format!("{nested_prefix}{nested}/");
                        scopes.push(SpineProjectCompanionScope {
                            base_dir: String::new(),
                            label_prefix: child_prefix.clone(),
                            disk_root: Some(child_root.clone()),
                        });
                        nested_queue.push_back((child_root, child_prefix, nested_depth + 1));
                    }
                }
            }
            branch_name = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        }
    }
    scopes
}

fn list_disk_sibling_names(dir: &std::path::Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                out.insert(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    out
}

fn read_disk_sibling(dir: &std::path::Path, name: &str) -> Option<Vec<u8>> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':']) {
        return None;
    }
    let path = dir.join(name);
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 * 1024 {
        return None;
    }
    std::fs::read(path).ok()
}

struct SpineProjectCompanion {
    /// Bare export filename used by `import_spine` to derive its `.atlas` name.
    file_name: String,
    base_dir: String,
    disk_root: Option<PathBuf>,
    /// Report path relative to the `.spine` directory, e.g. `../hero.skel` for a folder-nested project.
    label: String,
    kind: &'static str,
    version: String,
    skeleton: SpineSkeleton,
    /// True when the export was paired by the `.spine` header skeleton name instead of the file stem.
    matched_by_skeleton_name: bool,
}

fn spine_project_scope_siblings(scope: &SpineProjectCompanionScope, loader: &ResourceLoader) -> BTreeSet<String> {
    match &scope.disk_root {
        Some(dir) => list_disk_sibling_names(dir),
        None => loader.list_sibling_names(&scope.base_dir),
    }
}

fn read_spine_project_scope_file(scope: &SpineProjectCompanionScope, loader: &ResourceLoader, candidate: &str) -> Option<Vec<u8>> {
    match &scope.disk_root {
        Some(dir) => read_disk_sibling(dir, candidate),
        None => loader.read_rel(&scope.base_dir, candidate).map(|(_, bytes)| bytes),
    }
}

fn try_spine_project_companion_candidate(
    scope: &SpineProjectCompanionScope,
    candidate: &str,
    loader: &ResourceLoader,
    diagnostics: &mut Vec<String>,
    tried: &mut BTreeSet<String>,
) -> Option<SpineProjectCompanion> {
    let label = format!("{}{}", scope.label_prefix, candidate);
    if !tried.insert(label.clone()) {
        return None;
    }
    let Some(bytes) = read_spine_project_scope_file(scope, loader, candidate) else {
        diagnostics.push(format!("`{label}` listed beside `.spine` but could not be read"));
        return None;
    };
    let lower = candidate.to_ascii_lowercase();
    if lower.ends_with(".skel") || lower.ends_with(".skel.bytes") {
        let Some(version) = probe_skel_version(&bytes) else {
            diagnostics.push(format!("`{label}` does not carry a recognizable Spine binary header"));
            return None;
        };
        let group = spine_group(&version);
        if !matches!(group, "3.7" | "4.0" | "4.1" | "4.2") {
            diagnostics.push(format!("`{label}` uses Spine binary version {version} (group {group}); native parser supports 3.7/4.0/4.1/4.2"));
            return None;
        }
        match parse_skel(&bytes) {
            Ok(skeleton) => {
                let version = if skeleton.version.is_empty() { version } else { skeleton.version.clone() };
                return Some(SpineProjectCompanion {
                    file_name: candidate.to_owned(),
                    base_dir: scope.base_dir.clone(),
                    disk_root: scope.disk_root.clone(),
                    label,
                    kind: "spine-skel",
                    version,
                    skeleton,
                    matched_by_skeleton_name: false,
                });
            }
            Err(error) => {
                diagnostics.push(format!("`{label}` Spine binary parse failed: {error}"));
                return None;
            }
        }
    }
    if lower.ends_with(".json") || lower.ends_with(".json.txt") {
        match decode_spine_json_text(&bytes) {
            Ok(text) => match data_text_spine::json::parse_json(&text) {
                Ok(skeleton) => {
                    let version = if skeleton.version.is_empty() { "unknown".to_owned() } else { skeleton.version.clone() };
                    return Some(SpineProjectCompanion {
                        file_name: candidate.to_owned(),
                        base_dir: scope.base_dir.clone(),
                        disk_root: scope.disk_root.clone(),
                        label,
                        kind: "spine-json",
                        version,
                        skeleton,
                        matched_by_skeleton_name: false,
                    });
                }
                Err(error) => diagnostics.push(format!("`{label}` Spine JSON parse failed: {error}")),
            },
            Err(error) => diagnostics.push(format!("`{label}` Spine JSON decode failed: {error}")),
        }
    }
    None
}

/// Groups Spine export-looking stems inside one scope for the global single-export fallback.
/// Binary `.skel`/`.skel.bytes` files count directly; `.json`/`.json.txt` files must parse as
/// Spine JSON so an unrelated `manifest.json`/`package.json` cannot block or hijack pairing.
fn spine_export_groups_for_scope(
    scope: &SpineProjectCompanionScope,
    siblings: &BTreeSet<String>,
    loader: &ResourceLoader,
    json_budget: &mut usize,
) -> BTreeMap<String, Vec<String>> {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut json_candidates: Vec<(String, String)> = Vec::new();
    for sibling in siblings {
        let lower = sibling.to_ascii_lowercase();
        if let Some(stem) = lower.strip_suffix(".skel.bytes").or_else(|| lower.strip_suffix(".skel")) {
            groups.entry(stem.to_owned()).or_default().push(sibling.clone());
        } else if let Some(stem) = lower.strip_suffix(".json.txt").or_else(|| lower.strip_suffix(".json")) {
            json_candidates.push((stem.to_owned(), sibling.clone()));
        }
    }
    for (stem, sibling) in json_candidates {
        if *json_budget == 0 {
            continue;
        }
        *json_budget -= 1;
        let Some(bytes) = read_spine_project_scope_file(scope, loader, &sibling) else { continue };
        let Ok(text) = decode_spine_json_text(&bytes) else { continue };
        if data_text_spine::json::parse_json(&text).is_ok() {
            groups.entry(stem).or_default().push(sibling);
        }
    }
    for names in groups.values_mut() {
        names.sort_by_key(|sibling| {
            let lower = sibling.to_ascii_lowercase();
            if lower.ends_with(".skel") { 0 } else if lower.ends_with(".skel.bytes") { 1 } else if lower.ends_with(".json") { 2 } else { 3 }
        });
    }
    groups
}

fn load_spine_project_companion(
    name: &str,
    skeleton_name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
) -> (Option<SpineProjectCompanion>, Vec<String>) {
    let stem = spine_project_companion_stem(name);
    // Renamed `.spine` author project files still carry the true skeleton name inside their
    // raw-DEFLATE envelope header. When no export matches the filename stem, that header name is
    // the authoritative second stem to match inside the same bounded scopes. Reject separators so
    // a malformed header can never escape the candidate list.
    let skeleton_stem = {
        let trimmed = skeleton_name.trim();
        if trimmed.is_empty()
            || trimmed == "."
            || trimmed == ".."
            || trimmed.contains(['/', '\\', ':', '\0'])
            || trimmed.eq_ignore_ascii_case(&stem)
        {
            None
        } else {
            Some(trimmed.to_owned())
        }
    };
    let mut diagnostics = Vec::new();
    let mut tried = BTreeSet::new();
    let mut remaining_scopes: Vec<(SpineProjectCompanionScope, BTreeSet<String>)> = Vec::new();
    let mut any_same_stem_candidate = false;
    let mut json_budget = 64usize;
    for scope in spine_project_companion_scopes(main_dir, loader) {
        let siblings = spine_project_scope_siblings(&scope, loader);
        let same_stem = ordered_spine_companion_candidates(&siblings, &stem);
        let skeleton_same = skeleton_stem
            .as_deref()
            .map(|skeleton| ordered_spine_companion_candidates(&siblings, skeleton))
            .unwrap_or_default();
        let mut ordered_same = same_stem.clone();
        for candidate in &skeleton_same {
            if !ordered_same.contains(candidate) {
                ordered_same.push(candidate.clone());
            }
        }
        if !ordered_same.is_empty() {
            any_same_stem_candidate = true;
        }
        for candidate in &ordered_same {
            if let Some(mut companion) = try_spine_project_companion_candidate(&scope, candidate, loader, &mut diagnostics, &mut tried) {
                if !same_stem.contains(candidate) {
                    companion.matched_by_skeleton_name = true;
                }
                return (Some(companion), diagnostics);
            }
        }
        // Preserve the original contract for the project's own directory and immediate parent:
        // a single differently named export there may pair when no same-stem export exists.
        // JSON candidates must parse as Spine JSON so unrelated manifest/package JSON files
        // cannot split the export groups or block pairing.
        let legacy_fallback = scope.label_prefix.is_empty() || scope.label_prefix == "../";
        if legacy_fallback && ordered_same.is_empty() {
            let mut groups = spine_export_groups_for_scope(&scope, &siblings, loader, &mut json_budget);
            if groups.len() == 1
                && let Some((_, candidates)) = groups.pop_first()
            {
                for candidate in candidates {
                    if let Some(companion) = try_spine_project_companion_candidate(&scope, &candidate, loader, &mut diagnostics, &mut tried) {
                        return (Some(companion), diagnostics);
                    }
                }
            }
        }
        if !legacy_fallback {
            remaining_scopes.push((scope, siblings));
        }
    }
    // Global fallback for descendant/sibling export folders: accept a differently named export
    // only when every scanned folder together contains exactly one Spine export stem. If any
    // same-stem candidate existed (even malformed), never guess another rig.
    if !any_same_stem_candidate {
        let mut per_scope_groups = Vec::new();
        let mut export_stems: BTreeSet<String> = BTreeSet::new();
        for (scope, siblings) in remaining_scopes {
            let groups = spine_export_groups_for_scope(&scope, &siblings, loader, &mut json_budget);
            export_stems.extend(groups.keys().cloned());
            per_scope_groups.push((scope, groups));
        }
        if export_stems.len() == 1 {
            for (scope, groups) in per_scope_groups {
                let Some((_, candidates)) = groups.into_iter().next() else { continue };
                for candidate in candidates {
                    if let Some(companion) = try_spine_project_companion_candidate(&scope, &candidate, loader, &mut diagnostics, &mut tried) {
                        return (Some(companion), diagnostics);
                    }
                }
                break;
            }
        }
    }
    (None, diagnostics)
}

/// Builds an on-disk loader rooted at the common ancestor of the selected `.spine` folder and its
/// companion export folder, returning `(loader, companion_base_dir, project_dir)` relative to that
/// shared root. This lets the companion catalogue and project-side fallback files (e.g. an `.atlas`
/// kept beside the `.spine`) resolve from one confined view without `..` escaping the loader root.
fn spine_project_disk_view(
    loader: &ResourceLoader,
    companion_dir: &std::path::Path,
) -> Option<(ResourceLoader, String, String)> {
    let project_dir = loader.root.as_ref()?;
    let mut common = project_dir.clone();
    while !companion_dir.starts_with(&common) {
        common = common.parent()?.to_path_buf();
    }
    let companion_base = companion_dir.strip_prefix(&common).ok()?.to_string_lossy().replace('\\', "/");
    let project_relative = project_dir.strip_prefix(&common).ok()?.to_string_lossy().replace('\\', "/");
    Some((loader.rebased_disk_root(common), companion_base, project_relative))
}

/// Imports a `.spine` Editor author project by pairing it with its official runtime export.
///
/// The `.spine` container itself is a private, editor-versioned Kryo object graph with no public
/// specification; it is recognized for metadata only and never guessed into geometry. When the
/// project carries sibling/archived runtime export files (same-stem `.skel`/`.json` plus `.atlas`
/// and page PNGs), their official runtime skeleton data is imported through the native Spine
/// pipeline so the project renders and animates without an external converter.
fn import_spine_project(
    bytes: &[u8],
    name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
    probe: &ProbeReport,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let Some(meta) = spine_project::inspect_spine_project(bytes) else {
        return Err(Open2dError::invalid_input(format!(
            "`{name}` did not match the Spine Editor `.spine` raw-DEFLATE project envelope"
        )));
    };
    let (companion, diagnostics) = load_spine_project_companion(name, &meta.skeleton_name, main_dir, loader);
    if let Some(companion) = companion {
        let (companion_loader, companion_base, project_atlas_dir) = if let Some(dir) = companion.disk_root.as_ref() {
            match spine_project_disk_view(loader, dir) {
                Some((rebased, base, project_dir)) => (Some(rebased), base, project_dir),
                None => (None, companion.base_dir.clone(), main_dir.to_owned()),
            }
        } else {
            (None, companion.base_dir.clone(), main_dir.to_owned())
        };
        let active_loader = companion_loader.as_ref().unwrap_or(loader);
        let fallback_atlas_dirs: Vec<String> =
            if project_atlas_dir != companion_base { vec![project_atlas_dir] } else { Vec::new() };
        let mut result = import_spine(
            companion.skeleton,
            &companion.file_name,
            &companion_base,
            "spine-project",
            active_loader,
            request,
            &fallback_atlas_dirs,
        )?;
        result.project.name = name.to_owned();
        result.report.format = "spine-project".to_owned();
        result.report.format_version = meta.editor_version.clone();
        result.report.dependencies.insert(0, DependencyStatus {
            kind: "spine-companion-export".to_owned(),
            path: companion.label.clone(),
            status: "present".to_owned(),
            detail: format!(
                "Spine runtime export ({}, version {}) read beside the `.spine` author project at `{}`; native `.spine` parsing currently covers the envelope and {} bone records, while skins/attachments/animations come from this companion export",
                companion.kind, companion.version, companion.label, meta.bones.len()
            ),
        });
        result.report.notes.insert(0, format!(
            "Spine Editor `.spine` author project recognized by raw-DEFLATE envelope: editor {}, skeleton `{}`, {} -> {} decompressed bytes",
            meta.editor_version, meta.skeleton_name, meta.compressed_bytes, meta.uncompressed_bytes
        ));
        result.report.notes.insert(1, format!(
            "Skeleton, skins and animation data were read from the official companion runtime export `{}` ({}, Spine {}), not parsed from the private `.spine` payload; keep `.spine` beside its `.skel`/`.json`, `.atlas` and page PNGs (or bundle them in a ZIP)",
            companion.label, companion.kind, companion.version
        ));
        let mut companion_rest = companion.label.as_str();
        while let Some(stripped) = companion_rest.strip_prefix("../") {
            companion_rest = stripped;
        }
        if companion.label.starts_with("../") && companion_rest.contains('/') {
            result.report.notes.insert(2, format!(
                "Companion runtime export is located in a sibling export folder (`{}`) of the `.spine` project; its `.atlas` and texture pages resolve relative to that export folder (atlas falls back beside the `.spine` project when absent there)",
                companion.label
            ));
        } else if companion.label.starts_with("../") {
            result.report.notes.insert(2, format!(
                "Companion runtime export is located in an ancestor folder (`{}`) of the natively nested `.spine` project; its `.atlas` and texture pages resolve relative to that export folder (atlas falls back beside the `.spine` project when absent there)",
                companion.label
            ));
        } else if companion.label.contains('/') {
            result.report.notes.insert(2, format!(
                "Companion runtime export is located in a child export folder (`{}`) below the `.spine` project; its `.atlas` and texture pages resolve relative to that export folder (atlas falls back beside the `.spine` project when absent there)",
                companion.label
            ));
        }
        if companion.matched_by_skeleton_name {
            result.report.notes.push(format!(
                "Companion runtime export `{}` was matched through the `.spine` header skeleton name `{}` because the project file stem `{}` differs",
                companion.label,
                meta.skeleton_name,
                spine_project_companion_stem(name)
            ));
        }
        return Ok(result);
    }
    let mut detail_suffix = String::new();
    if !diagnostics.is_empty() {
        detail_suffix = format!(" Companion export candidates failed: {}", diagnostics.join("; "));
    }
    if request.strict {
        let stem = spine_project_companion_stem(name);
        return Err(Open2dError::invalid_input(format!(
            "Spine Editor `.spine` author project (editor {}, skeleton `{}`) is a private Kryo project payload, not a runtime skeleton export; no usable companion export was found. Keep `{stem}.skel` (supported 3.7/4.0/4.1/4.2) or `{stem}.json` beside the project, in a sibling/child export folder, or in `resourcesBase64` with its `.atlas` and page PNGs, or import a runtime export directly.{}",
            meta.editor_version, meta.skeleton_name, detail_suffix
        )));
    }
    let fps = request.fps.unwrap_or(30).clamp(1, 120);
    let (mut project, _) = live2d_base(name, "spine-project", &probe.format_version, fps, request.duration_frames.unwrap_or(1), request)?;
    let mut report = ImportReport {
        format: "spine-project".to_owned(),
        format_version: meta.editor_version.clone(),
        achieved_level: "F0".to_owned(),
        levels: levels_for(&["F0"]),
        losses: Vec::new(),
        source_map: BTreeMap::new(),
        dependencies: Vec::new(),
        animations: Vec::new(),
        layers_created: 0,
        parameters_created: 0,
        assets_created: 0,
        verified_roundtrip: false,
        notes: vec![
            format!(
                "Spine Editor `.spine` author project recognized by raw-DEFLATE envelope: editor {}, skeleton `{}`, {} -> {} decompressed bytes",
                meta.editor_version, meta.skeleton_name, meta.compressed_bytes, meta.uncompressed_bytes
            ),
            format!(
                "F0 only: private Kryo project payload is not decoded and no usable sibling `.skel`/`.json` runtime export was paired with it{detail_suffix}"
            ),
        ],
    };
    add_loss(
        &mut report.losses,
        "spine-project-not-runtime-export",
        "Spine Editor `.spine` author project",
        &meta.skeleton_name,
        format!(
            "Editor project envelope (editor {}) is not a runtime skeleton export and no companion export was found; keep same-stem `.skel`/`.json` beside it (with `.atlas` + PNGs) or export from Spine Editor before rendering",
            meta.editor_version
        ),
    );
    project.name = name.to_owned();
    verify_roundtrip(&mut project)?;
    report.verified_roundtrip = true;
    Ok(ImportAssetResult { project, report })
}

fn import_live2d_moc3(bytes: &[u8], name: &str, request: &ImportAssetRequest) -> Result<ImportAssetResult, Open2dError> {
    if request.strict {
        return Err(Open2dError::invalid_input(
            "`.moc3` strict import not supported in batch 1: compiled runtime model has no public geometry spec; non-strict returns F0 identification",
        ));
    }
    let fps = request.fps.unwrap_or(30).clamp(1, 120);
    let (mut project, mut report) = live2d_base(name, "live2d-moc3", "moc3", fps, request.duration_frames.unwrap_or(1), request)?;
    add_loss(
        &mut report.losses,
        "moc3-geometry-not-imported",
        "Live2D `.moc3` ArtMesh geometry",
        name,
        format!("`.moc3` magic verified ({} bytes); ArtMesh/drawable/deformer sections intentionally NOT decoded via guesswork. Route: batch 2 Cubism native bridge evaluation.", bytes.len()),
    );
    report.achieved_level = "F0".to_owned();
    report.levels = levels_for(&["F0"]);
    report.notes.push("`.moc3` identified by binary signature `MOC3` independent of extension; F0 only, no fabricated geometry, no ArtMesh/DrawOrder/Deformer claimed.".to_owned());
    finish_live2d(&mut project, &mut report)?;
    Ok(ImportAssetResult { project, report })
}

fn infer_parameter_range(id: &str, observed_min: f32, observed_max: f32) -> (f32, f32) {
    let (base_min, base_max): (f32, f32) = if id.contains("Angle") {
        (-30.0, 30.0)
    } else if id.contains("Eye") || id.contains("Mouth") || id.contains("Opacity") || id.contains("Blink") {
        (0.0, 1.0)
    } else if observed_min >= -1.5 && observed_max <= 1.5 {
        (-1.0, 1.0)
    } else {
        (-10.0, 10.0)
    };
    (base_min.min(observed_min - 0.01), base_max.max(observed_max + 0.01))
}

fn import_live2d_sidecar(kind: &str, text: &str, name: &str, request: &ImportAssetRequest) -> Result<ImportAssetResult, Open2dError> {
    match kind {
        "motion3" => import_live2d_motion3(text, name, request),
        "exp3" => {
            let exp = parse_exp3(text).map_err(|error| Open2dError::invalid_input(format!("exp3 parse failed: {error}")))?;
            let fps = request.fps.unwrap_or(30).clamp(1, 120);
            let (mut project, mut report) = live2d_base(name, "live2d-exp3", "exp3", fps, request.duration_frames.unwrap_or(1), request)?;
            let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
            let mut parametric = ParametricDef::default();
            for param in &exp.parameters {
                let value = param.value as f32;
                let min = value.min(0.0).min(-1.0);
                let max = value.max(0.0).max(1.0);
                if param.blend != "Overwrite" && !param.blend.is_empty() {
                    add_loss(&mut report.losses, "exp3-blend-mode", "Live2D expression blend mode", &param.id, format!("Blend `{}` stored as neutral parameter preset value {} (no ArtMesh keyform to add/multiply against)", param.blend, value));
                }
                parametric.parameters.push(ParameterDef { id: param.id.clone(), min, max, neutral: value });
                report.source_map.insert(format!("live2d:param:{}", param.id), param.id.clone());
            }
            project.components[root_index].parametric = Some(parametric);
            report.parameters_created = exp.parameters.len();
            report.achieved_level = "F3".to_owned();
            report.levels = levels_for(&["F0", "F3", "F4"]);
            report.notes.push("Expression parameter preset values stored in editable `ParametricDef.parameters` (neutral value). F3 achieved for parameter presets; no ArtMesh keyform offsets claimed.".to_owned());
            finish_live2d(&mut project, &mut report)?;
            Ok(ImportAssetResult { project, report })
        }
        "cdi3" => {
            let cdi = parse_cdi3(text).map_err(|error| Open2dError::invalid_input(format!("cdi3 parse failed: {error}")))?;
            let fps = request.fps.unwrap_or(30).clamp(1, 120);
            let (mut project, mut report) = live2d_base(name, "live2d-cdi3", "cdi3", fps, 1, request)?;
            register_cdi3_parameters(&cdi, &mut project, &mut report);
            report.achieved_level = "F0".to_owned();
            report.levels = levels_for(&["F0"]);
            report.notes.push(format!("`.cdi3.json` parameter display info parsed ({} parameters registered with default [-30,30] ranges; cdi3 does not define numeric ranges)", cdi.parameters.len()));
            finish_live2d(&mut project, &mut report)?;
            Ok(ImportAssetResult { project, report })
        }
        "physics3" => {
            let value = parse_physics3(text).map_err(|error| Open2dError::invalid_input(format!("physics3 parse failed: {error}")))?;
            sidecar_f0(value, "live2d-physics3", name, request, "physics3 parameters/settings validated as JSON; pendulum physics simulation not mapped to Open2D secondary tracks in batch 1")
        }
        "pose3" => {
            let value = parse_pose3(text).map_err(|error| Open2dError::invalid_input(format!("pose3 parse failed: {error}")))?;
            sidecar_f0(value, "live2d-pose3", name, request, "pose3 group opacity linkage validated as JSON; part linkage not applied without ArtMesh parts")
        }
        "userdata3" => {
            let value = parse_userdata3(text).map_err(|error| Open2dError::invalid_input(format!("userdata3 parse failed: {error}")))?;
            sidecar_f0(value, "live2d-userdata3", name, request, "userdata3 metadata validated and accepted as F0; external user data notes recorded as source metadata")
        }
        "motionsync3" => {
            let value = parse_motionsync3(text).map_err(|error| Open2dError::invalid_input(format!("motionsync3 parse failed: {error}")))?;
            sidecar_f0(value, "live2d-motionsync3", name, request, "motionsync3 lip-sync settings validated as JSON; audio lip-sync driving not attached in batch 1")
        }
        other => Err(Open2dError::invalid_input(format!("Unknown Live2D JSON kind `{other}`"))),
    }
}

fn sidecar_f0(value: Value, format_id: &str, name: &str, request: &ImportAssetRequest, note: &str) -> Result<ImportAssetResult, Open2dError> {
    if request.strict {
        return Err(Open2dError::invalid_input(format!("Live2D `{format_id}` sidecar is F0-metadata only in batch 1; strict mode requires native simulation support")));
    }
    let fps = request.fps.unwrap_or(30).clamp(1, 120);
    let (mut project, mut report) = live2d_base(name, format_id, "3", fps, 1, request)?;
    add_loss(&mut report.losses, "sidecar-metadata-only", "Live2D sidecar runtime behavior", name, note.to_owned());
    report.achieved_level = "F0".to_owned();
    report.levels = levels_for(&["F0"]);
    report.notes.push(format!("Validated JSON object with {} top-level keys; {note}", value.as_object().map(|o| o.len()).unwrap_or(0)));
    finish_live2d(&mut project, &mut report)?;
    Ok(ImportAssetResult { project, report })
}

fn import_live2d_motion3(text: &str, name: &str, request: &ImportAssetRequest) -> Result<ImportAssetResult, Open2dError> {
    let motion = parse_motion3(text).map_err(|error| Open2dError::invalid_input(format!("Live2D motion3 parse failed: {error}")))?;
    let fps = request.fps.unwrap_or_else(|| {
        if motion.fps.is_finite() && motion.fps > 0.0 { motion.fps.round().clamp(1.0, 120.0) as u32 } else { 30 }
    }).clamp(1, 120);
    let default_duration = ((motion.duration.max(0.0) * f64::from(fps)).ceil() as u32).saturating_add(1).max(1);
    let duration_frames = request.duration_frames.unwrap_or(default_duration).max(1);
    let (mut project, mut report) = live2d_base(name, "live2d-motion3", "3", fps, duration_frames, request)?;

    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    let mut parametric = ParametricDef::default();
    let mut seen_params = BTreeSet::new();
    let mut part_opacity_curves = 0usize;
    let mut model_curves = 0usize;

    for curve in &motion.curves {
        match curve.target.as_str() {
            "Parameter" => {
                if !seen_params.insert(curve.id.clone()) {
                    add_loss(&mut report.losses, "motion3-duplicate-curve", "Live2D duplicate parameter curve", &curve.id, "Multiple motion3 curves share the same parameter id; first curve retained as track, duplicate recorded here");
                    continue;
                }
                let mut observed_min = curve.start_value as f32;
                let mut observed_max = curve.start_value as f32;
                let mut keys = Vec::with_capacity(duration_frames as usize);
                for frame in 0..duration_frames {
                    let t = f64::from(frame) / f64::from(fps);
                    let value = curve.evaluate(t) as f32;
                    observed_min = observed_min.min(value);
                    observed_max = observed_max.max(value);
                    keys.push(ParameterTrackKey { frame, value });
                }
                let (min, max) = infer_parameter_range(&curve.id, observed_min, observed_max);
                parametric.parameters.push(ParameterDef {
                    id: curve.id.clone(),
                    min,
                    max,
                    neutral: curve.start_value as f32,
                });
                parametric.tracks.push(ParameterTrack {
                    parameter: curve.id.clone(),
                    interpolation: TrackInterpolation::Linear,
                    keys,
                });
                report.source_map.insert(format!("live2d:param:{}", curve.id), curve.id.clone());
            }
            "PartOpacity" => part_opacity_curves += 1,
            "Model" => model_curves += 1,
            other => {
                add_loss(&mut report.losses, "motion3-target-unknown", "Live2D motion target", &curve.id, format!("Unknown motion3 target `{other}` ignored"));
            }
        }
    }

    if part_opacity_curves > 0 {
        add_loss(&mut report.losses, "part-opacity-target-unbound", "Live2D PartOpacity curves", name, format!("{part_opacity_curves} `PartOpacity` curves parsed and evaluated in Boost, but part opacity requires Live2D Part/ArtMesh geometry (moc3) to drive visually"));
    }
    if model_curves > 0 {
        add_loss(&mut report.losses, "model-target-unbound", "Live2D Model opacity curves", name, format!("{model_curves} `Model` opacity curves not mapped to whole-stage opacity in batch 1"));
    }
    if !seen_params.is_empty() {
        add_loss(&mut report.losses, "parameter-range-inferred", "Live2D parameter numeric range", "motion3 curves", "motion3 does not carry parameter min/max metadata; ranges inferred from parameter id convention and widened to cover every sampled curve value so nothing clamps");
        add_loss(&mut report.losses, "motion3-parameter-only-geometry", "Live2D standalone motion3", name, "A `.motion3.json` file contains parameter curves, not mesh geometry: its parameter curves are restored as native Open2D `ParameterTrack`s on `stage` (F2/F3/F4 for parameter tracks), while driving actual ArtMesh visuals requires the companion model geometry");
    }

    project.components[root_index].parametric = Some(parametric);
    report.parameters_created = project.components[root_index].parametric.as_ref().map(|p| p.parameters.len()).unwrap_or(0);
    report.animations = vec![AnimationInfo {
        name: name.to_owned(),
        duration_seconds: motion.duration,
        imported: true,
    }];
    report.achieved_level = "F4".to_owned();
    report.levels = levels_for(&["F0", "F2", "F3", "F4"]);
    report.notes.push(format!("motion3 duration {}s, fps {} sampled into {duration_frames} integer-frame `ParameterTrack` keys (segment types Linear/Bezier/Stepped/InverseStepped evaluated natively by Boost)", motion.duration, motion.fps));
    finish_live2d(&mut project, &mut report)?;
    Ok(ImportAssetResult { project, report })
}

#[cfg(test)]
mod spine_hash_tests {
    use super::spine_binary_hash_matches;

    #[test]
    fn spine_hash_matches_3x_text_and_4x_raw_base64_words() {
        assert!(spine_binary_hash_matches(b"not-used", "3.7.93", "abc", "abc"));
        assert!(!spine_binary_hash_matches(b"not-used", "3.7.93", "abc", "def"));
        // Base64 `Kdl0xVJ9dCM` decodes to the 8 big-endian bytes 29 d9 74 c5 52 7d 74 23.
        let header = [0x29, 0xd9, 0x74, 0xc5, 0x52, 0x7d, 0x74, 0x23];
        assert!(spine_binary_hash_matches(&header, "4.2.43", "cannot_match_hex_format", "Kdl0xVJ9dCM"));
        assert!(!spine_binary_hash_matches(&header, "4.2.43", "cannot_match_hex_format", "AAAAAAAAAAA"));
        assert!(!spine_binary_hash_matches(&header, "3.7.93", "cannot_match", "Kdl0xVJ9dCM"));
    }
}
