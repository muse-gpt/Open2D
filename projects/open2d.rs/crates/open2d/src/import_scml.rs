//! Native Spriter `.scml` importer.
//!
//! Declared bones become native `BoneDef` bones, object timelines get per-track
//! virtual bones under their parent bone so both bone motion and per-object offset
//! animation survive, and sprite attachments become mesh+skin layers bound 1:1 to
//! those virtual bones with attachment switching mapped to frame exposure.
//! SCML uses y-up and counter-clockwise positive angles; converted to Open2D y-down
//! clockwise degrees. No external converter or runtime is used.

use std::collections::{BTreeMap, BTreeSet};

use geometry::Affine2;

use crate::model::{BitmapAsset, MeshDef, MeshVertex, TimelineEvent, Transform};
use crate::skeleton::{BoneDef, BoneWeight, SkeletonDef, SkeletonPoseKey};

use super::import_json_atlas::decode_still_bytes;
use super::import_zip::XmlNode;
use super::{
    AnimationInfo, DependencyStatus, ImportAssetRequest, ImportAssetResult, ImportLoss,
    ImportReport, Open2dError, ResourceLoader, add_loss, highest_level, levels_for,
    new_project, placeholder_asset, push_mesh_layer, sanitize_id, uniform_scale,
    verify_roundtrip,
};

pub(super) fn is_scml_bytes(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    std::str::from_utf8(head).map(|s| s.contains("<spriter_data")).unwrap_or(false)
}

fn attr_num(node: &XmlNode, key: &str, def: f32) -> f32 {
    node.attr(key).and_then(|s| s.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(def)
}

fn children<'a>(node: &'a XmlNode, tag: &str) -> Vec<&'a XmlNode> {
    node.children.iter().filter(|c| c.tag == tag).collect()
}

#[derive(Clone, Copy)]
struct BoneTKey {
    time: f64,
    x: f32,
    y: f32,
    angle: f32,
    sx: f32,
    sy: f32,
}

#[derive(Clone, Copy)]
struct ObjTKey {
    time: f64,
    folder: i32,
    line: i32,
    x: f32,
    y: f32,
    angle: f32,
    sx: f32,
    sy: f32,
    opacity: f32,
}

enum TimelineKind {
    Bone(Vec<BoneTKey>),
    Obj(Vec<ObjTKey>),
}

struct MlBoneRef {
    ref_id: String,
    bone_decl_id: String,
    timeline_id: String,
}

struct MlObjRef {
    parent_ref: String,
    timeline_id: String,
}

struct MlKey {
    time: f64,
    bone_refs: Vec<MlBoneRef>,
    obj_refs: Vec<MlObjRef>,
}

#[derive(Clone)]
struct ScmlFile {
    name: String,
    width: f32,
    height: f32,
    pivot_x: f32,
    pivot_y: f32,
}

#[derive(Clone, Copy)]
struct SampledObj {
    x: f32,
    y: f32,
    angle: f32,
    sx: f32,
    sy: f32,
    folder: i32,
    line: i32,
    alpha: f32,
}

fn lerp(a: f32, b: f32, u: f32) -> f32 {
    a + (b - a) * u
}

fn lerp_angle(a: f32, b: f32, u: f32) -> f32 {
    let diff = (b - a + 540.0).rem_euclid(360.0) - 180.0;
    a + diff * u
}

fn interp_bone(keys: &[BoneTKey], lt: f64, seg_len: f64, looping: bool) -> BoneTKey {
    if keys.is_empty() {
        return BoneTKey { time: 0.0, x: 0.0, y: 0.0, angle: 0.0, sx: 1.0, sy: 1.0 };
    }
    if lt <= keys[0].time {
        return keys[0];
    }
    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        if lt >= a.time && lt <= b.time {
            let span = (b.time - a.time).max(1e-6);
            let u = ((lt - a.time) / span).clamp(0.0, 1.0) as f32;
            return BoneTKey {
                time: lt,
                x: lerp(a.x, b.x, u),
                y: lerp(a.y, b.y, u),
                angle: lerp_angle(a.angle, b.angle, u),
                sx: lerp(a.sx, b.sx, u),
                sy: lerp(a.sy, b.sy, u),
            };
        }
    }
    let last = *keys.last().unwrap();
    if looping && seg_len > last.time + 1e-6 && keys.len() > 1 {
        let first = keys[0];
        let span = (seg_len - last.time).max(1e-6);
        let u = ((lt - last.time) / span).clamp(0.0, 1.0) as f32;
        return BoneTKey {
            time: lt,
            x: lerp(last.x, first.x, u),
            y: lerp(last.y, first.y, u),
            angle: lerp_angle(last.angle, first.angle, u),
            sx: lerp(last.sx, first.sx, u),
            sy: lerp(last.sy, first.sy, u),
        };
    }
    BoneTKey { time: lt, ..last }
}

