//! Native ZIP container access for `.zip` asset bundles and `.ora` OpenRaster documents.
//! Uses Boost `data-binary-zip` for central-directory indexing and deflate/store member
//! decoding, with path confinement, member count caps and decompression budgets.

use std::cell::Cell;
use std::collections::BTreeMap;

use boost_source::binary::{ByteSource, ContentIdentity, ReadOutcome, ReadResult, SourceCapabilities};
use data_binary_core::{Budget, BudgetTracker, RegionalDecoder};
use data_binary_zip::{ZipArchiveIndex, ZipMember, index_zip_slice, read_member_payload};

use super::{
    BitmapAsset, DependencyStatus, Element, ImportAssetRequest, ImportAssetResult, ImportReport,
    Layer, Open2dError, ResourceLoader, Transform, add_loss, decode_png_rgba, levels_for,
    new_project, verify_roundtrip,
};

/// GBK (CP936) regional fallback for Chinese Windows ZIP tools that omit the UTF-8 flag.
fn decode_gbk_member_name(raw: &[u8]) -> Option<String> {
    if raw.is_ascii() {
        return None;
    }
    encoding_rs::GBK.decode_without_bom_handling_and_without_replacement(raw).map(|s| s.into_owned())
}
static GBK_REGIONAL: RegionalDecoder = &decode_gbk_member_name;

const MAX_ZIP_MEMBERS: usize = 50_000;
const MAX_MEMBER_DECODED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_ZIP_DECODED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub(super) fn is_zip_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") || bytes.starts_with(b"PK\x07\x08")
}

struct BorrowedZipSource<'a> {
    bytes: &'a [u8],
}

impl ByteSource for BorrowedZipSource<'_> {
    fn length(&self) -> Option<u64> {
        Some(self.bytes.len() as u64)
    }
    fn read_at(&self, offset: u64, destination: &mut [u8]) -> ReadResult {
        let offset = offset as usize;
        if offset >= self.bytes.len() {
            return Ok(ReadOutcome::Eof);
        }
        let to_copy = destination.len().min(self.bytes.len() - offset);
        destination[..to_copy].copy_from_slice(&self.bytes[offset..offset + to_copy]);
        if to_copy == destination.len() {
            Ok(ReadOutcome::Complete)
        } else {
            Ok(ReadOutcome::Partial { bytes_read: to_copy as u64 })
        }
    }
    fn capabilities(&self) -> SourceCapabilities {
        SourceCapabilities::MEMORY
    }
    fn identity(&self) -> ContentIdentity {
        ContentIdentity::new("open2d-import-zip")
    }
}

/// Indexed ZIP archive that decompresses only requested members on demand.
pub(super) struct ZipStore {
    bytes: Vec<u8>,
    index: ZipArchiveIndex,
    by_norm: BTreeMap<String, usize>,
    by_bare: BTreeMap<String, Vec<usize>>,
    decoded_total: Cell<u64>,
}

impl ZipStore {
    pub fn open(bytes: Vec<u8>) -> Result<Self, Open2dError> {
        if !is_zip_magic(&bytes) {
            return Err(Open2dError::invalid_input("Not a ZIP archive (missing PK signature)"));
        }
        let index = index_zip_slice("open2d-import-zip", &bytes)
            .map_err(|error| Open2dError::invalid_input(format!("ZIP central directory index failed: {error}")))?;
        let mut by_norm: BTreeMap<String, usize> = BTreeMap::new();
        let mut by_bare: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (idx, member) in index.members.iter().enumerate() {
            if member.is_directory() || member.is_symlink() || member.is_encrypted() {
                continue;
            }
            let raw_name = member.decode_name(&[GBK_REGIONAL]).replace('\\', "/");
            if raw_name.contains("__MACOSX/") {
                continue;
            }
            let Some(norm) = super::normalize_rel(&raw_name) else {
                // Refuse path traversal (../, absolute drive, etc.) members without failing other entries.
                continue;
            };
            if norm.is_empty() {
                continue;
            }
            if by_norm.len() >= MAX_ZIP_MEMBERS {
                return Err(Open2dError::invalid_input(format!("ZIP archive exceeds {MAX_ZIP_MEMBERS} member safety limit")));
            }
            let bare = norm.rsplit('/').next().unwrap_or(&norm).to_owned();
            by_norm.insert(norm, idx);
            by_bare.entry(bare).or_default().push(idx);
        }
        Ok(Self {
            bytes,
            index,
            by_norm,
            by_bare,
            decoded_total: Cell::new(0),
        })
    }

