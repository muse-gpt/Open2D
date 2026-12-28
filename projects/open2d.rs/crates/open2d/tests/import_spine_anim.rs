//! Acceptance tests for Spine constraint solving and timeline baking (A0/A1):
//! IK + transform constraints, shear / non-uniform scale rest affines, mesh FFD
//! deform keys, slot alpha tracks and dynamic draw order.

use std::collections::BTreeMap;

use open2d::import::{ImportAssetRequest, encode_base64, import_asset};
use open2d::skeleton::evaluate_skeleton_at;
use open2d::{Element, LayerDeformer, render_frame};
use serde_json::{Value, json};

fn make_png_page(w: u32, h: u32) -> Vec<u8> {
    let mut rgba = vec![0_u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            if x < w / 2 {
                rgba[idx..idx + 4].copy_from_slice(&[230, 30, 30, 255]);
            } else {
                rgba[idx..idx + 4].copy_from_slice(&[30, 40, 230, 255]);
            }
        }
    }
    data_binary_png::encode_png(w, h, &rgba).expect("encode png")
}

fn atlas_text() -> &'static str {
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
  bounds: 0, 0, 16, 16
"
}

fn rig_json() -> Value {
    json!({
        "skeleton": { "spine": "4.1.24", "x": -100, "y": -100, "width": 200, "height": 200, "fps": 30 },
        "bones": [
            { "name": "root" },
            { "name": "upper", "parent": "root", "length": 50 },
            { "name": "lower", "parent": "upper", "x": 50, "length": 50 },
            { "name": "target", "parent": "root", "x": 50, "y": 60 },
            { "name": "target2", "parent": "root", "x": 25, "y": 40 },
            { "name": "follower", "parent": "root", "x": 0, "y": 30 },
            { "name": "sheared", "parent": "root", "x": -40, "y": 0, "shearX": 25, "scaleX": 1.5, "scaleY": 0.7 }
        ],
        "ik": [
            { "name": "armIk", "order": 1, "bones": ["upper", "lower"], "target": "target", "bendPositive": true, "mix": 1 }
        ],
        "transform": [
            { "name": "follow", "order": 2, "bones": ["follower"], "target": "target2", "mixRotate": 1, "mixX": 1, "mixY": 1, "mixScaleX": 0, "mixScaleY": 0, "mixShearY": 0 }
        ],
        "slots": [
            { "name": "slotMesh", "bone": "upper", "attachment": "mMesh" },
            { "name": "slotQuad", "bone": "root", "attachment": "q" },
            { "name": "slotTop", "bone": "root", "attachment": "t", "color": "ffffffff" }
        ],
        "skins": [
            {
                "name": "default",
                "attachments": {
                    "slotMesh": {
                        "mMesh": {
                            "type": "mesh",
                            "path": "meshTex",
                            "width": 16,
                            "height": 16,
                            "vertexCount": 4,
                            "uvs": [0, 0, 1, 0, 1, 1, 0, 1],
                            "triangles": [0, 1, 2, 0, 2, 3],
                            "vertices": [-8, -8, 8, -8, 8, 8, -8, 8],
                            "hull": 4
                        }
                    },
                    "slotQuad": {
                        "q": { "type": "region", "path": "quad", "width": 16, "height": 16 },
                        "qAlt": { "type": "region", "path": "quadAlt", "width": 16, "height": 16, "x": 20 }
                    },
                    "slotTop": {
                        "t": { "type": "region", "path": "quad", "width": 16, "height": 16, "x": 0, "y": 24 }
                    }
                }
            }
        ],
        "animations": {
            "act": {
                "bones": {
                    "target": {
                        "translate": [
                            { "time": 0, "x": 0, "y": 0 },
                            { "time": 0.5, "x": 40, "y": -60 }
                        ]
                    },
                    "sheared": {
                        "scale": [
                            { "time": 0, "x": 1, "y": 1 },
                            { "time": 0.5, "x": 2, "y": 0.5 }
                        ],
                        "shear": [
                            { "time": 0, "x": 0, "y": 0 },
                            { "time": 0.5, "x": 30, "y": 10 }
                        ]
                    }
                },
                "slots": {
                    "slotMesh": {
                        "alpha": [
                            { "time": 0, "value": 1 },
                            { "time": 0.5, "value": 0.25 }
                        ]
                    },
                    "slotQuad": {
                        "attachment": [
                            { "time": 0, "name": "q" },
                            { "time": 0.25, "name": "qAlt" }
                        ]
                    }
                },
                "attachments": {
                    "default": {
                        "slotMesh": {
                            "mMesh": {
                                "deform": [
                                    { "time": 0, "offset": 4, "vertices": [0, 0] },
                                    { "time": 0.5, "offset": 4, "vertices": [6, 4] }
                                ]
                            }
                        }
                    }
                },
                "drawOrder": [
                    { "time": 0, "offsets": [{ "slot": "slotQuad", "offset": -1 }] },
                    { "time": 0.5 }
                ]
            }
        }
    })
}