fn interp_obj(keys: &[ObjTKey], lt: f64, seg_len: f64, looping: bool) -> ObjTKey {
    if keys.is_empty() {
        return ObjTKey { time: 0.0, folder: 0, line: 0, x: 0.0, y: 0.0, angle: 0.0, sx: 1.0, sy: 1.0, opacity: 1.0 };
    }
    if lt <= keys[0].time {
        return keys[0];
    }
    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        if lt >= a.time && lt <= b.time {
            let span = (b.time - a.time).max(1e-6);
            let u = ((lt - a.time) / span).clamp(0.0, 1.0) as f32;
            // Discrete attachment indices (`folder`/`line`) are never interpolated.
            let cur = if lt - a.time < b.time - lt { a } else { b };
            return ObjTKey {
                time: lt,
                folder: cur.folder,
                line: cur.line,
                x: lerp(a.x, b.x, u),
                y: lerp(a.y, b.y, u),
                angle: lerp_angle(a.angle, b.angle, u),
                sx: lerp(a.sx, b.sx, u),
                sy: lerp(a.sy, b.sy, u),
                opacity: lerp(a.opacity, b.opacity, u),
            };
        }
    }
    let last = *keys.last().unwrap();
    if looping && seg_len > last.time + 1e-6 && keys.len() > 1 {
        let first = keys[0];
        let span = (seg_len - last.time).max(1e-6);
        let u = ((lt - last.time) / span).clamp(0.0, 1.0) as f32;
        return ObjTKey {
            time: lt,
            x: lerp(last.x, first.x, u),
            y: lerp(last.y, first.y, u),
            angle: lerp_angle(last.angle, first.angle, u),
            sx: lerp(last.sx, first.sx, u),
            sy: lerp(last.sy, first.sy, u),
            opacity: lerp(last.opacity, first.opacity, u),
            ..last
        };
    }
    ObjTKey { time: lt, ..last }
}

struct TimelineIndex {
    seg_idx: usize,
    seg_start: f64,
    seg_len: f64,
}

fn ml_segment(ml: &[MlKey], length_ms: f64, t: f64) -> TimelineIndex {
    if ml.is_empty() {
        return TimelineIndex { seg_idx: 0, seg_start: 0.0, seg_len: length_ms.max(1.0) };
    }
    let mut idx = 0;
    for (i, k) in ml.iter().enumerate() {
        if t >= k.time - 1e-6 {
            idx = i;
        }
    }
    let start = ml[idx].time;
    let end = if idx + 1 < ml.len() { ml[idx + 1].time } else { length_ms.max(start + 1.0) };
    TimelineIndex { seg_idx: idx, seg_start: start, seg_len: (end - start).max(1.0) }
}

fn sample_bone(
    bone_decl_id: &str,
    t: f64,
    ml: &[MlKey],
    length_ms: f64,
    timelines: &BTreeMap<String, TimelineKind>,
    looping: bool,
) -> (f32, f32, f32, f32, f32) {
    if ml.is_empty() {
        return (0.0, 0.0, 0.0, 1.0, 1.0);
    }
    let seg = ml_segment(ml, length_ms, t);
    let lt = t - seg.seg_start;
    let eval = |seg_idx: usize, local_t: f64, seg_len: f64| -> Option<(f32, f32, f32, f32, f32)> {
        let br = ml[seg_idx].bone_refs.iter().find(|b| b.bone_decl_id == bone_decl_id)?;
        match timelines.get(&br.timeline_id) {
            Some(TimelineKind::Bone(keys)) if !keys.is_empty() => {
                let k = interp_bone(keys, local_t, seg_len, looping);
                Some((k.x, k.y, k.angle, k.sx, k.sy))
            }
            _ => None,
        }
    };
    if let Some(v) = eval(seg.seg_idx, lt, seg.seg_len) {
        return v;
    }
    for prev in (0..seg.seg_idx).rev() {
        let prev_end = if prev + 1 < ml.len() { ml[prev + 1].time - ml[prev].time } else { seg.seg_len };
        if let Some(v) = eval(prev, prev_end, prev_end) {
            return v;
        }
    }
    (0.0, 0.0, 0.0, 1.0, 1.0)
}

struct Track {
    parent_open: Option<String>,
    timeline_id: String,
    sprite_bone_id: String,
}