    pub fn norm_keys(&self) -> Vec<String> {
        self.by_norm.keys().cloned().collect()
    }

    pub fn has_norm(&self, norm: &str) -> bool {
        self.by_norm.contains_key(norm)
    }

    pub fn read_exact_norm(&self, norm: &str) -> Option<(String, Vec<u8>)> {
        let &idx = self.by_norm.get(norm)?;
        let key = self.norm_key(idx);
        self.read_member(idx).map(|b| (key, b))
    }

    pub fn member_uncompressed_size(&self, idx: usize) -> u64 {
        self.index.members.get(idx).map(|m| m.uncompressed_size).unwrap_or(u64::MAX)
    }

    /// Finds a member index by normalized root-relative path, then by unique path suffix,
    /// then by bare filename (preferring shortest path).
    pub fn find_member(&self, path: &str) -> Option<usize> {
        let norm = super::normalize_rel(path)?;
        if let Some(&idx) = self.by_norm.get(&norm) {
            return Some(idx);
        }
        let suffix = format!("/{norm}");
        let suffix_hits: Vec<usize> = self.by_norm.iter()
            .filter(|(k, _)| k.ends_with(&suffix))
            .map(|(_, &i)| i)
            .collect();
        if suffix_hits.len() == 1 {
            return Some(suffix_hits[0]);
        }
        let bare = norm.rsplit('/').next().unwrap_or(&norm);
        let candidates = self.by_bare.get(bare)?;
        candidates.iter().copied().min_by_key(|idx| {
            let key = self.norm_key(*idx);
            (key.matches('/').count(), key.len())
        })
    }

    pub fn norm_key(&self, idx: usize) -> String {
        let raw = self.index.members[idx].decode_name(&[GBK_REGIONAL]).replace('\\', "/");
        super::normalize_rel(&raw).unwrap_or(raw)
    }

    pub fn read_by_norm(&self, path: &str) -> Option<Vec<u8>> {
        let idx = self.find_member(path)?;
        self.read_member(idx)
    }

    pub fn read_named(&self, bare: &str) -> Option<(String, Vec<u8>)> {
        let list = self.by_bare.get(bare)?;
        let idx = list.iter().copied().min_by_key(|idx| {
            let key = self.norm_key(*idx);
            (key.matches('/').count(), key.len())
        })?;
        let key = self.norm_key(idx);
        self.read_member(idx).map(|b| (key, b))
    }

    pub fn read_member(&self, idx: usize) -> Option<Vec<u8>> {
        let member: &ZipMember = self.index.members.get(idx)?;
        if member.is_directory() || member.is_encrypted() || member.is_symlink() {
            return None;
        }
        let size = member.uncompressed_size;
        if size > MAX_MEMBER_DECODED_BYTES {
            return None;
        }
        let total = self.decoded_total.get();
        if total.saturating_add(size) > MAX_TOTAL_ZIP_DECODED_BYTES {
            return None;
        }
        let limits = Budget {
            max_read_bytes: member.compressed_size.saturating_add(4096).max(65536),
            max_decoded_bytes: size.max(1024),
            max_scan_bytes: 64 * 1024 * 1024,
            ..Budget::default()
        };
        let mut ledger = BudgetTracker::new(limits);
        let source = BorrowedZipSource { bytes: &self.bytes };
        let payload = read_member_payload(source, member, &mut ledger).ok()?;
        self.decoded_total.set(total.saturating_add(payload.len() as u64));
        Some(payload)
    }