fn import_rig(val: &Value, fps: u32, frames: u32) -> open2d::import::ImportAssetResult {
    let text = serde_json::to_string(val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("rig.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        animation: Some("act".to_owned()),
        width: Some(200),
        height: Some(200),
        fps: Some(fps),
        duration_frames: Some(frames),
        ..ImportAssetRequest::default()
    };
    import_asset(&req).expect("spine import")
}

fn loss_codes(res: &open2d::import::ImportAssetResult) -> Vec<String> {
    res.report.losses.iter().map(|l| l.code.clone()).collect()
}

#[test]
fn spine_constraints_deform_alpha_and_draw_order_are_baked() {
    let res = import_rig(&rig_json(), 30, 20);
    let losses = loss_codes(&res);
    for code in [
        "spine-constraints-not-solved",
        "transform-mode-inherit",
        "negative-scale-reflection",
        "shear-unsupported",
        "non-uniform-scale",
        "non-uniform-scale-timeline",
        "shear-timeline",
        "inherit-timeline",
        "slot-color-timeline",
        "draw-order-static",
        "deform-timeline-unmapped",
    ] {
        assert!(!losses.iter().any(|l| l == code), "constant/now-supported loss `{code}` must be gone: {losses:?}");
    }
    let comp = &res.project.components[0];
    let skel = comp.skeleton.as_ref().expect("skeleton");
    assert_eq!(skel.bones.len(), 7);
    // 20 frames baked from the 0.5s animation plus held tail.
    assert_eq!(skel.pose_keys.len(), 20, "pose keys: {}", skel.pose_keys.len());
    assert!(skel.pose_keys.iter().any(|k| k.name.as_deref() == Some("act")));

    // Shear + non-uniform setup scale cannot be represented by Transform alone.
    let sheared = skel.bones.iter().find(|b| b.id == "sheared").expect("sheared bone");
    assert!(sheared.rest_affine.is_some(), "sheared rest bone carries a local affine");
    assert!(skel.bones.iter().find(|b| b.id == "follower").expect("follower").rest_affine.is_none());
    // Shear/scale timeline reaches the baked pose affines.
    let late = skel.pose_keys.iter().rev().find(|k| k.frame == 18).expect("frame 18 pose key");
    assert!(late.local_affines.contains_key("sheared"), "sheared affine at frame 18: {:?}", late.local_affines.keys().collect::<Vec<_>>());
    let aff = late.local_affines["sheared"];
    // Spine 4.1: scale timelines multiply setup scale, shear timelines add to setup shear.
    // Final keys: scaleX = 1.5 * 2 = 3.0, scaleY = 0.7 * 0.5 = 0.35, shearX = 25 + 30 = 55, shearY = 0 + 10 = 10.
    // Open2D affine is J * W * J: a = A, b = -C, c = -B, d = D with
    // A = cos(rot+shearX)*scaleX, B = cos(rot+90+shearY)*scaleY, C = sin(rot+shearX)*scaleX, D = sin(rot+90+shearY)*scaleY.
    let (sx_final, sy_final) = (3.0_f32, 0.35_f32);
    let shx = 55.0_f32.to_radians();
    let shy = 100.0_f32.to_radians();
    let want = [
        sx_final * shx.cos(),
        -sx_final * shx.sin(),
        -sy_final * shy.cos(),
        sy_final * shy.sin(),
    ];
    for (i, (got, expect)) in aff[..4].iter().zip(want.iter()).enumerate() {
        assert!((got - expect).abs() < 1e-3, "aff[{i}] = {got}, want {expect} (full {:?})", &aff[..4]);
    }

    // IK: lower tip reaches the target bone's world position on every evaluated frame.
    let distance = |a: [f32; 2], b: [f32; 2]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
    let mut tip_positions = Vec::new();
    for frame in [0_u32, 7, 15, 19] {
        let (_, evaluated, _) = evaluate_skeleton_at(skel, frame).expect("evaluate skeleton");
        let upper_origin = evaluated.bone("upper").unwrap().world_affine().apply([0.0, 0.0]);
        let target_origin = evaluated.bone("target").unwrap().world_affine().apply([0.0, 0.0]);
        let tip = evaluated.bone("lower").unwrap().world_affine().apply([50.0, 0.0]);
        let reach = distance(tip, upper_origin);
        let want = distance(target_origin, upper_origin);
        assert!((reach - want).abs() < 0.05, "frame {frame}: IK reach {reach} vs target distance {want}");
        // Transform constraint: follower world origin tracks target2 world origin.
        let follower_origin = evaluated.bone("follower").unwrap().world_affine().apply([0.0, 0.0]);
        let t2 = evaluated.bone("target2").unwrap().world_affine().apply([0.0, 0.0]);
        assert!(distance(follower_origin, t2) < 0.05, "frame {frame}: follower {follower_origin:?} vs target2 {t2:?}");
        tip_positions.push(tip);
    }
    assert!(distance(tip_positions[0], tip_positions[2]) > 5.0, "IK tip moves as the target animates: {tip_positions:?}");
    assert!(distance(tip_positions[2], tip_positions[3]) < 1e-3, "IK holds after the last target key");

    // Layers: slotQuad two attachments + slotMesh + slotTop.
    assert_eq!(comp.layers.len(), 4, "layers: {:?}", comp.layers.iter().map(|l| (&l.id, l.order)).collect::<Vec<_>>());
    let mesh_layer = comp.layers.iter().find(|l| l.id.contains("slotMesh")).expect("mesh layer");
    assert_eq!(mesh_layer.deformers.len(), 3, "Mesh + Deform + Skin; got {:?}", mesh_layer.deformers.len());
    let deform_keys = match &mesh_layer.deformers[1] {
        LayerDeformer::Deform { keys } => keys,
        other => panic!("expected deform deformer, got {other:?}"),
    };
    assert!(!deform_keys.is_empty(), "mesh deform keys baked");
    let last_deform = deform_keys.last().unwrap();
    assert_eq!(last_deform.offsets.len(), 4);
    // Deform offsets live in the same rest-bone working frame as the imported mesh vertices:
    // Spine mesh-local (6, 4) y-flipped into Open2D then mapped through the slot bone's rest pose
    // (the setup IK bends `upper`, and mesh vertices + offsets share that rest frame).
    let upper_rest = skel.bones.iter().find(|b| b.id == "upper").unwrap().rest.to_affine();
    let want_offset = upper_rest.apply([6.0, -4.0]);
    let got = last_deform.offsets[2];
    assert!((got[0] - want_offset[0]).abs() < 1e-3 && (got[1] - want_offset[1]).abs() < 1e-3, "vertex 2 offset {got:?}, want {want_offset:?}");

    // Slot alpha keys on the mesh layer descend from 1.0 towards 0.25.
    assert!(mesh_layer.opacity_keys.len() >= 2, "opacity keys: {:?}", mesh_layer.opacity_keys);
    let first_alpha = mesh_layer.opacity_keys.first().unwrap().opacity;
    let last_alpha = mesh_layer.opacity_keys.last().unwrap().opacity;
    assert!((first_alpha - 1.0).abs() < 1e-3, "first alpha {first_alpha}");
    assert!((last_alpha - 0.25).abs() < 1e-3, "last alpha {last_alpha}");

    // Draw order: slotQuad moves before slotMesh at frame 0, restored at frame 15.
    let quad_layers: Vec<_> = comp.layers.iter().filter(|l| l.name.starts_with("slotQuad")).collect();
    assert_eq!(quad_layers.len(), 2);
    for layer in &quad_layers {
        assert!(!layer.order_keys.is_empty(), "quad layer carries dynamic order keys");
        let at0 = layer.order_keys.iter().rev().find(|k| k.frame <= 0).map(|k| k.order);
        let at15 = layer.order_keys.iter().rev().find(|k| k.frame <= 15).map(|k| k.order);
        assert!(at0.is_some() && at15.is_some(), "order keys cover frame 0 and 15: {:?}", layer.order_keys);
        assert_ne!(at0, at15, "draw order swaps back when the override ends");
    }
    let mesh_rank0 = mesh_layer.order_keys.iter().rev().find(|k| k.frame <= 0).map(|k| k.order).unwrap_or(mesh_layer.order);
    let quad_rank0 = quad_layers[0].order_keys.iter().rev().find(|k| k.frame <= 0).unwrap().order;
    assert!(quad_rank0 < mesh_rank0, "frame 0: slotQuad ({quad_rank0}) draws before slotMesh ({mesh_rank0})");
    let quad_rank15 = quad_layers[0].order_keys.iter().rev().find(|k| k.frame <= 15).unwrap().order;
    let mesh_rank15 = mesh_layer.order_keys.iter().rev().find(|k| k.frame <= 15).map(|k| k.order).unwrap_or(mesh_layer.order);
    assert!(quad_rank15 > mesh_rank15, "frame 15: setup order restored, slotQuad ({quad_rank15}) after slotMesh ({mesh_rank15})");

    // Render sanity and roundtrip pixel identity.
    let f0 = render_frame(&res.project, 0).expect("render 0");
    let f15 = render_frame(&res.project, 15).expect("render 15");
    assert!(f0.pixels.chunks_exact(4).any(|p| p[3] > 200), "frame 0 paints opaque pixels");
    let f15_translucent = f15.pixels.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255);
    assert!(f15_translucent, "frame 15 slot alpha 0.25 yields translucent pixels from the mesh layer");
    assert_ne!(f0.pixels, f15.pixels);
    let reopened = open2d::Project::open(&res.project.save().unwrap()).expect("reopen");
    assert_eq!(render_frame(&reopened, 0).unwrap().pixels, f0.pixels);
    assert_eq!(render_frame(&reopened, 15).unwrap().pixels, f15.pixels);
}