fn sample_obj(
    track: &Track,
    t: f64,
    ml: &[MlKey],
    length_ms: f64,
    decl_open_to_id: &BTreeMap<String, String>,
    timelines: &BTreeMap<String, TimelineKind>,
    looping: bool,
) -> Option<SampledObj> {
    let timeline_keys = match timelines.get(&track.timeline_id) {
        Some(TimelineKind::Obj(keys)) if !keys.is_empty() => keys,
        _ => return None,
    };
    if ml.is_empty() {
        let k = interp_obj(timeline_keys, t, length_ms.max(1.0), looping);
        return Some(SampledObj { x: k.x, y: k.y, angle: k.angle, sx: k.sx, sy: k.sy, folder: k.folder, line: k.line, alpha: k.opacity });
    }
    let seg = ml_segment(ml, length_ms, t);
    let ml_key = &ml[seg.seg_idx];
    let has_ref = ml_key.obj_refs.iter().any(|or| {
        if or.timeline_id != track.timeline_id {
            return false;
        }
        let pd = ml_key
            .bone_refs
            .iter()
            .find(|b| b.ref_id == or.parent_ref)
            .map(|b| b.bone_decl_id.clone())
            .or_else(|| decl_open_to_id.contains_key(&or.parent_ref).then(|| or.parent_ref.clone()));
        let po = pd.as_ref().and_then(|d| decl_open_to_id.get(d)).cloned();
        po == track.parent_open
    });
    if !has_ref {
        return None;
    }
    let k = interp_obj(timeline_keys, t - seg.seg_start, seg.seg_len, looping);
    Some(SampledObj { x: k.x, y: k.y, angle: k.angle, sx: k.sx, sy: k.sy, folder: k.folder, line: k.line, alpha: k.opacity })
}

fn local_quad(px: f32, py: f32, w: f32, h: f32) -> [[f32; 2]; 4] {
    let lx = -px * w;
    let ty = -(1.0 - py) * h;
    [[lx, ty], [lx + w, ty], [lx + w, ty + h], [lx, ty + h]]
}

fn world_matrices(ordered_ids: &[String], parents: &BTreeMap<String, Option<String>>, locals: &BTreeMap<String, Transform>) -> BTreeMap<String, Affine2> {
    let mut out: BTreeMap<String, Affine2> = BTreeMap::new();
    for id in ordered_ids {
        let local = locals.get(id).copied().unwrap_or_default().to_affine();
        let w = match parents.get(id).and_then(|p| p.as_deref()) {
            Some(p) => out.get(p).copied().unwrap_or(Affine2::IDENTITY).then(&local),
            None => local,
        };
        out.insert(id.clone(), w);
    }
    out
}

