//! Spine 运行时求值：把导入的骨架、约束与时间线逐帧烘焙成 Open2D 的骨架帧与图层轨道。
//!
//! 算法对齐官方 Spine runtime（`Bone.UpdateWorldTransform`、`IkConstraint.Apply`、
//! `TransformConstraint.Apply*` 与 3.8/4.1 共有的 `Skeleton.UpdateCache` 顺序）：
//! - 每根骨在 Spine 坐标系（y 向上）中解算世界矩阵，支持 `transformMode` 继承、shear、
//!   逐轴缩放与负缩放反射；
//! - IK（1 骨 / 2 骨，含 softness、stretch、uniform）与 Transform 约束（local/relative ×
//!   absolute/relative 四种模式）逐帧按 order 求解；
//! - 骨骼时间线（rotate/translate/scale/shear/inherit）逐帧采样；
//! - slot alpha、动态画序与 Mesh 顶点形变（deform）逐帧采样为 Open2D 图层轨道。
//!
//! 结果以 Open2D 坐标系（y 向下）的局部仿射 `[a, b, c, d, tx, ty]` 输出，仅当局部变换不能由
//! 均匀缩放 + 旋转的 `Transform` 近似表达时才写入精确仿射覆盖。

use std::collections::BTreeMap;

use data_text_spine::curve::{sample_curve_frames, sample_deform_positions};
use data_text_spine::model::{
    BoneTimelineKind, BoneTransformMode, SpineAnimation, SpineAttachment, SpineMesh, SpineSkeleton,
};
use geometry::Affine2;

use crate::model::{MeshDeformKey, Transform};

const DEG_TO_RAD: f64 = std::f64::consts::PI / 180.0;
const RAD_TO_DEG: f64 = 180.0 / std::f64::consts::PI;
const TIME_EPS: f64 = 1e-5;

/// Spine 坐标系世界矩阵：`x' = a*x + b*y + x`，`y' = c*x + d*y + y`。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct SpineWorld {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub x: f64,
    pub y: f64,
}

impl SpineWorld {
    fn identity() -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, x: 0.0, y: 0.0 }
    }
}

/// Spine 坐标系局部变换（与 `Bone.x/y/rotation/scaleX/scaleY/shearX/shearY` 一致）。
#[derive(Debug, Clone, Copy)]
struct Local {
    x: f64,
    y: f64,
    rotation: f64,
    scale_x: f64,
    scale_y: f64,
    shear_x: f64,
    shear_y: f64,
}

#[derive(Debug, Clone)]
struct RuntimeBone {
    parent: Option<usize>,
    mode: BoneTransformMode,
    setup_mode: BoneTransformMode,
    length: f64,
    setup: Local,
    local: Local,
    applied: Local,
    world: SpineWorld,
    children: Vec<usize>,
}

#[derive(Debug, Clone)]
struct IkData {
    order: usize,
    bones: Vec<usize>,
    target: usize,
    setup_mix: f64,
    setup_softness: f64,
    bend_positive: bool,
    compress: bool,
    stretch: bool,
    uniform: bool,
}

#[derive(Debug, Clone, Copy)]
struct IkState {
    mix: f64,
    softness: f64,
    bend_positive: bool,
    compress: bool,
    stretch: bool,
}

#[derive(Debug, Clone)]
struct TransformData {
    order: usize,
    bones: Vec<usize>,
    target: usize,
    local: bool,
    relative: bool,
    offset_rotation: f64,
    offset_x: f64,
    offset_y: f64,
    offset_scale_x: f64,
    offset_scale_y: f64,
    offset_shear_y: f64,
    setup_mixes: Mixes,
}

#[derive(Debug, Clone, Copy)]
struct Mixes {
    rotate: f64,
    x: f64,
    y: f64,
    scale_x: f64,
    scale_y: f64,
    shear_y: f64,
}

#[derive(Debug, Clone)]
struct PathGeometry {
    closed: bool,
    constant_speed: bool,
    vertices: data_text_spine::model::SpineVertices,
    lengths: Vec<f32>,
}

#[derive(Debug, Clone)]
struct PathData {
    order: usize,
    bones: Vec<usize>,
    target_bone: usize,
    /// Bones whose world transforms feed path vertices (target slot bone + weighted bones).
    vertex_bones: Vec<usize>,
    position_mode: usize,
    spacing_mode: usize,
    rotate_mode: usize,
    offset_rotation: f64,
    setup_position: f64,
    setup_spacing: f64,
    setup_mix_rotate: f64,
    setup_mix_x: f64,
    setup_mix_y: f64,
    geometry: Option<PathGeometry>,
}

#[derive(Debug, Clone, Copy)]
struct PathState {
    position: f64,
    spacing: f64,
    mix_rotate: f64,
    mix_x: f64,
    mix_y: f64,
}

#[derive(Debug, Clone, Copy)]
enum CacheEntry {
    Bone(usize),
    Ik(usize),
    Transform(usize),
    Path(usize),
}

/// Spine 运行时求值器：持有骨骼当前状态与约束求解顺序。
#[derive(Debug, Clone)]
pub(crate) struct SpineRuntime {
    bones: Vec<RuntimeBone>,
    ik: Vec<IkData>,
    transform: Vec<TransformData>,
    path: Vec<PathData>,
    cache: Vec<CacheEntry>,
    ik_states: Vec<IkState>,
    mix_states: Vec<Mixes>,
    path_states: Vec<PathState>,
}

impl SpineRuntime {
    /// 按骨架 setup 数据构建运行时（约束顺序对齐官方 `Skeleton.UpdateCache`）。
    pub(crate) fn new(skel: &SpineSkeleton) -> Self {
        let bone_count = skel.bones.len();
        let mut bones: Vec<RuntimeBone> = Vec::with_capacity(bone_count);
        for bone in &skel.bones {
            let parent = bone.parent.filter(|p| *p < bone_count);
            let setup = Local {
                x: finite_or(bone.x, 0.0),
                y: finite_or(bone.y, 0.0),
                rotation: finite_or(bone.rotation, 0.0),
                scale_x: finite_or(bone.scale_x, 1.0),
                scale_y: finite_or(bone.scale_y, 1.0),
                shear_x: finite_or(bone.shear_x, 0.0),
                shear_y: finite_or(bone.shear_y, 0.0),
            };
            bones.push(RuntimeBone {
                parent,
                mode: bone.transform_mode,
                setup_mode: bone.transform_mode,
                length: finite_or(bone.length, 0.0),
                setup,
                local: setup,
                applied: setup,
                world: SpineWorld::default(),
                children: Vec::new(),
            });
        }
        for index in 0..bone_count {
            if let Some(parent) = bones[index].parent
                && parent != index
            {
                bones[parent].children.push(index);
            }
        }
        let ik: Vec<IkData> = skel
            .ik_constraints
            .iter()
            .map(|c| IkData {
                order: c.order,
                bones: c.bones.iter().copied().filter(|b| *b < bone_count).collect(),
                target: c.target.min(bone_count.saturating_sub(1)),
                setup_mix: f64::from(c.mix),
                setup_softness: f64::from(c.softness),
                bend_positive: c.bend_positive,
                compress: c.compress,
                stretch: c.stretch,
                uniform: c.uniform,
            })
            .collect();
        let transform: Vec<TransformData> = skel
            .transform_constraints
            .iter()
            .map(|c| TransformData {
                order: c.order,
                bones: c.bones.iter().copied().filter(|b| *b < bone_count).collect(),
                target: c.target.min(bone_count.saturating_sub(1)),
                local: c.local,
                relative: c.relative,
                offset_rotation: f64::from(c.offset_rotation),
                offset_x: f64::from(c.offset_x),
                offset_y: f64::from(c.offset_y),
                offset_scale_x: f64::from(c.offset_scale_x),
                offset_scale_y: f64::from(c.offset_scale_y),
                offset_shear_y: f64::from(c.offset_shear_y),
                setup_mixes: Mixes {
                    rotate: f64::from(c.mix_rotate),
                    x: f64::from(c.mix_x),
                    y: f64::from(c.mix_y),
                    scale_x: f64::from(c.mix_scale_x),
                    scale_y: f64::from(c.mix_scale_y),
                    shear_y: f64::from(c.mix_shear_y),
                },
            })
            .collect();
        let path: Vec<PathData> = skel
            .path_constraints
            .iter()
            .map(|c| {
                let target_slot = c.target_slot.min(skel.slots.len().saturating_sub(1));
                let target_bone = skel.slots.get(target_slot).map(|s| s.bone).unwrap_or(0).min(bone_count.saturating_sub(1));
                let geometry = find_path_geometry(skel, target_slot);
                let mut vertex_bones = vec![target_bone];
                if let Some(geometry) = &geometry {
                    if geometry.vertices.weighted {
                        let mut cursor = 0usize;
                        for _ in 0..geometry.vertices.vertex_count {
                            let Some(&count) = geometry.vertices.bones.get(cursor) else { break };
                            cursor += 1;
                            for _ in 0..count {
                                if let Some(&bone) = geometry.vertices.bones.get(cursor) {
                                    if bone < bone_count && !vertex_bones.contains(&bone) {
                                        vertex_bones.push(bone);
                                    }
                                }
                                cursor += 1;
                            }
                        }
                    }
                }
                PathData {
                    order: c.order,
                    bones: c.bones.iter().copied().filter(|b| *b < bone_count).collect(),
                    target_bone,
                    vertex_bones,
                    position_mode: c.position_mode,
                    spacing_mode: c.spacing_mode,
                    rotate_mode: c.rotate_mode,
                    offset_rotation: f64::from(c.offset_rotation),
                    setup_position: f64::from(c.position),
                    setup_spacing: f64::from(c.spacing),
                    setup_mix_rotate: f64::from(c.mix_rotate),
                    setup_mix_x: f64::from(c.mix_x),
                    setup_mix_y: f64::from(c.mix_y),
                    geometry,
                }
            })
            .collect();
        let mut runtime = Self {
            bones,
            ik,
            transform,
            path,
            cache: Vec::new(),
            ik_states: Vec::new(),
            mix_states: Vec::new(),
            path_states: Vec::new(),
        };
        runtime.cache = build_update_cache(&runtime.bones, &runtime.ik, &runtime.transform, &runtime.path);
        runtime.reset_states();
        runtime
    }

    fn reset_states(&mut self) {
        self.ik_states = self
            .ik
            .iter()
            .map(|c| IkState {
                mix: c.setup_mix,
                softness: c.setup_softness,
                bend_positive: c.bend_positive,
                compress: c.compress,
                stretch: c.stretch,
            })
            .collect();
        self.mix_states = self.transform.iter().map(|c| c.setup_mixes).collect();
        self.path_states = self
            .path
            .iter()
            .map(|c| PathState {
                position: c.setup_position,
                spacing: c.setup_spacing,
                mix_rotate: c.setup_mix_rotate,
                mix_x: c.setup_mix_x,
                mix_y: c.setup_mix_y,
            })
            .collect();
    }

    /// 重置到 setup pose（无任何时间线）并解算全部世界矩阵。
    pub(crate) fn setup_worlds(&mut self) -> Vec<SpineWorld> {
        for bone in &mut self.bones {
            bone.local = bone.setup;
            bone.mode = bone.setup_mode;
        }
        self.reset_states();
        self.run_cache();
        self.bones.iter().map(|b| b.world).collect()
    }

    /// 采样 `anim` 在 `time`（秒）的骨骼局部变换并解算世界矩阵。
    pub(crate) fn frame_worlds(&mut self, anim: &SpineAnimation, time: f32) -> Vec<SpineWorld> {
        let time_f64 = f64::from(time);
        for bone in &mut self.bones {
            bone.local = bone.setup;
            bone.mode = bone.setup_mode;
        }
        self.reset_states();
        apply_bone_timelines(&mut self.bones, anim, time_f64);
        self.apply_ik_timelines(anim, time_f64);
        self.apply_transform_timelines(anim, time_f64);
        self.apply_path_timelines(anim, time_f64);
        self.run_cache();
        self.bones.iter().map(|b| b.world).collect()
    }

    /// 用当前解算出的骨骼状态（worlds 来自 `setup_worlds` 或 `frame_worlds`）生成 Open2D 姿态。
    pub(crate) fn bake_current_pose(&self, worlds: &[SpineWorld], origin: [f64; 2], bone_ids: &[String]) -> BakedPose {
        let applied: Vec<Local> = self.bones.iter().map(|b| b.applied).collect();
        let parents: Vec<Option<usize>> = self.bones.iter().map(|b| b.parent).collect();
        bake_pose(worlds, &parents, &applied, bone_ids, origin)
    }