#[test]
fn spine_slot_rgb_tint_is_baked_sampled_and_rendered() {
    let val = json!({
        "skeleton": { "spine": "4.1.24", "x": -32, "y": -32, "width": 64, "height": 64, "fps": 30 },
        "bones": [{ "name": "root" }],
        "slots": [{ "name": "s", "bone": "root", "attachment": "q", "color": "808080ff" }],
        "skins": [{
            "name": "default",
            "attachments": {
                "s": { "q": { "type": "region", "path": "quad", "width": 16, "height": 16 } }
            }
        }],
        "animations": {
            "act": {
                "slots": {
                    "s": {
                        "color": [
                            { "time": 0, "color": "ffffffff" },
                            { "time": 0.5, "color": "804020ff" }
                        ]
                    }
                }
            }
        }
    });
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("tint.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        animation: Some("act".to_owned()),
        width: Some(64),
        height: Some(64),
        fps: Some(30),
        duration_frames: Some(20),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("tint spine import");
    let losses = loss_codes(&res);
    assert!(!losses.iter().any(|l| l == "slot-rgb-tint-ignored"), "slot RGB tint is now represented: {losses:?}");
    assert!(!losses.iter().any(|l| l == "slot-dark-tint-ignored"), "single-color slot has no dark tint loss: {losses:?}");
    let comp = &res.project.components[0];
    let layer = comp.layers.iter().find(|l| l.id == "spine-s-q").expect("slot layer");
    assert!((layer.tint[0] - 128.0 / 255.0).abs() < 1e-3, "setup RGB tint baked statically: {:?}", layer.tint);
    assert!((layer.tint[1] - 128.0 / 255.0).abs() < 1e-3);
    assert!((layer.tint[2] - 128.0 / 255.0).abs() < 1e-3);
    assert!(layer.tint_keys.len() >= 2, "animated tint keys: {:?}", layer.tint_keys);
    assert_eq!(layer.tint_keys.first().unwrap().tint, [1.0, 1.0, 1.0]);
    let last_tint = layer.tint_keys.last().unwrap().tint;
    assert!((last_tint[0] - 0x80 as f32 / 255.0).abs() < 1e-3, "last tint {last_tint:?}");
    assert!((last_tint[1] - 0x40 as f32 / 255.0).abs() < 1e-3);
    assert!((last_tint[2] - 0x20 as f32 / 255.0).abs() < 1e-3);

    let table0 = open2d::evaluate(&res.project, 0).expect("evaluate frame 0");
    let draw0 = table0.layers.iter().find(|d| d.layer == "spine-s-q").expect("draw 0");
    assert_eq!(draw0.tint, [1.0, 1.0, 1.0]);
    let table15 = open2d::evaluate(&res.project, 15).expect("evaluate frame 15");
    let draw15 = table15.layers.iter().find(|d| d.layer == "spine-s-q").expect("draw 15");
    assert!((draw15.tint[0] - last_tint[0]).abs() < 1e-4);
    assert!((draw15.tint[1] - last_tint[1]).abs() < 1e-4);
    assert!((draw15.tint[2] - last_tint[2]).abs() < 1e-4);

    let f0 = render_frame(&res.project, 0).expect("render 0");
    let f15 = render_frame(&res.project, 15).expect("render 15");
    let idx = f0
        .pixels
        .chunks_exact(4)
        .position(|p| p[3] == 255 && p[0] > 200)
        .expect("opaque red pixel from the atlas left half");
    let p0 = &f0.pixels[idx * 4..idx * 4 + 4];
    let p15 = &f15.pixels[idx * 4..idx * 4 + 4];
    assert_eq!(p0, &[230, 30, 30, 255]);
    assert!((i32::from(p15[0]) - 115).abs() <= 1, "tinted red channel {p15:?}");
    assert!((i32::from(p15[1]) - 8).abs() <= 1, "tinted green channel {p15:?}");
    assert!((i32::from(p15[2]) - 4).abs() <= 1, "tinted blue channel {p15:?}");

    let reopened = open2d::Project::open(&res.project.save().unwrap()).expect("reopen tint project");
    assert_eq!(render_frame(&reopened, 15).unwrap().pixels, f15.pixels);
}

#[test]
fn spine_dual_color_dark_tint_baked_sampled_and_rendered() {
    let val = json!({
        "skeleton": { "spine": "4.2.43", "x": -32, "y": -32, "width": 64, "height": 64, "fps": 30 },
        "bones": [{ "name": "root" }],
        "slots": [{ "name": "s", "bone": "root", "attachment": "q", "color": "ffffffff", "dark": "ff0000" }],
        "skins": [{
            "name": "default",
            "attachments": {
                "s": { "q": { "type": "region", "path": "quad", "width": 16, "height": 16 } }
            }
        }],
        "animations": {
            "act": {
                "slots": {
                    "s": {
                        "twoColor": [
                            { "time": 0, "light": "ffffffff", "dark": "ff0000" },
                            { "time": 0.5, "light": "808080ff", "dark": "0000ff" }
                        ]
                    }
                }
            }
        }
    });
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("two-color.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        animation: Some("act".to_owned()),
        width: Some(64),
        height: Some(64),
        fps: Some(30),
        duration_frames: Some(20),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("two-color spine import");
    let losses = loss_codes(&res);
    assert!(!losses.iter().any(|l| l == "slot-dark-tint-ignored"), "two-color tint is represented, not lost: {losses:?}");
    assert!(
        res.report.notes.iter().any(|n| n.contains("Spine two-color tint") && n.contains("1 two-color timeline(s)")),
        "two-color note: {:?}",
        res.report.notes
    );
    let comp = &res.project.components[0];
    let layer = comp.layers.iter().find(|l| l.id == "spine-s-q").expect("slot layer");
    assert_eq!(layer.dark, [1.0, 0.0, 0.0], "setup dark endpoint baked statically");
    assert!(layer.dark_keys.len() >= 2, "animated dark keys: {:?}", layer.dark_keys);
    assert_eq!(layer.dark_keys.first().unwrap().dark, [1.0, 0.0, 0.0]);
    let last_dark = layer.dark_keys.last().unwrap().dark;
    assert_eq!(last_dark, [0.0, 0.0, 1.0]);
    assert!((layer.tint_keys.last().unwrap().tint[0] - 0x80 as f32 / 255.0).abs() < 1e-3);

    let table0 = open2d::evaluate(&res.project, 0).expect("evaluate frame 0");
    let draw0 = table0.layers.iter().find(|d| d.layer == "spine-s-q").expect("draw 0");
    assert_eq!(draw0.dark, [1.0, 0.0, 0.0]);
    let table15 = open2d::evaluate(&res.project, 15).expect("evaluate frame 15");
    let draw15 = table15.layers.iter().find(|d| d.layer == "spine-s-q").expect("draw 15");
    assert_eq!(draw15.dark, [0.0, 0.0, 1.0]);

    let f0 = render_frame(&res.project, 0).expect("render 0");
    let f15 = render_frame(&res.project, 15).expect("render 15");
    let idx = f0
        .pixels
        .chunks_exact(4)
        .position(|p| p[3] == 255 && p[0] > 200)
        .expect("opaque red pixel from the atlas left half");
    let p0 = &f0.pixels[idx * 4..idx * 4 + 4];
    let p15 = &f15.pixels[idx * 4..idx * 4 + 4];
    assert_eq!(p0, &[255, 30, 30, 255], "frame 0 light=white dark=red lifts red to full");
    assert!((i32::from(p15[0]) - 115).abs() <= 1, "two-color red channel {p15:?}");
    assert!((i32::from(p15[1]) - 15).abs() <= 1, "two-color green channel {p15:?}");
    assert!((i32::from(p15[2]) - 240).abs() <= 1, "two-color blue channel {p15:?}");

    let reopened = open2d::Project::open(&res.project.save().unwrap()).expect("reopen two-color project");
    assert_eq!(render_frame(&reopened, 15).unwrap().pixels, f15.pixels);
}

#[test]
fn spine_transient_deform_is_reported_as_note_not_loss() {
    let mut val = rig_json();
    // Displacement only exists between sampled frames 18 (0.6s) and 19 (0.6333s).
    val["animations"]["act"]["attachments"]["default"]["slotMesh"]["mMesh"]["deform"] = json!([
        { "time": 0.61, "offset": 4, "vertices": [9, 9] },
        { "time": 0.62, "offset": 4, "vertices": [0, 0] }
    ]);
    let res = import_rig(&val, 30, 20);
    let losses = loss_codes(&res);
    assert!(!losses.iter().any(|l| l == "deform-timeline-unmapped"), "static deform track is not a loss: {losses:?}");
    assert!(
        res.report.notes.iter().any(|n| n.contains("Spine FFD") && n.contains("no vertex displacement")),
        "notes explain the static deform track: {:?}",
        res.report.notes
    );
    let comp = &res.project.components[0];
    let mesh_layer = comp.layers.iter().find(|l| l.id.contains("slotMesh")).expect("mesh layer");
    assert_eq!(mesh_layer.deformers.len(), 2, "no empty deform deformer is emitted");
}

// ---------------------------------------------------------------------------
// A2: atlas region fallback resolution
// ---------------------------------------------------------------------------

fn region_rig_json() -> Value {
    json!({
        "skeleton": { "spine": "4.1.24", "x": 0, "y": 0, "width": 64, "height": 64, "fps": 30 },
        "bones": [{ "name": "root" }],
        "slots": [
            { "name": "s1", "bone": "root", "attachment": "r1" },
            { "name": "s2", "bone": "root", "attachment": "r2" }
        ],
        "skins": [{
            "name": "default",
            "attachments": {
                "s1": { "r1": { "type": "region", "path": "sub/quad", "width": 16, "height": 16 } },
                "s2": { "r2": { "type": "region", "path": "deep/meshTex", "width": 16, "height": 16 } }
            }
        }],
        "animations": { "idle": {} }
    })
}

fn import_with_atlas(val: &Value, atlas: &str, strict: bool) -> Result<open2d::import::ImportAssetResult, open2d::Open2dError> {
    let text = serde_json::to_string(val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas.as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("rig.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        strict,
        width: Some(64),
        height: Some(64),
        ..ImportAssetRequest::default()
    };
    import_asset(&req)
}

#[test]
fn spine_atlas_region_fallback_matches_unique_tail_or_path_suffix() {
    let atlas = "\
page.png
size: 32, 32
format: RGBA8888
filter: Linear, Linear
repeat: none
pma: false
quad
  bounds: 0, 0, 16, 16
pack/deep/meshTex
  bounds: 16, 0, 16, 16
";
    let res = import_with_atlas(&region_rig_json(), atlas, true).expect("strict import resolves fallback regions");
    let losses = loss_codes(&res);
    assert!(!losses.iter().any(|l| l == "placeholder-texture"), "fallback regions resolve, losses: {losses:?}");
    let comp = &res.project.components[0];
    assert_eq!(comp.layers.len(), 2);
    // Both attachments got real 16x16 crops from the atlas page, not 1x1 placeholders.
    let tex_assets: Vec<_> = res.project.assets.iter().filter(|a| a.id.starts_with("spine-tex-")).collect();
    assert_eq!(tex_assets.len(), 2, "one bitmap per resolved region");
    for asset in &tex_assets {
        assert_eq!((asset.width, asset.height), (16, 16), "asset {} is a real crop", asset.id);
        assert!(asset.rgba.len() == 16 * 16 * 4);
        assert!(asset.rgba.chunks_exact(4).any(|p| p[3] == 255), "crop has opaque pixels");
    }
}

#[test]
fn spine_atlas_ambiguous_basename_is_not_guessed() {
    let atlas = "\
page.png
size: 32, 32
format: RGBA8888
filter: Linear, Linear
repeat: none
pma: false
a/quad
  bounds: 0, 0, 16, 16
b/quad
  bounds: 16, 0, 16, 16
pack/deep/meshTex
  bounds: 16, 0, 16, 16
";
    let res = import_with_atlas(&region_rig_json(), atlas, false).expect("non-strict import continues with placeholder");
    let losses = loss_codes(&res);
    assert!(losses.iter().any(|l| l == "placeholder-texture"), "ambiguous `sub/quad` must not pick a/quad or b/quad: {losses:?}");
    // s1 is placeholder (1x1) while s2 still resolves uniquely.
    let comp = &res.project.components[0];
    assert_eq!(comp.layers.len(), 2);
    let s1_layer = comp.layers.iter().find(|l| l.name.starts_with("s1")).expect("s1 layer");
    let elem_id = s1_layer.frames.iter().find_map(|f| f.clone()).expect("s1 exposure");
    let s1_asset = comp
        .elements
        .iter()
        .find_map(|e| match e {
            Element::Bitmap { id, asset, .. } if *id == elem_id => Some(asset.clone()),
            _ => None,
        })
        .expect("s1 bitmap element");
    let asset = res.project.assets.iter().find(|a| a.id == s1_asset).expect("s1 asset");
    assert_eq!((asset.width, asset.height), (1, 1), "ambiguous region falls back to placeholder");
    assert!(res.project.assets.iter().any(|a| a.width == 16 && a.height == 16), "s2 still resolved");
    // Strict mode surfaces the ambiguity as an error instead of guessing.
    assert!(import_with_atlas(&region_rig_json(), atlas, true).is_err(), "strict import rejects ambiguous region");
}

#[test]
fn spine_slot_blend_modes_are_baked_and_rendered() {
    let val = json!({
        "skeleton": { "spine": "4.1.24", "x": -32, "y": -32, "width": 64, "height": 64, "fps": 30 },
        "bones": [{ "name": "root" }],
        "slots": [
            { "name": "base", "bone": "root", "attachment": "q" },
            { "name": "glow", "bone": "root", "attachment": "m", "blend": "additive" }
        ],
        "skins": [{
            "name": "default",
            "attachments": {
                "base": { "q": { "type": "region", "path": "quad", "width": 16, "height": 16 } },
                "glow": { "m": { "type": "region", "path": "meshTex", "width": 16, "height": 16 } }
            }
        }],
        "animations": { "idle": {} }
    });
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("blend.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        width: Some(64),
        height: Some(64),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("blend spine import");
    let losses = loss_codes(&res);
    assert!(!losses.iter().any(|l| l == "blend-mode-normalized"), "supported additive blend is not a loss: {losses:?}");
    let comp = &res.project.components[0];
    let base = comp.layers.iter().find(|l| l.id == "spine-base-q").expect("base layer");
    let glow = comp.layers.iter().find(|l| l.id == "spine-glow-m").expect("glow layer");
    assert_eq!(base.blend, "normal");
    assert_eq!(glow.blend, "add");
    assert!(res.report.notes.iter().any(|n| n.contains("Spine slot blend modes") && n.contains("1 layer(s) use add/multiply/screen")));

    let table = open2d::evaluate(&res.project, 0).expect("evaluate blend frame");
    assert_eq!(table.layers.iter().find(|d| d.layer == "spine-glow-m").unwrap().blend, "add");

    let frame = render_frame(&res.project, 0).expect("render blend frame");
    let pixel = |x: u32, y: u32| {
        let i = ((y * frame.width + x) * 4) as usize;
        [frame.pixels[i], frame.pixels[i + 1], frame.pixels[i + 2], frame.pixels[i + 3]]
    };
    let center = pixel(32, 32);
    assert_eq!(center, [255, 70, 255, 255], "red base + blue additive light sums to magenta at the overlap");
    assert_eq!(pixel(2, 2), [0, 0, 0, 0], "outside the quad stays transparent");

    let reopened = open2d::Project::open(&res.project.save().unwrap()).expect("reopen blend project");
    assert_eq!(render_frame(&reopened, 0).unwrap().pixels, frame.pixels);
}

#[test]
fn spine_unknown_slot_blend_is_reported_as_loss() {
    let val = json!({
        "skeleton": { "spine": "4.1.24", "x": -32, "y": -32, "width": 64, "height": 64, "fps": 30 },
        "bones": [{ "name": "root" }],
        "slots": [{ "name": "s", "bone": "root", "attachment": "q", "blend": "subtract" }],
        "skins": [{
            "name": "default",
            "attachments": { "s": { "q": { "type": "region", "path": "quad", "width": 16, "height": 16 } } }
        }],
        "animations": { "idle": {} }
    });
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("blend-unknown.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        width: Some(64),
        height: Some(64),
        strict: false,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("non-strict import continues");
    let losses = loss_codes(&res);
    assert!(losses.iter().any(|l| l == "blend-mode-normalized"), "unknown blend reported: {losses:?}");
    assert_eq!(res.project.components[0].layers[0].blend, "normal");
}

#[test]
fn spine_clipping_attachment_is_baked_as_stage_mask_and_rendered() {
    let val = json!({
        "skeleton": { "spine": "4.2.10", "x": -32, "y": -32, "width": 64, "height": 64, "fps": 30 },
        "bones": [
            { "name": "root" },
            { "name": "clipBone", "parent": "root" }
        ],
        "slots": [
            { "name": "clip", "bone": "clipBone", "attachment": "shape" },
            { "name": "base", "bone": "root", "attachment": "q" }
        ],
        "skins": [{
            "name": "default",
            "attachments": {
                "clip": { "shape": {
                    "type": "clipping", "end": "base", "vertexCount": 4,
                    "vertices": [-2, -2, 2, -2, 2, 2, -2, 2]
                } },
                "base": { "q": { "type": "region", "path": "quad", "width": 16, "height": 16 } }
            }
        }],
        "animations": {
            "slide": {
                "bones": { "clipBone": { "translate": [
                    { "time": 0, "x": 0, "y": 0 },
                    { "time": 1, "x": 4, "y": 0 }
                ] } }
            }
        }
    });
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("clip.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("clip.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        width: Some(64),
        height: Some(64),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("clipping spine import");
    let losses = loss_codes(&res);
    assert!(
        !losses.iter().any(|l| l == "spine-non-renderable-attachment" || l == "spine-clipping-invalid"),
        "active clipping is masked, not a skipped non-renderable loss: {losses:?}"
    );
    assert!(res.report.notes.iter().any(|n| n.contains("Spine clipping") && n.contains("1 active clipping attachment(s)") && n.contains("1 layer(s)")));
    let comp = &res.project.components[0];
    let base = comp.layers.iter().find(|l| l.id == "spine-base-q").expect("base layer");
    assert_eq!(base.mask_space, "stage");
    assert!(base.mask_keys.len() >= 2, "animated clipping polygon emits a mask track");
    let frame0_pts = &base.mask_keys.first().unwrap().points;
    let last_pts = &base.mask_keys.last().unwrap().points;
    let min_x = |pts: &[[f32; 2]]| pts.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
    let max_x = |pts: &[[f32; 2]]| pts.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
    assert!((min_x(frame0_pts) - 30.0).abs() < 0.01 && (max_x(frame0_pts) - 34.0).abs() < 0.01, "frame 0 clip x range {frame0_pts:?}");
    assert!((min_x(last_pts) - 34.0).abs() < 0.01 && (max_x(last_pts) - 38.0).abs() < 0.01, "last frame clip x range {last_pts:?}");
    let table0 = open2d::evaluate(&res.project, 0).expect("evaluate clip frame 0");
    let draw0 = table0.layers.iter().find(|d| d.layer == "spine-base-q").expect("base draw");
    assert_eq!(draw0.mask_space, "stage");
    assert!(matches!(draw0.mask, Some(open2d::Mask::Polygon { .. })));

    let alpha = |project: &open2d::Project, frame: u32, x: u32, y: u32| {
        let rendered = render_frame(project, frame).expect("render clip frame");
        let i = ((y * rendered.width + x) * 4 + 3) as usize;
        rendered.pixels[i]
    };
    assert_eq!(alpha(&res.project, 0, 31, 31), 255, "inside frame-0 clip polygon stays visible");
    assert_eq!(alpha(&res.project, 0, 35, 31), 0, "outside frame-0 clip polygon is masked");
    assert_eq!(alpha(&res.project, 30, 31, 31), 0, "clip moved right by frame 30");
    assert_eq!(alpha(&res.project, 30, 35, 31), 255, "frame-30 clip polygon reveals the right window");

    let reopened = open2d::Project::open(&res.project.save().unwrap()).expect("reopen clipping project");
    assert_eq!(
        render_frame(&reopened, 30).unwrap().pixels,
        render_frame(&res.project, 30).unwrap().pixels,
        "stage mask keys survive save/reopen"
    );
}

#[test]
fn spine_clipping_deform_timeline_moves_weighted_polygon_vertices() {
    let val = json!({
        "skeleton": { "spine": "4.2.10", "x": -32, "y": -32, "width": 64, "height": 64, "fps": 30 },
        "bones": [{ "name": "root" }],
        "slots": [
            { "name": "clip", "bone": "root", "attachment": "shape" },
            { "name": "base", "bone": "root", "attachment": "q" }
        ],
        "skins": [{
            "name": "default",
            "attachments": {
                "clip": { "shape": {
                    "type": "clipping", "end": "base", "vertexCount": 4,
                    "vertices": [1, 0, -2, -2, 1, 1, 0, 2, -2, 1, 1, 0, 2, 2, 1, 1, 0, -2, 2, 1]
                } },
                "base": { "q": { "type": "region", "path": "quad", "width": 16, "height": 16 } }
            }
        }],
        "animations": { "grow": { "attachments": { "default": { "clip": { "shape": {
            "deform": [{ "time": 0.5, "vertices": [4, 0, 4, 0, 4, 0, 4, 0] }]
        } } } } } }
    });
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("clip.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("clip-deform.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        animation: Some("grow".to_owned()),
        width: Some(64),
        height: Some(64),
        duration_frames: Some(24),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("clipping deform spine import");
    let losses = loss_codes(&res);
    assert!(!losses.iter().any(|l| l == "deform-timeline-unmapped" || l == "spine-clipping-invalid"), "clipping deform should resolve: {losses:?}");
    assert!(res.report.notes.iter().any(|n| n.contains("Spine clipping deform: 1 deform timeline(s)")), "clipping deform note: {:?}", res.report.notes);
    let base = res.project.components[0].layers.iter().find(|l| l.id == "spine-base-q").expect("base layer");
    assert_eq!(base.mask_space, "stage");
    let x_range = |pts: &[[f32; 2]]| {
        pts.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p[0]), hi.max(p[0])))
    };
    let before = base.mask_keys.first().expect("initial mask before deform");
    let after = base.mask_keys.iter().find(|k| k.frame == 15).expect("frame 15 mask with deform");
    let (lo0, hi0) = x_range(&before.points);
    let (lo1, hi1) = x_range(&after.points);
    assert!((lo0 - 30.0).abs() < 0.01 && (hi0 - 34.0).abs() < 0.01, "pre-deform x range {lo0}..{hi0}");
    assert!((lo1 - 34.0).abs() < 0.01 && (hi1 - 38.0).abs() < 0.01, "post-deform x range {lo1}..{hi1}");
    let alpha = |frame: u32, x: u32, y: u32| {
        let rendered = render_frame(&res.project, frame).expect("render clipping deform frame");
        rendered.pixels[((y * rendered.width + x) * 4 + 3) as usize]
    };
    assert_eq!(alpha(0, 31, 31), 255, "pre-deform clip covers left pixel");
    assert_eq!(alpha(0, 35, 31), 0, "pre-deform clip excludes right pixel");
    assert_eq!(alpha(20, 31, 31), 0, "deformed clip shifted off left pixel");
    assert_eq!(alpha(20, 35, 31), 255, "deformed clip reveals shifted right pixel");
    let reopened = open2d::Project::open(&res.project.save().unwrap()).expect("reopen clipping deform project");
    assert_eq!(render_frame(&reopened, 20).unwrap().pixels, render_frame(&res.project, 20).unwrap().pixels);
}

#[test]
fn spine_all_animations_zero_resets_deform_at_clip_boundary() {
    let mut val = rig_json();
    val["animations"]["idle"] = json!({});
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("deform-clips.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        all_animations: true,
        width: Some(200),
        height: Some(200),
        fps: Some(30),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("multi-animation deform spine import");
    let comp = &res.project.components[0];
    assert_eq!(comp.labels.iter().map(|l| (l.name.as_str(), l.frame)).collect::<Vec<_>>(), vec![("act", 0), ("idle", 16)]);
    assert_eq!(res.project.duration_frames, 17, "act 16 frames + empty idle 1 frame");
    let mesh_layer = comp.layers.iter().find(|l| l.id.contains("slotMesh")).expect("mesh layer");
    let keys = mesh_layer.deformers.iter().find_map(|d| match d {
        LayerDeformer::Deform { keys } => Some(keys),
        _ => None,
    }).expect("deform keys");
    let before = keys.iter().find(|k| k.frame == 15).expect("act final deform key at frame 15");
    assert!(before.offsets.iter().any(|o| o[0].abs() > 1e-4 || o[1].abs() > 1e-4), "act deforms before idle starts");
    let reset = keys.iter().find(|k| k.frame == 16).expect("zero reset key at idle clip start");
    assert!(reset.offsets.iter().all(|o| o[0].abs() < 1e-5 && o[1].abs() < 1e-5), "idle clip restores undeformed mesh: {:?}", reset.offsets);
}

#[test]
fn spine_multi_animation_clips_labels_runtime_switch_and_events() {
    let val = json!({
        "skeleton": { "spine": "4.1.24", "x": -32, "y": -32, "width": 64, "height": 64, "fps": 10 },
        "bones": [{ "name": "root" }, { "name": "moving", "parent": "root" }],
        "slots": [{ "name": "s", "bone": "moving", "attachment": "q" }],
        "skins": [{
            "name": "default",
            "attachments": {
                "s": {
                    "q": { "type": "region", "path": "quad", "width": 16, "height": 16 },
                    "qAlt": { "type": "region", "path": "quadAlt", "width": 16, "height": 16 }
                }
            }
        }],
        "animations": {
            "stand": {
                "bones": { "moving": { "translate": [{ "time": 0, "x": 0, "y": 0 }, { "time": 0.2, "x": 0, "y": 0 }] } }
            },
            "wave": {
                "bones": { "moving": { "translate": [{ "time": 0, "x": 30, "y": 0 }, { "time": 0.2, "x": 30, "y": 0 }] } },
                "slots": { "s": { "attachment": [{ "time": 0, "name": "qAlt" }] } },
                "events": [{ "time": 0.1, "name": "hit" }]
            },
            "crouch": {
                "bones": { "moving": { "translate": [{ "time": 0, "x": -30, "y": 0 }, { "time": 0.2, "x": -30, "y": 0 }] } },
                "events": [{ "time": 0.1, "name": "hit" }]
            }
        }
    });
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("multi.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        all_animations: true,
        width: Some(64),
        height: Some(64),
        fps: Some(10),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("multi-animation spine import");
    assert_eq!(res.project.duration_frames, 9, "3 clips x (ceil(0.2s*10fps)+1) = 9 frames");
    assert_eq!(res.report.achieved_level, "F4");
    let comp = &res.project.components[0];
    assert_eq!(
        comp.labels.iter().map(|l| (l.name.as_str(), l.frame)).collect::<Vec<_>>(),
        vec![("crouch", 0), ("stand", 3), ("wave", 6)]
    );
    let label_frame = |name: &str| comp.labels.iter().find(|l| l.name == name).expect(name).frame;
    let (crouch_f, stand_f, wave_f) = (label_frame("crouch"), label_frame("stand"), label_frame("wave"));
    assert_eq!((crouch_f, stand_f, wave_f), (0, 3, 6));
    assert!(res.report.animations.iter().all(|a| a.imported), "all clips marked imported: {:?}", res.report.animations);
    let skel = comp.skeleton.as_ref().expect("skeleton");
    assert_eq!(skel.pose_keys.len(), 9);
    let named: Vec<(u32, &str)> = skel.pose_keys.iter().filter_map(|k| Some((k.frame, k.name.as_deref()?))).collect();
    assert_eq!(named, vec![(0, "crouch"), (3, "stand"), (6, "wave")]);
    assert_eq!(comp.events.len(), 2, "events from both clips kept: {:?}", comp.events);
    assert_eq!(comp.events.iter().map(|e| (e.frame, e.id.as_str())).collect::<Vec<_>>(), vec![(1, "spine-ev-0-0"), (7, "spine-ev-2-0")]);
    assert_ne!(comp.events[0].id, comp.events[1].id, "same-named source events stay distinct across clips");

    // All three clips render differently: stand at x=0, wave shifted +30 with qAlt, crouch shifted -30.
    let render_at = |f: u32| render_frame(&res.project, f).unwrap();
    let (f_crouch, f_stand, f_wave) = (render_at(crouch_f), render_at(stand_f), render_at(wave_f));
    assert_ne!(f_stand.pixels, f_wave.pixels);
    assert_ne!(f_stand.pixels, f_crouch.pixels);
    let opaque_count = |frame: &open2d::render::Frame| frame.pixels.chunks_exact(4).filter(|p| p[3] > 0).count();
    assert!(opaque_count(&f_stand) > 100 && opaque_count(&f_wave) > 100 && opaque_count(&f_crouch) > 100);

    let package = res.project.publish();
    let mut runtime = open2d::runtime::RuntimeState::from_package(&package).unwrap();
    let table_wave = runtime.play_label(&package, "wave").expect("play wave label");
    assert_eq!(runtime.frame(&package), wave_f);
    assert_eq!(runtime.cycle(&package), 0);
    assert_eq!(runtime.clip.as_ref().map(|c| (c.start, c.end, c.label.as_str())), Some((wave_f, wave_f + 3, "wave")));
    assert!(!table_wave.layers.is_empty());
    // Clip loops inside [wave_f, wave_f+3): cursor at wave_f+4 wraps to wave_f+1 on cycle 1.
    let _ = runtime.advance(&package, f64::from(wave_f + 4)).unwrap();
    assert_eq!(runtime.frame(&package), wave_f + 1, "clip wraps inside its own range");
    assert_eq!(runtime.cycle(&package), 1);
    let _ = runtime.advance(&package, f64::from(wave_f + 5)).unwrap();
    assert_eq!(runtime.frame(&package), wave_f + 2);
    let _ = runtime.advance(&package, f64::from(wave_f + 6)).unwrap();
    assert_eq!(runtime.frame(&package), wave_f, "clip seam returns to clip start, not whole timeline start");
    // Switching clips resets cursor and phase without clearing the log.
    let _ = runtime.play_label(&package, "crouch").unwrap();
    assert_eq!(runtime.frame(&package), crouch_f);
    let emitted = runtime.advance(&package, f64::from(crouch_f + 4)).unwrap();
    assert!(emitted.iter().any(|e| e.name == "hit" && e.at == 1.0), "crouch event at global frame 1: {emitted:?}");
    assert!(emitted.iter().all(|e| e.name == "hit"));
    let _ = runtime.clear_clip(&package).unwrap();
    assert!(runtime.clip.is_none());
    assert!(runtime.play_label(&package, "missing").is_err());
    // durationFrames + allAnimations is rejected rather than silently truncating one clip.
    let bad = ImportAssetRequest { all_animations: true, duration_frames: Some(2), ..req.clone() };
    assert!(import_asset(&bad).is_err());
}

#[test]
fn spine_region_uv_origin_maps_texture_top_to_quad_top_and_renders_upright() {
    // The region's 16x16 atlas crop has red on top, blue on bottom (page is 32x32).
    let mut rgba = vec![0_u8; 32 * 32 * 4];
    for y in 0..32_u32 {
        for x in 0..32_u32 {
            let idx = ((y * 32 + x) * 4) as usize;
            let color = if x < 16 && y < 16 {
                if y < 8 { [230, 30, 30, 255] } else { [30, 40, 230, 255] }
            } else {
                [0, 0, 0, 0]
            };
            rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }
    let val = json!({
        "skeleton": { "spine": "4.1.24", "x": -32, "y": -32, "width": 64, "height": 64, "fps": 30 },
        "bones": [{ "name": "root" }],
        "slots": [{ "name": "s", "bone": "root", "attachment": "q" }],
        "skins": [{ "name": "default", "attachments": { "s": { "q": { "type": "region", "path": "quad", "width": 16, "height": 16 } } } }],
        "animations": { "act": {} }
    });
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&data_binary_png::encode_png(32, 32, &rgba).unwrap()));
    let req = ImportAssetRequest {
        name: Some("region-uv.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        animation: Some("act".to_owned()),
        width: Some(64),
        height: Some(64),
        fps: Some(30),
        duration_frames: Some(1),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("region UV spine import");
    let layer = res.project.components[0].layers.iter().find(|l| l.id == "spine-s-q").expect("region layer");
    let mesh = layer.deformers.iter().find_map(|d| match d { LayerDeformer::Mesh { mesh, .. } => Some(mesh), _ => None }).expect("region mesh");
    assert_eq!(mesh.vertices.iter().map(|v| v.uv).collect::<Vec<_>>(), vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]], "bottom edge maps to v=1, top edge to v=0");
    let frame = render_frame(&res.project, 0).expect("render region frame");
    let mut min_x = u32::MAX;
    let mut max_x = 0_u32;
    let mut min_y = u32::MAX;
    let mut max_y = 0_u32;
    for (i, p) in frame.pixels.chunks_exact(4).enumerate() {
        if p[3] == 255 {
            let x = i as u32 % frame.width;
            let y = i as u32 / frame.width;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }
    assert!(min_x <= max_x && min_y <= max_y, "region renders opaque pixels");
    let center_x = (min_x + max_x) / 2;
    let pixel = |x: u32, y: u32| {
        let i = ((y * frame.width + x) * 4) as usize;
        [frame.pixels[i], frame.pixels[i + 1], frame.pixels[i + 2], frame.pixels[i + 3]]
    };
    assert_eq!(pixel(center_x, min_y + 2), [230, 30, 30, 255], "top of the quad samples the red top of the region texture");
    assert_eq!(pixel(center_x, max_y - 2), [30, 40, 230, 255], "bottom of the quad samples the blue bottom of the region texture");
}

#[test]
fn spine_38_legacy_deform_ffd_respects_selected_skin() {
    let mesh = json!({
        "type": "mesh",
        "path": "meshTex",
        "width": 16,
        "height": 16,
        "vertexCount": 4,
        "uvs": [0, 0, 1, 0, 1, 1, 0, 1],
        "triangles": [0, 1, 2, 0, 2, 3],
        "vertices": [-8, -8, 8, -8, 8, 8, -8, 8],
        "hull": 4
    });
    let val = json!({
        "skeleton": { "spine": "3.8.75", "x": -100, "y": -100, "width": 200, "height": 200, "fps": 30 },
        "bones": [{ "name": "root" }],
        "slots": [{ "name": "slotMesh", "bone": "root", "attachment": "mMesh" }],
        "skins": {
            "default": {},
            "00": { "slotMesh": { "mMesh": mesh.clone() } },
            "01": { "slotMesh": { "mMesh": mesh } }
        },
        "animations": {
            "act": {
                "deform": {
                    "00": { "slotMesh": { "mMesh": [
                        { "time": 0, "offset": 4, "vertices": [0, 0] },
                        { "time": 0.5, "offset": 4, "vertices": [40, 40] }
                    ] } },
                    "01": { "slotMesh": { "mMesh": [
                        { "time": 0, "offset": 4, "vertices": [0, 0] },
                        { "time": 0.5, "offset": 4, "vertices": [4, 2] }
                    ] } }
                }
            }
        }
    });
    let text = serde_json::to_string(&val).unwrap();
    let mut resources = BTreeMap::new();
    resources.insert("rig.atlas".to_owned(), encode_base64(atlas_text().as_bytes()));
    resources.insert("page.png".to_owned(), encode_base64(&make_png_page(32, 32)));
    let req = ImportAssetRequest {
        name: Some("legacy-deform.json".to_owned()),
        bytes_base64: Some(encode_base64(text.as_bytes())),
        resources_base64: resources,
        skin: Some("01".to_owned()),
        animation: Some("act".to_owned()),
        width: Some(200),
        height: Some(200),
        fps: Some(10),
        duration_frames: Some(6),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("3.8 legacy deform import");
    let losses = loss_codes(&res);
    assert!(!losses.iter().any(|l| l == "deform-timeline-unmapped"), "legacy deform must resolve: {losses:?}");
    assert!(
        res.report.notes.iter().any(|n| n.contains("Spine FFD: 1 mesh deform track")),
        "expected one baked legacy FFD track: {:?}",
        res.report.notes
    );
    let comp = &res.project.components[0];
    let layer = comp.layers.iter().find(|l| l.id.contains("slotMesh")).expect("mesh layer");
    let keys = layer.deformers.iter().find_map(|d| match d {
        LayerDeformer::Deform { keys } => Some(keys),
        _ => None,
    }).expect("legacy deform deformer");
    let last = keys.last().expect("deform keys");
    assert_eq!(last.frame, 5, "0.5s animation sampled to frame 5 at 10 fps");
    // Selected skin 01 has [4, 2] (not skin 00's [40, 40]); Spine y-down maps to Open2D y-up.
    let got = last.offsets[2];
    assert!((got[0] - 4.0).abs() < 1e-3 && (got[1] + 2.0).abs() < 1e-3, "selected-skin deform offset {got:?}");
}