pub(super) fn import_scml(
    bytes: &[u8],
    main_name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let text = std::str::from_utf8(bytes).map_err(|e| Open2dError::invalid_input(format!("SCML is not valid UTF-8 XML: {e}")))?;
    let root = XmlNode::parse(text).map_err(|e| Open2dError::invalid_input(format!("Invalid SCML XML: {e}")))?;
    if root.tag != "spriter_data" {
        return Err(Open2dError::invalid_input(format!("SCML root tag must be <spriter_data>, found <{}>", root.tag)));
    }
    let version = root.attr("version").unwrap_or("1.0").to_owned();

    let mut files: BTreeMap<(i32, i32), ScmlFile> = BTreeMap::new();
    for (fpos, folder) in children(&root, "folder").into_iter().enumerate() {
        let fid = folder.attr("id").and_then(|s| s.parse::<i32>().ok()).unwrap_or(fpos as i32);
        for (lpos, file) in children(folder, "file").into_iter().enumerate() {
            let lid = file.attr("id").and_then(|s| s.parse::<i32>().ok()).unwrap_or(lpos as i32);
            let entry = ScmlFile {
                name: file.attr("name").unwrap_or("").to_owned(),
                width: attr_num(file, "width", 32.0).max(1.0),
                height: attr_num(file, "height", 32.0).max(1.0),
                pivot_x: attr_num(file, "pivot_x", 0.0),
                pivot_y: attr_num(file, "pivot_y", 1.0),
            };
            files.entry((fid, lid)).or_insert_with(|| entry.clone());
            files.entry((fpos as i32, lpos as i32)).or_insert(entry);
        }
    }

    let entities = children(&root, "entity");
    if entities.is_empty() {
        return Err(Open2dError::invalid_input("SCML contains no <entity> elements"));
    }
    let entity = if let Some(want) = request.entry.as_deref() {
        entities.iter().copied().find(|e| e.attr("name") == Some(want)).ok_or_else(|| {
            let avail: Vec<&str> = entities.iter().map(|e| e.attr("name").unwrap_or("")).collect();
            Open2dError::invalid_input(format!("SCML entity `{want}` not found; available entities: {avail:?}"))
        })?
    } else {
        entities[0]
    };
    let entity_name = entity.attr("name").unwrap_or(main_name).to_owned();
    let mut notes = Vec::new();
    if entities.len() > 1 {
        notes.push(format!("SCML document has {} entities; imported `{entity_name}` (use `entry` to select another entity)", entities.len()));
    }

    let mut decl_bones: Vec<(String, String, Option<String>)> = Vec::new();
    let mut decl_to_open: BTreeMap<String, String> = BTreeMap::new();
    if let Some(bones_node) = children(entity, "bones").into_iter().next() {
        for (bpos, b) in children(bones_node, "bone").into_iter().enumerate() {
            let id = b.attr("id").map(|s| s.to_owned()).unwrap_or_else(|| bpos.to_string());
            let oid = format!("scml-bone-{bpos}-{}", sanitize_id(&id));
            let parent_decl = b.attr("parent").map(|s| s.to_owned());
            decl_to_open.insert(id.clone(), oid.clone());
            decl_bones.push((id, oid, parent_decl));
        }
    }

    let decl_index: BTreeMap<&str, usize> = decl_bones.iter().enumerate().map(|(i, b)| (b.0.as_str(), i)).collect();
    let mut topo: Vec<usize> = Vec::new();
    let mut state = vec![0u8; decl_bones.len()];
    fn visit(idx: usize, decl_bones: &[(String, String, Option<String>)], decl_index: &BTreeMap<&str, usize>, state: &mut [u8], topo: &mut Vec<usize>) {
        if state[idx] != 0 {
            return;
        }
        state[idx] = 1;
        if let Some(p) = decl_bones[idx].2.as_deref() {
            if let Some(&pi) = decl_index.get(p) {
                if pi != idx {
                    visit(pi, decl_bones, decl_index, state, topo);
                }
            }
        }
        state[idx] = 2;
        topo.push(idx);
    }
    for i in 0..decl_bones.len() {
        visit(i, &decl_bones, &decl_index, &mut state, &mut topo);
    }

    let anims: Vec<&XmlNode> = children(entity, "animations").into_iter().flat_map(|a| children(a, "animation")).collect();
    if anims.is_empty() {
        return Err(Open2dError::invalid_input("SCML entity contains no <animation> elements"));
    }
    let selected_anim = if let Some(want) = request.animation.as_deref() {
        anims.iter().copied().find(|a| a.attr("name") == Some(want)).ok_or_else(|| {
            let avail: Vec<&str> = anims.iter().map(|a| a.attr("name").unwrap_or("")).collect();
            Open2dError::invalid_input(format!("SCML animation `{want}` not found; available animations: {avail:?}"))
        })?
    } else {
        anims[0]
    };
    let anim_name = selected_anim.attr("name").unwrap_or("animation").to_owned();
    let length_ms = attr_num(selected_anim, "length", 1000.0).max(1.0) as f64;
    let looping = match selected_anim.attr("looping") {
        Some("false") | Some("0") => false,
        _ => true,
    };

    let mut timelines: BTreeMap<String, TimelineKind> = BTreeMap::new();
    let mut non_linear_curves = false;
    let mut non_uniform_scale = false;
    for tl in children(selected_anim, "timeline") {
        let tid = tl.attr("id").unwrap_or("").to_owned();
        let obj_type = tl.attr("object_type").unwrap_or("obj");
        let mut k_nodes = children(&tl, "key");
        k_nodes.sort_by(|a, b| attr_num(a, "time", 0.0).partial_cmp(&attr_num(b, "time", 0.0)).unwrap_or(std::cmp::Ordering::Equal));
        for k in &k_nodes {
            if let Some(ct) = k.attr("curve_type") {
                if ct != "linear" {
                    non_linear_curves = true;
                }
            }
        }
        if obj_type == "bone" {
            let mut out = Vec::new();
            for k in k_nodes {
                if let Some(bn) = children(k, "bone").into_iter().next() {
                    let sx = attr_num(bn, "scale_x", 1.0);
                    let sy = attr_num(bn, "scale_y", 1.0);
                    if (sx - sy).abs() > 1e-3 {
                        non_uniform_scale = true;
                    }
                    out.push(BoneTKey {
                        time: attr_num(k, "time", 0.0) as f64,
                        x: attr_num(bn, "x", 0.0),
                        y: attr_num(bn, "y", 0.0),
                        angle: attr_num(bn, "angle", 0.0),
                        sx,
                        sy,
                    });
                }
            }
            timelines.insert(tid, TimelineKind::Bone(out));
        } else {
            let mut out = Vec::new();
            for k in k_nodes {
                if let Some(ob) = children(k, "object").into_iter().next() {
                    let sx = attr_num(ob, "scale_x", 1.0);
                    let sy = attr_num(ob, "scale_y", 1.0);
                    if (sx - sy).abs() > 1e-3 {
                        non_uniform_scale = true;
                    }
                    out.push(ObjTKey {
                        time: attr_num(k, "time", 0.0) as f64,
                        folder: attr_num(ob, "folder", 0.0) as i32,
                        line: attr_num(ob, "line", 0.0) as i32,
                        x: attr_num(ob, "x", 0.0),
                        y: attr_num(ob, "y", 0.0),
                        angle: attr_num(ob, "angle", 0.0),
                        sx,
                        sy,
                        opacity: attr_num(ob, "opacity", 1.0).clamp(0.0, 1.0),
                    });
                }
            }
            timelines.insert(tid, TimelineKind::Obj(out));
        }
    }

    let mut ml: Vec<MlKey> = Vec::new();
    if let Some(mln) = children(selected_anim, "mainline").into_iter().next() {
        let mut k_nodes = children(mln, "key");
        k_nodes.sort_by(|a, b| attr_num(a, "time", 0.0).partial_cmp(&attr_num(b, "time", 0.0)).unwrap_or(std::cmp::Ordering::Equal));
        for k in k_nodes {
            let mut bone_refs = Vec::new();
            for br in children(k, "bone_ref") {
                bone_refs.push(MlBoneRef {
                    ref_id: br.attr("id").unwrap_or("").to_owned(),
                    bone_decl_id: br.attr("parent").unwrap_or("").to_owned(),
                    timeline_id: br.attr("timeline").unwrap_or("").to_owned(),
                });
            }
            let mut obj_refs = Vec::new();
            for or in children(k, "object_ref") {
                obj_refs.push(MlObjRef {
                    parent_ref: or.attr("parent").unwrap_or("").to_owned(),
                    timeline_id: or.attr("timeline").unwrap_or("").to_owned(),
                });
            }
            ml.push(MlKey { time: attr_num(k, "time", 0.0) as f64, bone_refs, obj_refs });
        }
    }

    let mut tracks: Vec<Track> = Vec::new();
    let mut track_seen: BTreeSet<(Option<String>, String)> = BTreeSet::new();
    for k in &ml {
        for or in &k.obj_refs {
            let pd = k.bone_refs.iter().find(|b| b.ref_id == or.parent_ref).map(|b| b.bone_decl_id.clone())
                .or_else(|| decl_to_open.contains_key(&or.parent_ref).then(|| or.parent_ref.clone()));
            let parent_open = pd.as_ref().and_then(|d| decl_to_open.get(d)).cloned();
            let pair = (parent_open.clone(), or.timeline_id.clone());
            if track_seen.insert(pair) {
                let sprite_bone_id = format!("scml-sprite-{}-{}", tracks.len(), sanitize_id(&or.timeline_id));
                tracks.push(Track { parent_open, timeline_id: or.timeline_id.clone(), sprite_bone_id });
            }
        }
    }
    if ml.is_empty() {
        for (tid, kind) in &timelines {
            if matches!(kind, TimelineKind::Obj(_)) && !track_seen.iter().any(|(_, t)| t == tid) {
                tracks.push(Track { parent_open: None, timeline_id: tid.clone(), sprite_bone_id: format!("scml-sprite-root-{}", sanitize_id(tid)) });
            }
        }
    }

    let fps = request.fps.unwrap_or(24).clamp(1, 120);
    let duration_frames = ((length_ms / 1000.0) * fps as f64).round().max(1.0) as u32;

    // Decode required textures before geometry so rest mesh sizes match real bitmaps.
    let mut needed_files: BTreeSet<(i32, i32)> = BTreeSet::new();
    for kind in timelines.values() {
        if let TimelineKind::Obj(keys) = kind {
            for k in keys {
                needed_files.insert((k.folder, k.line));
            }
        }
    }
    let mut assets: Vec<BitmapAsset> = Vec::new();
    let mut asset_map: BTreeMap<(i32, i32), String> = BTreeMap::new();
    let mut dims_map: BTreeMap<(i32, i32), (f32, f32)> = BTreeMap::new();
    let mut dependencies: Vec<DependencyStatus> = Vec::new();
    let mut placeholder_count = 0usize;
    let mut losses: Vec<ImportLoss> = Vec::new();
    let mut source_map: BTreeMap<String, String> = BTreeMap::new();

    for pair in &needed_files {
        let sf = match files.get(pair) {
            Some(f) => f,
            None => continue,
        };
        let aid = format!("scml-tex-{}-{}", pair.0, pair.1);
        let loaded = loader.read_rel(main_dir, &sf.name).or_else(|| loader.find_named_file(&sf.name));
        match loaded.and_then(|(_, b)| decode_still_bytes(&b).ok()) {
            Some((w, h, rgba)) => {
                assets.push(BitmapAsset { id: aid.clone(), width: w, height: h, rgba });
                dims_map.insert(*pair, (w as f32, h as f32));
                dependencies.push(DependencyStatus { kind: "texture".to_owned(), path: sf.name.clone(), status: "loaded".to_owned(), detail: format!("{}x{} decoded natively", w, h) });
            }
            None => {
                if request.strict {
                    return Err(Open2dError::invalid_input(format!("Spriter SCML file texture `{}` (folder {}, line {}) not found or undecodable (strict mode refuses placeholders)", sf.name, pair.0, pair.1)));
                }
                placeholder_count += 1;
                assets.push(placeholder_asset(&aid));
                dims_map.insert(*pair, (sf.width, sf.height));
                add_loss(&mut losses, "placeholder-texture", "Spriter SCML file", &sf.name, format!("File `{}` could not be loaded; assigned 1x1 magenta placeholder", sf.name));
                dependencies.push(DependencyStatus { kind: "texture".to_owned(), path: sf.name.clone(), status: "placeholder".to_owned(), detail: "File texture missing or undecodable; 1x1 placeholder used".to_owned() });
            }
        }
        source_map.insert(aid.clone(), sf.name.clone());
        asset_map.insert(*pair, aid);
    }

    // Ordered bone id list and parent map (declared topological order then sprite virtual bones).
    let mut ordered_ids: Vec<String> = Vec::new();
    let mut parent_map: BTreeMap<String, Option<String>> = BTreeMap::new();
    for &di in &topo {
        let (_, ref oid, ref pd) = decl_bones[di];
        ordered_ids.push(oid.clone());
        parent_map.insert(oid.clone(), pd.as_deref().and_then(|p| decl_to_open.get(p)).cloned());
    }
    for tr in &tracks {
        ordered_ids.push(tr.sprite_bone_id.clone());
        parent_map.insert(tr.sprite_bone_id.clone(), tr.parent_open.clone());
    }

    let mut all_bone_locals: Vec<BTreeMap<String, Transform>> = Vec::with_capacity(duration_frames as usize);
    let mut all_obj: Vec<Vec<Option<SampledObj>>> = Vec::with_capacity(duration_frames as usize);
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    let mut any_quad = false;
    let mut draw_order_changed = false;

    if ml.len() > 1 {
        let first_order: Vec<&String> = ml[0].obj_refs.iter().map(|o| &o.timeline_id).collect();
        for k in ml.iter().skip(1) {
            let ko: Vec<&String> = k.obj_refs.iter().map(|o| &o.timeline_id).collect();
            let common_a: Vec<&&String> = first_order.iter().filter(|id| ko.contains(id)).collect();
            let common_b: Vec<&&String> = ko.iter().filter(|id| first_order.contains(id)).collect();
            if common_a != common_b {
                draw_order_changed = true;
            }
        }
    }

    for f in 0..duration_frames {
        let t = if duration_frames <= 1 { 0.0 } else { (f as f64 / duration_frames as f64) * length_ms };
        let mut locals: BTreeMap<String, Transform> = BTreeMap::new();
        for (di, (_, oid, _)) in decl_bones.iter().enumerate() {
            let (bx, by, bang, bsx, bsy) = sample_bone(&decl_bones[di].0, t, &ml, length_ms, &timelines, looping);
            locals.insert(oid.clone(), Transform { x: bx, y: -by, rotation: -bang, scale: uniform_scale(bsx, bsy) });
        }
        let worlds_no_origin = world_matrices(&ordered_ids, &parent_map, &locals);
        let mut obj_row = Vec::with_capacity(tracks.len());
        for tr in &tracks {
            let s = sample_obj(tr, t, &ml, length_ms, &decl_to_open, &timelines, looping);
            if let Some(sv) = s {
                let obj_local = Transform { x: sv.x, y: -sv.y, rotation: -sv.angle, scale: uniform_scale(sv.sx, sv.sy) };
                locals.insert(tr.sprite_bone_id.clone(), obj_local);
                if let Some((tw, th)) = dims_map.get(&(sv.folder, sv.line)) {
                    if let Some(sf) = files.get(&(sv.folder, sv.line)) {
                        let ow = worlds_no_origin.get(&tr.sprite_bone_id).copied().unwrap_or(Affine2::IDENTITY);
                        for corner in local_quad(sf.pivot_x, sf.pivot_y, *tw, *th) {
                            let p = ow.apply(corner);
                            min_x = min_x.min(p[0]);
                            min_y = min_y.min(p[1]);
                            max_x = max_x.max(p[0]);
                            max_y = max_y.max(p[1]);
                            any_quad = true;
                        }
                    }
                }
            }
            obj_row.push(s);
        }
        all_bone_locals.push(locals);
        all_obj.push(obj_row);
    }

    let pad = 24.0;
    let (origin_x, origin_y, canvas_w, canvas_h) = if any_quad {
        ((-min_x + pad), (-min_y + pad), (max_x - min_x + 2.0 * pad).ceil().max(32.0) as u32, (max_y - min_y + 2.0 * pad).ceil().max(32.0) as u32)
    } else {
        (128.0, 128.0, 256, 256)
    };

    // Apply origin offset to root bones (no parent) and build pose keys and rest worlds.
    let mut pose_keys: Vec<SkeletonPoseKey> = Vec::with_capacity(duration_frames as usize);
    for f in 0..duration_frames as usize {
        let mut m = all_bone_locals[f].clone();
        for id in &ordered_ids {
            if parent_map.get(id).and_then(|p| p.as_deref()).is_none() {
                if let Some(tr) = m.get_mut(id) {
                    tr.x += origin_x;
                    tr.y += origin_y;
                }
            }
        }
        pose_keys.push(SkeletonPoseKey { local_affines: BTreeMap::new(), frame: f as u32, name: None, locals: m });
    }
    let rest_locals = pose_keys[0].locals.clone();
    let rest_worlds = world_matrices(&ordered_ids, &parent_map, &rest_locals);

    let mut bone_defs: Vec<BoneDef> = Vec::new();
    for &di in &topo {
        let (_, ref oid, _) = decl_bones[di];
        let parent_open = parent_map.get(oid).cloned().flatten();
        bone_defs.push(BoneDef { rest_affine: None, id: oid.clone(), parent: parent_open, rest: rest_locals.get(oid).copied().unwrap_or_default(), pivot: [0.0, 0.0] });
    }
    for tr in &tracks {
        bone_defs.push(BoneDef { rest_affine: None,
            id: tr.sprite_bone_id.clone(),
            parent: tr.parent_open.clone(),
            rest: rest_locals.get(&tr.sprite_bone_id).copied().unwrap_or_default(),
            pivot: [0.0, 0.0],
        });
    }

    let mut elements = Vec::new();
    let mut layers = Vec::new();
    let mut unmapped_displays = 0usize;
    for (ti, tr) in tracks.iter().enumerate() {
        let mut pairs_in_track: BTreeSet<(i32, i32)> = BTreeSet::new();
        for f in 0..duration_frames as usize {
            if let Some(Some(s)) = all_obj.get(f).and_then(|row| row.get(ti)) {
                pairs_in_track.insert((s.folder, s.line));
            }
        }
        for (sub, pair) in pairs_in_track.iter().enumerate() {
            let aid = match asset_map.get(pair) {
                Some(a) => a.clone(),
                None => {
                    unmapped_displays += 1;
                    continue;
                }
            };
            let (tw, th) = dims_map.get(pair).copied().unwrap_or((32.0, 32.0));
            let sf = files.get(pair);
            let (px, py) = sf.map(|f| (f.pivot_x, f.pivot_y)).unwrap_or((0.0, 1.0));
            let slot_name = sf.map(|f| {
                let base = f.name.rsplit(['/', '\\']).next().unwrap_or(&f.name);
                base.rsplit_once('.').map(|(s, _)| s.to_owned()).unwrap_or_else(|| base.to_owned())
            }).unwrap_or_else(|| format!("obj-{}-{}", pair.0, pair.1));

            let sprite_bone_id = &tr.sprite_bone_id;
            let rw = rest_worlds.get(sprite_bone_id).copied().unwrap_or(Affine2::IDENTITY);
            let corners = local_quad(px, py, tw, th);
            let mesh_def = MeshDef {
                vertices: corners.iter().map(|c| {
                    let p = rw.apply(*c);
                    MeshVertex { rest: p, uv: [0.0, 0.0] }
                }).collect::<Vec<_>>(),
                triangles: vec![[0, 1, 2], [0, 2, 3]],
            };
            let mut mesh_def = mesh_def;
            mesh_def.vertices[0].uv = [0.0, 0.0];
            mesh_def.vertices[1].uv = [1.0, 0.0];
            mesh_def.vertices[2].uv = [1.0, 1.0];
            mesh_def.vertices[3].uv = [0.0, 1.0];
            let weights: Vec<Vec<BoneWeight>> = (0..4).map(|_| vec![BoneWeight { bone: sprite_bone_id.clone(), weight: 1.0 }]).collect();

            let key = format!("scml-track-{ti}-att-{}-{}", pair.0, pair.1);
            let mut slot_keys: Vec<Option<String>> = Vec::with_capacity(duration_frames as usize);
            let mut alpha_sum = 0.0f32;
            let mut alpha_n = 0usize;
            for f in 0..duration_frames as usize {
                let matched = all_obj.get(f).and_then(|row| row.get(ti)).and_then(|s| *s).filter(|s| (s.folder, s.line) == *pair);
                if let Some(ms) = matched {
                    slot_keys.push(Some(key.clone()));
                    alpha_sum += ms.alpha;
                    alpha_n += 1;
                } else {
                    slot_keys.push(None);
                }
            }
            let alpha = if alpha_n > 0 { alpha_sum / alpha_n as f32 } else { 1.0 };
            let layer_id = format!("scml-layer-{}-{}", ti, sub);
            let elem_id = format!("scml-elem-{}-{}", ti, sub);
            push_mesh_layer(&mut elements, &mut layers, &layer_id, &elem_id, &aid, &slot_name, &slot_keys, &key, duration_frames, &mesh_def, &weights, alpha, ti, sub as i32, Vec::new(), "normal".to_owned(), Vec::new(), [1.0, 1.0, 1.0], Vec::new(), [0.0, 0.0, 0.0], Vec::new(), None);
        }
    }

    // Timeline events -> TimelineEvent.
    let mut events: Vec<TimelineEvent> = Vec::new();
    let mut has_event_ref = false;
    for el in children(selected_anim, "eventline") {
        let el_id = el.attr("id").unwrap_or("0");
        for (ki, k) in children(el, "key").into_iter().enumerate() {
            let t_ms = attr_num(k, "time", 0.0) as f64;
            let frame = ((t_ms / length_ms) * duration_frames as f64).round() as u32;
            let value = k.attr("value").unwrap_or("").to_owned();
            events.push(TimelineEvent {
                id: format!("scml-event-{el_id}-{}", k.attr("id").unwrap_or(&ki.to_string())),
                name: value,
                frame: frame.min(duration_frames.saturating_sub(1)),
                payload: None,
            });
        }
    }
    if let Some(mln) = children(selected_anim, "mainline").into_iter().next() {
        if mln.children.iter().any(|k| children(k, "event_ref").len() > 0) {
            has_event_ref = true;
        }
    }

    let mut project = new_project(main_name, canvas_w, canvas_h, fps, duration_frames, looping)?;
    project.name = entity_name.clone();
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    {
        let comp = &mut project.components[root_index];
        comp.elements = elements;
        comp.layers = layers;
        comp.skeleton = Some(SkeletonDef { bones: bone_defs, attach_points: Vec::new(), pose_keys, weights: None });
        comp.events = events;
    }
    project.assets = assets;

    notes.push(format!(
        "Baked Spriter SCML entity `{entity_name}` animation `{anim_name}` by FK sampling into Open2D `poseKeys` ({} frames at {} fps, length {} ms); SCML y-up/counter-clockwise converted to y-down/clockwise",
        duration_frames, fps, length_ms
    ));
    if non_linear_curves {
        add_loss(&mut losses, "non-linear-curve-sampled-linearly", "Spriter SCML timeline curve", &anim_name, "Non-linear curve_type keys were approximated by piecewise linear interpolation between adjacent keys");
    }
    if non_uniform_scale {
        add_loss(&mut losses, "non-uniform-scale-approximated", "Spriter SCML scale", &anim_name, "Non-uniform scale_x/scale_y approximated by mean uniform scale (Open2D bone transform uses uniform scale)");
    }
    if draw_order_changed {
        add_loss(&mut losses, "z-order-key-change-approximated", "Spriter SCML draw order", &anim_name, "Mainline object_ref order changes across keys; layer draw order fixed by first mainline appearance");
    }
    if has_event_ref {
        notes.push("SCML mainline <event_ref> links were not expanded per reference; <eventline> <key value> events were exported as TimelineEvent entries".to_owned());
    }
    if !ml.is_empty() {
        notes.push("Mainline bone_ref/object_ref `<parent>` links resolved to SCML bone IDs; root bone canvas origin centered on sampled bounding box".to_owned());
    }

    verify_roundtrip(&project)?;
    let root_comp = &project.components[root_index];
    let layers_created = root_comp.layers.len();
    let mut achieved: Vec<&str> = vec!["F0"];
    if layers_created > 0 && placeholder_count == 0 && unmapped_displays == 0 {
        achieved.push("F1");
    } else if layers_created > 0 {
        notes.push(format!("F1 static restoration not fully claimed: placeholder_count={placeholder_count}, unmapped_displays={unmapped_displays}"));
    }
    let has_pose = !root_comp.skeleton.as_ref().map(|s| s.pose_keys.is_empty()).unwrap_or(true) && !decl_bones.is_empty();
    if has_pose {
        achieved.push("F2");
    }
    achieved.push("F3");
    achieved.push("F4");
    let achieved_level = highest_level(&achieved);

    let animations: Vec<AnimationInfo> = anims.iter().map(|a| {
        let aname = a.attr("name").unwrap_or("animation").to_owned();
        let len_ms = attr_num(a, "length", 0.0).max(0.0) as f64;
        AnimationInfo { name: aname.clone(), duration_seconds: len_ms / 1000.0, imported: aname == anim_name }
    }).collect();

    let assets_len = project.assets.len();
    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: "spriter-scml".to_owned(),
            format_version: version,
            achieved_level,
            levels: levels_for(&achieved),
            losses,
            source_map,
            dependencies,
            animations,
            layers_created,
            parameters_created: 0,
            assets_created: assets_len,
            verified_roundtrip: true,
            notes,
        },
    })
}