    /// Locates ORA `stack.xml` (archive root, or a single top-level directory prefix).
    pub fn find_ora_stack_xml(&self) -> Option<String> {
        if self.has_norm("stack.xml") {
            return Some("stack.xml".to_owned());
        }
        let stacks: Vec<String> = self.by_norm.keys()
            .filter(|k| k.ends_with("/stack.xml") && k.matches('/').count() == 1)
            .cloned()
            .collect();
        if stacks.len() == 1 {
            Some(stacks[0].clone())
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Minimal strict XML parser (for OpenRaster stack.xml and Starling TextureAtlas)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct XmlNode {
    pub tag: String,
    pub attrs: BTreeMap<String, String>,
    pub children: Vec<XmlNode>,
}

pub(super) fn xml_attr_num(v: Option<&str>) -> f64 {
    v.and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0)
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if let Some(semi) = after.find(';').filter(|&s| s <= 12) {
            let entity = &after[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => {
                    if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                    } else if let Some(dec) = entity.strip_prefix('#') {
                        dec.parse::<u32>().ok().and_then(char::from_u32)
                    } else {
                        None
                    }
                }
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

impl XmlNode {
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.get(key).map(String::as_str)
    }

    pub fn collect_tag<'a>(&'a self, tag: &str, out: &mut Vec<&'a XmlNode>) {
        if self.tag == tag {
            out.push(self);
        }
        for child in &self.children {
            child.collect_tag(tag, out);
        }
    }

    pub fn parse(text: &str) -> Result<XmlNode, String> {
        let mut s = text.trim_start_matches('\u{feff}').trim();
        let mut stack: Vec<XmlNode> = Vec::new();
        let mut root: Option<XmlNode> = None;
        let mut nodes_seen = 0usize;
        while !s.is_empty() {
            let Some(lt) = s.find('<') else {
                break;
            };
            let after_lt = &s[lt + 1..];
            if after_lt.starts_with("!--") {
                let end = after_lt.find("-->").ok_or_else(|| "Unterminated XML comment".to_owned())?;
                s = after_lt[end + 3..].trim_start();
                continue;
            }
            if after_lt.starts_with('?') {
                let end = after_lt.find("?>").ok_or_else(|| "Unterminated XML processing instruction".to_owned())?;
                s = after_lt[end + 2..].trim_start();
                continue;
            }
            if after_lt.starts_with("![CDATA[") {
                let end = after_lt.find("]]>").ok_or_else(|| "Unterminated CDATA section".to_owned())?;
                s = after_lt[end + 3..].trim_start();
                continue;
            }
            if after_lt.starts_with("!DOCTYPE") || after_lt.starts_with('!') {
                let end = after_lt.find('>').ok_or_else(|| "Unterminated XML declaration".to_owned())?;
                s = after_lt[end + 1..].trim_start();
                continue;
            }
            if after_lt.starts_with('/') {
                let gt = after_lt.find('>').ok_or_else(|| "Unterminated closing XML tag".to_owned())?;
                let close_name = after_lt[1..gt].trim();
                let Some(node) = stack.pop() else {
                    return Err(format!("Unmatched closing XML tag `</{close_name}>`"));
                };
                if node.tag != close_name {
                    return Err(format!("Mismatched XML closing tag: expected `</{}>` got `</{close_name}>`", node.tag));
                }
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    root = Some(node);
                }
                s = after_lt[gt + 1..].trim_start();
                continue;
            }

            let gt = after_lt.find('>').ok_or_else(|| "Unterminated opening XML tag".to_owned())?;
            let mut inner = after_lt[..gt].trim_end();
            let self_closing = inner.ends_with('/');
            if self_closing {
                inner = inner[..inner.len() - 1].trim_end();
            }
            let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
            let tag_name = inner[..name_end].to_owned();
            if tag_name.is_empty() {
                return Err("Empty XML tag name".to_owned());
            }
            nodes_seen += 1;
            if nodes_seen > 200_000 {
                return Err("XML node count safety limit exceeded".to_owned());
            }
            let mut attrs = BTreeMap::new();
            let mut rest = inner[name_end..].trim_start();
            while !rest.is_empty() {
                let key_end = rest.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(rest.len());
                let key = &rest[..key_end];
                rest = rest[key_end..].trim_start();
                if !rest.starts_with('=') {
                    return Err(format!("Malformed attribute `{key}` on tag `{tag_name}`"));
                }
                rest = rest[1..].trim_start();
                let quote = rest.chars().next().ok_or_else(|| format!("Missing value for attribute `{key}`"))?;
                if quote != '"' && quote != '\'' {
                    return Err(format!("Attribute `{key}` value must be quoted"));
                }
                rest = &rest[1..];
                let val_end = rest.find(quote).ok_or_else(|| format!("Unterminated value for attribute `{key}`"))?;
                attrs.insert(key.to_owned(), decode_entities(&rest[..val_end]));
                rest = rest[val_end + 1..].trim_start();
            }
            let node = XmlNode { tag: tag_name, attrs, children: Vec::new() };
            if self_closing {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else if root.is_none() {
                    root = Some(node);
                } else {
                    return Err("Multiple root elements in XML document".to_owned());
                }
            } else {
                if stack.is_empty() {
                    if root.is_some() {
                        return Err("Multiple root elements in XML document".to_owned());
                    }
                }
                stack.push(node);
            }
            s = after_lt[gt + 1..].trim_start();
        }
        if !stack.is_empty() {
            return Err(format!("Unclosed XML element `<{}>`", stack.last().map(|n| n.tag.as_str()).unwrap_or("?")));
        }
        root.ok_or_else(|| "XML document has no root element".to_owned())
    }
}

// ---------------------------------------------------------------------------
// OpenRaster (.ora) layered document import
// ---------------------------------------------------------------------------

fn ora_attr_f32(node: &XmlNode, key: &str, default: f32) -> f32 {
    node.attr(key).and_then(|s| s.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(default)
}

fn ora_walk_stack<'a>(
    node: &'a XmlNode,
    group_opacity: f32,
    group_visible: bool,
    source_index: usize,
    out: &mut Vec<(usize, &'a XmlNode, f32, bool)>,
) {
    if node.tag == "stack" {
        let op = (group_opacity * ora_attr_f32(node, "opacity", 1.0)).clamp(0.0, 1.0);
        let vis = group_visible && node.attr("visibility").map(|v| v != "hidden").unwrap_or(true);
        for child in &node.children {
            ora_walk_stack(child, op, vis, out.len() + 1, out);
        }
    } else if node.tag == "layer" {
        let op = (group_opacity * ora_attr_f32(node, "opacity", 1.0)).clamp(0.0, 1.0);
        let vis = group_visible && node.attr("visibility").map(|v| v != "hidden").unwrap_or(true);
        out.push((source_index, node, op, vis));
    }
}

pub(super) fn import_ora(
    loader: &ResourceLoader,
    main_name: &str,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let Some(zip) = &loader.zip else {
        return Err(Open2dError::invalid_input("ORA OpenRaster import requires an OpenRaster ZIP container"));
    };
    let stack_path = zip.find_ora_stack_xml().ok_or_else(|| Open2dError::invalid_input("OpenRaster archive is missing stack.xml at root"))?;
    let stack_xml = zip.read_by_norm(&stack_path).ok_or_else(|| Open2dError::invalid_input("Failed to decode ORA stack.xml member"))?;
    let stack_text = std::str::from_utf8(&stack_xml).map_err(|e| Open2dError::invalid_input(format!("ORA stack.xml is not UTF-8: {e}")))?;
    let root = XmlNode::parse(stack_text).map_err(|e| Open2dError::invalid_input(format!("ORA stack.xml parse failed: {e}")))?;
    if root.tag != "image" {
        return Err(Open2dError::invalid_input(format!("ORA stack.xml root must be `<image>`, found `<{}>`", root.tag)));
    }

    // Collect layers in XML document order (top-most first per OpenRaster spec), then reverse
    // so Open2D `order` (ascending, bottom drawn first) preserves compositing.
    let mut doc_order: Vec<(usize, &XmlNode, f32, bool)> = Vec::new();
    for child in &root.children {
        ora_walk_stack(child, 1.0, true, doc_order.len(), &mut doc_order);
    }

    let mut losses = Vec::new();
    let dependencies = vec![DependencyStatus {
        kind: "source-archive".to_owned(),
        path: main_name.to_owned(),
        status: "embedded".to_owned(),
        detail: format!("OpenRaster ZIP member `{stack_path}` and layer PNGs decoded natively via Boost ZIP/PNG"),
    }];
    let mut notes = vec![
        "OpenRaster layer stack mapped bottom-to-top to Open2D `order`; nested stack opacity and visibility folded into leaf layers".to_owned(),
    ];
    let mut width = root.attr("w").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let mut height = root.attr("h").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    if width == 0 || height == 0 {
        if let Some(merged) = zip.read_by_norm("mergedimage.png") {
            if let Ok((mw, mh, _)) = decode_png_rgba(&merged) {
                if width == 0 { width = mw; }
                if height == 0 { height = mh; }
            }
        }
    }

    let mut assets = Vec::new();
    let mut elements = Vec::new();
    let mut layers = Vec::new();
    let mut source_map = BTreeMap::new();
    let mut placeholder_count = 0usize;
    let mut skipped_layers = 0usize;
    let mut blend_normalized = 0usize;
    let mut max_bottom = 0u32;
    let mut max_right = 0u32;

    // Reverse document order: last XML layer = bottom-most drawn first (order = 0).
    for (rank, (_src_idx, layer_node, group_op, group_vis)) in doc_order.iter().enumerate().rev() {
        let rank_rev = doc_order.len() - 1 - rank;
        let Some(src) = layer_node.attr("src") else {
            skipped_layers += 1;
            continue;
        };
        let Some(png_bytes) = zip.read_by_norm(src) else {
            if request.strict {
                return Err(Open2dError::invalid_input(format!("Strict ORA import: layer source `{src}` missing or undecodable")));
            }
            placeholder_count += 1;
            add_loss(&mut losses, "ora-layer-source-missing", "ORA layer PNG", src, "Layer PNG member missing or failed safety budget; skipped layer");
            continue;
        };
        let Ok((w, h, rgba)) = decode_png_rgba(&png_bytes) else {
            if request.strict {
                return Err(Open2dError::invalid_input(format!("Strict ORA import: layer PNG `{src}` failed to decode")));
            }
            placeholder_count += 1;
            add_loss(&mut losses, "ora-layer-png-decode-failed", "ORA layer PNG", src, "Layer PNG bytes could not be decoded; skipped layer");
            continue;
        };
        if w == 0 || h == 0 {
            skipped_layers += 1;
            continue;
        }
        let x = ora_attr_f32(layer_node, "x", 0.0);
        let y = ora_attr_f32(layer_node, "y", 0.0);
        max_right = max_right.max((x.max(0.0) as u32).saturating_add(w));
        max_bottom = max_bottom.max((y.max(0.0) as u32).saturating_add(h));

        let blend = layer_node.attr("composite-op").unwrap_or("svg:src-over");
        let name = layer_node.attr("name").unwrap_or("layer");
        if blend != "svg:src-over" {
            blend_normalized += 1;
            add_loss(&mut losses, "blend-mode-normalized", "ORA composite-op", name, format!("ORA composite-op `{blend}` approximated by Open2D normal alpha compositing"));
        }

        let asset_id = format!("ora-asset-{rank_rev}");
        let elem_id = format!("ora-elem-{rank_rev}");
        let layer_id = format!("ora-layer-{rank_rev}");
        assets.push(BitmapAsset { id: asset_id.clone(), width: w, height: h, rgba });
        elements.push(Element::Bitmap {
            id: elem_id.clone(),
            asset: asset_id,
            x,
            y,
            width: w as f32,
            height: h as f32,
        });
        layers.push(Layer { opacity_keys: Vec::new(), blend: "normal".to_owned(), order_keys: Vec::new(), tint: [1.0, 1.0, 1.0], tint_keys: Vec::new(), dark: [0.0, 0.0, 0.0], dark_keys: Vec::new(),
            id: layer_id.clone(),
            name: name.to_owned(),
            order: rank_rev as i32,
            frames: vec![Some(elem_id); request.duration_frames.unwrap_or(1).max(1) as usize],
            transform: Transform::default(),
            opacity: group_op.clamp(0.0, 1.0),
            tween: None,
            mask: None,
            mask_space: "layer".to_owned(),
            mask_keys: Vec::new(),
            binding: None,
            visible: *group_vis,
            deformers: Vec::new(),
            secondary: false,
            skin: None,
        });
        source_map.insert(format!("ora:layer:{name}:{rank_rev}"), layer_id);
    }

    if layers.is_empty() && request.strict {
        return Err(Open2dError::invalid_input("Strict ORA import: archive contains no decodable raster layers"));
    }
    if skipped_layers > 0 {
        notes.push(format!("Skipped {skipped_layers} non-raster/empty layer entries without `src` pixels"));
    }
    if blend_normalized > 0 {
        notes.push(format!("Normalized {blend_normalized} non-default ORA blend mode(s) to normal compositing"));
    }

    let fallback_h = height.max(max_bottom);
    let cw = request.width.unwrap_or(width.max(max_right).max(64)).max(1);
    let ch = request.height.unwrap_or(height.max(fallback_h).max(64)).max(1);
    let fps = request.fps.unwrap_or(24).clamp(1, 120);
    let duration = request.duration_frames.unwrap_or(1).max(1);
    let mut project = new_project(main_name, cw, ch, fps, duration, false)?;
    project.name = main_name.to_owned();
    for layer in &mut layers {
        layer.frames = vec![layer.frames.first().cloned().flatten(); duration as usize];
    }
    let layers_created = layers.len();
    project.assets = assets;
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    project.components[root_index].elements = elements;
    project.components[root_index].layers = layers;

    verify_roundtrip(&project)?;
    let assets_len = project.assets.len();
    let achieved: Vec<&str> = if layers_created == 0 {
        vec!["F0"]
    } else if placeholder_count == 0 {
        vec!["F0", "F1", "F3", "F4"]
    } else {
        vec!["F0", "F3", "F4"]
    };
    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: "ora".to_owned(),
            format_version: root.attr("version").unwrap_or("0.0.1").to_owned(),
            achieved_level: super::highest_level(&achieved),
            levels: levels_for(&achieved),
            losses,
            source_map,
            dependencies,
            animations: Vec::new(),
            layers_created,
            parameters_created: 0,
            assets_created: assets_len,
            verified_roundtrip: true,
            notes,
        },
    })
}
