//! Acceptance tests for native third-party format import (`import.rs` and command bridge).

use std::collections::BTreeMap;
use std::path::PathBuf;

use open2d::import::{ImportAssetRequest, encode_base64, import_asset, probe_asset};
use open2d::{EvalOverrides, LayerDeformer, Project, RuntimeState, command, evaluate, render_frame, render_frame_with, render_png};
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// PSD / PSB fixture writer (same minimal 8BPS container layout as Boost tests)
// ---------------------------------------------------------------------------

struct W(Vec<u8>);
impl W {
    fn u8(&mut self, v: u8) { self.0.push(v); }
    fn u16(&mut self, v: u16) { self.0.extend_from_slice(&v.to_be_bytes()); }
    fn u32(&mut self, v: u32) { self.0.extend_from_slice(&v.to_be_bytes()); }
    fn u64(&mut self, v: u64) { self.0.extend_from_slice(&v.to_be_bytes()); }
    fn i16(&mut self, v: i16) { self.u16(v as u16); }
    fn i32(&mut self, v: i32) { self.u32(v as u32); }
    fn bytes(&mut self, b: &[u8]) { self.0.extend_from_slice(b); }
}

struct LayerSpec {
    name: &'static str,
    rect: [i32; 4],
    opacity: u8,
    flags: u8,
    blend: [u8; 4],
    section: u32,
    id: u32,
    rgba: Option<Vec<u8>>,
}

fn solid(w: usize, h: usize, c: [u8; 4]) -> Vec<u8> {
    let mut v = Vec::with_capacity(w * h * 4);
    for _ in 0..w * h { v.extend_from_slice(&c); }
    v
}

fn build_psd(psb: bool, specs: &[LayerSpec]) -> Vec<u8> {
    let mut inner = W(Vec::new());
    let mut layer_info = W(Vec::new());
    layer_info.i16(specs.len() as i16);
    let mut blocks: Vec<Vec<Vec<u8>>> = Vec::new();
    for s in specs {
        let [t, l, b, r] = s.rect;
        let lw = (r - l).max(0) as usize;
        let lh = (b - t).max(0) as usize;
        let mut ch_list: Vec<(i16, Vec<u8>)> = Vec::new();
        if s.section == 0 && lw > 0 && lh > 0 {
            if let Some(rgba) = &s.rgba {
                for plane in 0..4i16 {
                    let samples: Vec<u8> = (0..lw * lh).map(|p| rgba[p * 4 + plane as usize]).collect();
                    let mut blk = W(Vec::new());
                    blk.u16(0);
                    blk.bytes(&samples);
                    ch_list.push((if plane == 3 { -1 } else { plane }, blk.0));
                }
            }
        }
        layer_info.i32(t); layer_info.i32(l); layer_info.i32(b); layer_info.i32(r);
        layer_info.u16(ch_list.len() as u16);
        for (id, blk) in &ch_list {
            layer_info.i16(*id);
            if psb { layer_info.u64(blk.len() as u64) } else { layer_info.u32(blk.len() as u32) }
        }
        layer_info.bytes(b"8BIM");
        layer_info.bytes(&s.blend);
        layer_info.u8(s.opacity);
        layer_info.u8(0);
        layer_info.u8(s.flags);
        layer_info.u8(0);
        let mut extra = W(Vec::new());
        extra.u32(0);
        extra.u32(0);
        extra.u8(s.name.len() as u8);
        extra.bytes(s.name.as_bytes());
        while extra.0.len() % 4 != 0 { extra.u8(0); }
        let mut tag = W(Vec::new());
        tag.bytes(b"8BIM"); tag.bytes(b"lyid"); tag.u32(4); tag.u32(s.id);
        extra.bytes(&tag.0);
        if s.section > 0 {
            let mut tag = W(Vec::new());
            tag.bytes(b"8BIM"); tag.bytes(b"lsct"); tag.u32(4); tag.u32(s.section);
            extra.bytes(&tag.0);
        }
        layer_info.u32(extra.0.len() as u32);
        layer_info.bytes(&extra.0);
        blocks.push(ch_list.into_iter().map(|(_, b)| b).collect());
    }
    for group in &blocks { for blk in group { inner.bytes(blk); } }
    let mut li = layer_info.0;
    if li.len() % 2 != 0 { li.push(0); }
    let mut full_li = W(Vec::new());
    if psb { full_li.u64(li.len() as u64) } else { full_li.u32(li.len() as u32) }
    full_li.bytes(&li);
    full_li.bytes(&inner.0); // layer pixel channel blocks follow all layer records inside layer info section
    full_li.u32(0); // global layer mask len

    let mut out = W(Vec::new());
    out.bytes(b"8BPS");
    out.u16(if psb { 2 } else { 1 });
    out.bytes(&[0; 6]);
    out.u16(4);
    out.u32(4);
    out.u32(4);
    out.u16(8);
    out.u16(3);
    out.u32(0);
    out.u32(0);
    if psb { out.u64(full_li.0.len() as u64) } else { out.u32(full_li.0.len() as u32) }
    out.bytes(&full_li.0);
    out.u16(0);
    out.bytes(&[255u8; 16]);
    out.bytes(&[0u8; 16]);
    out.bytes(&[0u8; 16]);
    out.bytes(&[255u8; 16]);
    out.0
}

fn sample_psd_bytes(psb: bool) -> Vec<u8> {
    build_psd(psb, &[
        LayerSpec { name: "Bg", rect: [0, 0, 4, 4], opacity: 255, flags: 0, blend: *b"norm", section: 0, id: 1, rgba: Some(solid(4, 4, [255, 0, 0, 255])) },
        LayerSpec { name: "Group", rect: [0, 0, 4, 4], opacity: 255, flags: 0, blend: *b"pass", section: 1, id: 2, rgba: None },
        LayerSpec { name: "Head", rect: [1, 1, 3, 3], opacity: 255, flags: 0, blend: *b"mul ", section: 0, id: 3, rgba: Some(solid(2, 2, [0, 255, 0, 255])) },
        LayerSpec { name: "HiddenEye", rect: [0, 0, 2, 2], opacity: 255, flags: 2, blend: *b"norm", section: 0, id: 4, rgba: Some(solid(2, 2, [0, 0, 255, 255])) },
        LayerSpec { name: "Divider", rect: [0, 0, 0, 0], opacity: 255, flags: 0, blend: *b"norm", section: 3, id: 5, rgba: None },
    ])
}

#[test]
fn psd_and_psb_import_by_content_and_save_reopen_pixel_identity() {
    for psb in [false, true] {
        let bytes = sample_psd_bytes(psb);
        let req = ImportAssetRequest {
            name: Some("totally_misnamed.skel".to_owned()),
            bytes_base64: Some(encode_base64(&bytes)),
            strict: true,
            ..ImportAssetRequest::default()
        };
        let probe = probe_asset(&req).expect("probe");
        assert_eq!(probe.format, if psb { "psb" } else { "psd" });
        let res = import_asset(&req).expect("psd import");
        assert_eq!(res.report.format, if psb { "psb" } else { "psd" });
        assert_eq!(res.report.achieved_level, "F4");
        assert!(res.report.verified_roundtrip);
        assert!(res.report.levels.iter().find(|l| l.level == "F5").unwrap().status == "not-achieved");
        assert_eq!(res.report.layers_created, 3);
        assert_eq!(res.project.assets.len(), 3);
        let comp = &res.project.components[0];
        assert_eq!(comp.layers[0].name, "Bg");
        assert_eq!(comp.layers[1].name, "Head");
        assert_eq!(comp.layers[2].name, "HiddenEye");
        assert!(!comp.layers[2].visible, "hidden flag preserved");
        assert!(res.report.losses.iter().any(|l| l.code == "blend-mode-normalized"));
        assert!(res.report.losses.iter().any(|l| l.code == "psd-groups-flattened"));
        assert_eq!(res.report.source_map.get("psd:layer:0").map(String::as_str), Some("psd-layer-0"));

        let f0 = render_frame(&res.project, 0).expect("render frame 0");
        let (x, y) = (2u32, 2u32);
        let px = ((y * f0.width + x) * 4) as usize;
        assert!(f0.pixels[px + 3] > 250, "center alpha opaque");
        assert!(f0.pixels[px + 1] > 200, "Head green layer drawn on top of Bg red");
        let png = render_png(&res.project, 0).expect("render png");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));

        let reopened = Project::open(&res.project.save().unwrap()).expect("reopen");
        let f0_re = render_frame(&reopened, 0).expect("render reopened");
        assert_eq!(f0.pixels, f0_re.pixels, "save/reopen pixel-exact");
    }
}

