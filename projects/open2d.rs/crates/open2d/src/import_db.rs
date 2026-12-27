//! Native DragonBones JSON armature import (5.x contracts): skeleton hierarchy, slot
//! image/mesh displays with atlas/standalone textures, weighted and unweighted mesh LBS,
//! sampled pose tracks (`poseKeys`), slot display switching and timeline events.

use std::collections::{BTreeMap, BTreeSet};

use geometry::Affine2;
use serde_json::{Value, json};

use crate::model::{BitmapAsset, Element, Layer, MeshDef, MeshVertex, TimelineEvent, Transform};
use crate::skeleton::{BoneDef, BoneWeight, SkeletonDef, SkeletonPoseKey};

use super::import_json_atlas::{
    JsonAtlasData, extract_region_canvas, find_region_spec, load_json_atlas_page,
    parse_json_atlas_value,
};
use super::{
    AnimationInfo, DependencyStatus, ImportAssetRequest, ImportAssetResult, ImportLoss,
    ImportReport, Open2dError, ResourceLoader, add_loss, highest_level, levels_for,
    new_project, placeholder_asset, push_mesh_layer, sanitize_id, uniform_scale,
    verify_roundtrip,
};

fn v_num(v: &Value, key: &str, def: f64) -> f64 {
    v.get(key).and_then(Value::as_f64).filter(|n| n.is_finite()).unwrap_or(def)
}

fn v_str<'a>(v: &'a Value, key: &str, def: &'a str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or(def)
}

fn v_bool(v: &Value, key: &str, def: bool) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        _ => def,
    }
}

fn f32_arr(v: Option<&Value>) -> Vec<f32> {
    v.and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect())
        .unwrap_or_default()
}

fn u32_arr(v: Option<&Value>) -> Vec<u32> {
    v.and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|x| x.as_u64()).map(|x| x as u32).collect())
        .unwrap_or_default()
}

fn affine_from_fields(x: f32, y: f32, rot_deg: f32, scx: f32, scy: f32) -> Affine2 {
    if (scx - scy).abs() < 1e-6 {
        Transform { x, y, rotation: rot_deg, scale: scx }.to_affine()
    } else {
        let r = (rot_deg as f64).to_radians();
        let (s, c) = r.sin_cos();
        let (s, c) = (s as f32, c as f32);
        Affine2 { a: c * scx, b: s * scx, c: -s * scy, d: c * scy, tx: x, ty: y }
    }
}

fn display_transform_affine(t: &Value) -> (Affine2, bool) {
    let x = v_num(t, "x", 0.0) as f32;
    let y = v_num(t, "y", 0.0) as f32;
    let has_sk = t.get("skX").is_some() || t.get("skY").is_some();
    let (rot, skew) = if t.get("rotate").is_some() || t.get("skew").is_some() {
        (v_num(t, "rotate", 0.0), v_num(t, "skew", 0.0))
    } else if has_sk {
        let sk_y = v_num(t, "skY", 0.0);
        (sk_y, v_num(t, "skX", 0.0) - sk_y)
    } else {
        (0.0, 0.0)
    };
    let scx = t.get("scX").or_else(|| t.get("scaleX")).and_then(Value::as_f64).unwrap_or(1.0);
    let scy = t.get("scY").or_else(|| t.get("scaleY")).and_then(Value::as_f64).unwrap_or(1.0);
    let m = if skew.abs() < 1e-4 {
        affine_from_fields(x, y, rot as f32, scx as f32, scy as f32)
    } else {
        let rr = (rot as f64).to_radians();
        let rs = ((rot + skew) as f64).to_radians();
        let (s1, c1) = (rr.sin(), rr.cos());
        let (s2, c2) = (rs.sin(), rs.cos());
        Affine2 {
            a: (c1 * scx) as f32,
            b: (s1 * scx) as f32,
            c: (-s2 * scy) as f32,
            d: (c2 * scy) as f32,
            tx: x,
            ty: y,
        }
    };
    (m, skew.abs() > 1e-4)
}

fn find_timeline<'a>(obj: &'a Value, primary: &str, fallback: &str) -> Option<&'a Vec<Value>> {
    obj.get(primary).and_then(Value::as_array).filter(|a| !a.is_empty())
        .or_else(|| obj.get(fallback).and_then(Value::as_array).filter(|a| !a.is_empty()))
}

/// Expands DragonBones keyframe array (`duration` frames per entry, default 1) into an
/// integer-indexed step timeline of values.
fn expand_step_timeline<T, F>(frames: &[Value], anim_dur: u32, default: T, mut value_of: F) -> Vec<T>
where
    T: Clone,
    F: FnMut(&Value) -> T,
{
    let mut out = vec![default; anim_dur.max(1) as usize];
    let mut cursor = 0u32;
    for entry in frames {
        if cursor >= anim_dur {
            break;
        }
        let dur = (v_num(entry, "duration", 1.0).round() as i64).max(1) as u32;
        let val = value_of(entry);
        let end = cursor.saturating_add(dur).min(anim_dur);
        for f in cursor..end {
            out[f as usize] = val.clone();
        }
        cursor = cursor.saturating_add(dur);
    }
    out
}

fn normalize_delta_deg(d: f64) -> f64 {
    let mut r = d % 360.0;
    if r > 180.0 {
        r -= 360.0;
    }
    if r < -180.0 {
        r += 360.0;
    }
    r
}

fn display_type_id(d: &Value) -> i32 {
    match d.get("type") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) as i32,
        Some(Value::String(s)) => match s.as_str() {
            "armature" => 1,
            "mesh" => 2,
            "boundingBox" => 3,
            "path" => 4,
            _ => 0,
        },
        _ => 0,
    }
}

fn slot_active_key(di: usize, displays: &[&Value]) -> Option<String> {
    if di >= displays.len() {
        return None;
    }
    let name = displays[di].get("name").and_then(Value::as_str).unwrap_or("disp");
    Some(format!("disp-{di}-{}", sanitize_id(name)))
}

fn has_easing(entry: &Value) -> bool {
    match entry.get("tweenEasing") {
        None | Some(Value::Null) => false,
        Some(Value::Number(n)) => {
            let v = n.as_f64().unwrap_or(0.0);
            !(v == -1.0 || v == 0.0)
        }
        _ => true,
    }
}