    fn apply_ik_timelines(&mut self, anim: &SpineAnimation, time: f64) {
        for timeline in &anim.ik_timelines {
            if timeline.kind != "ik" || timeline.index >= self.ik_states.len() || timeline.frames.is_empty() {
                continue;
            }
            if time + TIME_EPS < f64::from(timeline.frames[0].time) {
                continue;
            }
            let components = timeline.frames[0].values.len().clamp(1, 2);
            let values = sample_curve_frames(&timeline.frames, time as f32, components);
            let state = &mut self.ik_states[timeline.index];
            if let Some(mix) = values.first() {
                state.mix = f64::from(*mix);
            }
            if components >= 2
                && let Some(softness) = values.get(1)
            {
                state.softness = f64::from(*softness);
            }
            let pos = last_frame_le(timeline.frames.iter().map(|f| f64::from(f.time)), time);
            let setup = &self.ik[timeline.index];
            state.bend_positive = timeline.bend_positive.get(pos).copied().unwrap_or(setup.bend_positive);
            state.compress = timeline.compress.get(pos).copied().unwrap_or(setup.compress);
            state.stretch = timeline.stretch.get(pos).copied().unwrap_or(setup.stretch);
        }
    }

    fn apply_transform_timelines(&mut self, anim: &SpineAnimation, time: f64) {
        for timeline in &anim.transform_timelines {
            if timeline.kind != "transform" || timeline.index >= self.mix_states.len() || timeline.frames.is_empty() {
                continue;
            }
            if time + TIME_EPS < f64::from(timeline.frames[0].time) {
                continue;
            }
            let components = timeline.frames[0].values.len();
            let values = sample_curve_frames(&timeline.frames, time as f32, components);
            let mixes = &mut self.mix_states[timeline.index];
            if values.len() >= 6 {
                mixes.rotate = f64::from(values[0]);
                mixes.x = f64::from(values[1]);
                mixes.y = f64::from(values[2]);
                mixes.scale_x = f64::from(values[3]);
                mixes.scale_y = f64::from(values[4]);
                mixes.shear_y = f64::from(values[5]);
            } else if values.len() >= 4 {
                // Spine 3.x 二进制/旧 JSON：rotate, translate, scale, shear 四分量。
                mixes.rotate = f64::from(values[0]);
                mixes.x = f64::from(values[1]);
                mixes.y = f64::from(values[1]);
                mixes.scale_x = f64::from(values[2]);
                mixes.scale_y = f64::from(values[2]);
                mixes.shear_y = f64::from(values[3]);
            }
        }
    }

    fn apply_path_timelines(&mut self, anim: &SpineAnimation, time: f64) {
        for timeline in &anim.path_timelines {
            if timeline.index >= self.path_states.len() || timeline.frames.is_empty() {
                continue;
            }
            if time + TIME_EPS < f64::from(timeline.frames[0].time) {
                continue;
            }
            let components = timeline.frames[0].values.len().max(1);
            let values = sample_curve_frames(&timeline.frames, time as f32, components);
            let state = &mut self.path_states[timeline.index];
            match timeline.kind.as_str() {
                "path-position" => {
                    if let Some(value) = values.first() {
                        state.position = f64::from(*value);
                    }
                }
                "path-spacing" => {
                    if let Some(value) = values.first() {
                        state.spacing = f64::from(*value);
                    }
                }
                "path-mix" => {
                    if values.len() >= 3 {
                        state.mix_rotate = f64::from(values[0]);
                        state.mix_x = f64::from(values[1]);
                        state.mix_y = f64::from(values[2]);
                    } else if values.len() == 2 {
                        // Spine 3.7 binary path-mix stores rotate mix + translate mix.
                        state.mix_rotate = f64::from(values[0]);
                        state.mix_x = f64::from(values[1]);
                        state.mix_y = f64::from(values[1]);
                    }
                }
                _ => {}
            }
        }
    }

    fn run_cache(&mut self) {
        for bone in &mut self.bones {
            bone.applied = bone.local;
        }
        let cache = self.cache.clone();
        for entry in cache {
            match entry {
                CacheEntry::Bone(index) => update_bone_world(&mut self.bones, index),
                CacheEntry::Ik(index) => {
                    let Some(data) = self.ik.get(index).cloned() else { continue };
                    let state = self.ik_states[index];
                    let bend_direction = if state.bend_positive { 1 } else { -1 };
                    match data.bones.as_slice() {
                        [single] => {
                            let target_x = self.bones[data.target].world.x;
                            let target_y = self.bones[data.target].world.y;
                            ik_apply_one(
                                &mut self.bones,
                                *single,
                                target_x,
                                target_y,
                                state.compress,
                                state.stretch,
                                data.uniform,
                                state.mix,
                            );
                        }
                        [parent, child, ..] => {
                            let target_x = self.bones[data.target].world.x;
                            let target_y = self.bones[data.target].world.y;
                            ik_apply_two(
                                &mut self.bones,
                                *parent,
                                *child,
                                target_x,
                                target_y,
                                bend_direction,
                                state.stretch,
                                state.softness,
                                state.mix,
                            );
                        }
                        _ => {}
                    }
                }
                CacheEntry::Transform(index) => {
                    let Some(data) = self.transform.get(index).cloned() else { continue };
                    let mixes = self.mix_states[index];
                    transform_apply(&mut self.bones, &data, &mixes);
                }
                CacheEntry::Path(index) => {
                    let Some(data) = self.path.get(index).cloned() else { continue };
                    let state = self.path_states[index];
                    path_apply(&mut self.bones, &data, &state);
                }
            }
        }
    }
}

fn finite_or(value: f32, fallback: f64) -> f64 {
    if value.is_finite() { f64::from(value) } else { fallback }
}

/// 返回最后一个 `time <= at` 的帧下标（调用方已保证首帧生效）。
fn last_frame_le(times: impl Iterator<Item = f64>, at: f64) -> usize {
    let mut chosen = 0usize;
    for (index, t) in times.enumerate() {
        if t <= at + TIME_EPS {
            chosen = index;
        } else {
            break;
        }
    }
    chosen
}

fn sort_bone(bones: &[RuntimeBone], sorted: &mut [bool], cache: &mut Vec<CacheEntry>, index: usize, depth: usize) {
    if sorted[index] || depth > bones.len() {
        return;
    }
    if let Some(parent) = bones[index].parent {
        sort_bone(bones, sorted, cache, parent, depth + 1);
    }
    sorted[index] = true;
    cache.push(CacheEntry::Bone(index));
}

fn sort_reset(bones: &[RuntimeBone], sorted: &mut [bool], children: &[usize], depth: usize) {
    if depth > bones.len() {
        return;
    }
    for &child in children {
        if sorted[child] {
            sort_reset(bones, sorted, &bones[child].children, depth + 1);
        }
        sorted[child] = false;
    }
}

fn build_update_cache(
    bones: &[RuntimeBone],
    ik: &[IkData],
    transform: &[TransformData],
    path: &[PathData],
) -> Vec<CacheEntry> {
    let mut sorted = vec![false; bones.len()];
    let mut cache: Vec<CacheEntry> = Vec::new();
    let mut order: Vec<(usize, u8, usize)> = Vec::new();
    for (index, constraint) in ik.iter().enumerate() {
        order.push((constraint.order, 0, index));
    }
    for (index, constraint) in transform.iter().enumerate() {
        order.push((constraint.order, 1, index));
    }
    for (index, constraint) in path.iter().enumerate() {
        order.push((constraint.order, 2, index));
    }
    order.sort_by_key(|(order, rank, index)| (*order, *rank, *index));
    for (_, rank, index) in order {
        match rank {
            0 => {
                let Some(constraint) = ik.get(index) else { continue };
                if constraint.bones.is_empty() {
                    continue;
                }
                sort_bone(bones, &mut sorted, &mut cache, constraint.target, 0);
                let first = constraint.bones[0];
                sort_bone(bones, &mut sorted, &mut cache, first, 0);
                cache.push(CacheEntry::Ik(index));
                sort_reset(bones, &mut sorted, &bones[first].children, 0);
                if constraint.bones.len() > 1 {
                    if let Some(last) = constraint.bones.last() {
                        sorted[*last] = true;
                    }
                }
            }
            1 => {
                let Some(constraint) = transform.get(index) else { continue };
                if constraint.bones.is_empty() {
                    continue;
                }
                sort_bone(bones, &mut sorted, &mut cache, constraint.target, 0);
                if constraint.local {
                    for &bone in &constraint.bones {
                        if let Some(parent) = bones[bone].parent {
                            sort_bone(bones, &mut sorted, &mut cache, parent, 0);
                        }
                    }
                } else {
                    for &bone in &constraint.bones {
                        sort_bone(bones, &mut sorted, &mut cache, bone, 0);
                    }
                }
                cache.push(CacheEntry::Transform(index));
                for &bone in &constraint.bones {
                    sort_reset(bones, &mut sorted, &bones[bone].children, 0);
                }
                for &bone in &constraint.bones {
                    sorted[bone] = true;
                }
            }
            _ => {
                let Some(constraint) = path.get(index) else { continue };
                if constraint.bones.is_empty() {
                    continue;
                }
                for &bone in &constraint.vertex_bones {
                    if bone < bones.len() {
                        sort_bone(bones, &mut sorted, &mut cache, bone, 0);
                    }
                }
                for &bone in &constraint.bones {
                    sort_bone(bones, &mut sorted, &mut cache, bone, 0);
                }
                cache.push(CacheEntry::Path(index));
                for &bone in &constraint.bones {
                    sort_reset(bones, &mut sorted, &bones[bone].children, 0);
                }
                for &bone in &constraint.bones {
                    sorted[bone] = true;
                }
            }
        }
    }
    for index in 0..bones.len() {
        sort_bone(bones, &mut sorted, &mut cache, index, 0);
    }
    cache
}

fn find_path_geometry(skel: &SpineSkeleton, slot_index: usize) -> Option<PathGeometry> {
    let slot = skel.slots.get(slot_index)?;
    let mut found: Option<&SpineAttachment> = None;
    if let Some(key) = slot.attachment.as_deref() {
        if let Some(skin) = skel.skins.iter().find(|skin| skin.name == "default") {
            found = skin.find(slot_index, key);
        }
        if found.is_none() {
            found = skel.skins.iter().find_map(|skin| skin.find(slot_index, key));
        }
    }
    if found.is_none() {
        found = skel.skins.iter().find_map(|skin| {
            skin.slots
                .get(&slot_index)
                .and_then(|attachments| attachments.values().find(|att| matches!(att, SpineAttachment::Path { .. })))
        });
    }
    match found? {
        SpineAttachment::Path { closed, constant_speed, vertices, lengths, .. } => Some(PathGeometry {
            closed: *closed,
            constant_speed: *constant_speed,
            vertices: vertices.clone(),
            lengths: lengths.clone(),
        }),
        _ => None,
    }
}

fn path_world_vertices(geometry: &PathGeometry, target_bone: usize, worlds: &[SpineWorld]) -> Vec<f64> {
    let vertex_count = geometry.vertices.vertex_count;
    if !geometry.vertices.weighted {
        let xy = geometry.vertices.unweighted_xy();
        let bone = worlds.get(target_bone).copied().unwrap_or_default();
        let mut out = Vec::with_capacity(vertex_count * 2);
        for item in xy.iter().take(vertex_count) {
            let x = f64::from(item[0]);
            let y = f64::from(item[1]);
            out.push(bone.a * x + bone.b * y + bone.x);
            out.push(bone.c * x + bone.d * y + bone.y);
        }
        return out;
    }
    let mut out = Vec::with_capacity(vertex_count * 2);
    let mut b_cursor = 0usize;
    let mut f_cursor = 0usize;
    for _ in 0..vertex_count {
        let Some(&count) = geometry.vertices.bones.get(b_cursor) else { break };
        b_cursor += 1;
        let mut wx = 0.0_f64;
        let mut wy = 0.0_f64;
        for _ in 0..count {
            let Some(&bone_index) = geometry.vertices.bones.get(b_cursor) else { break };
            b_cursor += 1;
            let Some(&px) = geometry.vertices.vertices.get(f_cursor) else { break };
            let Some(&py) = geometry.vertices.vertices.get(f_cursor + 1) else { break };
            let Some(&weight) = geometry.vertices.vertices.get(f_cursor + 2) else { break };
            f_cursor += 3;
            if let Some(bone) = worlds.get(bone_index) {
                let x = f64::from(px);
                let y = f64::from(py);
                let w = f64::from(weight);
                wx += (bone.a * x + bone.b * y + bone.x) * w;
                wy += (bone.c * x + bone.d * y + bone.y) * w;
            }
        }
        out.push(wx);
        out.push(wy);
    }
    out
}

fn path_copy_range(src: &[f64], start: usize, count: usize, dst: &mut [f64], dst_offset: usize) {
    for i in 0..count {
        let value = src.get(start + i).copied().unwrap_or(0.0);
        if let Some(slot) = dst.get_mut(dst_offset + i) {
            *slot = value;
        }
    }
}