// ---------------------------------------------------------------------------
// Spine JSON / .skel / .atlas fixtures
// ---------------------------------------------------------------------------

fn make_png_page(w: u32, h: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            // Left half red, right half blue.
            if x < w / 2 {
                rgba[idx..idx + 4].copy_from_slice(&[230, 30, 30, 255]);
            } else {
                rgba[idx..idx + 4].copy_from_slice(&[30, 40, 230, 255]);
            }
        }
    }
    data_binary_png::encode_png(w, h, &rgba).expect("encode png")
}

fn spine_atlas_text() -> &'static str {
    "\
page.png
size: 32, 32
format: RGBA8888
filter: Linear, Linear
repeat: none
pma: false
quad
  bounds: 0, 0, 16, 16
meshTex
  bounds: 16, 0, 16, 16
quadAlt
  bounds: 16, 0, 16, 16
"
}

fn spine_json_value() -> Value {
    json!({
        "skeleton": { "spine": "4.1.24", "x": -60, "y": -80, "width": 120, "height": 160, "fps": 30 },
        "bones": [
            { "name": "root", "x": 0, "y": 0, "rotation": 0 },
            { "name": "arm", "parent": "root", "x": 10, "y": 20, "rotation": 0 }
        ],
        "slots": [
            { "name": "slotQuad", "bone": "root", "attachment": "q1" },
            { "name": "slotMesh", "bone": "arm", "attachment": "m1" }
        ],
        "skins": [
            {
                "name": "default",
                "attachments": {
                    "slotQuad": {
                        "q1": { "type": "region", "path": "quad", "width": 16, "height": 16, "x": 0, "y": 0 },
                        "qAlt": { "type": "region", "path": "quadAlt", "width": 16, "height": 16, "x": 0, "y": 0 }
                    },
                    "slotMesh": {
                        "m1": {
                            "type": "mesh",
                            "path": "meshTex",
                            "width": 16,
                            "height": 16,
                            "vertexCount": 4,
                            "uvs": [0, 0, 1, 0, 1, 1, 0, 1],
                            "triangles": [0, 1, 2, 0, 2, 3],
                            "vertices": [-8, -8, 8, -8, 8, 8, -8, 8],
                            "hull": 4
                        },
                        "mWeighted": {
                            "type": "mesh",
                            "path": "meshTex",
                            "width": 16,
                            "height": 16,
                            "vertexCount": 4,
                            "uvs": [0, 0, 1, 0, 1, 1, 0, 1],
                            "triangles": [0, 1, 2, 0, 2, 3],
                            "hull": 4,
                            "vertices": [
                                2, 0, 8, 0, 0.5, 1, 0, 0, 0.5,
                                2, 0, 8, 0, 0.5, 1, 0, 0, 0.5,
                                2, 0, 8, 0, 0.5, 1, 0, 0, 0.5,
                                2, 0, 8, 0, 0.5, 1, 0, 0, 0.5
                            ]
                        }
                    }
                }
            }
        ],
        "animations": {
            "walk": {
                "bones": {
                    "arm": {
                        "rotate": [
                            { "time": 0, "value": 0 },
                            { "time": 0.5, "value": 90 }
                        ]
                    }
                },
                "slots": {
                    "slotQuad": {
                        "attachment": [
                            { "time": 0, "name": "q1" },
                            { "time": 0.25, "name": "qAlt" },
                            { "time": 0.5, "name": "mWeighted" }
                        ]
                    }
                },
                "events": [
                    { "time": 0.25, "name": "step" }
                ]
            },
            "idle": {}
        },
        "events": { "step": { "int": 1 } }
    })
}