pub(super) fn import_dragonbones(
    root_val: &Value,
    main_name: &str,
    main_dir: &str,
    loader: &ResourceLoader,
    request: &ImportAssetRequest,
) -> Result<ImportAssetResult, Open2dError> {
    let version = root_val.get("version").map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())).unwrap_or_else(|| "5.5".to_owned());
    let armatures = root_val.get("armature").and_then(Value::as_array).filter(|a| !a.is_empty())
        .ok_or_else(|| Open2dError::invalid_input("DragonBones JSON has no armature array"))?;
    let arm_idx = armatures.iter().position(|a| {
        request.entry.as_deref().map(|e| a.get("name").and_then(Value::as_str) == Some(e)).unwrap_or(false)
    }).unwrap_or(0);
    let arm = &armatures[arm_idx];
    let arm_name = v_str(arm, "name", "armature");
    let fps = (v_num(arm, "frameRate", v_num(root_val, "frameRate", 24.0)).round() as u32).clamp(1, 120);

    let anim_arr = arm.get("animation").and_then(Value::as_array);
    let selected_anim = anim_arr.and_then(|arr| {
        if arr.is_empty() {
            return None;
        }
        if let Some(want) = &request.animation {
            if let Some(hit) = arr.iter().find(|a| v_str(a, "name", "") == want.as_str()) {
                return Some(hit);
            }
        }
        arr.iter().max_by_key(|a| v_num(a, "duration", 0.0) as i64)
    });
    let default_anim_dur = selected_anim.map(|a| (v_num(a, "duration", 1.0).round() as i64).max(1) as u32).unwrap_or(1);
    let duration_frames = request.duration_frames.unwrap_or(default_anim_dur).clamp(1, 3600);
    let loops = selected_anim.map(|a| v_num(a, "playTimes", 0.0) as i64 == 0).unwrap_or(true);

    let raw_bones = arm.get("bone").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut bone_names: Vec<String> = Vec::with_capacity(raw_bones.len());
    let mut used_names = BTreeSet::new();
    for (i, b) in raw_bones.iter().enumerate() {
        let base = if v_str(b, "name", "").is_empty() { format!("bone-{i}") } else { v_str(b, "name", "").to_owned() };
        bone_names.push(super::unique_name(&base, &mut used_names));
    }
    let mut name_to_raw: BTreeMap<String, usize> = BTreeMap::new();
    for (i, b) in raw_bones.iter().enumerate() {
        name_to_raw.entry(v_str(b, "name", "").to_owned()).or_insert(i);
    }

    let mut parent_raw: Vec<Option<usize>> = Vec::with_capacity(raw_bones.len());
    for (i, b) in raw_bones.iter().enumerate() {
        let p = b.get("parent").and_then(Value::as_str).and_then(|pn| name_to_raw.get(pn).copied()).filter(|&pi| pi != i);
        parent_raw.push(p);
    }

    let aabb = arm.get("aabb");
    let has_aabb = aabb.map(|a| v_num(a, "width", 0.0) > 0.0 && v_num(a, "height", 0.0) > 0.0).unwrap_or(false);
    let aabb_w = aabb.map(|a| v_num(a, "width", 0.0)).unwrap_or(0.0) as f32;
    let aabb_h = aabb.map(|a| v_num(a, "height", 0.0)).unwrap_or(0.0) as f32;
    let aabb_y = aabb.map(|a| v_num(a, "y", 0.0)).unwrap_or(0.0) as f32;
    let root_local_x = raw_bones.first().and_then(|b| b.get("transform")).map(|t| v_num(t, "x", 0.0)).unwrap_or(0.0) as f32;
    let default_w = if has_aabb { (aabb_w.ceil() as u32).max(256) } else { 1024 };
    let default_h = if has_aabb { (aabb_h.ceil() as u32).max(256) } else { 1024 };
    let canvas_w = request.width.unwrap_or(default_w).max(64);
    let canvas_h = request.height.unwrap_or(default_h).max(64);
    let origin_x = canvas_w as f32 * 0.5 - root_local_x;
    let origin_y = if has_aabb {
        canvas_h as f32 * 0.5 - (aabb_y + aabb_h * 0.5)
    } else {
        canvas_h as f32 * 0.75
    };

    let mut losses: Vec<ImportLoss> = Vec::new();
    let mut notes = Vec::new();
    let mut bone_defs: Vec<BoneDef> = Vec::with_capacity(raw_bones.len());
    let mut bone_ids: Vec<String> = Vec::with_capacity(raw_bones.len());
    let mut inherit_approx = false;
    let mut non_uniform_scale_count = 0usize;

    for (i, b) in raw_bones.iter().enumerate() {
        let (x, y, rot, scx, scy, skew_bad) = b.get("transform").map(|t| {
            let (m, skew_bad) = display_transform_affine(t);
            let r = m.b.atan2(m.a).to_degrees();
            let sx = (m.a * m.a + m.b * m.b).sqrt();
            let sy = (m.c * m.c + m.d * m.d).sqrt();
            (m.tx, m.ty, r, sx, sy, skew_bad)
        }).unwrap_or((0.0, 0.0, 0.0, 1.0, 1.0, false));
        if skew_bad {
            add_loss(&mut losses, "shear-unsupported", "DragonBones bone shear", &bone_names[i], "Bone rest skew/skX-skY is non-zero; Open2D Transform carries rotation and uniform scale only");
        }
        if (scx - scy).abs() > 1e-3 {
            non_uniform_scale_count += 1;
        }
        if !v_bool(b, "inheritTranslation", true) || !v_bool(b, "inheritRotation", true) || !v_bool(b, "inheritScale", true) {
            inherit_approx = true;
        }
        let mut lx = x;
        let mut ly = y;
        if parent_raw[i].is_none() {
            lx += origin_x;
            ly += origin_y;
        }
        let id = sanitize_id(&format!("db-bone-{i}-{}", bone_names[i]));
        let parent_id = parent_raw[i].map(|p| bone_ids[p].clone());
        let local = Transform { x: lx, y: ly, rotation: rot, scale: uniform_scale(scx, scy) };
        bone_defs.push(BoneDef { rest_affine: None, id: id.clone(), parent: parent_id, rest: local, pivot: [0.0, 0.0] });
        bone_ids.push(id);
    }
    if inherit_approx {
        add_loss(&mut losses, "dragonbones-inheritance-approximated", "DragonBones bone inheritance", arm_name, "Some bones disable inheritTranslation/inheritRotation/inheritScale; mapped to ordinary parent FK");
    }
    if non_uniform_scale_count > 0 {
        add_loss(&mut losses, "non-uniform-scale", "DragonBones non-uniform scale", arm_name, format!("{non_uniform_scale_count} bone(s) have non-uniform rest scaleX/scaleY; approximated by average magnitude scale"));
    }

    let local_affines: Vec<Affine2> = bone_defs.iter().map(|b| b.rest.to_affine()).collect();
    let mut rest_world_memo: Vec<Option<Affine2>> = vec![None; raw_bones.len()];
    fn world_of(idx: usize, parents: &[Option<usize>], locals: &[Affine2], memo: &mut [Option<Affine2>]) -> Affine2 {
        if let Some(m) = memo[idx] {
            return m;
        }
        let m = match parents[idx] {
            Some(p) if p != idx && p < parents.len() => world_of(p, parents, locals, memo).then(&locals[idx]),
            _ => locals[idx],
        };
        memo[idx] = Some(m);
        m
    }
    for i in 0..raw_bones.len() {
        let _ = world_of(i, &parent_raw, &local_affines, &mut rest_world_memo);
    }
    let rest_world: Vec<Affine2> = rest_world_memo.into_iter().map(|m| m.unwrap_or(Affine2::IDENTITY)).collect();

    let raw_slots = arm.get("slot").and_then(Value::as_array).cloned().unwrap_or_default();
    let slot_count = raw_slots.len();
    let mut slot_bone: Vec<usize> = Vec::with_capacity(slot_count);
    let mut slot_names: Vec<String> = Vec::with_capacity(slot_count);
    for (si, s) in raw_slots.iter().enumerate() {
        let sname = v_str(s, "name", "");
        slot_names.push(if sname.is_empty() { format!("slot-{si}") } else { sname.to_owned() });
        let bi = s.get("parent").and_then(Value::as_str).and_then(|bn| name_to_raw.get(bn).copied()).unwrap_or(0);
        slot_bone.push(if raw_bones.is_empty() { 0 } else { bi });
    }

    let default_skin_name = v_str(arm, "defaultSkin", "default");
    let skins = arm.get("skin").and_then(Value::as_array).cloned().unwrap_or_default();
    let default_skin = skins.iter().find(|s| v_str(s, "name", "") == default_skin_name).or_else(|| skins.first());
    let skin_slots = default_skin.and_then(|s| s.get("slot")).and_then(Value::as_array).cloned().unwrap_or_default();

    // Locate DragonBones texture atlas JSON (`SubTexture` / `textureAtlas`).
    let main_stem = main_name.strip_suffix(".json").unwrap_or(main_name);
    let base_stem = main_stem.strip_suffix("_ske").unwrap_or(main_stem);
    let tex_stem_want = format!("{base_stem}_tex.json");
    let mut atlas_candidates = loader.find_files_with_suffix(".json", 8 * 1024 * 1024);
    atlas_candidates.sort_by_key(|(path, _, _)| {
        let file = path.rsplit('/').next().unwrap_or(path);
        if file == tex_stem_want { 0 } else if file.ends_with("_tex.json") { 1 } else { 2 }
    });
    let mut atlas_data: Option<(String, String, JsonAtlasData)> = None;
    for (path, _dir, bytes) in &atlas_candidates {
        let text = String::from_utf8_lossy(bytes);
        if text.contains("\"SubTexture\"") || text.contains("\"textureAtlas\"") {
            if let Ok(val) = serde_json::from_str::<Value>(&text) {
                if let Some(Ok(atlas)) = parse_json_atlas_value(&val) {
                    let dir = path.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_else(|| main_dir.to_owned());
                    let fname = path.rsplit('/').next().unwrap_or(path).to_owned();
                    atlas_data = Some((fname, dir, atlas));
                    break;
                }
            }
        }
    }

    let mut dependencies = Vec::new();
    let mut atlas_page_rgba: Option<(u32, u32, Vec<u8>)> = None;
    if let Some((af, ad, at)) = &atlas_data {
        if let Some((page_name, pw, ph, rgba)) = load_json_atlas_page(loader, ad, af, at, af) {
            notes.push(format!("DragonBones texture atlas `{af}` matched (page `{page_name}`, {pw}x{ph}) with {} sub-textures", at.regions.len()));
            dependencies.push(DependencyStatus {
                kind: "texture-atlas".to_owned(),
                path: af.clone(),
                status: "present".to_owned(),
                detail: format!("Atlas `{}` and page `{page_name}` ({pw}x{ph}) loaded", at.image_path),
            });
            atlas_page_rgba = Some((pw, ph, rgba));
        } else {
            dependencies.push(DependencyStatus {
                kind: "texture-atlas".to_owned(),
                path: af.clone(),
                status: "missing-page".to_owned(),
                detail: "Atlas metadata found but page image could not be loaded; trying loose PNGs".to_owned(),
            });
        }
    }

    let mut assets: Vec<BitmapAsset> = Vec::new();
    let mut elements: Vec<Element> = Vec::new();
    let mut layers: Vec<Layer> = Vec::new();
    let mut source_map = BTreeMap::new();
    let mut placeholder_count = 0usize;
    let mut unmapped_armature_displays = 0usize;

    let mut slot_keys: Vec<Vec<Option<String>>> = vec![vec![None; duration_frames as usize]; slot_count.max(1)];
    let mut slot_displays: Vec<Vec<&Value>> = vec![Vec::new(); slot_count.max(1)];
    let mut slot_pivot_x: Vec<Vec<f32>> = vec![Vec::new(); slot_count.max(1)];
    for s in &skin_slots {
        let sname = v_str(s, "name", "");
        if let Some(si) = slot_names.iter().position(|n| n == sname) {
            if let Some(disp) = s.get("display").and_then(Value::as_array) {
                for d in disp {
                    if slot_displays[si].len() < 64 {
                        slot_displays[si].push(d);
                        let px = d.get("pivot").map(|p| v_num(p, "x", 0.0)).unwrap_or(0.5) as f32;
                        slot_pivot_x[si].push(px);
                    }
                }
            }
        }
    }

    let mut has_slot_timeline: Vec<bool> = vec![false; slot_count.max(1)];
    if let Some(anim) = selected_anim {
        if let Some(anim_slots) = anim.get("slot").and_then(Value::as_array) {
            for aslot in anim_slots {
                let sname = v_str(aslot, "name", "");
                if let Some(si) = slot_names.iter().position(|n| n == sname) {
                    if let Some(dframes) = find_timeline(aslot, "displayFrame", "frame") {
                        has_slot_timeline[si] = true;
                        let timeline = expand_step_timeline(dframes, duration_frames, 0i32, |entry| {
                            match entry.get("value").or_else(|| entry.get("displayIndex")) {
                                Some(Value::Null) => -1,
                                Some(v) if v.as_i64().is_some() => v.as_i64().unwrap() as i32,
                                _ => 0,
                            }
                        });
                        for f in 0..(duration_frames as usize).min(timeline.len()) {
                            let idx = timeline[f];
                            if idx < 0 {
                                slot_keys[si][f] = None;
                            } else {
                                slot_keys[si][f] = slot_active_key(idx as usize, &slot_displays[si])
                                    .or_else(|| slot_active_key(0, &slot_displays[si]));
                            }
                        }
                    }
                    if aslot.get("ffd").is_some() || aslot.get("colorFrame").is_some() {
                        add_loss(&mut losses, "dragonbones-ffd-color-timeline", "DragonBones slot deform/color timeline", &sname, "Mesh FFD vertex deform or slot color/alpha timeline is not mapped to Open2D pose tracks (static alpha used)");
                    }
                }
            }
        }
    }
    for si in 0..slot_displays.len() {
        if has_slot_timeline[si] {
            continue;
        }
        let setup_index = raw_slots.get(si).and_then(|s| s.get("displayIndex")).and_then(Value::as_i64).unwrap_or(0).max(0) as usize;
        let default_idx = if slot_displays[si].is_empty() { None } else { Some(setup_index.min(slot_displays[si].len() - 1)) };
        let default_key = default_idx.and_then(|di| slot_active_key(di, &slot_displays[si]));
        for f in 0..duration_frames as usize {
            slot_keys[si][f] = default_key.clone();
        }
    }

    let mut asset_cache: BTreeMap<String, String> = BTreeMap::new();

    for si in 0..slot_displays.len() {
        if slot_displays[si].is_empty() {
            continue;
        }
        let sname = slot_names[si].clone();
        let s_bone = slot_bone[si].min(raw_bones.len().saturating_sub(1));
        for (di, disp) in slot_displays[si].iter().enumerate() {
            let dtype = display_type_id(disp);
            if dtype == 3 || dtype == 4 {
                add_loss(&mut losses, "dragonbones-nonrender-pendant-skipped", "DragonBones boundingBox/path display", &sname, "BoundingBox or path display has no raster pixels and was not turned into a visual layer");
                continue;
            }
            if dtype == 1 {
                unmapped_armature_displays += 1;
                add_loss(&mut losses, "dragonbones-armature-display-unmapped", "DragonBones nested armature display", &sname, "Nested child armature display requires multi-armature instantiation; skipped visual without claiming F1");
                continue;
            }
            let dname = v_str(disp, "name", &sname);
            let dpath = v_str(disp, "path", dname);
            let Some(key) = slot_active_key(di, &slot_displays[si]) else { continue; };

            let px = slot_pivot_x[si][di];
            let py = disp.get("pivot").map(|p| v_num(p, "y", 0.0)).unwrap_or(0.5) as f32;
            let (m_disp, disp_skew) = disp.get("transform").map(display_transform_affine).unwrap_or((Affine2::IDENTITY, false));
            if disp_skew {
                add_loss(&mut losses, "shear-unsupported", "DragonBones display shear", &sname, format!("Display `{dname}` transform has non-zero skew"));
            }

            let mut region_tex: Option<(u32, u32, Vec<u8>)> = None;
            if let (Some((_, _, at)), Some((pw, ph, prgba))) = (&atlas_data, &atlas_page_rgba) {
                for cand_key in [dname, dpath, sname.as_str()] {
                    if let Some(spec) = find_region_spec(at, cand_key) {
                        if let Some(ext) = extract_region_canvas(spec, *pw, *ph, prgba) {
                            region_tex = Some(ext);
                            break;
                        }
                    }
                }
            }
            let mut loose_tex: Option<(u32, u32, Vec<u8>)> = None;
            if region_tex.is_none() {
                let candidates = [dname.to_owned(), format!("{dname}.png"), dpath.to_owned(), format!("{dpath}.png")];
                for cand in candidates {
                    if let Some((_, bytes)) = loader.read_rel(main_dir, &cand).or_else(|| loader.find_named_file(cand.rsplit('/').next().unwrap_or(&cand))) {
                        if let Ok((w, h, rgba)) = super::import_json_atlas::decode_still_bytes(&bytes) {
                            loose_tex = Some((w, h, rgba));
                            break;
                        }
                    }
                }
            }

            let cache_key = if region_tex.is_some() {
                format!("atlas-region:{dname}:{dpath}")
            } else if loose_tex.is_some() {
                format!("loose:{dname}:{dpath}")
            } else {
                format!("missing:{dname}:{dpath}")
            };
            let asset_id = if let Some(existing) = asset_cache.get(&cache_key) {
                existing.clone()
            } else {
                let aid = format!("db-asset-{}", assets.len());
                let asset = if let Some((w, h, rgba)) = region_tex.clone().or(loose_tex.clone()) {
                    BitmapAsset { id: aid.clone(), width: w, height: h, rgba }
                } else {
                    if request.strict {
                        return Err(Open2dError::invalid_input(format!("DragonBones display `{dname}` in slot `{sname}` texture `{key}` not found (strict mode refuses placeholder textures)")));
                    }
                    placeholder_count += 1;
                    add_loss(&mut losses, "placeholder-texture", "DragonBones display texture", dname, format!("Display `{dname}` in slot `{sname}` has no atlas sub-texture or loose PNG; assigned 1x1 magenta placeholder"));
                    placeholder_asset(&aid)
                };
                assets.push(asset);
                asset_cache.insert(cache_key, aid.clone());
                aid
            };

            let (fw, fh) = match assets.iter().find(|a| a.id == asset_id) {
                Some(a) if a.width > 1 => (a.width as f32, a.height as f32),
                _ => loose_tex.as_ref().map(|(w, h, _)| (*w as f32, *h as f32)).unwrap_or((64.0, 64.0)),
            };

            let (mesh_opt, weights_opt): (Option<MeshDef>, Option<Vec<Vec<BoneWeight>>>) = if dtype == 2 {
                let g = disp.get("geometry").filter(|v| v.is_object()).unwrap_or(disp);
                let verts_flat = f32_arr(g.get("vertices"));
                let uvs_flat = f32_arr(g.get("uvs"));
                let tri_flat = u32_arr(g.get("triangles"));
                if let Some((mesh, w)) = compute_mesh_vertices(&verts_flat, &uvs_flat, g, m_disp, s_bone, &rest_world, &bone_ids, &sname, &mut losses) {
                    let clean_tris = clean_triangles(&mesh.vertices, &tri_flat);
                    if clean_tris.is_empty() {
                        add_loss(&mut losses, "dragonbones-mesh-empty-triangles", "DragonBones mesh", &sname, format!("Mesh `{dname}` has 0 non-degenerate triangles after filtering; skipped"));
                        (None, None)
                    } else {
                        (Some(MeshDef { vertices: mesh.vertices, triangles: clean_tris }), Some(w))
                    }
                } else {
                    (None, None)
                }
            } else {
                let left = -px * fw;
                let top = -py * fh;
                let right = left + fw;
                let bottom = top + fh;
                let corners = [[left, top], [right, top], [right, bottom], [left, bottom]];
                let mut vertices = Vec::with_capacity(4);
                let mut weights = Vec::with_capacity(4);
                for c in corners {
                    let local_p = m_disp.apply(c);
                    let comp_p = rest_world[s_bone].apply(local_p);
                    vertices.push(MeshVertex { rest: comp_p, uv: [((c[0] - left) / fw.max(1.0)).clamp(0.0, 1.0), ((c[1] - top) / fh.max(1.0)).clamp(0.0, 1.0)] });
                    weights.push(vec![BoneWeight { bone: bone_ids.get(s_bone).cloned().unwrap_or_default(), weight: 1.0 }]);
                }
                (Some(MeshDef { vertices, triangles: vec![[0, 1, 2], [0, 2, 3]] }), Some(weights))
            };

            let (Some(mesh_def), Some(weights)) = (mesh_opt, weights_opt) else { continue; };
            let elem_id = format!("db-elem-{si}-{di}");
            let layer_id = format!("db-layer-{si}-{di}");
            push_mesh_layer(
                &mut elements, &mut layers, &layer_id, &elem_id, &asset_id, &sname, &slot_keys[si],
                &key, duration_frames, &mesh_def, &weights, 1.0, si, di as i32, Vec::new(), "normal".to_owned(), Vec::new(), [1.0, 1.0, 1.0], Vec::new(), [0.0, 0.0, 0.0], Vec::new(), None,
            );
            source_map.entry(format!("dragonbones:slot:{sname}")).or_insert(layer_id.clone());
            source_map.insert(format!("dragonbones:display:{sname}:{di}"), layer_id);
        }
    }

    let mut pose_keys = Vec::new();
    if let Some(anim) = selected_anim {
        let mut non_uniform_anim = false;
        let mut tween_approx = false;
        let mut bone_offsets: Vec<Vec<[f32; 5]>> = vec![vec![[0.0, 0.0, 0.0, 1.0, 1.0]; duration_frames as usize]; raw_bones.len()];
        if let Some(b_anim_list) = anim.get("bone").and_then(Value::as_array) {
            for b_anim in b_anim_list {
                let bname = v_str(b_anim, "name", "");
                let Some(bi) = name_to_raw.get(bname).copied() else { continue; };
                let tl_scale = v_num(b_anim, "scale", 1.0) as f32;
                let tl_offset = v_num(b_anim, "offset", 0.0) as f32;
                let mut tx_series = vec![0.0f32; duration_frames as usize];
                let mut ty_series = vec![0.0f32; duration_frames as usize];
                let mut rot_series = vec![0.0f32; duration_frames as usize];
                let mut scx_series = vec![1.0f32; duration_frames as usize];
                let mut scy_series = vec![1.0f32; duration_frames as usize];

                let all_frames = b_anim.get("frame").and_then(Value::as_array).filter(|a| !a.is_empty());
                let has_all_transform = all_frames.map(|arr| arr.iter().any(|f| f.get("transform").is_some())).unwrap_or(false);
                if has_all_transform {
                    let mut acc_rot = 0.0f64;
                    let mut prev_raw: Option<f64> = None;
                    let expanded = expand_merged_bone_frames(all_frames.unwrap(), duration_frames, &mut acc_rot, &mut prev_raw);
                    for (f, vals) in expanded.into_iter().enumerate().take(duration_frames as usize) {
                        if (vals[4] - vals[3]).abs() > 1e-3 {
                            non_uniform_anim = true;
                        }
                        bone_offsets[bi][f] = [vals[0] * tl_scale + tl_offset, vals[1] * tl_scale, vals[2], vals[3], vals[4]];
                    }
                    continue;
                }

                if let Some(tframes) = b_anim.get("translateFrame").and_then(Value::as_array).filter(|a| !a.is_empty()).or_else(|| {
                    if all_frames.map(|arr| arr.iter().any(|f| f.get("x").is_some() || f.get("y").is_some())).unwrap_or(false) { all_frames } else { None }
                }) {
                    tx_series = expand_step_timeline(tframes, duration_frames, 0.0, |e| v_num(e, "x", 0.0) as f32);
                    ty_series = expand_step_timeline(tframes, duration_frames, 0.0, |e| v_num(e, "y", 0.0) as f32);
                    for e in tframes {
                        if has_easing(e) { tween_approx = true; }
                    }
                }
                if let Some(rframes) = b_anim.get("rotateFrame").and_then(Value::as_array).filter(|a| !a.is_empty()) {
                    let mut acc_rot = 0.0f64;
                    let mut prev_raw: Option<f64> = None;
                    let mut cursor = 0u32;
                    for e in rframes {
                        if cursor >= duration_frames { break; }
                        let dur = (v_num(e, "duration", 1.0).round() as i64).max(1) as u32;
                        let raw = v_num(e, "rotate", 0.0);
                        let cw = e.get("clockwise").or_else(|| e.get("clockWise")).and_then(Value::as_f64).unwrap_or(0.0);
                        match prev_raw {
                            None => acc_rot = raw,
                            Some(pr) => {
                                let mut d = normalize_delta_deg(raw - pr);
                                if cw != 0.0 {
                                    let extra_turns = (cw.abs() - 1.0).max(0.0).round() * 360.0;
                                    if cw > 0.0 {
                                        if d < 0.0 { d += 360.0; }
                                        d += extra_turns;
                                    } else {
                                        if d > 0.0 { d -= 360.0; }
                                        d -= extra_turns;
                                    }
                                }
                                acc_rot += d;
                            }
                        }
                        prev_raw = Some(raw);
                        if (v_num(e, "skew", 0.0)).abs() > 1e-4 || has_easing(e) {
                            tween_approx = true;
                        }
                        let end = (cursor + dur).min(duration_frames);
                        for f in cursor..end {
                            rot_series[f as usize] = acc_rot as f32;
                        }
                        cursor = end;
                    }
                }
                if let Some(sframes) = b_anim.get("scaleFrame").and_then(Value::as_array).filter(|a| !a.is_empty()) {
                    scx_series = expand_step_timeline(sframes, duration_frames, 1.0, |e| {
                        let v = e.get("x").or_else(|| e.get("scX")).and_then(Value::as_f64).unwrap_or(1.0) as f32;
                        let sy = e.get("y").or_else(|| e.get("scY")).and_then(Value::as_f64).unwrap_or(1.0) as f32;
                        if (v - sy).abs() > 1e-3 { non_uniform_anim = true; }
                        v
                    });
                    scy_series = expand_step_timeline(sframes, duration_frames, 1.0, |e| e.get("y").or_else(|| e.get("scY")).and_then(Value::as_f64).unwrap_or(1.0) as f32);
                    for e in sframes {
                        if has_easing(e) { tween_approx = true; }
                    }
                }

                for f in 0..duration_frames as usize {
                    bone_offsets[bi][f] = [tx_series[f], ty_series[f], rot_series[f], scx_series[f], scy_series[f]];
                }
            }
        }
        if non_uniform_anim {
            add_loss(&mut losses, "non-uniform-scale", "DragonBones animation scale", arm_name, "Animation scale keyframes have non-equal scaleX/scaleY; mapped to uniform average scale per frame");
        }
        if tween_approx {
            add_loss(&mut losses, "dragonbones-tween-curve-approximated", "DragonBones tween easing", arm_name, "Non-linear tweenEasing/curve or rotate skew offsets approximated by integer-frame baking");
        }

        for f in 0..duration_frames {
            let mut locals = BTreeMap::new();
            for i in 0..bone_defs.len() {
                let rest = bone_defs[i].rest;
                let [dx, dy, drot, scx, scy] = bone_offsets[i][f as usize];
                locals.insert(bone_defs[i].id.clone(), Transform {
                    x: rest.x + dx,
                    y: rest.y + dy,
                    rotation: rest.rotation + drot,
                    scale: rest.scale * uniform_scale(scx, scy),
                });
            }
            pose_keys.push(SkeletonPoseKey { local_affines: BTreeMap::new(),
                frame: f,
                name: if f == 0 { Some(v_str(anim, "name", "animation").to_owned()) } else { None },
                locals,
            });
        }
    }

    let mut events = Vec::new();
    if let Some(anim) = selected_anim {
        let mut ev_idx = 0usize;
        if let Some(aframes) = anim.get("frame").and_then(Value::as_array) {
            let mut cursor = 0u32;
            for af in aframes {
                let start_frame = cursor;
                cursor = cursor.saturating_add((v_num(af, "duration", 1.0).round() as i64).max(1) as u32);
                let mut ev_items: Vec<&Value> = Vec::new();
                if let Some(ev) = af.get("event").filter(|v| v.is_object()) {
                    ev_items.push(ev);
                }
                if let Some(evs) = af.get("events").and_then(Value::as_array) {
                    ev_items.extend(evs.iter().filter(|e| e.is_object()));
                }
                for ev in ev_items {
                    if start_frame >= duration_frames {
                        continue;
                    }
                    let ename = v_str(ev, "name", "event").to_owned();
                    let id = format!("db-ev-{ev_idx}");
                    events.push(TimelineEvent {
                        id: id.clone(),
                        name: ename.clone(),
                        frame: start_frame,
                        payload: Some(json!({
                            "name": ename,
                            "intValue": ev.get("int").or_else(|| ev.get("intValue")).and_then(Value::as_i64).unwrap_or(0),
                            "stringValue": ev.get("string").or_else(|| ev.get("stringValue")).and_then(Value::as_str).unwrap_or(""),
                        })),
                    });
                    source_map.insert(format!("dragonbones:event:{ename}:{start_frame}"), id);
                    ev_idx += 1;
                }
            }
        }
    }

    if arm.get("ik").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false) {
        add_loss(&mut losses, "dragonbones-constraint-not-solved", "DragonBones IK constraint", arm_name, "IK constraint(s) not solved in pose baking (FK tracks only)");
    }

    let mut project = new_project(main_name, canvas_w, canvas_h, fps, duration_frames, loops)?;
    project.name = if arm_name.is_empty() { main_name.to_owned() } else { arm_name.to_owned() };
    let root_index = project.components.iter().position(|c| c.id == project.root).unwrap_or(0);
    {
        let comp = &mut project.components[root_index];
        comp.elements = elements;
        comp.layers = layers;
        comp.skeleton = if bone_defs.is_empty() { None } else {
            Some(SkeletonDef { bones: bone_defs, attach_points: Vec::new(), pose_keys, weights: None })
        };
        comp.events = events;
    }
    project.assets = assets;
    if let Some(anim) = selected_anim {
        notes.push(format!("Baked DragonBones animation `{}` by integer-frame FK sampling into Open2D `poseKeys` ({} frames at {} fps; translation/rotation offsets relative to rest bone local)", v_str(anim, "name", "animation"), duration_frames, fps));
    }

    verify_roundtrip(&project)?;
    let root_comp = &project.components[root_index];
    let layers_created = root_comp.layers.len();
    let mut achieved: Vec<&str> = vec!["F0"];
    if layers_created > 0 && placeholder_count == 0 && unmapped_armature_displays == 0 {
        achieved.push("F1");
    } else if layers_created > 0 {
        notes.push(format!("F1 static restoration not fully claimed: placeholder_count={placeholder_count}, unmapped nested armature displays={unmapped_armature_displays}"));
    }
    let has_pose = root_comp.skeleton.as_ref().map(|s| !s.pose_keys.is_empty()).unwrap_or(false);
    if selected_anim.is_some() && has_pose && !raw_bones.is_empty() {
        achieved.push("F2");
    }
    achieved.push("F3");
    achieved.push("F4");
    let achieved_level = highest_level(&achieved);

    let animations: Vec<AnimationInfo> = anim_arr.map(|arr| arr.iter().map(|a| {
        let aname = v_str(a, "name", "animation").to_owned();
        let dur = v_num(a, "duration", 0.0);
        AnimationInfo {
            name: aname.clone(),
            duration_seconds: dur / fps as f64,
            imported: selected_anim.map(|s| v_str(s, "name", "") == aname).unwrap_or(false),
        }
    }).collect()).unwrap_or_default();

    let assets_len = project.assets.len();
    Ok(ImportAssetResult {
        project,
        report: ImportReport {
            format: "dragonbones-json".to_owned(),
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


#[allow(clippy::too_many_arguments)]
fn expand_merged_bone_frames(
    frames: &[Value],
    duration_frames: u32,
    acc_rot: &mut f64,
    prev_raw: &mut Option<f64>,
) -> Vec<[f32; 5]> {
    let mut out = Vec::with_capacity(duration_frames as usize);
    let mut cursor = 0u32;
    for entry in frames {
        if cursor >= duration_frames {
            break;
        }
        let dur = (v_num(entry, "duration", 1.0).round() as i64).max(1) as u32;
        let t = entry.get("transform").filter(|v| v.is_object()).unwrap_or(entry);
        let x = v_num(t, "x", 0.0) as f32;
        let y = v_num(t, "y", 0.0) as f32;
        let raw = v_num(t, "rotate", v_num(t, "skY", 0.0));
        let cw = t.get("clockwise").and_then(Value::as_f64).unwrap_or(0.0);
        match prev_raw {
            None => *acc_rot = raw,
            Some(pr) => {
                let mut d = normalize_delta_deg(raw - *pr);
                if cw != 0.0 {
                    let extra = (cw.abs() - 1.0).max(0.0).round() * 360.0;
                    if cw > 0.0 {
                        if d < 0.0 { d += 360.0; }
                        d += extra;
                    } else {
                        if d > 0.0 { d -= 360.0; }
                        d -= extra;
                    }
                }
                *acc_rot += d;
            }
        }
        *prev_raw = Some(raw);
        let scx = t.get("scX").or_else(|| t.get("scaleX")).and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let scy = t.get("scY").or_else(|| t.get("scaleY")).and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let val = [x, y, *acc_rot as f32, scx, scy];
        let end = (cursor + dur).min(duration_frames);
        while (out.len() as u32) < end {
            out.push(val);
        }
        cursor = end;
    }
    while (out.len() as u32) < duration_frames {
        out.push(out.last().copied().unwrap_or([0.0, 0.0, 0.0, 1.0, 1.0]));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn compute_mesh_vertices(
    verts_flat: &[f32],
    uvs_flat: &[f32],
    g: &Value,
    m_disp: Affine2,
    slot_bone: usize,
    rest_world: &[Affine2],
    bone_ids: &[String],
    slot_name: &str,
    losses: &mut Vec<ImportLoss>,
) -> Option<(MeshDef, Vec<Vec<BoneWeight>>)> {
    let v_count = if uvs_flat.len() / 2 > 0 { uvs_flat.len() / 2 } else { verts_flat.len() / 2 };
    if v_count == 0 {
        return None;
    }
    let weights_raw = f32_arr(g.get("weights"));
    let mut positions: Vec<[f32; 2]> = Vec::with_capacity(v_count);
    let mut weights: Vec<Vec<BoneWeight>> = Vec::with_capacity(v_count);
    let bone_id_of = |raw_bi: usize| -> Option<(usize, String)> {
        bone_ids.get(raw_bi).map(|id| (raw_bi, id.clone()))
    };

    if weights_raw.is_empty() {
        for i in 0..v_count {
            let vx = verts_flat.get(2 * i).copied().unwrap_or(0.0);
            let vy = verts_flat.get(2 * i + 1).copied().unwrap_or(0.0);
            let comp_p = rest_world[slot_bone].apply(m_disp.apply([vx, vy]));
            positions.push(comp_p);
            weights.push(vec![BoneWeight { bone: bone_ids.get(slot_bone).cloned().unwrap_or_default(), weight: 1.0 }]);
        }
    } else if let Some(bone_poses) = g.get("bonePose").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let sp = f32_arr(g.get("slotPose"));
        let slot_m = if sp.len() >= 6 {
            Affine2 { a: sp[0], b: sp[1], c: sp[2], d: sp[3], tx: sp[4], ty: sp[5] }
        } else {
            m_disp
        };
        let mut pose_map: Vec<(usize, Affine2)> = Vec::new();
        for bp in bone_poses {
            let arr: Vec<f32> = bp.as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|v| v as f32)).collect()).unwrap_or_default();
            if arr.len() >= 7 {
                let m = Affine2 { a: arr[1], b: arr[2], c: arr[3], d: arr[4], tx: arr[5], ty: arr[6] };
                pose_map.push((arr[0] as usize, m));
            }
        }
        let mut i_w = 0usize;
        for vi in 0..v_count {
            let count = weights_raw.get(i_w).copied().unwrap_or(0.0).max(0.0) as usize;
            i_w += 1;
            let mut accum = [0.0f32, 0.0f32];
            let mut wsum = 0.0f32;
            let mut vweights: Vec<BoneWeight> = Vec::new();
            for _ in 0..count {
                let raw_bi = weights_raw.get(i_w).copied().unwrap_or(0.0).max(0.0) as usize;
                let w = weights_raw.get(i_w + 1).copied().unwrap_or(0.0).max(0.0);
                i_w += 2;
                let Some((bone_idx, bone_id)) = bone_id_of(raw_bi) else { continue; };
                let pose_mat = pose_map.iter().find(|(r, _)| *r == raw_bi).map(|(_, m)| *m).unwrap_or(Affine2::IDENTITY);
                let Some(inv_m) = pose_mat.inverse() else { continue; };
                let vx = verts_flat.get(2 * vi).copied().unwrap_or(0.0);
                let vy = verts_flat.get(2 * vi + 1).copied().unwrap_or(0.0);
                let q_b = inv_m.apply(slot_m.apply([vx, vy]));
                let comp_b = rest_world[bone_idx].apply(q_b);
                accum[0] += comp_b[0] * w;
                accum[1] += comp_b[1] * w;
                wsum += w;
                vweights.push(BoneWeight { bone: bone_id, weight: w });
            }
            if wsum > 1e-6 {
                positions.push([accum[0] / wsum, accum[1] / wsum]);
                for bw in &mut vweights {
                    bw.weight /= wsum;
                }
                weights.push(vweights);
            } else {
                positions.push(rest_world[slot_bone].apply(m_disp.apply([verts_flat.get(2 * vi).copied().unwrap_or(0.0), verts_flat.get(2 * vi + 1).copied().unwrap_or(0.0)])));
                weights.push(vec![BoneWeight { bone: bone_ids.get(slot_bone).cloned().unwrap_or_default(), weight: 1.0 }]);
            }
        }
    } else {
        let bones_arr: Vec<usize> = g.get("bones").and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n as usize)).collect())
            .unwrap_or_default();
        let v_num = verts_flat.len() / 2;
        let weight_count = (weights_raw.len().saturating_sub(v_num)) / 2;
        let mut i_w = 0usize;
        let mut i_v = 0usize;
        let loop_count = weight_count.max(v_num);
        for _ in 0..loop_count {
            if i_w >= weights_raw.len() {
                break;
            }
            let count = weights_raw[i_w].max(0.0) as usize;
            i_w += 1;
            let mut accum = [0.0f32, 0.0f32];
            let mut wsum = 0.0f32;
            let mut vweights: Vec<BoneWeight> = Vec::new();
            for _ in 0..count {
                if i_w + 1 >= weights_raw.len() {
                    break;
                }
                let bone_ref = weights_raw[i_w].max(0.0) as usize;
                let w = weights_raw[i_w + 1].max(0.0);
                i_w += 2;
                let vx = verts_flat.get(i_v).copied().unwrap_or(0.0);
                let vy = verts_flat.get(i_v + 1).copied().unwrap_or(0.0);
                i_v += 2;
                let raw_bi = bones_arr.get(bone_ref).copied().unwrap_or(bone_ref);
                if let Some((bi, bone_id)) = bone_id_of(raw_bi) {
                    let comp_p = rest_world[bi].apply([vx, vy]);
                    accum[0] += comp_p[0] * w;
                    accum[1] += comp_p[1] * w;
                    wsum += w;
                    vweights.push(BoneWeight { bone: bone_id, weight: w });
                }
            }
            if wsum > 1e-6 {
                for bw in &mut vweights {
                    bw.weight /= wsum;
                }
                positions.push([accum[0] / wsum, accum[1] / wsum]);
                weights.push(vweights);
            }
        }
        while positions.len() < v_count {
            let vi = positions.len();
            let vx = verts_flat.get(2 * vi).copied().unwrap_or(0.0);
            let vy = verts_flat.get(2 * vi + 1).copied().unwrap_or(0.0);
            positions.push(rest_world[slot_bone].apply(m_disp.apply([vx, vy])));
            weights.push(vec![BoneWeight { bone: bone_ids.get(slot_bone).cloned().unwrap_or_default(), weight: 1.0 }]);
        }
    }

    let mut vertices = Vec::with_capacity(v_count);
    for (i, p) in positions.into_iter().take(v_count).enumerate() {
        let u = uvs_flat.get(2 * i).copied().unwrap_or(0.0);
        let v = uvs_flat.get(2 * i + 1).copied().unwrap_or(0.0);
        vertices.push(MeshVertex { rest: p, uv: [u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)] });
    }
    weights.truncate(vertices.len());
    if vertices.len() != weights.len() || vertices.is_empty() {
        add_loss(losses, "dragonbones-mesh-vertex-mismatch", "DragonBones mesh vertices", slot_name, "Mesh vertex count mismatch after parsing weights");
        return None;
    }
    Some((MeshDef { vertices, triangles: Vec::new() }, weights))
}

fn clean_triangles(vertices: &[MeshVertex], raw: &[u32]) -> Vec<[u32; 3]> {
    let v_len = vertices.len() as u32;
    let mut out = Vec::new();
    for c in raw.chunks_exact(3) {
        let (a, b, d) = (c[0], c[1], c[2]);
        if a >= v_len || b >= v_len || d >= v_len || a == b || b == d || a == d {
            continue;
        }
        let (ra, rb, rd) = (vertices[a as usize].rest, vertices[b as usize].rest, vertices[d as usize].rest);
        let cross = (rb[0] - ra[0]) * (rd[1] - ra[1]) - (rb[1] - ra[1]) * (rd[0] - ra[0]);
        if !cross.is_finite() || cross.abs() <= 1e-6 {
            continue;
        }
        out.push([a, b, d]);
    }
    out
}