fn path_add_before_position(p: f64, temp: &[f64], i: usize, out: &mut [f64], o: usize) {
    let x1 = temp.get(i).copied().unwrap_or(0.0);
    let y1 = temp.get(i + 1).copied().unwrap_or(0.0);
    let x2 = temp.get(i + 2).copied().unwrap_or(x1);
    let y2 = temp.get(i + 3).copied().unwrap_or(y1);
    let dx = x2 - x1;
    let dy = y2 - y1;
    let r = dy.atan2(dx);
    if o < out.len() {
        out[o] = x1 + p * r.cos();
    }
    if o + 1 < out.len() {
        out[o + 1] = y1 + p * r.sin();
    }
    if o + 2 < out.len() {
        out[o + 2] = r;
    }
}

fn path_add_after_position(p: f64, temp: &[f64], i: usize, out: &mut [f64], o: usize) {
    let x1 = temp.get(i).copied().unwrap_or(0.0);
    let y1 = temp.get(i + 1).copied().unwrap_or(0.0);
    let x2 = temp.get(i + 2).copied().unwrap_or(x1);
    let y2 = temp.get(i + 3).copied().unwrap_or(y1);
    let dx = x2 - x1;
    let dy = y2 - y1;
    let r = dy.atan2(dx);
    if o < out.len() {
        out[o] = x2 + p * r.cos();
    }
    if o + 1 < out.len() {
        out[o + 1] = y2 + p * r.sin();
    }
    if o + 2 < out.len() {
        out[o + 2] = r;
    }
}