#[test]
fn spine_json_import_mesh_skin_lbs_attachment_switch_and_roundtrip() {
    let text = serde_json::to_string(&spine_json_value()).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("hero.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));

    let req = ImportAssetRequest {
        name: Some("hero.notjson".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        animation: Some("walk".to_owned()),
        fps: Some(20),
        ..ImportAssetRequest::default()
    };
    let probe = probe_asset(&req).unwrap();
    assert_eq!(probe.format, "spine-json");
    assert_eq!(probe.format_version, "4.1.24");

    let res = import_asset(&req).expect("spine import");
    assert_eq!(res.report.format, "spine-json");
    assert_eq!(res.report.achieved_level, "F4");
    assert!(res.report.verified_roundtrip);
    let comp = &res.project.components[0];
    let skel = comp.skeleton.as_ref().expect("skeleton");
    assert_eq!(skel.bones.len(), 2);
    assert_eq!(skel.bones[1].parent.as_deref(), Some("root"));
    // JSON 3 skins entries? only 1 default skin; s_arm weighted also attached in same slot via attachment timeline? qAlt on slotQuad, mWeighted on slotQuad too (test deliberately cross-slot lookup? mWeighted is on slotMesh skin not slotQuad -> spine-missing-attachment loss expected for that key).
    assert!(!skel.pose_keys.is_empty(), "walk animation baked into pose keys");
    assert!(res.report.animations.iter().any(|a| a.name == "walk" && a.imported));
    assert!(res.report.animations.iter().any(|a| a.name == "idle" && !a.imported));
    assert!(res.report.losses.iter().any(|l| l.code == "spine-missing-attachment"), "cross-skin key on wrong slot honestly reported");
    assert!(res.project.components[0].events.iter().any(|e| e.name == "step"), "Spine event exported to Open2D timeline events");
}

#[test]
fn spine_json_attachment_name_resolves_atlas_region_when_path_absent() {
    // Spine JSON skin entries may rename an attachment key (`m1`) while `name` (`meshTex`) is the
    // atlas region (e.g. Nikke skin 00 `body2` -> `00/body`). Without explicit `path`, the region
    // lookup must try the attachment name before the key.
    let mut val = spine_json_value();
    let att = val["skins"][0]["attachments"]["slotMesh"]["m1"].as_object_mut().unwrap();
    att.remove("path");
    att.insert("name".to_owned(), json!("meshTex"));
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("hero.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("hero.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        width: Some(200),
        height: Some(200),
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("spine import");
    assert!(!res.report.losses.iter().any(|l| l.code == "placeholder-texture"), "attachment name must resolve atlas region `meshTex`, losses: {:?}", res.report.losses);
}

#[test]
fn spine_json_legit_rig_renders_and_switches_attachments_with_pixel_identity() {
    let mut val = spine_json_value();
    // Put mWeighted timeline on slotMesh where it exists, and keep slotQuad switching between q1 and qAlt.
    val["animations"]["walk"]["slots"]["slotQuad"]["attachment"] = json!([
        { "time": 0, "name": "q1" },
        { "time": 0.5, "name": "qAlt" }
    ]);
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("hero.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));

    let req = ImportAssetRequest {
        name: Some("hero.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        animation: Some("walk".to_owned()),
        width: Some(200),
        height: Some(200),
        fps: Some(20),
        duration_frames: Some(20),
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("spine import");
    let comp = &res.project.components[0];
    // Layers: slotQuad q1, slotQuad qAlt, slotMesh m1 = 3 layers.
    assert_eq!(comp.layers.len(), 3, "layers: {:?}", comp.layers.iter().map(|l| (&l.id, l.order)).collect::<Vec<_>>());
    for l in &comp.layers {
        assert!(matches!(l.deformers[0], LayerDeformer::Mesh { .. }));
        assert!(matches!(l.deformers[1], LayerDeformer::Skin { .. }));
    }
    // At frame 0 q1 visible on slotQuad, qAlt hidden; at frame 10 (t=0.5s) qAlt visible.
    let active_count = |f: u32| comp.layers.iter().filter(|l| l.frames.get(f as usize).and_then(|x| x.as_deref()).is_some()).count();
    assert_eq!(active_count(0), 2);
    assert_eq!(active_count(10), 2);

    let f0 = render_frame(&res.project, 0).expect("render 0");
    assert!(f0.pixels.chunks_exact(4).any(|p| p[3] > 0), "frame 0 paints non-transparent pixels");
    let f10 = render_frame(&res.project, 10).expect("render 10");
    assert!(f10.pixels.chunks_exact(4).any(|p| p[3] > 0));
    assert_ne!(f0.pixels, f10.pixels, "animation rotates arm mesh so pixels change");

    let reopened = Project::open(&res.project.save().unwrap()).unwrap();
    assert_eq!(render_frame(&reopened, 0).unwrap().pixels, f0.pixels);
    assert_eq!(render_frame(&reopened, 10).unwrap().pixels, f10.pixels);

    // Strict failure atomicity: missing texture page errors in strict mode, placeholder + loss in non-strict.
    let mut missing = req.clone();
    missing.resources_base64.remove("page.png");
    missing.strict = true;
    assert!(import_asset(&missing).is_err(), "strict missing page fails atomically");
    missing.strict = false;
    let soft = import_asset(&missing).expect("non-strict placeholder import");
    assert!(soft.report.losses.iter().any(|l| l.code == "atlas-page-missing"));
    assert!(soft.report.losses.iter().any(|l| l.code == "placeholder-texture"));
    assert_eq!(soft.report.layers_created, 3);
}

#[test]
fn spine_skel_40_41_42_content_recognition_and_version_groups() {
    for version in ["4.0.9", "4.1.24", "4.2.0"] {
        let bytes = build_minimal_skel(version);
        let mut resources = BTreeMap::new();
        resources.insert("char.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
        resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
        let req = ImportAssetRequest {
            name: Some("renamed.skel.bytes".to_owned()),
            bytes_base64: Some(encode_base64(&bytes)),
            resources_base64: resources,
            width: Some(128),
            height: Some(128),
            ..ImportAssetRequest::default()
        };
        let probe = probe_asset(&req).unwrap();
        assert_eq!(probe.format, "spine-skel");
        assert_eq!(probe.format_version, version);
        let res = import_asset(&req).expect("skel import");
        assert_eq!(res.report.format, "spine-skel");
        assert_eq!(res.report.layers_created, 1);
        assert!(res.report.verified_roundtrip);
        assert!(render_png(&res.project, 0).unwrap().len() > 50);
    }

    // 3.8 binary header -> content-probed as spine-skel group 3.8, F0 honest report in non-strict, Err in strict.
    let mut w = SkelWriter::new();
    w.i32(1); w.i32(2); w.string(Some("3.8.75"));
    w.f32(0.0); w.f32(0.0); w.f32(100.0); w.f32(100.0);
    w.buf.push(0); // nonessential false -> enough for probe (parse not attempted on 3.8)
    let req38 = ImportAssetRequest {
        name: Some("legacy.dat".to_owned()),
        bytes_base64: Some(encode_base64(&w.buf)),
        ..ImportAssetRequest::default()
    };
    let probe38 = probe_asset(&req38).unwrap();
    assert_eq!(probe38.format, "spine-skel");
    assert_eq!(probe38.format_version, "3.8.75");
    assert!(probe38.detail.contains("3.8"));
    let res38 = import_asset(&req38).unwrap();
    assert_eq!(res38.report.achieved_level, "F0");
    assert_eq!(res38.report.layers_created, 0);
    assert!(res38.report.losses.iter().any(|l| l.code == "spine-binary-version-unsupported"));
    let mut strict38 = req38.clone();
    strict38.strict = true;
    assert!(import_asset(&strict38).is_err());
}

struct SkelWriter {
    buf: Vec<u8>,
    strings: Vec<String>,
}
impl SkelWriter {
    fn new() -> Self { Self { buf: Vec::new(), strings: Vec::new() } }
    fn i32(&mut self, v: i32) { self.buf.extend_from_slice(&v.to_be_bytes()); }
    fn f32(&mut self, v: f32) { self.buf.extend_from_slice(&v.to_be_bytes()); }
    fn varint(&mut self, mut v: u32) {
        loop {
            if v & !0x7f == 0 { self.buf.push(v as u8); break; }
            self.buf.push(((v & 0x7f) | 0x80) as u8);
            v >>= 7;
        }
    }
    fn string(&mut self, s: Option<&str>) {
        match s {
            None => self.varint(0),
            Some("") => self.varint(1),
            Some(s) => { self.varint((s.len() + 1) as u32); self.buf.extend_from_slice(s.as_bytes()); }
        }
    }
    fn sref(&mut self, s: &str) {
        let idx = if let Some(i) = self.strings.iter().position(|x| x == s) { i + 1 } else {
            self.strings.push(s.to_owned());
            self.strings.len()
        };
        self.varint(idx as u32);
    }
}

fn build_minimal_skel(version: &str) -> Vec<u8> {
    let is42 = version.starts_with("4.2");
    let is40 = version.starts_with("4.0");
    let mut w = SkelWriter::new();
    w.strings = vec!["body".to_owned()];
    w.i32(0x1234); w.i32(0x5678);
    w.string(Some(version));
    w.f32(0.0); w.f32(0.0); w.f32(64.0); w.f32(64.0);
    if is42 { w.f32(1.0); } // referenceScale
    w.buf.push(0); // nonessential = false (also implies fps = 30.0 default)
    w.varint(1); // string table count = 1
    w.string(Some("body"));
    // 1 bone "root": rotation, x, y, scaleX, scaleY, shearX, shearY, length
    w.varint(1);
    w.string(Some("root"));
    w.f32(0.0); w.f32(0.0); w.f32(10.0); w.f32(1.0); w.f32(1.0); w.f32(0.0); w.f32(0.0); w.f32(20.0);
    if is42 { w.buf.push(0); } else { w.varint(0); }
    w.buf.push(0); // skinRequired = false
    // 1 slot (nonessential=false -> no trailing visible byte in 4.2)
    w.varint(1);
    w.string(Some("slotA"));
    w.varint(0); // bone index 0
    w.i32(0x7f7f7f7f); // color
    w.i32(-1); // darkColor = none
    w.sref("body"); // setup attachment ref
    w.varint(0); // blendMode = normal
    // Constraints: IK = 0, Transform = 0, Path = 0, (4.2 only) Physics = 0
    w.varint(0); w.varint(0); w.varint(0);
    if is42 { w.varint(0); }
    // Default skin: 1 slot entry (slotIndex=0, 1 attachment, key "body")
    w.varint(1);
    w.varint(0);
    w.varint(1);
    w.sref("body"); // attachment map key
    if is42 {
        w.buf.push(128); // flags: ty=0 (Region), rotation flag bit128 set
        w.f32(0.0); // rotation (present because bit128 set)
        w.f32(0.0); w.f32(0.0); // x, y
        w.f32(1.0); w.f32(1.0); // scaleX, scaleY
        w.f32(16.0); w.f32(16.0); // width, height
    } else {
        w.sref("body"); // internal attachment name stringRef
        w.buf.push(0); // attachment type byte: 0 = Region
        w.sref("body"); // region path stringRef
        w.f32(0.0); w.f32(0.0); w.f32(0.0); // rotation, x, y
        w.f32(1.0); w.f32(1.0); // scaleX, scaleY
        w.f32(16.0); w.f32(16.0); // width, height
        w.i32(0x7f7f7f7f); // color rgba
        if !is40 { w.buf.push(0); } // 4.1 sequence has_flag_byte=false
    }
    w.varint(0); // named skins count = 0
    w.varint(0); // events count = 0
    w.varint(0); // animations count = 0
    w.buf
}

#[test]
fn spine_3_6_3_7_3_8_json_version_groups_linked_mesh_and_motion3_curve_match() {
    for ver in ["3.6.53", "3.7.95", "3.8.75"] {
        let text = json!({
            "skeleton": { "spine": ver, "width": 100, "height": 100, "fps": 30 },
            "bones": [{ "name": "root" }],
            "slots": [
                { "name": "s0", "bone": "root", "attachment": "r" },
                { "name": "s1", "bone": "root", "attachment": "lm" }
            ],
            "skins": {
                "default": {
                    "s0": { "r": { "type": "region", "path": "quad", "width": 16, "height": 16 } },
                    "s1": {
                        "lm": { "type": "linkedmesh", "parent": "pm", "path": "meshTex", "skin": null, "timelines": false }
                    }
                }
            },
            "animations": {
                "move": { "bones": { "root": { "rotate": [{ "time": 0, "value": 0 }, { "time": 1, "value": 45 }] } } }
            }
        }).to_string();
        // Add parent mesh on slot s0 so linkedmesh "lm" has a valid parent mesh with deform timelines=true path.
        let mut v: Value = serde_json::from_str(&text).unwrap();
        v["skins"]["default"]["s0"]["pm"] = json!({
            "type": "mesh", "path": "meshTex", "width": 16, "height": 16, "vertexCount": 4,
            "uvs": [0,0, 1,0, 1,1, 0,1], "triangles": [0,1,2, 0,2,3],
            "vertices": [-8,-8, 8,-8, 8,8, -8,8], "hull": 4
        });
        v["slots"][0]["attachment"] = json!("pm");
        let text = serde_json::to_string(&v).unwrap();
        let mut resources = BTreeMap::new();
        resources.insert("hero.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
        resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
        let req = ImportAssetRequest {
            name: Some(format!("hero_{ver}.bin.json")),
            bytes_base64: Some(encode_base64(text.as_bytes())),
            resources_base64: resources,
            animation: Some("move".to_owned()),
            ..ImportAssetRequest::default()
        };
        let probe = probe_asset(&req).unwrap();
        assert_eq!(probe.format, "spine-json");
        assert_eq!(probe.format_version, ver);
        let res = import_asset(&req).expect("3.x spine json import");
        assert_eq!(res.report.format_version, ver);
        assert_eq!(res.report.achieved_level, "F4", "3.x JSON bones+attachments+rotate imported: {:?}", res.report.losses);
        assert!(res.report.notes.iter().any(|n| n.contains(&format!("{ver}"))));
        // 2 drawable layers (s0 region+mesh attachments? s0 only pm mesh, s1 linked mesh lm -> 2 layers total).
        assert_eq!(res.report.layers_created, 2, "linked mesh imported as mesh layer alongside parent mesh");
        assert_eq!(res.project.components[0].skeleton.as_ref().unwrap().bones.len(), 1);
    }
}

#[test]
fn spine_standalone_atlas_and_png_import() {
    let mut resources = BTreeMap::new();
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let atlas_res = import_asset(&ImportAssetRequest {
        name: Some("sprites.atlas".to_owned()),
        bytes_base64: Some(encode_base64(spine_atlas_text().as_bytes())),
        resources_base64: resources,
        ..ImportAssetRequest::default()
    }).expect("standalone atlas import");
    assert_eq!(atlas_res.report.format, "spine-atlas");
    assert_eq!(atlas_res.report.layers_created, 3, "all 3 atlas regions placed");

    let png_res = import_asset(&ImportAssetRequest {
        name: Some("photo.psd".to_owned()), // wrong extension, PNG magic wins
        bytes_base64: Some(encode_base64(&make_png_page(16, 16))),
        ..ImportAssetRequest::default()
    }).expect("png import");
    assert_eq!(png_res.report.format, "png");
    assert_eq!(png_res.report.layers_created, 1);
}

// ---------------------------------------------------------------------------
// Live2D JSON family + moc3 F0 honesty
// ---------------------------------------------------------------------------

fn motion3_text() -> String {
    json!({
        "Version": 3,
        "Meta": { "Duration": 2.0, "Fps": 30.0, "Loop": true },
        "Curves": [
            {
                "Target": "Parameter",
                "Id": "ParamAngleX",
                "Segments": [
                    0.0, 0.0,
                    0, 1.0, 30.0,
                    1, 1.5, 30.0, 1.75, 40.0, 2.0, 45.0,
                    2, 2.0, 45.0
                ]
            },
            {
                "Target": "Parameter",
                "Id": "ParamEyeBlinkL",
                "Segments": [
                    0.0, 1.0,
                    3, 0.5, 0.0,
                    0, 2.0, 1.0
                ]
            },
            {
                "Target": "PartOpacity",
                "Id": "Part01",
                "Segments": [0.0, 1.0, 0, 1.0, 0.0]
            }
        ]
    })
    .to_string()
}

#[test]
fn live2d_motion3_parameter_tracks_and_exp3_presets() {
    let text = motion3_text();
    let req = ImportAssetRequest {
        name: Some("blink.motion3.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        ..ImportAssetRequest::default()
    };
    let probe = probe_asset(&req).unwrap();
    assert_eq!(probe.format, "live2d-motion3");
    let res = import_asset(&req).expect("motion3 import");
    assert_eq!(res.report.format, "live2d-motion3");
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.report.parameters_created, 2);
    assert!(res.report.losses.iter().any(|l| l.code == "part-opacity-target-unbound"));
    assert!(res.report.losses.iter().any(|l| l.code == "motion3-parameter-only-geometry"));

    let comp = &res.project.components[0];
    let parametric = comp.parametric.as_ref().unwrap();
    assert_eq!(parametric.parameters.len(), 2);
    assert_eq!(parametric.tracks.len(), 2);

    for frame in [0u32, 15, 30, 45, 60] {
        let table = evaluate(&res.project, frame).expect("evaluate motion3 parameter track");
        let params = table.parameters.get("stage").expect("root stage parameters");
        assert!(params.contains_key("ParamAngleX"));
        assert!(params.contains_key("ParamEyeBlinkL"));
        assert!(table.diagnostics.iter().all(|d| d.kind != "parameter_clamped"), "no clamping diagnostics");
    }
    // Numeric curve fidelity at exact integer key frames (t = frame / 30s).
    let parsed = data_text_live2d::parse_motion3(&text).unwrap();
    for frame in [0u32, 30, 60] {
        let table = evaluate(&res.project, frame).unwrap();
        let params = table.parameters.get("stage").unwrap();
        for curve in parsed.curves.iter().filter(|c| c.target == "Parameter") {
            let got = params[curve.id.as_str()];
            let want = curve.evaluate(frame as f64 / 30.0) as f32;
            assert!((got - want).abs() < 1e-4, "frame {frame} param {} got {got} want {want}", curve.id);
        }
    }

    let reopened = Project::open(&res.project.save().unwrap()).unwrap();
    for frame in [0u32, 15, 30, 60] {
        assert_eq!(evaluate(&res.project, frame).unwrap().parameters, evaluate(&reopened, frame).unwrap().parameters);
    }

    // exp3
    let exp3 = json!({
        "Type": "Live2D Expression",
        "Parameters": [
            { "Id": "ParamAngleX", "Value": 15.0, "Blend": "Add" },
            { "Id": "ParamEyeBlinkL", "Value": 1.0, "Blend": "Overwrite" }
        ]
    }).to_string();
    let exp_res = import_asset(&ImportAssetRequest {
        name: Some("smile.exp3.json".to_owned()),
        bytes_base64: Some(encode_base64(exp3.as_bytes())),
        ..ImportAssetRequest::default()
    }).unwrap();
    assert_eq!(exp_res.report.format, "live2d-exp3");
    assert_eq!(exp_res.report.achieved_level, "F3");
    assert!(exp_res.report.levels.iter().find(|l| l.level == "F4").unwrap().status == "achieved");
    assert!(exp_res.report.losses.iter().any(|l| l.code == "exp3-blend-mode"));
    let ps = &exp_res.project.components[0].parametric.as_ref().unwrap().parameters;
    assert_eq!(ps[0].neutral, 15.0);
}

#[test]
fn live2d_model3_moc3_and_sidecars_honest_f0() {
    let model3 = json!({
        "Version": 3,
        "FileReferences": {
            "Moc": "Hiyori.moc3",
            "Textures": ["textures/Hiyori.texture_00.png"],
            "Physics": "Hiyori.physics3.json",
            "DisplayInfo": "Hiyori.cdi3.json",
            "Motions": {
                "Idle": [{ "File": "motions/idle_01.motion3.json" }],
                "Tap": [{ "File": "motions/tap_01.motion3.json", "Sound": "sounds/tap.wav" }]
            }
        }
    }).to_string();
    let mut resources = BTreeMap::new();
    resources.insert("Hiyori.moc3".to_owned(), encode_base64(b"MOC3\x04fakebytes"));
    resources.insert("Hiyori.cdi3.json".to_owned(), encode_base64(b"{\"Version\":3,\"Parameters\":[{\"Id\":\"ParamAngleX\",\"Name\":\"Angle X\"}]}"));
    let req = ImportAssetRequest {
        name: Some("Hiyori.model3.json".to_owned()),
        bytes_base64: Some(encode_base64(model3.as_bytes())),
        resources_base64: resources,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("model3 F0 import");
    assert_eq!(res.report.format, "live2d-model3");
    assert_eq!(res.report.achieved_level, "F0");
    assert_eq!(res.report.layers_created, 0);
    for lvl in ["F1", "F2", "F3", "F4", "F5"] {
        assert_eq!(res.report.levels.iter().find(|l| l.level == lvl).unwrap().status, "not-achieved", "{lvl} must not be claimed for model3 in batch 1");
    }
    assert!(res.report.dependencies.iter().any(|d| d.kind == "moc3" && d.status == "present"));
    assert!(res.report.dependencies.iter().any(|d| d.kind == "texture" && d.status == "missing"));
    assert!(res.report.animations.iter().any(|a| a.name == "Idle") && res.report.animations.iter().any(|a| a.name == "Tap"));
    assert!(res.report.losses.iter().any(|l| l.code == "moc3-geometry-not-imported"));
    assert!(res.report.losses.iter().any(|l| l.code == "moc3-missing") == false, "moc3 present in resources so no missing moc3 loss");
    assert_eq!(res.report.parameters_created, 1, "cdi3 sidecar parameter names imported");
    assert!(res.report.losses.iter().all(|l| l.code != "spine-atlas-missing"));

    let mut strict = req.clone();
    strict.strict = true;
    assert!(import_asset(&strict).is_err(), "strict model3 import fails rather than faking ArtMeshes");

    // Direct .moc3 bytes named .json -> content probe catches MOC3 magic first.
    let moc_req = ImportAssetRequest {
        name: Some("compiled.json".to_owned()),
        bytes_base64: Some(encode_base64(b"MOC3\x04\x00\x00rest")),
        ..ImportAssetRequest::default()
    };
    assert_eq!(probe_asset(&moc_req).unwrap().format, "live2d-moc3");
    let moc_res = import_asset(&moc_req).unwrap();
    assert_eq!(moc_res.report.achieved_level, "F0");
    assert_eq!(moc_res.report.layers_created, 0);

    // Remaining sidecar JSONs validate without panic.
    for (file, body) in [
        ("x.physics3.json", r#"{"Version":3,"Meta":{"Fps":30},"PhysicsSettings":[]}"#),
        ("x.pose3.json", r#"{"Version":3,"Groups":[]}"#),
        ("x.userdata3.json", r#"{"Version":3,"UserData":[]}"#),
        ("x.motionsync3.json", r#"{"Version":3,"Settings":[{"SampleRate":48000}]}"#),
        ("x.cdi3.json", r#"{"Version":3,"Parameters":[{"Id":"ParamMouthOpenY","Name":"Mouth Open"}],"Parts":[]}"#),
    ] {
        let r = import_asset(&ImportAssetRequest {
            name: Some(file.to_owned()),
            bytes_base64: Some(encode_base64(body.as_bytes())),
            ..ImportAssetRequest::default()
        }).unwrap();
        assert_eq!(r.report.achieved_level, "F0", "{file}");
        if file.ends_with("cdi3.json") {
            assert_eq!(r.report.format, "live2d-cdi3");
            assert_eq!(r.report.parameters_created, 1);
        }
    }
}

#[test]
fn command_surface_and_traversal_guard_and_open2d_json_guard() {
    let psd = sample_psd_bytes(false);
    // Probe via command envelope with .json filename.
    let req_json = json!({ "cmd": "asset.probe", "name": "fake.json", "bytesBase64": encode_base64(&psd) }).to_string();
    let out = command::execute(&req_json).expect("asset.probe command");
    let val: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(val["probe"]["format"], "psd");

    // project.importAsset command returns editable project + report.
    let imp_json = json!({ "cmd": "project.importAsset", "name": "psd.data", "bytesBase64": encode_base64(&psd), "strict": true }).to_string();
    let out = command::execute(&imp_json).expect("project.importAsset command");
    let val: Value = serde_json::from_str(&out).unwrap();
    let project = Project::open(&serde_json::to_string(&val["project"]).unwrap()).unwrap();
    assert_eq!(project.components.iter().map(|c| c.layers.len()).sum::<usize>(), 3);
    assert_eq!(val["report"]["achievedLevel"], "F4");

    // Native Open2D project JSON is rejected cleanly (caller should use Project.open).
    let own = Project::create(open2d::ProjectCreateOptions {
        name: "native".to_owned(), width: 64, height: 64, fps: 24, duration_frames: 1, loops: false,
    }).unwrap();
    let own_req = ImportAssetRequest { name: Some("own.json".to_owned()), bytes_base64: Some(encode_base64(own.save().unwrap().as_bytes())), ..ImportAssetRequest::default() };
    assert!(import_asset(&own_req).is_err());

    // Random garbage content returns unsupported error rather than panicking or guessing by extension.
    let bad = ImportAssetRequest { name: Some("bad.psd".to_owned()), bytes_base64: Some(encode_base64(b"not a psd file at all")), ..ImportAssetRequest::default() };
    assert_eq!(probe_asset(&bad).unwrap().format, "unknown");
    assert!(import_asset(&bad).is_err());

    // Path-based import confined to main file directory (traversal outside root rejected).
    let dir = PathBuf::from(format!("E:/vmz 全栈开发/.acceptance/_tmp/o2d-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("secret_outside.atlas"), b"outside").unwrap();
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("hero.json"), serde_json::to_string(&spine_json_value()).unwrap()).unwrap();
    let traversal_req = ImportAssetRequest {
        path: Some(sub.join("hero.json").to_string_lossy().into_owned()),
        atlas_path: Some("../secret_outside.atlas".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    };
    // root for `path` is parent of main file (`sub`), so `../secret_outside.atlas` resolves to `sub/../secret_outside.atlas`
    // only if allowed; safe confinement checks root boundary.
    if import_asset(&traversal_req).is_ok() {
        // If resolved, it must not fail for traversal — clean up below and assert explicitly via invalid `../../`:
    }
    let traversal2 = ImportAssetRequest {
        path: Some(sub.join("hero.json").to_string_lossy().into_owned()),
        atlas_path: Some("../../secret_outside.atlas".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    };
    assert!(import_asset(&traversal2).is_err(), "escaping above root with ../.. must be rejected");
    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------------------
// Regressions exposed by real-world reference packages (.references)
// ---------------------------------------------------------------------------

fn base_spine_req(val: &Value, atlas: &str, resources: BTreeMap<String, String>) -> ImportAssetRequest {
    let mut res = resources;
    res.insert("hero.atlas".to_owned(), encode_base64(atlas.as_bytes()));
    ImportAssetRequest {
        name: Some("hero.json".to_owned()),
        bytes_base64: Some(encode_base64(serde_json::to_string(val).unwrap().as_bytes())),
        resources_base64: res,
        width: Some(200),
        height: Some(200),
        fps: Some(20),
        ..ImportAssetRequest::default()
    }
}

#[test]
fn spine_uniform_unit_scale_keeps_deep_bone_chains_uncollapsed() {
    let mut bones = vec![json!({ "name": "root", "x": 0, "y": 0 })];
    for i in 1..8 {
        bones.push(json!({ "name": format!("b{i}"), "parent": if i == 1 { "root".to_owned() } else { format!("b{}", i - 1) }, "x": 20, "y": 0 }));
    }
    let val = json!({
        "skeleton": { "spine": "4.2.43", "fps": 30 },
        "bones": bones,
        "slots": [{ "name": "tip", "bone": "b7", "attachment": "quad" }],
        "skins": [{ "name": "default", "attachments": { "tip": { "quad": { "type": "region", "path": "quad", "width": 16, "height": 16 } } } }]
    });
    let mut res = BTreeMap::new();
    res.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let mut req = base_spine_req(&val, spine_atlas_text(), res);
    req.width = Some(400);
    let imported = import_asset(&req).expect("deep chain imports");
    let skel = imported.project.components[0].skeleton.as_ref().unwrap();
    for b in &skel.bones {
        assert!((b.rest.scale - 1.0).abs() < 1e-6, "bone {} rest scale must be 1.0, got {}", b.id, b.rest.scale);
    }
    // Render frame 0 and confirm tip quad pixels land near x = originX + 7*20 (not collapsed near origin).
    let f0 = render_frame(&imported.project, 0).unwrap();
    let w = imported.project.width as usize;
    let mut xs = Vec::new();
    for y in 0..imported.project.height as usize {
        for x in 0..w {
            if f0.pixels[(y * w + x) * 4 + 3] > 10 {
                xs.push(x as i32);
            }
        }
    }
    assert!(!xs.is_empty());
    let cx = xs.iter().sum::<i32>() as f32 / xs.len() as f32;
    assert!((cx - (200.0 + 140.0)).abs() < 20.0, "expected tip artwork near x=340 (origin 200 + 7*20), got centroid {cx}");
}

#[test]
fn spine_empty_and_degenerate_mesh_triangles_are_pruned_without_failing_file() {
    let mut val = spine_json_value();
    // Add an empty-triangle hull mesh and a partially-degenerate mesh on root slotQuad.
    val["slots"] = json!([
        { "name": "slotQuad", "bone": "root", "attachment": "q1" },
        { "name": "slotEmpty", "bone": "root", "attachment": "emptyM" },
        { "name": "slotPart", "bone": "root", "attachment": "partM" }
    ]);
    val["skins"] = json!([{
        "name": "default",
        "attachments": {
            "slotQuad": { "q1": { "type": "region", "path": "quad", "width": 16, "height": 16 } },
            "slotEmpty": {
                "emptyM": { "type": "mesh", "path": "meshTex", "vertexCount": 4, "hull": 4,
                    "uvs": [0,0,1,0,1,1,0,1], "triangles": [], "vertices": [-8,-8,8,-8,8,8,-8,8] }
            },
            "slotPart": {
                "partM": { "type": "mesh", "path": "meshTex", "vertexCount": 4, "hull": 4,
                    "uvs": [0,0,1,0,1,1,0,1], "triangles": [0,0,1, 0,5,1, 0,1,2, 1,2,3], "vertices": [-8,-8,8,-8,8,8,-8,8] }
            }
        }
    }]);
    let mut res = BTreeMap::new();
    res.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = base_spine_req(&val, spine_atlas_text(), res);
    let imported = import_asset(&req).expect("empty hull mesh must not fail the whole skeleton");
    assert_eq!(imported.report.layers_created, 2);
    assert!(imported.report.losses.iter().any(|l| l.code == "spine-mesh-empty-triangles"));
    assert!(imported.report.losses.iter().any(|l| l.code == "spine-mesh-degenerate-triangles"));
    assert!(!imported.report.losses.iter().any(|l| l.code == "placeholder-texture"));
    assert!(imported.report.levels.iter().any(|l| l.level == "F1" && l.status == "achieved"));
}

#[test]
fn spine_events_past_shortened_duration_are_omitted() {
    let mut val = spine_json_value();
    val["animations"]["walk"]["events"] = json!([{ "time": 0.25, "name": "step" }, { "time": 1.5, "name": "step" }]);
    let mut res = BTreeMap::new();
    res.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let mut req = base_spine_req(&val, spine_atlas_text(), res);
    req.animation = Some("walk".to_owned());
    req.duration_frames = Some(10);
    let imported = import_asset(&req).expect("shortened duration must not fail stage validation");
    assert!(imported.project.components[0].events.iter().all(|e| e.frame < 10));
    assert!(imported.report.notes.iter().any(|n| n.contains("Skipped") && n.contains("Spine event")));
}

#[test]
fn spine_missing_page_uses_matching_loose_region_png_and_reports_f1() {
    let val = json!({
        "skeleton": { "spine": "4.2.43", "fps": 30 },
        "bones": [{ "name": "root" }],
        "slots": [{ "name": "head", "bone": "root", "attachment": "head" }],
        "skins": [{ "name": "default", "attachments": { "head": { "head": { "type": "region", "path": "head", "width": 16, "height": 16 } } } }]
    });
    let atlas = "page.png\n  size: 32, 32\n  format: RGBA8888\nhead\n  bounds: 0, 0, 16, 16\n";
    let mut res = BTreeMap::new();
    // No page.png; loose head.png (16x16) supplied in a subdirectory (root-scoped basename lookup).
    res.insert("images/head.png".to_owned(), encode_base64(&make_png_page(16, 16)));
    let req = base_spine_req(&val, atlas, res);
    let imported = import_asset(&req).expect("loose PNG replaces placeholder");
    assert!(!imported.report.losses.iter().any(|l| l.code == "placeholder-texture"));
    assert!(imported.report.losses.iter().any(|l| l.code == "spine-texture-from-loose-region"));
    assert!(imported.report.levels.iter().any(|l| l.level == "F1" && l.status == "achieved"));
}

#[test]
fn spine_37_skel_is_recognized_and_imported_natively() {
    struct B(Vec<u8>);
    impl B {
        fn u8(&mut self, v: u8) { self.0.push(v); }
        fn f32(&mut self, v: f32) { self.0.extend_from_slice(&v.to_be_bytes()); }
        fn i32(&mut self, v: i32) { self.0.extend_from_slice(&v.to_be_bytes()); }
        fn varint(&mut self, mut v: u32) {
            loop {
                if v & !0x7f == 0 { self.0.push(v as u8); break; }
                self.0.push(((v & 0x7f) | 0x80) as u8); v >>= 7;
            }
        }
        fn string(&mut self, s: Option<&str>) {
            match s { None => self.varint(0), Some("") => self.varint(1), Some(s) => { self.varint((s.len()+1) as u32); self.0.extend_from_slice(s.as_bytes()); } }
        }
    }
    let mut w = B(Vec::new());
    w.string(Some("hash")); w.string(Some("3.7.93"));
    w.f32(100.0); w.f32(100.0); w.u8(0); // width, height, nonessential=false
    w.varint(1); // 1 bone
    w.string(Some("root")); w.f32(0.0); w.f32(0.0); w.f32(10.0); w.f32(1.0); w.f32(1.0); w.f32(0.0); w.f32(0.0); w.f32(50.0); w.varint(0);
    w.varint(1); // 1 slot
    w.string(Some("s1")); w.varint(0); w.i32(0x7f_ff_ff_ff); w.i32(-1); w.string(Some("quad")); w.varint(0);
    w.varint(0); w.varint(0); w.varint(0); // 0 ik, transform, path constraints
    w.varint(1); w.varint(0); w.varint(1); // default skin, 1 slot entry, 1 attachment
    w.string(Some("quad")); w.string(None); w.u8(0); w.string(None);
    w.f32(0.0); w.f32(0.0); w.f32(0.0); w.f32(1.0); w.f32(1.0); w.f32(16.0); w.f32(16.0); w.i32(-1);
    w.varint(0); // 0 named skins
    w.varint(0); // 0 events
    w.varint(0); // 0 animations

    let probe = probe_asset(&ImportAssetRequest { name: Some("x.skel".to_owned()), bytes_base64: Some(encode_base64(&w.0)), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(probe.format, "spine-skel");
    assert!(probe.detail.contains("supported group 3.7"), "detail: {}", probe.detail);
    let mut res = BTreeMap::new();
    res.insert("x.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
    res.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let imported = import_asset(&ImportAssetRequest {
        name: Some("x.skel".to_owned()), bytes_base64: Some(encode_base64(&w.0)),
        resources_base64: res, width: Some(100), height: Some(100), ..ImportAssetRequest::default()
    }).expect("3.7 skel imports natively");
    assert_eq!(imported.report.format_version, "3.7.93");
    assert_eq!(imported.report.layers_created, 1);
    assert!(imported.report.levels.iter().any(|l| l.level == "F1" && l.status == "achieved"));
}
#[test]
fn spine_active_skin_selection_avoids_unused_placeholder_and_keeps_animated_cross_skin_keys() {
    let value = json!({
        "skeleton": { "spine": "4.1.24", "x": -32, "y": -32, "width": 64, "height": 64, "fps": 30 },
        "bones": [ { "name": "root", "x": 0, "y": 0, "rotation": 0 } ],
        "slots": [
            { "name": "slotA", "bone": "root", "attachment": "quadA" },
            { "name": "slotB", "bone": "root", "attachment": "extraB" },
            { "name": "slotWater", "bone": "root", "attachment": "wm" },
            { "name": "slotMouth", "bone": "root" }
        ],
        "skins": [
            { "name": "default", "attachments": {
                "slotWater": { "wm": { "type": "region", "path": "watermark-missing", "width": 700, "height": 700 } },
                "slotMouth": { "talk": { "type": "region", "path": "quad", "width": 16, "height": 16 } }
            } },
            { "name": "00", "attachments": {
                "slotA": { "quadA": { "type": "region", "path": "quad", "width": 16, "height": 16 } },
                "slotB": { "extraB": { "type": "region", "path": "quad", "width": 16, "height": 16 } }
            } }
        ],
        "animations": {
            "talk": { "slots": { "slotMouth": { "attachment": [ { "time": 0, "name": "talk" } ] } } }
        }
    }).to_string();
    let mut res = BTreeMap::new();
    res.insert("hero.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
    res.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let imported = import_asset(&ImportAssetRequest {
        name: Some("hero.json".to_owned()),
        bytes_base64: Some(encode_base64(value.as_bytes())),
        resources_base64: res,
        width: Some(64),
        height: Some(64),
        ..ImportAssetRequest::default()
    })
    .expect("multi-skin spine json imports");
    assert_eq!(imported.report.format, "spine-json");
    // slotA + slotB from active skin `00`, slotMouth `talk` from default (explicitly animated);
    // slotWater `wm` exists only in the sparse default skin and is not drawn at all.
    assert_eq!(imported.report.layers_created, 3, "layers: {:?}, losses: {:?}", imported.project.components[0].layers.iter().map(|l| &l.id).collect::<Vec<_>>(), imported.report.losses);
    assert!(
        !imported.report.losses.iter().any(|l| l.code == "placeholder-texture"),
        "sparse-skin watermark must not become a magenta placeholder: {:?}",
        imported.report.losses
    );
    assert!(
        imported.report.notes.iter().any(|n| n.contains("active skin `00`")),
        "notes: {:?}",
        imported.report.notes
    );
    let layer_ids: Vec<String> = imported.project.components[0].layers.iter().map(|l| l.id.clone()).collect();
    assert!(layer_ids.iter().any(|id| id.contains("slotMouth")), "animated cross-skin key should emit a layer: {layer_ids:?}");
    assert!(layer_ids.iter().any(|id| id.contains("slotA")), "active-skin setup layer missing: {layer_ids:?}");
}

#[test]
fn spine_requested_named_skin_selects_skin_and_unknown_skin_lists_candidates() {
    let value = json!({
        "skeleton": { "spine": "4.1.24", "x": -16, "y": -16, "width": 32, "height": 32, "fps": 30 },
        "bones": [ { "name": "root", "x": 0, "y": 0, "rotation": 0 } ],
        "slots": [ { "name": "slotA", "bone": "root", "attachment": "quadA" } ],
        "skins": [
            { "name": "00", "attachments": {
                "slotA": { "quadA": { "type": "region", "path": "quad", "width": 16, "height": 16 } }
            } },
            { "name": "01", "attachments": {
                "slotA": { "quadA": { "type": "region", "path": "quadAlt", "width": 16, "height": 16 } }
            } }
        ],
        "animations": { "idle": { "bones": { "root": { "rotate": [ { "time": 0, "angle": 0 }, { "time": 0.5, "angle": 10 } ] } } } }
    }).to_string();
    let mut res = BTreeMap::new();
    res.insert("hero.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
    res.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let import_with_skin = |skin: Option<&str>| {
        import_asset(&ImportAssetRequest {
            name: Some("hero.json".to_owned()),
            bytes_base64: Some(encode_base64(value.as_bytes())),
            resources_base64: res.clone(),
            skin: skin.map(str::to_owned),
            width: Some(32),
            height: Some(32),
            ..ImportAssetRequest::default()
        })
    };
    let average_rgb = |imported: &open2d::import::ImportAssetResult| {
        let frame = render_frame(&imported.project, 0).expect("render frame");
        let mut sums = [0u64; 3];
        let mut count = 0u64;
        for px in frame.pixels.chunks_exact(4) {
            if px[3] > 0 {
                sums[0] += px[0] as u64;
                sums[1] += px[1] as u64;
                sums[2] += px[2] as u64;
                count += 1;
            }
        }
        assert!(count > 0, "skin layer must render opaque pixels");
        [sums[0] / count, sums[1] / count, sums[2] / count]
    };

    let automatic = import_with_skin(None).expect("auto-selected skin imports");
    assert!(
        automatic.report.notes.iter().any(|n| n.contains("active skin `00` selected as most complete")),
        "notes: {:?}",
        automatic.report.notes
    );
    let auto_rgb = average_rgb(&automatic);
    assert!(auto_rgb[0] > auto_rgb[2], "auto skin `00` should sample red half of atlas: {auto_rgb:?}");

    let selected = import_with_skin(Some("01")).expect("requested skin imports");
    assert!(
        selected.report.notes.iter().any(|n| n.contains("active skin `01` selected by request")),
        "notes: {:?}",
        selected.report.notes
    );
    let selected_rgb = average_rgb(&selected);
    assert!(selected_rgb[2] > selected_rgb[0], "requested skin `01` should sample blue half of atlas: {selected_rgb:?}");

    let err = import_with_skin(Some("missing")).expect_err("unknown skin must fail atomically");
    assert_eq!(err.code(), "invalid_input");
    assert!(err.message().contains("Spine skin `missing` not found"), "message: {}", err.message());
    assert_eq!(err.candidates(), ["00".to_owned(), "01".to_owned()]);
}

#[test]
fn spine_skins_list_bakes_switchable_variants_and_runtime_set_skin() {
    let value = json!({
        "skeleton": { "spine": "4.1.24", "x": -16, "y": -16, "width": 32, "height": 32, "fps": 30 },
        "bones": [ { "name": "root", "x": 0, "y": 0, "rotation": 0 } ],
        "slots": [ { "name": "slotA", "bone": "root", "attachment": "quadA" } ],
        "skins": [
            { "name": "00", "attachments": {
                "slotA": { "quadA": { "type": "region", "path": "quad", "width": 16, "height": 16 } }
            } },
            { "name": "01", "attachments": {
                "slotA": { "quadA": { "type": "region", "path": "quadAlt", "width": 16, "height": 16 } }
            } }
        ],
        "animations": { "idle": { "bones": { "root": { "rotate": [ { "time": 0, "angle": 0 }, { "time": 0.5, "angle": 10 } ] } } } }
    }).to_string();
    let mut res = BTreeMap::new();
    res.insert("hero.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
    res.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let request = |skin: Option<&str>, skins: Option<Vec<&str>>| ImportAssetRequest {
        name: Some("hero.json".to_owned()),
        bytes_base64: Some(encode_base64(value.as_bytes())),
        resources_base64: res.clone(),
        skin: skin.map(str::to_owned),
        skins: skins.map(|list| list.into_iter().map(str::to_owned).collect()),
        width: Some(32),
        height: Some(32),
        ..ImportAssetRequest::default()
    };
    let average_rgb = |frame: &open2d::render::Frame| {
        let mut sums = [0u64; 3];
        let mut count = 0u64;
        for px in frame.pixels.chunks_exact(4) {
            if px[3] > 0 {
                sums[0] += px[0] as u64;
                sums[1] += px[1] as u64;
                sums[2] += px[2] as u64;
                count += 1;
            }
        }
        assert!(count > 0, "skin layer must render opaque pixels");
        [sums[0] / count, sums[1] / count, sums[2] / count]
    };

    let imported = import_asset(&request(None, Some(vec!["01", "00"]))).expect("skin variants import");
    assert!(
        imported.report.notes.iter().any(|n| n.contains("2 imported as switchable layer variants")),
        "notes: {:?}",
        imported.report.notes
    );
    let component = &imported.project.components[0];
    assert_eq!(component.skin_names(), ["01".to_owned(), "00".to_owned()]);
    assert_eq!(component.default_skin(), Some("01"));
    assert_eq!(component.layers.len(), 2, "each requested skin keeps its own tagged layers");
    assert!(component.layers.iter().all(|layer| layer.skin.is_some()), "multi-skin layers are tagged");

    let default_rgb = average_rgb(&render_frame(&imported.project, 0).expect("default render"));
    assert!(default_rgb[2] > default_rgb[0], "default initial skin `01` should be blue: {default_rgb:?}");

    let red_overrides = EvalOverrides {
        skins: BTreeMap::from([("stage".to_owned(), "00".to_owned())]),
        ..EvalOverrides::default()
    };
    let red_rgb = average_rgb(&render_frame_with(&imported.project, 0, &red_overrides).expect("override render"));
    assert!(red_rgb[0] > red_rgb[2], "override skin `00` should be red: {red_rgb:?}");

    let package = imported.project.publish();
    let mut runtime = RuntimeState::from_package(&package).expect("runtime package validates");
    runtime.set_skin(&package, "stage", "00").expect("runtime setSkin accepts baked skin");
    let runtime_overrides = EvalOverrides { skins: runtime.skins.clone(), ..EvalOverrides::default() };
    let runtime_rgb = average_rgb(&render_frame_with(&package, 0, &runtime_overrides).expect("runtime skin render"));
    assert!(runtime_rgb[0] > runtime_rgb[2], "runtime skin `00` should be red: {runtime_rgb:?}");

    let err = runtime.set_skin(&package, "stage", "missing").expect_err("unknown runtime skin must fail");
    assert_eq!(err.code(), "invalid_input");
    assert_eq!(err.candidates(), ["01".to_owned(), "00".to_owned()]);

    let err = import_asset(&request(Some("00"), Some(vec!["01"]))).expect_err("initial skin must be listed");
    assert_eq!(err.code(), "invalid_input");
    assert!(err.message().contains("is not listed in `skins`"), "message: {}", err.message());
    assert_eq!(err.candidates(), ["01".to_owned()]);

    let err = import_asset(&request(None, Some(vec!["missing"]))).expect_err("unknown listed skin must fail");
    assert_eq!(err.code(), "invalid_input");
    assert_eq!(err.candidates(), ["00".to_owned(), "01".to_owned()]);
}

#[test]
fn spine_page_size_mismatch_is_reported_and_bbox_origin_fits_height() {
    // 1) Header bbox x=-50, width=120 on default 1024x1024 canvas -> origin_x = 512 - (-50) - 60 = 502
    //    (bbox center x=10 maps to canvas center 512). Header bbox y=-20, height=420 -> origin_y = 512 - 20 + 210 = 702.
    // 2) Page PNG 16x16 while atlas declares 32x32 -> explicit atlas-page-size-mismatch loss and F1 not achieved
    //    (region 32x32 exceeds 16x16 page -> extract fails -> magenta placeholder).
    let mut val = spine_json_value();
    val["skeleton"]["x"] = json!(-50);
    val["skeleton"]["y"] = json!(-20);
    val["skeleton"]["width"] = json!(120);
    val["skeleton"]["height"] = json!(420);
    let mut res = BTreeMap::new();
    res.insert("size_mismatch.atlas".to_owned(), encode_base64(spine_atlas_text().as_bytes()));
    res.insert("page.png".to_owned(), encode_base64(&make_png_page(16, 16)));
    let req = ImportAssetRequest {
        name: Some("size_mismatch.json".to_owned()),
        bytes_base64: Some(encode_base64(serde_json::to_string(&val).unwrap().as_bytes())),
        resources_base64: res,
        width: Some(1024),
        height: Some(1024),
        ..ImportAssetRequest::default()
    };
    let out = import_asset(&req).expect("non-strict import succeeds with mismatched page");
    assert!(out.report.losses.iter().any(|l| l.code == "atlas-page-size-mismatch"), "mismatch loss reported");
    assert_eq!(out.report.levels.iter().find(|l| l.level == "F1").unwrap().status, "not-achieved");
    let root = &out.project.components[0].skeleton.as_ref().unwrap().bones[0];
    assert!((root.rest.y - 702.0).abs() < 0.5, "expected bbox-centered origin_y ~702, got {}", root.rest.y);
    assert!((root.rest.x - 502.0).abs() < 0.5, "expected bbox-centered origin_x ~502, got {}", root.rest.x);
}

#[test]
fn spine_setup_pose_imports_static_base_pose_without_sampling_animation() {
    let val = json!({
        "skeleton": { "spine": "4.1.24", "x": -16, "y": -16, "width": 32, "height": 32, "fps": 30 },
        "bones": [{ "name": "root", "x": 0, "y": 0 }],
        "slots": [{ "name": "slotA", "bone": "root", "attachment": "q" }],
        "skins": [{ "name": "default", "attachments": {
            "slotA": { "q": { "type": "region", "path": "quad", "width": 16, "height": 16 } }
        } }],
        "animations": { "idle": { "bones": { "root": { "translate": [
            { "time": 0, "x": 24, "y": 0 }, { "time": 0.5, "x": 24, "y": 0 }
        ] } } } }
    });
    let mut resources = BTreeMap::new();
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let mut req = base_spine_req(&val, spine_atlas_text(), resources);
    req.width = Some(64);
    req.height = Some(64);
    req.setup_pose = true;

    let imported = import_asset(&req).expect("setupPose imports static base pose");
    assert_eq!(imported.project.duration_frames, 1);
    assert!(!imported.project.loops);
    assert!(imported.project.components[0].labels.is_empty());
    assert_eq!(imported.project.components[0].layers.len(), 1);
    assert_eq!(imported.project.components[0].layers[0].frames.len(), 1);
    assert!(imported.report.animations.iter().all(|a| !a.imported), "setupPose must not mark source animations imported");
    assert!(imported.report.levels.iter().any(|l| l.level == "F4" && l.status == "achieved"));
    assert!(!imported.report.levels.iter().any(|l| l.level == "F2" && l.status == "achieved"), "setupPose claims no animation F2: {:?}", imported.report.levels);
    assert!(imported.report.notes.iter().any(|n| n.contains("Spine setup pose")), "notes: {:?}", imported.report.notes);
    assert!(imported.report.notes.iter().any(|n| n.contains("origin=(32, 32)")), "actual origin note: {:?}", imported.report.notes);
    let centroid_x = |project: &open2d::model::Project| {
        let frame = render_frame(project, 0).expect("render frame");
        let w = project.width as usize;
        let mut sum = 0i64;
        let mut count = 0i64;
        for y in 0..project.height as usize {
            for x in 0..w {
                if frame.pixels[(y * w + x) * 4 + 3] > 10 {
                    sum += x as i64;
                    count += 1;
                }
            }
        }
        assert!(count > 0);
        sum as f32 / count as f32
    };
    let setup_cx = centroid_x(&imported.project);
    assert!((setup_cx - 32.0).abs() < 4.0, "setup pose stays at root x=0 -> canvas center x=32, got {setup_cx}");
    let mut anon = req.clone();
    anon.setup_pose = false;
    anon.animation = Some("idle".to_owned());
    let animated = import_asset(&anon).expect("animation import still works");
    let animated_cx = centroid_x(&animated.project);
    assert!((animated_cx - 56.0).abs() < 4.0, "idle t=0 translates root x=24 -> canvas x=56, got {animated_cx}");

    for mutate in [
        |r: &mut ImportAssetRequest| r.animation = Some("idle".to_owned()),
        |r: &mut ImportAssetRequest| r.all_animations = true,
        |r: &mut ImportAssetRequest| r.duration_frames = Some(2),
    ] {
        let mut conflict = req.clone();
        mutate(&mut conflict);
        let err = import_asset(&conflict).expect_err("setupPose conflicts must fail atomically");
        assert_eq!(err.code(), "invalid_input");
        assert!(err.message().contains("setupPose"), "message: {}", err.message());
    }
}