#[allow(clippy::too_many_arguments)]
fn path_add_curve_position(
    p: f64,
    x1: f64,
    y1: f64,
    cx1: f64,
    cy1: f64,
    cx2: f64,
    cy2: f64,
    x2: f64,
    y2: f64,
    out: &mut [f64],
    o: usize,
    tangents: bool,
) {
    if p == 0.0 || p.is_nan() {
        if o < out.len() {
            out[o] = x1;
        }
        if o + 1 < out.len() {
            out[o + 1] = y1;
        }
        if o + 2 < out.len() {
            out[o + 2] = (cy1 - y1).atan2(cx1 - x1);
        }
        return;
    }
    let tt = p * p;
    let ttt = tt * p;
    let u = 1.0 - p;
    let uu = u * u;
    let uuu = uu * u;
    let ut = u * p;
    let ut3 = ut * 3.0;
    let uut3 = u * ut3;
    let utt3 = ut3 * p;
    let x = x1 * uuu + cx1 * uut3 + cx2 * utt3 + x2 * ttt;
    let y = y1 * uuu + cy1 * uut3 + cy2 * utt3 + y2 * ttt;
    if o < out.len() {
        out[o] = x;
    }
    if o + 1 < out.len() {
        out[o + 1] = y;
    }
    if tangents && o + 2 < out.len() {
        if p < 0.001 {
            out[o + 2] = (cy1 - y1).atan2(cx1 - x1);
        } else {
            let tx = x - (x1 * uu + cx1 * ut * 2.0 + cx2 * tt);
            let ty = y - (y1 * uu + cy1 * ut * 2.0 + cy2 * tt);
            out[o + 2] = ty.atan2(tx);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn path_compute_world_positions(
    data: &PathData,
    geometry: &PathGeometry,
    state: &PathState,
    spaces: &[f64],
    spaces_count: usize,
    tangents: bool,
    worlds: &[SpineWorld],
) -> Vec<f64> {
    let full = path_world_vertices(geometry, data.target_bone, worlds);
    let mut out = vec![0.0_f64; spaces_count * 3 + 2];
    if full.len() < 4 {
        return out;
    }
    let full_len = full.len();
    let closed = geometry.closed;
    if !geometry.constant_speed {
        let curve_count_base = full_len / 6;
        let curve_count = if closed {
            curve_count_base.saturating_sub(1)
        } else {
            curve_count_base.saturating_sub(2)
        };
        let path_length = geometry.lengths.get(curve_count).copied().unwrap_or(0.0) as f64;
        let mut position = if data.position_mode == 1 {
            state.position * path_length
        } else {
            state.position
        };
        let multiplier = match data.spacing_mode {
            2 => path_length,
            3 => path_length / spaces_count as f64,
            _ => 1.0,
        };
        let mut world = vec![0.0_f64; 8];
        let mut curve = 0usize;
        let mut prev_curve = i32::MIN;
        for i in 0..spaces_count {
            let space = spaces.get(i).copied().unwrap_or(0.0) * multiplier;
            position += space;
            let mut p = position;
            let o = i * 3;
            if closed {
                if path_length != 0.0 {
                    p %= path_length;
                    if p < 0.0 {
                        p += path_length;
                    }
                }
                curve = 0;
            } else if p < 0.0 {
                if prev_curve != -1 {
                    prev_curve = -1;
                    path_copy_range(&full, 2, 4, &mut world, 0);
                }
                path_add_before_position(p, &world, 0, &mut out, o);
                continue;
            } else if p > path_length {
                if prev_curve != -2 {
                    prev_curve = -2;
                    path_copy_range(&full, full_len.saturating_sub(6), 4, &mut world, 0);
                }
                path_add_after_position(p - path_length, &world, 0, &mut out, o);
                continue;
            }
            loop {
                let Some(&length_raw) = geometry.lengths.get(curve) else { break };
                let length = f64::from(length_raw);
                if p > length {
                    curve += 1;
                    continue;
                }
                if curve == 0 {
                    if length != 0.0 {
                        p /= length;
                    }
                } else {
                    let prev = geometry.lengths.get(curve - 1).copied().unwrap_or(0.0) as f64;
                    let denom = length - prev;
                    if denom != 0.0 {
                        p = (p - prev) / denom;
                    }
                }
                break;
            }
            if curve as i32 != prev_curve {
                prev_curve = curve as i32;
                if closed && curve == curve_count {
                    path_copy_range(&full, full_len.saturating_sub(4), 4, &mut world, 0);
                    path_copy_range(&full, 0, 4, &mut world, 4);
                } else {
                    path_copy_range(&full, curve * 6 + 2, 8, &mut world, 0);
                }
            }
            path_add_curve_position(
                p,
                world[0],
                world[1],
                world[2],
                world[3],
                world[4],
                world[5],
                world[6],
                world[7],
                &mut out,
                o,
                tangents || (i > 0 && space == 0.0),
            );
        }
        return out;
    }
    let mut vertices_length = full_len;
    let mut curve_count = full_len / 6;
    let mut world: Vec<f64>;
    if closed {
        vertices_length += 2;
        world = vec![0.0_f64; vertices_length];
        path_copy_range(&full, 2, full_len.saturating_sub(2), &mut world, 0);
        path_copy_range(&full, 0, 2, &mut world, vertices_length - 4);
        world[vertices_length - 2] = world[0];
        world[vertices_length - 1] = world[1];
    } else {
        curve_count = curve_count.saturating_sub(1);
        vertices_length = full_len.saturating_sub(4);
        world = vec![0.0_f64; vertices_length];
        path_copy_range(&full, 2, vertices_length, &mut world, 0);
    }
    let mut curves = vec![0.0_f64; curve_count];
    let mut path_length = 0.0_f64;
    if vertices_length >= 2 && curve_count > 0 {
        let mut x1 = world[0];
        let mut y1 = world[1];
        for i in 0..curve_count {
            let w = 2 + i * 6;
            let cx1 = world.get(w).copied().unwrap_or(0.0);
            let cy1 = world.get(w + 1).copied().unwrap_or(0.0);
            let cx2 = world.get(w + 2).copied().unwrap_or(0.0);
            let cy2 = world.get(w + 3).copied().unwrap_or(0.0);
            let x2 = world.get(w + 4).copied().unwrap_or(0.0);
            let y2 = world.get(w + 5).copied().unwrap_or(0.0);
            let tmpx = (x1 - cx1 * 2.0 + cx2) * 0.1875;
            let tmpy = (y1 - cy1 * 2.0 + cy2) * 0.1875;
            let dddfx = ((cx1 - cx2) * 3.0 - x1 + x2) * 0.09375;
            let dddfy = ((cy1 - cy2) * 3.0 - y1 + y2) * 0.09375;
            let mut ddfx = tmpx * 2.0 + dddfx;
            let mut ddfy = tmpy * 2.0 + dddfy;
            let mut dfx = (cx1 - x1) * 0.75 + tmpx + dddfx * 0.16666667;
            let mut dfy = (cy1 - y1) * 0.75 + tmpy + dddfy * 0.16666667;
            path_length += (dfx * dfx + dfy * dfy).sqrt();
            dfx += ddfx;
            dfy += ddfy;
            ddfx += dddfx;
            ddfy += dddfy;
            path_length += (dfx * dfx + dfy * dfy).sqrt();
            dfx += ddfx;
            dfy += ddfy;
            path_length += (dfx * dfx + dfy * dfy).sqrt();
            dfx += ddfx + dddfx;
            dfy += ddfy + dddfy;
            path_length += (dfx * dfx + dfy * dfy).sqrt();
            curves[i] = path_length;
            x1 = x2;
            y1 = y2;
        }
    }
    let mut position = if data.position_mode == 1 {
        state.position * path_length
    } else {
        state.position
    };
    let multiplier = match data.spacing_mode {
        2 => path_length,
        3 => path_length / spaces_count as f64,
        _ => 1.0,
    };
    let mut segments = [0.0_f64; 10];
    let mut curve_length = 0.0_f64;
    let mut curve = 0usize;
    let mut segment = 0usize;
    let mut prev_curve = i32::MIN;
    let mut x1 = 0.0_f64;
    let mut y1 = 0.0_f64;
    let mut cx1 = 0.0_f64;
    let mut cy1 = 0.0_f64;
    let mut cx2 = 0.0_f64;
    let mut cy2 = 0.0_f64;
    let mut x2 = 0.0_f64;
    let mut y2 = 0.0_f64;
    for i in 0..spaces_count {
        let space = spaces.get(i).copied().unwrap_or(0.0) * multiplier;
        position += space;
        let mut p = position;
        let o = i * 3;
        if closed {
            if path_length != 0.0 {
                p %= path_length;
                if p < 0.0 {
                    p += path_length;
                }
            }
            curve = 0;
        } else if p < 0.0 {
            path_add_before_position(p, &world, 0, &mut out, o);
            continue;
        } else if p > path_length {
            path_add_after_position(p - path_length, &world, vertices_length.saturating_sub(4), &mut out, o);
            continue;
        }
        loop {
            let Some(&length) = curves.get(curve) else { break };
            if p > length {
                curve += 1;
                continue;
            }
            if curve == 0 {
                if length != 0.0 {
                    p /= length;
                }
            } else {
                let prev = curves.get(curve - 1).copied().unwrap_or(0.0);
                let denom = length - prev;
                if denom != 0.0 {
                    p = (p - prev) / denom;
                }
            }
            break;
        }
        if curve as i32 != prev_curve {
            prev_curve = curve as i32;
            let ii = curve * 6;
            x1 = world.get(ii).copied().unwrap_or(0.0);
            y1 = world.get(ii + 1).copied().unwrap_or(0.0);
            cx1 = world.get(ii + 2).copied().unwrap_or(0.0);
            cy1 = world.get(ii + 3).copied().unwrap_or(0.0);
            cx2 = world.get(ii + 4).copied().unwrap_or(0.0);
            cy2 = world.get(ii + 5).copied().unwrap_or(0.0);
            x2 = world.get(ii + 6).copied().unwrap_or(0.0);
            y2 = world.get(ii + 7).copied().unwrap_or(0.0);
            let tmpx = (x1 - cx1 * 2.0 + cx2) * 0.03;
            let tmpy = (y1 - cy1 * 2.0 + cy2) * 0.03;
            let dddfx = ((cx1 - cx2) * 3.0 - x1 + x2) * 0.006;
            let dddfy = ((cy1 - cy2) * 3.0 - y1 + y2) * 0.006;
            let mut ddfx = tmpx * 2.0 + dddfx;
            let mut ddfy = tmpy * 2.0 + dddfy;
            let mut dfx = (cx1 - x1) * 0.3 + tmpx + dddfx * 0.16666667;
            let mut dfy = (cy1 - y1) * 0.3 + tmpy + dddfy * 0.16666667;
            curve_length = (dfx * dfx + dfy * dfy).sqrt();
            segments[0] = curve_length;
            for seg in segments.iter_mut().skip(1).take(7) {
                dfx += ddfx;
                dfy += ddfy;
                ddfx += dddfx;
                ddfy += dddfy;
                curve_length += (dfx * dfx + dfy * dfy).sqrt();
                *seg = curve_length;
            }
            dfx += ddfx;
            dfy += ddfy;
            curve_length += (dfx * dfx + dfy * dfy).sqrt();
            segments[8] = curve_length;
            dfx += ddfx + dddfx;
            dfy += ddfy + dddfy;
            curve_length += (dfx * dfx + dfy * dfy).sqrt();
            segments[9] = curve_length;
            segment = 0;
        }
        let mut pp = p * curve_length;
        loop {
            let Some(&length) = segments.get(segment) else { break };
            if pp > length {
                segment += 1;
                continue;
            }
            if segment == 0 {
                if length != 0.0 {
                    pp /= length;
                }
            } else {
                let prev = segments[segment - 1];
                let denom = length - prev;
                if denom != 0.0 {
                    pp = segment as f64 + (pp - prev) / denom;
                }
            }
            break;
        }
        path_add_curve_position(
            pp * 0.1,
            x1,
            y1,
            cx1,
            cy1,
            cx2,
            cy2,
            x2,
            y2,
            &mut out,
            o,
            tangents || (i > 0 && space == 0.0),
        );
    }
    out
}

fn path_apply(bones: &mut [RuntimeBone], data: &PathData, state: &PathState) {
    let Some(geometry) = data.geometry.as_ref() else { return };
    let mix_rotate = state.mix_rotate;
    let mix_x = state.mix_x;
    let mix_y = state.mix_y;
    if mix_rotate == 0.0 && mix_x == 0.0 && mix_y == 0.0 {
        return;
    }
    let bone_count = data.bones.len();
    if bone_count == 0 || data.target_bone >= bones.len() {
        return;
    }
    let tangents = data.rotate_mode == 0;
    let scale = data.rotate_mode == 2;
    let spaces_count = if tangents { bone_count } else { bone_count + 1 };
    let mut spaces = vec![0.0_f64; spaces_count];
    let mut lengths = vec![0.0_f64; bone_count];
    let spacing = state.spacing;
    match data.spacing_mode {
        2 => {
            if scale {
                for i in 0..spaces_count.saturating_sub(1) {
                    let bone = &bones[data.bones[i]];
                    let setup_length = bone.length;
                    let x = setup_length * bone.world.a;
                    let y = setup_length * bone.world.c;
                    lengths[i] = (x * x + y * y).sqrt();
                }
            }
            for item in spaces.iter_mut().skip(1) {
                *item = spacing;
            }
        }
        3 => {
            let mut sum = 0.0_f64;
            let mut i = 0usize;
            while i < spaces_count.saturating_sub(1) {
                let bone = &bones[data.bones[i]];
                let setup_length = bone.length;
                if setup_length < 0.00001 {
                    if scale {
                        lengths[i] = 0.0;
                    }
                    i += 1;
                    if let Some(slot) = spaces.get_mut(i) {
                        *slot = spacing;
                    }
                } else {
                    let x = setup_length * bone.world.a;
                    let y = setup_length * bone.world.c;
                    let length = (x * x + y * y).sqrt();
                    if scale {
                        lengths[i] = length;
                    }
                    i += 1;
                    if let Some(slot) = spaces.get_mut(i) {
                        *slot = length;
                    }
                    sum += length;
                }
            }
            if sum > 0.0 {
                let factor = spaces_count as f64 / sum * spacing;
                for item in spaces.iter_mut().skip(1) {
                    *item *= factor;
                }
            }
        }
        _ => {
            let length_spacing = data.spacing_mode == 0;
            let mut i = 0usize;
            while i < spaces_count.saturating_sub(1) {
                let bone = &bones[data.bones[i]];
                let setup_length = bone.length;
                if setup_length < 0.00001 {
                    if scale {
                        lengths[i] = 0.0;
                    }
                    i += 1;
                    if let Some(slot) = spaces.get_mut(i) {
                        *slot = spacing;
                    }
                } else {
                    let x = setup_length * bone.world.a;
                    let y = setup_length * bone.world.c;
                    let length = (x * x + y * y).sqrt();
                    if scale {
                        lengths[i] = length;
                    }
                    i += 1;
                    if let Some(slot) = spaces.get_mut(i) {
                        let base = if length_spacing { setup_length + spacing } else { spacing };
                        *slot = base * length / setup_length;
                    }
                }
            }
        }
    }
    let worlds: Vec<SpineWorld> = bones.iter().map(|bone| bone.world).collect();
    let positions = path_compute_world_positions(data, geometry, state, &spaces, spaces_count, tangents, &worlds);
    let mut bone_x = positions.first().copied().unwrap_or(0.0);
    let mut bone_y = positions.get(1).copied().unwrap_or(0.0);
    let mut offset_rotation = data.offset_rotation;
    let tip = if offset_rotation == 0.0 {
        data.rotate_mode == 1
    } else {
        let target = worlds[data.target_bone];
        offset_rotation *= if target.a * target.d - target.b * target.c > 0.0 {
            DEG_TO_RAD
        } else {
            -DEG_TO_RAD
        };
        false
    };
    for i in 0..bone_count {
        let bone_index = data.bones[i];
        let p = 3 + i * 3;
        let x = positions.get(p).copied().unwrap_or(0.0);
        let y = positions.get(p + 1).copied().unwrap_or(0.0);
        let dx = x - bone_x;
        let dy = y - bone_y;
        {
            let bone = &mut bones[bone_index];
            bone.world.x += (bone_x - bone.world.x) * mix_x;
            bone.world.y += (bone_y - bone.world.y) * mix_y;
            if scale {
                let length = lengths.get(i).copied().unwrap_or(0.0);
                if length != 0.0 {
                    let s = ((dx * dx + dy * dy).sqrt() / length - 1.0) * mix_rotate + 1.0;
                    bone.world.a *= s;
                    bone.world.c *= s;
                }
            }
        }
        bone_x = x;
        bone_y = y;
        if mix_rotate > 0.0 {
            let bone = &mut bones[bone_index];
            let a = bone.world.a;
            let b = bone.world.b;
            let c = bone.world.c;
            let d = bone.world.d;
            let mut r;
            if tangents {
                r = positions.get(p.saturating_sub(1)).copied().unwrap_or(0.0);
            } else if spaces.get(i + 1).copied().unwrap_or(0.0) == 0.0 {
                r = positions.get(p + 2).copied().unwrap_or(0.0);
            } else {
                r = dy.atan2(dx);
            }
            r -= c.atan2(a);
            let mut cos;
            let mut sin;
            if tip {
                cos = r.cos();
                sin = r.sin();
                let length = bone.length;
                bone_x += (length * (cos * a - sin * c) - dx) * mix_rotate;
                bone_y += (length * (sin * a + cos * c) - dy) * mix_rotate;
            } else {
                r += offset_rotation;
            }
            if r > std::f64::consts::PI {
                r -= std::f64::consts::TAU;
            } else if r < -std::f64::consts::PI {
                r += std::f64::consts::TAU;
            }
            r *= mix_rotate;
            cos = r.cos();
            sin = r.sin();
            bone.world.a = cos * a - sin * c;
            bone.world.b = cos * b - sin * d;
            bone.world.c = sin * a + cos * c;
            bone.world.d = sin * b + cos * d;
        }
        update_applied_transform(bones, bone_index);
    }
}

fn apply_bone_timelines(bones: &mut [RuntimeBone], anim: &SpineAnimation, time: f64) {
    for timeline in &anim.bone_timelines {
        let index = timeline.bone_index;
        let Some(bone) = bones.get_mut(index) else { continue };
        if timeline.frames.is_empty() {
            continue;
        }
        if timeline.kind == BoneTimelineKind::Inherit {
            if time + TIME_EPS < f64::from(timeline.frames[0].time) {
                continue;
            }
            let pos = last_frame_le(timeline.frames.iter().map(|f| f64::from(f.time)), time);
            if let Some(code) = timeline.inherit_modes.get(pos) {
                bone.mode = BoneTransformMode::from_index(*code);
            }
            continue;
        }
        if time + TIME_EPS < f64::from(timeline.frames[0].time) {
            continue;
        }
        let components = timeline.kind.value_count();
        if components == 0 {
            continue;
        }
        let values = sample_curve_frames(&timeline.frames, time as f32, components);
        let v0 = f64::from(values.first().copied().unwrap_or(0.0));
        let v1 = f64::from(values.get(1).copied().unwrap_or(0.0));
        let setup = bone.setup;
        let local = &mut bone.local;
        match timeline.kind {
            BoneTimelineKind::Rotate => local.rotation = setup.rotation + v0,
            BoneTimelineKind::Translate => {
                local.x = setup.x + v0;
                local.y = setup.y + v1;
            }
            BoneTimelineKind::TranslateX => local.x = setup.x + v0,
            BoneTimelineKind::TranslateY => local.y = setup.y + v0,
            BoneTimelineKind::Scale => {
                local.scale_x = setup.scale_x * v0;
                local.scale_y = setup.scale_y * v1;
            }
            BoneTimelineKind::ScaleX => local.scale_x = setup.scale_x * v0,
            BoneTimelineKind::ScaleY => local.scale_y = setup.scale_y * v0,
            BoneTimelineKind::Shear => {
                local.shear_x = setup.shear_x + v0;
                local.shear_y = setup.shear_y + v1;
            }
            BoneTimelineKind::ShearX => local.shear_x = setup.shear_x + v0,
            BoneTimelineKind::ShearY => local.shear_y = setup.shear_y + v0,
            BoneTimelineKind::Inherit => {}
        }
    }
}

fn update_bone_world(bones: &mut [RuntimeBone], index: usize) {
    let parent_world = bones[index].parent.map(|p| bones[p].world);
    let mode = bones[index].mode;
    let applied = bones[index].applied;
    bones[index].world = update_world_with(mode, parent_world.as_ref(), &applied);
}

fn set_applied_and_world(bones: &mut [RuntimeBone], index: usize, applied: Local) {
    let parent_world = bones[index].parent.map(|p| bones[p].world);
    let mode = bones[index].mode;
    bones[index].applied = applied;
    bones[index].world = update_world_with(mode, parent_world.as_ref(), &applied);
}

/// 对齐官方 `Bone.UpdateWorldTransform`（skeleton.scaleX/scaleY = 1）。
fn update_world_with(mode: BoneTransformMode, parent: Option<&SpineWorld>, local: &Local) -> SpineWorld {
    let rotation_y = local.rotation + 90.0 + local.shear_y;
    let la = (local.rotation + local.shear_x) * DEG_TO_RAD;
    let ly = rotation_y * DEG_TO_RAD;
    let mut a = la.cos() * local.scale_x;
    let mut b = ly.cos() * local.scale_y;
    let mut c = la.sin() * local.scale_x;
    let mut d = ly.sin() * local.scale_y;
    let Some(p) = parent else {
        return SpineWorld { a, b, c, d, x: local.x, y: local.y };
    };
    let wx = p.a * local.x + p.b * local.y + p.x;
    let wy = p.c * local.x + p.d * local.y + p.y;
    match mode {
        BoneTransformMode::Normal | BoneTransformMode::Unknown(_) => {
            let (pa, pb, pc, pd) = (p.a, p.b, p.c, p.d);
            SpineWorld {
                a: pa * a + pb * c,
                b: pa * b + pb * d,
                c: pc * a + pd * c,
                d: pc * b + pd * d,
                x: wx,
                y: wy,
            }
        }
        BoneTransformMode::OnlyTranslation => SpineWorld { a, b, c, d, x: wx, y: wy },
        BoneTransformMode::NoRotationOrReflection => {
            let (mut pa, mut pb, mut pc, mut pd) = (p.a, p.b, p.c, p.d);
            let s0 = pa * pa + pc * pc;
            let prx;
            if s0 > 0.0001 {
                let s = (pa * pd - pb * pc).abs() / s0;
                pb = pc * s;
                pd = pa * s;
                prx = pc.atan2(pa) * RAD_TO_DEG;
            } else {
                pa = 0.0;
                pc = 0.0;
                prx = 90.0 - pd.atan2(pb) * RAD_TO_DEG;
            }
            let rx = (local.rotation + local.shear_x - prx) * DEG_TO_RAD;
            let ry = (local.rotation + local.shear_y - prx + 90.0) * DEG_TO_RAD;
            let lax = rx.cos() * local.scale_x;
            let lb = ry.cos() * local.scale_y;
            let lc = rx.sin() * local.scale_x;
            let ld = ry.sin() * local.scale_y;
            SpineWorld {
                a: pa * lax - pb * lc,
                b: pa * lb - pb * ld,
                c: pc * lax + pd * lc,
                d: pc * lb + pd * ld,
                x: wx,
                y: wy,
            }
        }
        BoneTransformMode::NoScale | BoneTransformMode::NoScaleOrReflection => {
            let cos = (local.rotation * DEG_TO_RAD).cos();
            let sin = (local.rotation * DEG_TO_RAD).sin();
            let mut za = p.a * cos + p.b * sin;
            let mut zc = p.c * cos + p.d * sin;
            let mut s = (za * za + zc * zc).sqrt();
            if s > 0.00001 {
                s = 1.0 / s;
            }
            za *= s;
            zc *= s;
            s = (za * za + zc * zc).sqrt();
            if matches!(mode, BoneTransformMode::NoScale) && (p.a * p.d - p.b * p.c) < 0.0 {
                s = -s;
            }
            let r = std::f64::consts::FRAC_PI_2 + zc.atan2(za);
            let zb = r.cos() * s;
            let zd = r.sin() * s;
            let la = (local.shear_x * DEG_TO_RAD).cos() * local.scale_x;
            let lb = ((90.0 + local.shear_y) * DEG_TO_RAD).cos() * local.scale_y;
            let lc = (local.shear_x * DEG_TO_RAD).sin() * local.scale_x;
            let ld = ((90.0 + local.shear_y) * DEG_TO_RAD).sin() * local.scale_y;
            a = za * la + zb * lc;
            b = za * lb + zb * ld;
            c = zc * la + zd * lc;
            d = zc * lb + zd * ld;
            SpineWorld { a, b, c, d, x: wx, y: wy }
        }
    }
}

/// 对齐官方 `Bone.UpdateAppliedTransform`：由世界矩阵反解 applied 局部变换。
fn update_applied_transform(bones: &mut [RuntimeBone], index: usize) {
    let world = bones[index].world;
    let parent = bones[index].parent;
    let applied = if let Some(pidx) = parent {
        let p = bones[pidx].world;
        let det = p.a * p.d - p.b * p.c;
        if det.abs() < 1e-12 {
            bones[index].applied
        } else {
            let pid = 1.0 / det;
            let dx = world.x - p.x;
            let dy = world.y - p.y;
            let ax = dx * p.d * pid - dy * p.b * pid;
            let ay = dy * p.a * pid - dx * p.c * pid;
            let ia = pid * p.d;
            let id = pid * p.a;
            let ib = pid * p.b;
            let ic = pid * p.c;
            let ra = ia * world.a - ib * world.c;
            let rb = ia * world.b - ib * world.d;
            let rc = id * world.c - ic * world.a;
            let rd = id * world.d - ic * world.b;
            let mut ascale_x = (ra * ra + rc * rc).sqrt();
            let arotation;
            let ascale_y;
            let ashear_y;
            if ascale_x > 0.0001 {
                let d2 = ra * rd - rb * rc;
                ascale_y = d2 / ascale_x;
                ashear_y = (ra * rb + rc * rd).atan2(d2) * RAD_TO_DEG;
                arotation = rc.atan2(ra) * RAD_TO_DEG;
            } else {
                ascale_x = 0.0;
                ascale_y = (rb * rb + rd * rd).sqrt();
                ashear_y = 0.0;
                arotation = 90.0 - rd.atan2(rb) * RAD_TO_DEG;
            }
            Local { x: ax, y: ay, rotation: arotation, scale_x: ascale_x, scale_y: ascale_y, shear_x: 0.0, shear_y: ashear_y }
        }
    } else {
        Local {
            x: world.x,
            y: world.y,
            rotation: world.c.atan2(world.a) * RAD_TO_DEG,
            scale_x: (world.a * world.a + world.c * world.c).sqrt(),
            scale_y: (world.b * world.b + world.d * world.d).sqrt(),
            shear_x: 0.0,
            shear_y: (world.a * world.b + world.c * world.d).atan2(world.a * world.d - world.b * world.c) * RAD_TO_DEG,
        }
    };
    bones[index].applied = applied;
}

/// 对齐官方 `IkConstraint.Apply(Bone, ...)`（单骨 IK）。
#[allow(clippy::too_many_arguments)]
fn ik_apply_one(bones: &mut [RuntimeBone], index: usize, target_x: f64, target_y: f64, compress: bool, stretch: bool, uniform: bool, alpha: f64) {
    let Some(parent_idx) = bones[index].parent else { return };
    let bone = bones[index].clone();
    let p = bones[parent_idx].world;
    let (pa, pb, pc, pd) = (p.a, p.b, p.c, p.d);
    let mut rotation_ik = -bone.applied.shear_x - bone.applied.rotation;
    let (mut tx, mut ty);
    match bone.mode {
        BoneTransformMode::OnlyTranslation => {
            tx = target_x - bone.world.x;
            ty = target_y - bone.world.y;
        }
        BoneTransformMode::NoRotationOrReflection => {
            let s = (pa * pd - pb * pc).abs() / (pa * pa + pc * pc);
            let pb2 = -pc * s;
            let pd2 = pa * s;
            rotation_ik += pc.atan2(pa) * RAD_TO_DEG;
            let d = pa * pd2 - pb2 * pc;
            let x = target_x - p.x;
            let y = target_y - p.y;
            tx = (x * pd2 - y * pb2) / d - bone.applied.x;
            ty = (y * pa - x * pc) / d - bone.applied.y;
        }
        _ => {
            let x = target_x - p.x;
            let y = target_y - p.y;
            let d = pa * pd - pb * pc;
            tx = (x * pd - y * pb) / d - bone.applied.x;
            ty = (y * pa - x * pc) / d - bone.applied.y;
        }
    }
    rotation_ik += ty.atan2(tx) * RAD_TO_DEG;
    if bone.applied.scale_x < 0.0 {
        rotation_ik += 180.0;
    }
    if rotation_ik > 180.0 {
        rotation_ik -= 360.0;
    } else if rotation_ik < -180.0 {
        rotation_ik += 360.0;
    }
    let mut sx = bone.applied.scale_x;
    let mut sy = bone.applied.scale_y;
    if compress || stretch {
        match bone.mode {
            BoneTransformMode::NoScale | BoneTransformMode::NoScaleOrReflection => {
                tx = target_x - bone.world.x;
                ty = target_y - bone.world.y;
            }
            _ => {}
        }
        let b = bone.length * sx;
        let dd = (tx * tx + ty * ty).sqrt();
        if (compress && dd < b) || (stretch && dd > b && b > 0.0001) {
            let s = (dd / b - 1.0) * alpha + 1.0;
            sx *= s;
            if uniform {
                sy *= s;
            }
        }
    }
    let applied = Local {
        x: bone.applied.x,
        y: bone.applied.y,
        rotation: bone.applied.rotation + rotation_ik * alpha,
        scale_x: sx,
        scale_y: sy,
        shear_x: bone.applied.shear_x,
        shear_y: bone.applied.shear_y,
    };
    set_applied_and_world(bones, index, applied);
}

/// 对齐官方 `IkConstraint.Apply(parent, child, ...)`（两骨 IK）。
#[allow(clippy::too_many_arguments)]
fn ik_apply_two(
    bones: &mut [RuntimeBone],
    parent_idx: usize,
    child_idx: usize,
    target_x: f64,
    target_y: f64,
    bend_dir: i32,
    stretch: bool,
    softness: f64,
    alpha: f64,
) {
    if alpha == 0.0 {
        let applied = bones[child_idx].applied;
        set_applied_and_world(bones, child_idx, applied);
        return;
    }
    let pd = bones[parent_idx].applied;
    let cd = bones[child_idx].applied;
    let parent_world = bones[parent_idx].world;
    let px = pd.x;
    let py = pd.y;
    let mut psx = pd.scale_x;
    let mut psy = pd.scale_y;
    let mut sx = psx;
    let mut csx = cd.scale_x;
    let os1;
    let mut s2;
    let os2;
    if psx < 0.0 {
        psx = -psx;
        os1 = 180.0;
        s2 = -1;
    } else {
        os1 = 0.0;
        s2 = 1;
    }
    if psy < 0.0 {
        psy = -psy;
        s2 = -s2;
    }
    if csx < 0.0 {
        csx = -csx;
        os2 = 180.0;
    } else {
        os2 = 0.0;
    }
    let cx = cd.x;
    let u = (psx - psy).abs() <= 0.0001;
    let (cy, cwx, cwy) = if !u {
        (0.0, parent_world.a * cx + parent_world.x, parent_world.c * cx + parent_world.y)
    } else {
        (cd.y, parent_world.a * cx + parent_world.b * cd.y + parent_world.x, parent_world.c * cx + parent_world.d * cd.y + parent_world.y)
    };
    let pp = bones[parent_idx].parent.map(|i| bones[i].world).unwrap_or_else(SpineWorld::identity);
    let pp_det = pp.a * pp.d - pp.b * pp.c;
    let id = if pp_det.abs() < 1e-12 { 1.0 } else { 1.0 / pp_det };
    let x0 = cwx - pp.x;
    let y0 = cwy - pp.y;
    let dx = (x0 * pp.d - y0 * pp.b) * id - px;
    let dy = (y0 * pp.a - x0 * pp.c) * id - py;
    let l1 = (dx * dx + dy * dy).sqrt();
    let mut l2 = bones[child_idx].length * csx;
    let a1;
    let a2;
    if l1 < 0.0001 {
        ik_apply_one(bones, parent_idx, target_x, target_y, false, stretch, false, alpha);
        let ca = bones[child_idx].applied;
        let applied = Local { x: cx, y: cy, rotation: 0.0, scale_x: ca.scale_x, scale_y: ca.scale_y, shear_x: ca.shear_x, shear_y: ca.shear_y };
        set_applied_and_world(bones, child_idx, applied);
        return;
    }
    let xt = target_x - pp.x;
    let yt = target_y - pp.y;
    let mut tx = (xt * pp.d - yt * pp.b) * id - px;
    let mut ty = (yt * pp.a - xt * pp.c) * id - py;
    let mut dd = tx * tx + ty * ty;
    let mut softness = softness;
    if softness != 0.0 {
        softness *= psx * (csx + 1.0) / 2.0;
        let td = dd.sqrt();
        let sd = td - l1 - l2 * psx + softness;
        if sd > 0.0 {
            let mut p = (sd / (softness * 2.0)).min(1.0) - 1.0;
            p = (sd - softness * (1.0 - p * p)) / td;
            tx -= p * tx;
            ty -= p * ty;
            dd = tx * tx + ty * ty;
        }
    }
    if u {
        l2 *= psx;
        let mut cos = (dd - l1 * l1 - l2 * l2) / (2.0 * l1 * l2);
        if cos < -1.0 {
            cos = -1.0;
        } else if cos > 1.0 {
            cos = 1.0;
            if stretch {
                sx *= (dd.sqrt() / (l1 + l2) - 1.0) * alpha + 1.0;
            }
        }
        a2 = cos.acos() * f64::from(bend_dir);
        let a = l1 + l2 * cos;
        let b = l2 * a2.sin();
        a1 = (ty * a - tx * b).atan2(tx * a + ty * b);
    } else {
        let a = psx * l2;
        let b = psy * l2;
        let aa = a * a;
        let bb = b * b;
        let ta = ty.atan2(tx);
        let c = bb * l1 * l1 + aa * dd - aa * bb;
        let c1 = -2.0 * bb * l1;
        let c2 = bb - aa;
        let disc = c1 * c1 - 4.0 * c2 * c;
        let mut solved: Option<(f64, f64)> = None;
        if disc >= 0.0 {
            let mut q = disc.sqrt();
            if c1 < 0.0 {
                q = -q;
            }
            q = -(c1 + q) / 2.0;
            let r0 = q / c2;
            let r1 = c / q;
            let r = if r0.abs() < r1.abs() { r0 } else { r1 };
            if r * r <= dd {
                let y = (dd - r * r).sqrt() * f64::from(bend_dir);
                solved = Some((ta - y.atan2(r), (y / psy).atan2((r - l1) / psx)));
            }
        }
        if let Some((first, second)) = solved {
            a1 = first;
            a2 = second;
        } else {
            let mut min_angle = std::f64::consts::PI;
            let mut min_x = l1 - a;
            let mut min_dist = min_x * min_x;
            let mut min_y = 0.0;
            let mut max_angle = 0.0;
            let mut max_x = l1 + a;
            let mut max_dist = max_x * max_x;
            let mut max_y = 0.0;
            let c = -a * l1 / (aa - bb);
            if (-1.0..=1.0).contains(&c) {
                let ang = c.acos();
                let x = a * ang.cos() + l1;
                let y = b * ang.sin();
                let d2 = x * x + y * y;
                if d2 < min_dist {
                    min_angle = ang;
                    min_dist = d2;
                    min_x = x;
                    min_y = y;
                }
                if d2 > max_dist {
                    max_angle = ang;
                    max_dist = d2;
                    max_x = x;
                    max_y = y;
                }
            }
            if dd <= (min_dist + max_dist) / 2.0 {
                a1 = ta - (min_y * f64::from(bend_dir)).atan2(min_x);
                a2 = min_angle * f64::from(bend_dir);
            } else {
                a1 = ta - (max_y * f64::from(bend_dir)).atan2(max_x);
                a2 = max_angle * f64::from(bend_dir);
            }
        }
    }
    let os = cy.atan2(cx) * f64::from(s2);
    let rotation = pd.rotation;
    let mut a1 = (a1 - os) * RAD_TO_DEG + os1 - rotation;
    if a1 > 180.0 {
        a1 -= 360.0;
    } else if a1 < -180.0 {
        a1 += 360.0;
    }
    let parent_applied = Local {
        x: px,
        y: py,
        rotation: rotation + a1 * alpha,
        scale_x: sx,
        scale_y: pd.scale_y,
        shear_x: 0.0,
        shear_y: 0.0,
    };
    set_applied_and_world(bones, parent_idx, parent_applied);
    let rotation = cd.rotation;
    let mut a2 = ((a2 + os) * RAD_TO_DEG - cd.shear_x) * f64::from(s2) + os2 - rotation;
    if a2 > 180.0 {
        a2 -= 360.0;
    } else if a2 < -180.0 {
        a2 += 360.0;
    }
    let child_applied = Local {
        x: cx,
        y: cy,
        rotation: rotation + a2 * alpha,
        scale_x: cd.scale_x,
        scale_y: cd.scale_y,
        shear_x: cd.shear_x,
        shear_y: cd.shear_y,
    };
    set_applied_and_world(bones, child_idx, child_applied);
}

fn wrap_degrees(r: f64) -> f64 {
    let k = (16384.499_999_999_996 - r / 360.0) as i64;
    r - (16384 - k) as f64 * 360.0
}

fn transform_apply(bones: &mut [RuntimeBone], data: &TransformData, mixes: &Mixes) {
    if data.target >= bones.len() {
        return;
    }
    if data.local {
        if data.relative {
            transform_relative_local(bones, data, mixes);
        } else {
            transform_absolute_local(bones, data, mixes);
        }
    } else if data.relative {
        transform_relative_world(bones, data, mixes);
    } else {
        transform_absolute_world(bones, data, mixes);
    }
}

fn transform_absolute_world(bones: &mut [RuntimeBone], data: &TransformData, m: &Mixes) {
    let target = bones[data.target].world;
    let deg_rad_reflect = if target.a * target.d - target.b * target.c > 0.0 { DEG_TO_RAD } else { -DEG_TO_RAD };
    let offset_rotation = data.offset_rotation * deg_rad_reflect;
    let offset_shear_y = data.offset_shear_y * deg_rad_reflect;
    let temp_x = target.a * data.offset_x + target.b * data.offset_y + target.x;
    let temp_y = target.c * data.offset_x + target.d * data.offset_y + target.y;
    for &idx in &data.bones {
        if idx >= bones.len() {
            continue;
        }
        let mut w = bones[idx].world;
        let mut modified = false;
        if m.rotate != 0.0 {
            let mut r = target.c.atan2(target.a) - w.c.atan2(w.a) + offset_rotation;
            if r > std::f64::consts::PI {
                r -= std::f64::consts::TAU;
            } else if r < -std::f64::consts::PI {
                r += std::f64::consts::TAU;
            }
            r *= m.rotate;
            let (sin, cos) = r.sin_cos();
            let (a, b, c, d) = (w.a, w.b, w.c, w.d);
            w.a = cos * a - sin * c;
            w.b = cos * b - sin * d;
            w.c = sin * a + cos * c;
            w.d = sin * b + cos * d;
            modified = true;
        }
        if m.x != 0.0 || m.y != 0.0 {
            w.x += (temp_x - w.x) * m.x;
            w.y += (temp_y - w.y) * m.y;
            modified = true;
        }
        if m.scale_x != 0.0 {
            let s = (w.a * w.a + w.c * w.c).sqrt();
            if s != 0.0 {
                let factor = (s + ((target.a * target.a + target.c * target.c).sqrt() - s + data.offset_scale_x) * m.scale_x) / s;
                w.a *= factor;
                w.c *= factor;
            }
            modified = true;
        }
        if m.scale_y != 0.0 {
            let s = (w.b * w.b + w.d * w.d).sqrt();
            if s != 0.0 {
                let factor = (s + ((target.b * target.b + target.d * target.d).sqrt() - s + data.offset_scale_y) * m.scale_y) / s;
                w.b *= factor;
                w.d *= factor;
            }
            modified = true;
        }
        if m.shear_y > 0.0 {
            let (b, d) = (w.b, w.d);
            let by = d.atan2(b);
            let mut r = target.d.atan2(target.b) - target.c.atan2(target.a) - (by - w.c.atan2(w.a));
            if r > std::f64::consts::PI {
                r -= std::f64::consts::TAU;
            } else if r < -std::f64::consts::PI {
                r += std::f64::consts::TAU;
            }
            r = by + (r + offset_shear_y) * m.shear_y;
            let s = (b * b + d * d).sqrt();
            w.b = r.cos() * s;
            w.d = r.sin() * s;
            modified = true;
        }
        if modified {
            bones[idx].world = w;
            update_applied_transform(bones, idx);
        }
    }
}

fn transform_relative_world(bones: &mut [RuntimeBone], data: &TransformData, m: &Mixes) {
    let target = bones[data.target].world;
    let deg_rad_reflect = if target.a * target.d - target.b * target.c > 0.0 { DEG_TO_RAD } else { -DEG_TO_RAD };
    let offset_rotation = data.offset_rotation * deg_rad_reflect;
    let offset_shear_y = data.offset_shear_y * deg_rad_reflect;
    let temp_x = target.a * data.offset_x + target.b * data.offset_y + target.x;
    let temp_y = target.c * data.offset_x + target.d * data.offset_y + target.y;
    for &idx in &data.bones {
        if idx >= bones.len() {
            continue;
        }
        let mut w = bones[idx].world;
        let mut modified = false;
        if m.rotate != 0.0 {
            let mut r = target.c.atan2(target.a) + offset_rotation;
            if r > std::f64::consts::PI {
                r -= std::f64::consts::TAU;
            } else if r < -std::f64::consts::PI {
                r += std::f64::consts::TAU;
            }
            r *= m.rotate;
            let (sin, cos) = r.sin_cos();
            let (a, b, c, d) = (w.a, w.b, w.c, w.d);
            w.a = cos * a - sin * c;
            w.b = cos * b - sin * d;
            w.c = sin * a + cos * c;
            w.d = sin * b + cos * d;
            modified = true;
        }
        if m.x != 0.0 || m.y != 0.0 {
            w.x += temp_x * m.x;
            w.y += temp_y * m.y;
            modified = true;
        }
        if m.scale_x != 0.0 {
            let factor = ((target.a * target.a + target.c * target.c).sqrt() - 1.0 + data.offset_scale_x) * m.scale_x + 1.0;
            w.a *= factor;
            w.c *= factor;
            modified = true;
        }
        if m.scale_y != 0.0 {
            let factor = ((target.b * target.b + target.d * target.d).sqrt() - 1.0 + data.offset_scale_y) * m.scale_y + 1.0;
            w.b *= factor;
            w.d *= factor;
            modified = true;
        }
        if m.shear_y > 0.0 {
            let mut r = target.d.atan2(target.b) - target.c.atan2(target.a);
            if r > std::f64::consts::PI {
                r -= std::f64::consts::TAU;
            } else if r < -std::f64::consts::PI {
                r += std::f64::consts::TAU;
            }
            let (b, d) = (w.b, w.d);
            r = d.atan2(b) + (r - std::f64::consts::FRAC_PI_2 + offset_shear_y) * m.shear_y;
            let s = (b * b + d * d).sqrt();
            w.b = r.cos() * s;
            w.d = r.sin() * s;
            modified = true;
        }
        if modified {
            bones[idx].world = w;
            update_applied_transform(bones, idx);
        }
    }
}

fn transform_absolute_local(bones: &mut [RuntimeBone], data: &TransformData, m: &Mixes) {
    let target = bones[data.target].applied;
    for &idx in &data.bones {
        if idx >= bones.len() {
            continue;
        }
        let a = bones[idx].applied;
        let mut rotation = a.rotation;
        if m.rotate != 0.0 {
            let r = wrap_degrees(target.rotation - rotation + data.offset_rotation);
            rotation += r * m.rotate;
        }
        let mut x = a.x;
        let mut y = a.y;
        x += (target.x - x + data.offset_x) * m.x;
        y += (target.y - y + data.offset_y) * m.y;
        let mut scale_x = a.scale_x;
        let mut scale_y = a.scale_y;
        if m.scale_x != 0.0 && scale_x != 0.0 {
            scale_x = (scale_x + (target.scale_x - scale_x + data.offset_scale_x) * m.scale_x) / scale_x;
        }
        if m.scale_y != 0.0 && scale_y != 0.0 {
            scale_y = (scale_y + (target.scale_y - scale_y + data.offset_scale_y) * m.scale_y) / scale_y;
        }
        let mut shear_y = a.shear_y;
        if m.shear_y != 0.0 {
            let r = wrap_degrees(target.shear_y - shear_y + data.offset_shear_y);
            shear_y += r * m.shear_y;
        }
        let applied = Local { x, y, rotation, scale_x, scale_y, shear_x: a.shear_x, shear_y };
        set_applied_and_world(bones, idx, applied);
    }
}

fn transform_relative_local(bones: &mut [RuntimeBone], data: &TransformData, m: &Mixes) {
    let target = bones[data.target].applied;
    for &idx in &data.bones {
        if idx >= bones.len() {
            continue;
        }
        let a = bones[idx].applied;
        let rotation = a.rotation + (target.rotation + data.offset_rotation) * m.rotate;
        let x = a.x + (target.x + data.offset_x) * m.x;
        let y = a.y + (target.y + data.offset_y) * m.y;
        let scale_x = a.scale_x * (((target.scale_x - 1.0 + data.offset_scale_x) * m.scale_x) + 1.0);
        let scale_y = a.scale_y * (((target.scale_y - 1.0 + data.offset_scale_y) * m.scale_y) + 1.0);
        let shear_y = a.shear_y + (target.shear_y + data.offset_shear_y) * m.shear_y;
        let applied = Local { x, y, rotation, scale_x, scale_y, shear_x: a.shear_x, shear_y };
        set_applied_and_world(bones, idx, applied);
    }
}

/// 把 Spine 世界矩阵转换到 Open2D 坐标系（y 轴翻转 + 原点平移）：
/// `(a, b, c, d, tx, ty) = (a_s, -c_s, -b_s, d_s, x_s + origin_x, -y_s + origin_y)`。
pub(crate) fn world_to_open(world: &SpineWorld, origin: [f64; 2]) -> Affine2 {
    Affine2 {
        a: world.a as f32,
        b: (-world.c) as f32,
        c: (-world.b) as f32,
        d: world.d as f32,
        tx: (world.x + origin[0]) as f32,
        ty: (-world.y + origin[1]) as f32,
    }
}

/// 一帧烘焙后的骨架姿态：全部骨骼的近似 `Transform`，以及对近似不足的骨骼写入的精确局部仿射。
#[derive(Debug, Clone, Default)]
pub(crate) struct BakedPose {
    pub locals: BTreeMap<String, Transform>,
    pub local_affines: BTreeMap<String, [f32; 6]>,
}

fn affine_to_matrix(affine: &Affine2) -> [f32; 6] {
    [affine.a, affine.b, affine.c, affine.d, affine.tx, affine.ty]
}

/// 从精确局部仿射取近似 `Transform`（旋转取 X 轴方向，缩放取 X 轴长度，负缩放保留符号见反射分支）。
fn approximate_transform(affine: &Affine2) -> Transform {
    let sx = (affine.a * affine.a + affine.b * affine.b).sqrt();
    let det = affine.a * affine.d - affine.b * affine.c;
    let rotation = if sx > 1e-6 { affine.b.atan2(affine.a).to_degrees() } else { 0.0 };
    let scale = if sx > 1e-4 { if det < 0.0 { -sx } else { sx } } else { 1.0 };
    Transform { x: affine.tx, y: affine.ty, rotation, scale: if scale.is_finite() { scale } else { 1.0 } }
}

fn affine_matches_transform(affine: &Affine2, transform: &Transform) -> bool {
    let approx = transform.to_affine();
    let components = [
        (affine.a, approx.a),
        (affine.b, approx.b),
        (affine.c, approx.c),
        (affine.d, approx.d),
        (affine.tx, approx.tx),
        (affine.ty, approx.ty),
    ];
    components.iter().all(|(lhs, rhs)| {
        let tolerance = 1e-5 * (1.0 + lhs.abs().max(rhs.abs()));
        (lhs - rhs).abs() <= tolerance
    })
}

/// 由一帧世界矩阵生成 `BakedPose`：`local = parent_world⁻¹ ∘ world`（在 Open2D 坐标系）。
/// `applied` 为各骨当帧 applied 局部值，仅在父级世界矩阵奇异（零缩放父骨）时作为回退。
fn bake_pose(
    worlds: &[SpineWorld],
    parents: &[Option<usize>],
    applied: &[Local],
    bone_ids: &[String],
    origin: [f64; 2],
) -> BakedPose {
    let mut pose = BakedPose::default();
    let open_worlds: Vec<Affine2> = worlds.iter().map(|world| world_to_open(world, origin)).collect();
    for index in 0..worlds.len() {
        let world = open_worlds[index];
        let parent = parents.get(index).copied().flatten().filter(|p| *p < worlds.len() && *p != index);
        let local = match parent {
            None => Some(world),
            Some(pidx) => match open_worlds[pidx].inverse() {
                Some(inverse) => Some(inverse.then(&world)),
                None => applied.get(index).map(|l| local_to_open(*l)),
            },
        };
        let Some(local) = local else { continue };
        let approx = approximate_transform(&local);
        pose.locals.insert(bone_ids[index].clone(), approx);
        let determinant = local.a * local.d - local.b * local.c;
        let valid = [local.a, local.b, local.c, local.d, local.tx, local.ty].iter().all(|v| v.is_finite())
            && determinant.abs() >= 1e-12;
        if valid && !affine_matches_transform(&local, &approx) {
            pose.local_affines.insert(bone_ids[index].clone(), affine_to_matrix(&local));
        }
    }
    pose
}

/// 把 Spine 局部变换（不含原点平移）转为 Open2D 局部仿射。
fn local_to_open(local: Local) -> Affine2 {
    let (sin_x, cos_x) = (local.rotation + local.shear_x).to_radians().sin_cos();
    let (sin_y, cos_y) = (local.rotation + 90.0 + local.shear_y).to_radians().sin_cos();
    let a_s = cos_x * local.scale_x;
    let b_s = cos_y * local.scale_y;
    let c_s = sin_x * local.scale_x;
    let d_s = sin_y * local.scale_y;
    Affine2 { a: a_s as f32, b: (-c_s) as f32, c: (-b_s) as f32, d: d_s as f32, tx: local.x as f32, ty: (-local.y) as f32 }
}

/// 采样一个 slot 在 `time`（秒）的绝对 alpha（setup slot color alpha + rgba/alpha 时间线）。
pub(crate) fn slot_alpha_at(skel: &SpineSkeleton, anim: Option<&SpineAnimation>, slot_index: usize, time: f32) -> f32 {
    let setup = skel.slots.get(slot_index).map(|slot| slot.color[3]).unwrap_or(1.0);
    let Some(anim) = anim else { return setup.clamp(0.0, 1.0) };
    let mut alpha = setup;
    for timeline in &anim.slot_timelines {
        if timeline.slot_index != slot_index || timeline.frames.is_empty() {
            continue;
        }
        if (f64::from(time) + TIME_EPS) < f64::from(timeline.frames[0].time) {
            continue;
        }
        match timeline.kind.as_str() {
            "rgba" => {
                let values = sample_curve_frames(&timeline.frames, time, 4);
                if let Some(value) = values.get(3) {
                    alpha = *value;
                }
            }
            "rgba2" => {
                let values = sample_curve_frames(&timeline.frames, time, 7);
                if let Some(value) = values.get(3) {
                    alpha = *value;
                }
            }
            "alpha" => {
                let values = sample_curve_frames(&timeline.frames, time, 1);
                if let Some(value) = values.first() {
                    alpha = *value;
                }
            }
            _ => {}
        }
    }
    alpha.clamp(0.0, 1.0)
}

/// 采样一个 slot 在 `time`（秒）的 RGB 乘色（setup slot color RGB + rgba/rgb/rgba2/rgb2 时间线的 light 部分）。
///
/// `rgba2` / `rgb2` 的双色 tint 同时带 dark 端点，由 [`slot_dark_at`] 单独采样并由渲染层按
/// `tex * light + (1 - tex) * dark` 组合。
pub(crate) fn slot_tint_at(skel: &SpineSkeleton, anim: Option<&SpineAnimation>, slot_index: usize, time: f32) -> [f32; 3] {
    let setup_slot = skel.slots.get(slot_index);
    let setup = setup_slot
        .map(|slot| [slot.color[0], slot.color[1], slot.color[2]])
        .unwrap_or([1.0, 1.0, 1.0]);
    let Some(anim) = anim else {
        return [setup[0].clamp(0.0, 1.0), setup[1].clamp(0.0, 1.0), setup[2].clamp(0.0, 1.0)];
    };
    let mut tint = setup;
    for timeline in &anim.slot_timelines {
        if timeline.slot_index != slot_index || timeline.frames.is_empty() {
            continue;
        }
        if (f64::from(time) + TIME_EPS) < f64::from(timeline.frames[0].time) {
            continue;
        }
        let components = match timeline.kind.as_str() {
            "rgba" => 4,
            "rgb" => 3,
            "rgba2" => 7,
            "rgb2" => 6,
            _ => continue,
        };
        let values = sample_curve_frames(&timeline.frames, time, components);
        if values.len() >= 3 {
            tint = [values[0], values[1], values[2]];
        }
    }
    [tint[0].clamp(0.0, 1.0), tint[1].clamp(0.0, 1.0), tint[2].clamp(0.0, 1.0)]
}

/// 采样一个 slot 在 `time`（秒）的双色 dark 端点（setup `dark` + rgba2/rgb2 时间线）。
pub(crate) fn slot_dark_at(skel: &SpineSkeleton, anim: Option<&SpineAnimation>, slot_index: usize, time: f32) -> [f32; 3] {
    let setup = skel
        .slots
        .get(slot_index)
        .and_then(|slot| slot.dark_color)
        .unwrap_or([0.0, 0.0, 0.0]);
    let Some(anim) = anim else {
        return [setup[0].clamp(0.0, 1.0), setup[1].clamp(0.0, 1.0), setup[2].clamp(0.0, 1.0)];
    };
    let mut dark = setup;
    for timeline in &anim.slot_timelines {
        if timeline.slot_index != slot_index || timeline.frames.is_empty() {
            continue;
        }
        if (f64::from(time) + TIME_EPS) < f64::from(timeline.frames[0].time) {
            continue;
        }
        let (components, dark_offset) = match timeline.kind.as_str() {
            "rgba2" => (7, 4),
            "rgb2" => (6, 3),
            _ => continue,
        };
        let values = sample_curve_frames(&timeline.frames, time, components);
        if values.len() >= dark_offset + 3 {
            dark = [values[dark_offset], values[dark_offset + 1], values[dark_offset + 2]];
        }
    }
    [dark[0].clamp(0.0, 1.0), dark[1].clamp(0.0, 1.0), dark[2].clamp(0.0, 1.0)]
}

/// 该动画含双色（light + dark）tint 时间线的数量。
pub(crate) fn count_two_color_timelines(anim: &SpineAnimation) -> usize {
    anim.slot_timelines.iter().filter(|t| matches!(t.kind.as_str(), "rgba2" | "rgb2")).count()
}

/// 采样 `time`（秒）时每个 slot 的画序名次：`rank[slot]`，0 为最底、`slot_count - 1` 为最顶。
pub(crate) fn slot_ranks_at(skel: &SpineSkeleton, anim: Option<&SpineAnimation>, time: f32) -> Vec<usize> {
    let count = skel.slots.len();
    let setup: Vec<usize> = (0..count).collect();
    let Some(anim) = anim else { return setup };
    let mut chosen: Option<&Vec<usize>> = None;
    let t = f64::from(time) + TIME_EPS;
    for frame in &anim.draw_order {
        if f64::from(frame.time) <= t {
            chosen = Some(&frame.draw_order);
        } else {
            break;
        }
    }
    let Some(order) = chosen else { return setup };
    if order.len() != count {
        return setup;
    }
    let mut rank = vec![0usize; count];
    let mut seen = vec![false; count];
    let mut next = 0usize;
    for &slot in order {
        if slot < count && !seen[slot] {
            rank[slot] = next;
            seen[slot] = true;
            next += 1;
        }
    }
    for (slot, used) in seen.iter().enumerate() {
        if !used {
            rank[slot] = next;
            next += 1;
        }
    }
    rank
}

/// 一条 mesh 顶点形变轨道（已换算到 Open2D rest 组件空间）。
#[derive(Debug, Clone)]
pub(crate) struct BakedDeformTrack {
    pub slot_index: usize,
    pub attachment_name: String,
    pub keys: Vec<MeshDeformKey>,
}

/// 一次 deform 时间线烘焙的完整结果，用于如实报告未能解析或逐帧无位移的轨道。
#[derive(Debug, Clone, Default)]
pub(crate) struct DeformBakeOutcome {
    pub tracks: Vec<BakedDeformTrack>,
    /// 时间线指向的 mesh 附件无法在骨架/skin 中解析的条数。
    pub unresolved: usize,
    /// mesh 已解析，但在采样帧网格上没有任何顶点位移（例如 1 帧内的闪烁落在帧间）的条数。
    pub static_tracks: usize,
}

fn mesh_vertex_weights(mesh: &SpineMesh, slot_bone: usize) -> Vec<Vec<(usize, f32)>> {
    let v_count = mesh.vertices.vertex_count.max(mesh.vertex_count);
    if !mesh.vertices.weighted {
        return vec![vec![(slot_bone, 1.0)]; v_count];
    }
    let mut out = Vec::with_capacity(v_count);
    let mut b_cursor = 0usize;
    let mut f_cursor = 0usize;
    for _ in 0..v_count {
        let Some(&count) = mesh.vertices.bones.get(b_cursor) else {
            out.push(Vec::new());
            continue;
        };
        b_cursor += 1;
        let mut acc: Vec<(usize, f32)> = Vec::new();
        let mut total = 0.0f32;
        for _ in 0..count {
            let bi = mesh.vertices.bones.get(b_cursor).copied();
            b_cursor += 1;
            let w = mesh.vertices.vertices.get(f_cursor + 2).copied().unwrap_or(0.0);
            f_cursor += 3;
            if let Some(bi) = bi
                && w.is_finite()
                && w > 0.0
            {
                acc.push((bi, w));
                total += w;
            }
        }
        if total > 1e-8 {
            for item in &mut acc {
                item.1 /= total;
            }
            out.push(acc);
        } else {
            out.push(vec![(slot_bone, 1.0)]);
        }
    }
    out
}

/// 把一条 deform 时间线烘焙成 Open2D rest 组件空间的逐帧顶点偏移。
/// Samples a clipping attachment deform timeline as per-influence local `(dx, dy)` offsets.
/// The returned vector follows `SpineVertices::pair_to_vertex_and_bone()` order; empty or
/// missing timelines yield zeros so the static clipping polygon is unchanged.
pub(crate) fn clipping_deform_offsets(
    skel: &SpineSkeleton,
    anim: &SpineAnimation,
    slot_index: usize,
    attachment_name: &str,
    active_skin: Option<&str>,
    vertices: &data_text_spine::model::SpineVertices,
    time: f32,
) -> Vec<(f32, f32)> {
    let pair_count = vertices.pair_to_vertex_and_bone().len();
    let mut offsets = vec![(0.0f32, 0.0f32); pair_count];
    let mut chosen: Option<&data_text_spine::model::SpineDeformTimeline> = None;
    let active_skin = active_skin.filter(|name| !name.is_empty());
    let rank = |name: &str| -> u8 {
        if active_skin == Some(name) {
            0
        }
        else if name.is_empty() || name == "default" {
            1
        }
        else {
            2
        }
    };
    for tl in &anim.deform_timelines {
        if tl.slot_index != slot_index || tl.attachment_name != attachment_name || tl.frames.is_empty() {
            continue;
        }
        if let Some(active) = active_skin {
            if !tl.skin_name.is_empty() && tl.skin_name != "default" && tl.skin_name != active {
                continue;
            }
        }
        let Some(SpineAttachment::Clipping { .. }) = skel.find_attachment(
            (!tl.skin_name.is_empty()).then_some(tl.skin_name.as_str()),
            slot_index,
            attachment_name,
        ) else {
            continue;
        };
        let prefer = chosen.as_ref().is_none_or(|cur| rank(&tl.skin_name) < rank(&cur.skin_name));
        if prefer {
            chosen = Some(tl);
        }
    }
    let Some(timeline) = chosen else { return offsets };
    if (f64::from(time) + TIME_EPS) < f64::from(timeline.frames[0].time) {
        return offsets;
    }
    let positions = sample_deform_positions(&timeline.frames, time);
    let base = vertices.base_deform_xy();
    for (pair_index, offset) in offsets.iter_mut().enumerate() {
        let ddx = positions.get(pair_index * 2).copied().unwrap_or(0.0) - base.get(pair_index * 2).copied().unwrap_or(0.0);
        let ddy = positions.get(pair_index * 2 + 1).copied().unwrap_or(0.0) - base.get(pair_index * 2 + 1).copied().unwrap_or(0.0);
        if ddx.is_finite() && ddy.is_finite() {
            *offset = (ddx, ddy);
        }
    }
    offsets
}

///
/// `positions` 是绝对局部坐标（base + 偏移）；偏移按每条影响所绑骨骼的 rest 世界线性部分
/// 旋转/缩放到组件 rest 空间并按权重求和，随后由 `Skin` 变形步骤做 LBS。
pub(crate) fn bake_deform_tracks(
    skel: &SpineSkeleton,
    anim: &SpineAnimation,
    rest_world_open: &[Affine2],
    fps: f32,
    duration_frames: u32,
    active_skin: Option<&str>,
) -> DeformBakeOutcome {
    let mut tracks: Vec<BakedDeformTrack> = Vec::new();
    let mut unresolved = 0usize;
    let mut static_tracks = 0usize;
    let mut seen: BTreeMap<(usize, String), usize> = BTreeMap::new();
    // 同名 (slot, attachment) 只保留一条：当前皮肤优先，其次 default，忽略其他皮肤的 FFD。
    let active_skin = active_skin.filter(|name| !name.is_empty());
    let rank = |name: &str| -> u8 {
        if active_skin == Some(name) {
            0
        }
        else if name.is_empty() || name == "default" {
            1
        }
        else {
            2
        }
    };
    let mut ordered: Vec<&data_text_spine::model::SpineDeformTimeline> = anim
        .deform_timelines
        .iter()
        .filter(|tl| {
            active_skin.is_none_or(|active| {
                tl.skin_name.is_empty() || tl.skin_name == "default" || tl.skin_name == active
            })
        })
        .collect();
    ordered.sort_by_key(|tl| rank(&tl.skin_name));
    for timeline in ordered {
        if timeline.frames.is_empty() || timeline.slot_index >= skel.slots.len() {
            unresolved += 1;
            continue;
        }
        let key = (timeline.slot_index, timeline.attachment_name.clone());
        if seen.contains_key(&key) {
            continue;
        }
        let slot_bone = skel.slots[timeline.slot_index].bone;
        let skin_name = if timeline.skin_name.is_empty() { None } else { Some(timeline.skin_name.as_str()) };
        let Some(attachment) =
            skel.find_attachment(skin_name, timeline.slot_index, &timeline.attachment_name)
        else {
            unresolved += 1;
            continue;
        };
        let SpineAttachment::Mesh(mesh) = attachment else {
            // Clipping deform timelines are consumed by clipping polygon baking in import.rs.
            if matches!(attachment, SpineAttachment::Clipping { .. }) {
                continue;
            }
            unresolved += 1;
            continue;
        };
        let vertex_count = mesh.vertices.vertex_count.max(mesh.vertex_count);
        let pairs = mesh.vertices.pair_to_vertex_and_bone();
        let base = mesh.vertices.base_deform_xy();
        let weights = mesh_vertex_weights(mesh, slot_bone);
        let mut keys: Vec<MeshDeformKey> = Vec::new();
        let mut last: Vec<[f32; 2]> = vec![[0.0, 0.0]; vertex_count];
        for frame in 0..duration_frames {
            let time = frame as f32 / fps as f32;
            if (f64::from(time) + TIME_EPS) < f64::from(timeline.frames[0].time) {
                continue;
            }
            let positions = sample_deform_positions(&timeline.frames, time);
            if positions.len() < base.len() {
                continue;
            }
            let mut offsets = vec![[0.0f32; 2]; vertex_count];
            for (pair_index, &(vertex, bone_opt)) in pairs.iter().enumerate() {
                let Some(dx) = positions.get(pair_index * 2).copied() else { break };
                let dy = positions.get(pair_index * 2 + 1).copied().unwrap_or(0.0);
                let bx = base.get(pair_index * 2).copied().unwrap_or(0.0);
                let by = base.get(pair_index * 2 + 1).copied().unwrap_or(0.0);
                let ddx = dx - bx;
                let ddy = dy - by;
                if ddx.abs() < 1e-7 && ddy.abs() < 1e-7 {
                    continue;
                }
                if vertex >= vertex_count {
                    continue;
                }
                let bone = bone_opt.unwrap_or(slot_bone);
                let Some(world) = rest_world_open.get(bone) else { continue };
                // Spine 局部向量 (dx, dy) -> Open2D 向量 (dx, -dy) 后只经线性部分。
                let ox = world.a * ddx + world.c * (-ddy);
                let oy = world.b * ddx + world.d * (-ddy);
                let weight = if mesh.vertices.weighted {
                    weights
                        .get(vertex)
                        .and_then(|list| list.iter().find(|(b, _)| *b == bone).map(|(_, w)| *w))
                        .unwrap_or(0.0)
                } else {
                    1.0
                };
                offsets[vertex][0] += ox * weight;
                offsets[vertex][1] += oy * weight;
            }
            let changed = offsets
                .iter()
                .zip(last.iter())
                .any(|(now, prev)| (now[0] - prev[0]).abs() > 1e-4 || (now[1] - prev[1]).abs() > 1e-4);
            if changed {
                keys.push(MeshDeformKey { frame, offsets: offsets.clone() });
                last = offsets;
            }
        }
        if keys.is_empty() {
            static_tracks += 1;
            continue;
        }
        let slot_index = timeline.slot_index;
        let attachment_name = timeline.attachment_name.clone();
        seen.insert(key, tracks.len());
        tracks.push(BakedDeformTrack { slot_index, attachment_name, keys });
    }
    DeformBakeOutcome { tracks, unresolved, static_tracks }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Transform;

    fn base_local(rotation: f64) -> Local {
        Local { x: 0.0, y: 0.0, rotation, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 }
    }

    #[test]
    fn rotation_follows_normal_inheritance() {
        let parent = SpineWorld { a: 1.0, b: 0.0, c: 0.0, d: 1.0, x: 10.0, y: 20.0 };
        let world = update_world_with(BoneTransformMode::Normal, Some(&parent), &base_local(90.0));
        // rotation 90deg: local X axis -> world +Y (a=0, c=1), local Y axis -> world -X (b=-1, d=0).
        assert!((world.a).abs() < 1e-6);
        assert!((world.b + 1.0).abs() < 1e-6);
        assert!((world.c - 1.0).abs() < 1e-6);
        assert!((world.x - 10.0).abs() < 1e-9 && (world.y - 20.0).abs() < 1e-9);
    }

    #[test]
    fn only_translation_drops_parent_rotation() {
        let parent = SpineWorld { a: 0.0, b: 1.0, c: -1.0, d: 0.0, x: 5.0, y: 7.0 };
        let world = update_world_with(BoneTransformMode::OnlyTranslation, Some(&parent), &base_local(30.0));
        // rotation stays local 30 degrees, position inherits parent transform
        assert!((world.a - 30f64.to_radians().cos()).abs() < 1e-9);
        assert!((world.c - 30f64.to_radians().sin()).abs() < 1e-9);
        assert!((world.x - 5.0).abs() < 1e-9 && (world.y - 7.0).abs() < 1e-9);
    }

    #[test]
    fn shear_skews_axes() {
        let local = Local { x: 0.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 30.0, shear_y: 0.0 };
        let world = update_world_with(BoneTransformMode::Normal, None, &local);
        assert!((world.a - 30f64.to_radians().cos()).abs() < 1e-9);
        assert!((world.c - 30f64.to_radians().sin()).abs() < 1e-9);
        assert!(world.b.abs() < 1e-9 && (world.d - 1.0).abs() < 1e-9);
    }

    #[test]
    fn two_bone_ik_reaches_target() {
        // root -> upper(10,0) -> lower(10,0), target at (10, 10) should reach exactly.
        let mut bones = vec![
            RuntimeBone {
                parent: None,
                mode: BoneTransformMode::Normal,
                setup_mode: BoneTransformMode::Normal,
                length: 0.0,
                setup: Local { x: 0.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
                local: Local { x: 0.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
                applied: Local { x: 0.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
                world: SpineWorld::default(),
                children: vec![1],
            },
            RuntimeBone {
                parent: Some(0),
                mode: BoneTransformMode::Normal,
                setup_mode: BoneTransformMode::Normal,
                length: 10.0,
                setup: Local { x: 0.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
                local: Local { x: 0.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
                applied: Local { x: 0.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
                world: SpineWorld::default(),
                children: vec![2],
            },
            RuntimeBone {
                parent: Some(1),
                mode: BoneTransformMode::Normal,
                setup_mode: BoneTransformMode::Normal,
                length: 10.0,
                setup: Local { x: 10.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
                local: Local { x: 10.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
                applied: Local { x: 10.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
                world: SpineWorld::default(),
                children: vec![],
            },
        ];
        for index in 0..3 {
            update_bone_world(&mut bones, index);
        }
        ik_apply_two(&mut bones, 1, 2, 10.0, 10.0, 1, false, 0.0, 1.0);
        let tip = bones[2].world;
        let tip_x = tip.a * 10.0 + tip.x;
        let tip_y = tip.c * 10.0 + tip.y;
        assert!((tip_x - 10.0).abs() < 1e-4, "tip_x={tip_x}");
        assert!((tip_y - 10.0).abs() < 1e-4, "tip_y={tip_y}");
    }

    #[test]
    fn path_constraint_follows_constant_speed_geometry() {
        let make_bone = |parent, length, x| RuntimeBone {
            parent,
            mode: BoneTransformMode::Normal,
            setup_mode: BoneTransformMode::Normal,
            length,
            setup: Local { x, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
            local: Local { x, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
            applied: Local { x, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, shear_x: 0.0, shear_y: 0.0 },
            world: SpineWorld::default(),
            children: vec![],
        };
        let mut bones = vec![make_bone(None, 0.0, 0.0), make_bone(Some(0), 10.0, 0.0)];
        bones[0].world = SpineWorld { a: 1.0, b: 0.0, c: 0.0, d: 1.0, x: 0.0, y: 0.0 };
        bones[1].world = SpineWorld { a: 1.0, b: 0.0, c: 0.0, d: 1.0, x: 0.0, y: 0.0 };
        let geometry = PathGeometry {
            closed: false,
            constant_speed: true,
            vertices: data_text_spine::model::SpineVertices {
                vertex_count: 6,
                weighted: false,
                bones: vec![],
                vertices: vec![0.0, 0.0, 100.0, 0.0, 100.0, 0.0, 200.0, 0.0, 200.0, 0.0, 300.0, 0.0],
            },
            lengths: vec![],
        };
        let data = PathData {
            order: 0,
            bones: vec![1],
            target_bone: 0,
            vertex_bones: vec![0],
            position_mode: 0,
            spacing_mode: 1,
            rotate_mode: 1,
            offset_rotation: 0.0,
            setup_position: 0.0,
            setup_spacing: 0.0,
            setup_mix_rotate: 1.0,
            setup_mix_x: 1.0,
            setup_mix_y: 1.0,
            geometry: Some(geometry),
        };
        let state = PathState { position: 0.6, spacing: 25.0, mix_rotate: 0.0, mix_x: 1.0, mix_y: 1.0 };
        let worlds: Vec<SpineWorld> = bones.iter().map(|b| b.world).collect();
        let pos = path_compute_world_positions(&data, data.geometry.as_ref().unwrap(), &state, &[0.0, 25.0], 2, false, &worlds);
        // Values match official Spine 4.2 PathConstraint.computeWorldPositions on the same synthetic path.
        assert!((pos[0] - 100.13578717296299).abs() < 1e-6, "pos0={}", pos[0]);
        assert!((pos[3] - 125.40460010594174).abs() < 1e-6, "pos3={}", pos[3]);
        path_apply(&mut bones, &data, &state);
        assert!((bones[1].world.x - pos[0]).abs() < 1e-9, "x={}", bones[1].world.x);
    }

    #[test]
    fn bake_pose_marks_non_uniform_scale_as_affine() {
        let worlds = vec![SpineWorld { a: 2.0, b: 0.0, c: 0.0, d: 0.5, x: 100.0, y: 40.0 }];
        let parents = vec![None];
        let ids = vec!["root".to_owned()];
        let pose = bake_pose(&worlds, &parents, &[base_local(0.0)], &ids, [10.0, 20.0]);
        let matrix = pose.local_affines.get("root").expect("non-uniform scale needs an exact affine");
        assert!((matrix[0] - 2.0).abs() < 1e-6);
        assert!((matrix[3] - 0.5).abs() < 1e-6);
        assert!((matrix[4] - 110.0).abs() < 1e-4);
        assert!((matrix[5] - (-20.0)).abs() < 1e-4);
        let locals = pose.locals.get("root").unwrap();
        assert!((locals.scale - 2.0).abs() < 1e-4);
        // uniform rotation-only bone stays a plain Transform
        let simple = vec![SpineWorld { a: 0.0, b: -1.0, c: 1.0, d: 0.0, x: 0.0, y: 0.0 }];
        let pose = bake_pose(&simple, &parents, &[base_local(0.0)], &ids, [0.0, 0.0]);
        assert!(pose.local_affines.is_empty(), "rotation-only bone should not need affine override");
        let t = pose.locals.get("root").unwrap();
        assert!((t.rotation - (-90.0)).abs() < 1e-4);
        let _ = Transform::default();
    }
}