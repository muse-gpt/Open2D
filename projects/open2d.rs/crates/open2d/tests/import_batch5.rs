#![recursion_limit = "512"]

use open2d::import::{ImportAssetRequest, encode_base64, import_asset, probe_asset};
use open2d::render_frame;
use serde_json::{Value, json};

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    if data.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    } else {
        let chunks: Vec<&[u8]> = data.chunks(65535).collect();
        for (i, ch) in chunks.iter().enumerate() {
            let last = i + 1 == chunks.len();
            out.push(if last { 1 } else { 0 });
            let len = ch.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(ch);
        }
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn gzip_store(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 0x08, 0, 0, 0, 0, 0, 0, 3];
    if data.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    } else {
        let chunks: Vec<&[u8]> = data.chunks(65535).collect();
        for (i, ch) in chunks.iter().enumerate() {
            let last = i + 1 == chunks.len();
            out.push(if last { 1 } else { 0 });
            let len = ch.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(ch);
        }
    }
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

fn png_chunk(ctype: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(ctype);
    out.extend_from_slice(data);
    let mut cdata = ctype.to_vec();
    cdata.extend_from_slice(data);
    out.extend_from_slice(&crc32(&cdata).to_be_bytes());
    out
}

fn solid_rgba(w: u32, h: u32, c: [u8; 4]) -> Vec<u8> {
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..w * h {
        v.extend_from_slice(&c);
    }
    v
}

fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w * (h * 4 + 1)) as usize);
    for y in 0..h {
        raw.push(0);
        let off = (y * w * 4) as usize;
        raw.extend_from_slice(&rgba[off..off + (w * 4) as usize]);
    }
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &zlib_store(&raw)));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    let mut offsets = Vec::new();
    for (name, data) in entries {
        let off = out.len() as u32;
        offsets.push(off);
        let crc = crc32(data);
        let nlen = name.len() as u16;
        let len = data.len() as u32;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
    }
    let cd_start = out.len() as u32;
    for (i, (name, data)) in entries.iter().enumerate() {
        let crc = crc32(data);
        let nlen = name.len() as u16;
        let len = data.len() as u32;
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&nlen.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offsets[i].to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn req_bytes(bytes: &[u8], name: &str, resources: &[(&str, &[u8])], strict: bool) -> ImportAssetRequest {
    ImportAssetRequest {
        name: Some(name.to_owned()),
        bytes_base64: Some(encode_base64(bytes)),
        resources_base64: resources.iter().map(|(k, v)| ((*k).to_owned(), encode_base64(v))).collect(),
        strict,
        ..ImportAssetRequest::default()
    }
}

fn px(frame: &open2d::render::Frame, x: u32, y: u32) -> [u8; 4] {
    let o = ((y * frame.width + x) * 4) as usize;
    [frame.pixels[o], frame.pixels[o + 1], frame.pixels[o + 2], frame.pixels[o + 3]]
}

fn near(a: [u8; 4], b: [u8; 4], tol: i32) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| (i32::from(*x) - i32::from(*y)).abs() <= tol)
}

// ---------------------------------------------------------------------------
// Aseprite JSON
// ---------------------------------------------------------------------------

fn aseprite_fixture() -> (Value, Vec<u8>) {
    let mut sheet = solid_rgba(8, 8, [0, 0, 0, 0]);
    let set = |buf: &mut [u8], x0: u32, y0: u32, c: [u8; 4]| {
        for y in y0..y0 + 4 {
            for x in x0..x0 + 4 {
                let o = ((y * 8 + x) * 4) as usize;
                buf[o..o + 4].copy_from_slice(&c);
            }
        }
    };
    set(&mut sheet, 0, 0, [255, 0, 0, 255]);
    set(&mut sheet, 4, 0, [0, 255, 0, 255]);
    set(&mut sheet, 0, 4, [0, 0, 255, 255]);
    set(&mut sheet, 4, 4, [255, 255, 0, 255]);
    let png = encode_png(8, 8, &sheet);
    let doc = json!({
        "frames": [
            {"filename":"a","frame":{"x":0,"y":0,"w":4,"h":4},"rotated":false,"trimmed":false,
             "spriteSourceSize":{"x":2,"y":1,"w":4,"h":4},"sourceSize":{"w":8,"h":8},"duration":100},
            {"filename":"b","frame":{"x":4,"y":0,"w":4,"h":4},"rotated":false,"trimmed":false,
             "spriteSourceSize":{"x":2,"y":1,"w":4,"h":4},"sourceSize":{"w":8,"h":8},"duration":100}
        ],
        "meta": {
            "app": "https://www.aseprite.org/", "version": "1.3.10", "image": "sheet.png",
            "format": "RGBA8888", "size": {"w": 8, "h": 8},
            "frameTags": [
                {"name":"blink","from":0,"to":1,"direction":"forward"},
                {"name":"ping","from":0,"to":1,"direction":"pingpong"}
            ]
        }
    });
    (doc, png)
}

#[test]
fn aseprite_json_sheet_frames_trim_tags_and_strict() {
    let (doc, png) = aseprite_fixture();
    let bytes = serde_json::to_vec(&doc).unwrap();
    let probe = probe_asset(&req_bytes(&bytes, "sprite.json", &[("sheet.png", &png)], false)).unwrap();
    assert_eq!(probe.format, "aseprite-json");
    assert_eq!(probe.format_version, "1.3.10");

    let res = import_asset(&req_bytes(&bytes, "sprite.json", &[("sheet.png", &png)], false)).unwrap();
    assert_eq!(res.report.format, "aseprite-json");
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.report.layers_created, 1);
    assert_eq!(res.report.assets_created, 2);
    assert_eq!(res.project.fps, 10, "100ms frame duration schedules at 10 fps");
    assert_eq!(res.project.duration_frames, 2);
    assert!(res.report.animations.iter().any(|a| a.name == "blink" && a.imported));
    assert!(res.report.animations.iter().any(|a| a.name == "ping" && !a.imported));
    let root = res.project.components.iter().find(|c| c.id == res.project.root).unwrap();
    assert!(root.labels.iter().any(|l| l.name == "blink" && l.frame == 0));
    assert!(root.events.iter().any(|e| e.name == "tag:blink" && e.frame == 0));

    // Frame 0 extracted from (0,0) red 4x4; trimmed placement restored at (2,1).
    let a0 = &res.project.assets[0];
    assert_eq!((a0.width, a0.height), (4, 4));
    let o = 0;
    assert_eq!([a0.rgba[o], a0.rgba[o + 1], a0.rgba[o + 2], a0.rgba[o + 3]], [255, 0, 0, 255]);
    let f0 = render_frame(&res.project, 0).unwrap();
    assert_eq!((f0.width, f0.height), (8, 8));
    assert!(near(px(&f0, 3, 2), [255, 0, 0, 255], 0), "frame0 red pixel restored at trimmed offset (2,1)");
    assert_eq!(px(&f0, 0, 0)[3], 0, "outside trimmed sprite is transparent");
    let f1 = render_frame(&res.project, 1).unwrap();
    assert!(near(px(&f1, 3, 2), [0, 255, 0, 255], 0), "frame1 green pixel");

    // Explicit 2-frame ping-pong tag expands [0,1] without duplicate endpoints (same convention as .aseprite FrameTag).
    let mut ping_req = req_bytes(&bytes, "sprite.json", &[("sheet.png", &png)], false);
    ping_req.animation = Some("ping".to_owned());
    let ping = import_asset(&ping_req).unwrap();
    assert_eq!(ping.project.duration_frames, 2);
    let p0 = render_frame(&ping.project, 0).unwrap();
    let p1 = render_frame(&ping.project, 1).unwrap();
    assert!(near(px(&p0, 3, 2), [255, 0, 0, 255], 0));
    assert!(near(px(&p1, 3, 2), [0, 255, 0, 255], 0));

    // Missing sheet: non-strict records loss and magenta placeholders; strict fails atomically.
    let loose = import_asset(&req_bytes(&bytes, "sprite.json", &[], false)).unwrap();
    assert!(loose.report.losses.iter().any(|l| l.code == "aseprite-json-sheet-missing"));
    let lf0 = render_frame(&loose.project, 0).unwrap();
    assert!(near(px(&lf0, 3, 2), [255, 0, 255, 255], 0), "missing sheet falls back to magenta placeholder");
    let strict = import_asset(&req_bytes(&bytes, "sprite.json", &[], true));
    assert!(strict.is_err(), "strict mode rejects missing sheet atomically");

    // Unrotated sheets never trigger extra losses for clean input other than sheet resolution note.
    assert!(res.report.losses.iter().all(|l| l.code != "aseprite-json-sheet-missing"));
}

// ---------------------------------------------------------------------------
// Krita .kra
// ---------------------------------------------------------------------------

fn lzf_literal(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in raw.chunks(32) {
        out.push((chunk.len() - 1) as u8);
        out.extend_from_slice(chunk);
    }
    out
}

/// Builds a planar B,G,R,A tile buffer for a 64x64 Krita tile where `pixel(x,y)` returns RGBA.
fn krita_tile_planes(pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let (tw, th) = (64usize, 64usize);
    let count = tw * th;
    let mut raw = vec![0u8; count * 4];
    for y in 0..th {
        for x in 0..tw {
            let c = pixel(x as u32, y as u32);
            let i = y * tw + x;
            raw[i] = c[2]; // B
            raw[count + i] = c[1]; // G
            raw[2 * count + i] = c[0]; // R
            raw[3 * count + i] = c[3]; // A
        }
    }
    raw
}

fn krita_tile_stream(raw: &[u8], lzf: bool) -> Vec<u8> {
    let mut payload = Vec::new();
    if lzf {
        payload.push(1);
        payload.extend_from_slice(&lzf_literal(raw));
    } else {
        payload.push(0);
        payload.extend_from_slice(raw);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"VERSION 2\nTILEWIDTH 64\nTILEHEIGHT 64\nPIXELSIZE 4\nDATA 1\n");
    let comp = if lzf { "LZF" } else { "NONE" };
    out.extend_from_slice(format!("0,0,{comp},{}\n", payload.len()).as_bytes());
    out.extend_from_slice(&payload);
    out
}

fn krita_doc() -> Vec<u8> {
    let maindoc = r#"<?xml version="1.0" encoding="UTF-8"?>
<image version="2.0" name="doc" width="8" height="8" colorspacename="sRGB-elle-V2-srgbtrc.icc" colorspace="RGBA">
 <stack>
  <layer name="Top" nodetype="paintlayer" filename="layer1" x="0" y="0" opacity="255" visibility="visible" compositeOp="normal" colorspace="RGBA" colorspacename="RGBA"/>
  <layer name="Base" nodetype="paintlayer" filename="layer2" x="0" y="0" opacity="255" visibility="visible" compositeOp="normal" colorspace="RGBA" colorspacename="RGBA"/>
 </stack>
</image>"#;
    // Top layer: opaque red on left half x<4. Base layer: opaque green across canvas.
    let top_raw = krita_tile_planes(|x, y| if x < 4 && y < 8 { [255, 0, 0, 255] } else { [0, 0, 0, 0] });
    let base_raw = krita_tile_planes(|x, y| if x < 8 && y < 8 { [0, 255, 0, 255] } else { [0, 0, 0, 0] });
    let top = krita_tile_stream(&top_raw, true); // LZF literal path
    let base = krita_tile_stream(&base_raw, false); // raw flag path
    build_zip(&[
        ("mimetype", b"application/x-krita"),
        ("maindoc.xml", maindoc.as_bytes()),
        ("doc/layers/layer1", &top),
        ("doc/layers/layer2", &base),
    ])
}

#[test]
fn krita_tile_layers_lzf_and_strict() {
    let kra = krita_doc();
    let probe = probe_asset(&req_bytes(&kra, "drawing.kra", &[], false)).unwrap();
    assert_eq!(probe.format, "krita");
    assert_eq!(probe.format_version, "2.0");

    let res = import_asset(&req_bytes(&kra, "drawing.kra", &[], false)).unwrap();
    assert_eq!(res.report.format, "krita");
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.report.layers_created, 2);
    let root = res.project.components.iter().find(|c| c.id == res.project.root).unwrap();
    let names: Vec<(&str, i32)> = root.layers.iter().map(|l| (l.name.as_str(), l.order)).collect();
    assert_eq!(names, vec![("Base", 0), ("Top", 1)], "XML top-first order reversed to bottom-first Open2D order");
    let f = render_frame(&res.project, 0).unwrap();
    assert_eq!((f.width, f.height), (8, 8));
    assert!(near(px(&f, 1, 1), [255, 0, 0, 255], 0), "top LZF tile red pixel decoded from B,G,R,A planes");
    assert!(near(px(&f, 6, 1), [0, 255, 0, 255], 0), "base raw tile green visible where top is transparent");
    assert!(near(px(&f, 6, 6), [0, 255, 0, 255], 0), "interior base green opaque: {:?}", px(&f, 6, 6));
    assert!(near(px(&f, 7, 7), [0, 255, 0, 255], 0), "canvas edge cropped opaque, no tile-padding bleed: {:?}", px(&f, 7, 7));

    // Strict mode also accepts the same valid document.
    let strict = import_asset(&req_bytes(&kra, "drawing.kra", &[], true));
    assert!(strict.is_ok(), "valid raw/LZF tiles pass strict mode: {:?}", strict.err());

    // CMYK color space falls back to mergedimage.png preview (non-strict) with F0 + loss; strict refuses.
    let mut cmyk_doc = String::from_utf8_lossy(&kra).to_string();
    let _ = &mut cmyk_doc;
    let maindoc_cmyk = r#"<?xml version="1.0" encoding="UTF-8"?>
<image version="2.0" name="doc" width="8" height="8" colorspacename="CMYK" colorspace="CMYK">
 <stack>
  <layer name="Ink" nodetype="paintlayer" filename="layer1" x="0" y="0" opacity="255" visibility="visible"/>
 </stack>
</image>"#;
    let merged = encode_png(8, 8, &solid_rgba(8, 8, [12, 34, 56, 255]));
    let cmyk = build_zip(&[
        ("mimetype", b"application/x-krita"),
        ("maindoc.xml", maindoc_cmyk.as_bytes()),
        ("mergedimage.png", &merged),
    ]);
    let loose = import_asset(&req_bytes(&cmyk, "cmyk.kra", &[], false)).unwrap();
    assert_eq!(loose.report.achieved_level, "F0");
    assert_eq!(loose.report.layers_created, 1);
    assert!(loose.report.losses.iter().any(|l| l.code == "kra-merged-preview-fallback"));
    let mf = render_frame(&loose.project, 0).unwrap();
    assert!(near(px(&mf, 2, 2), [12, 34, 56, 255], 0));
    let cmyk_strict = import_asset(&req_bytes(&cmyk, "cmyk.kra", &[], true));
    assert!(cmyk_strict.is_err(), "strict Krita import refuses CMYK native decode");
}

// ---------------------------------------------------------------------------
// Lottie / dotLottie / .tgs
// ---------------------------------------------------------------------------

fn lottie_identity_ks() -> Value {
    json!({
        "a": {"a": 0, "k": [0, 0]},
        "p": {"a": 0, "k": [0, 0]},
        "s": {"a": 0, "k": [100, 100]},
        "r": {"a": 0, "k": 0},
        "o": {"a": 0, "k": 100}
    })
}

fn lottie_fixture() -> (Value, Vec<u8>) {
    let dot = encode_png(4, 4, &solid_rgba(4, 4, [255, 0, 255, 255]));
    let data_uri = format!("data:image/png;base64,{}", encode_base64(&dot));
    let doc = json!({
        "v": "5.7.4", "fr": 10, "ip": 0, "op": 20, "w": 64, "h": 64, "nm": "batch5-lottie", "ddd": 0,
        "assets": [
            {"id": "img_0", "w": 4, "h": 4, "u": "", "p": data_uri, "e": 1},
            {"id": "comp_0", "w": 16, "h": 16, "layers": [
                {"ddd": 0, "ind": 1, "ty": 1, "nm": "precomp-solid", "ip": 0, "op": 20, "st": 0,
                 "sc": "#ffff00", "sw": 8, "sh": 8, "ks": lottie_identity_ks()}
            ]}
        ],
        "layers": [
            {"ddd": 0, "ind": 1, "ty": 4, "nm": "moving-rect", "ip": 0, "op": 20, "st": 0, "ks": lottie_identity_ks(),
             "shapes": [
                {"ty": "gr", "nm": "rect-group", "it": [
                    {"ty": "rc", "nm": "rect", "p": {"a": 0, "k": [0, 32]}, "s": {"a": 0, "k": [24, 24]}, "r": {"a": 0, "k": 0}},
                    {"ty": "fl", "nm": "fill", "c": {"a": 0, "k": [1, 0, 0, 1]}, "o": {"a": 0, "k": 100}, "r": 1},
                    {"ty": "tr", "nm": "tr", "a": {"a": 0, "k": [0, 0]},
                     "p": {"a": 1, "k": [
                        {"t": 0, "s": [16, 0], "o": {"x": [0.333], "y": [0]}, "i": {"x": [0.667], "y": [1]}},
                        {"t": 10, "s": [48, 0]}
                     ]},
                     "s": {"a": 0, "k": [100, 100]}, "r": {"a": 0, "k": 0}, "o": {"a": 0, "k": 100}}
                ]}
             ]},
            {"ddd": 0, "ind": 2, "ty": 1, "nm": "green-solid", "ip": 0, "op": 20, "st": 0,
             "sc": "#00ff00", "sw": 10, "sh": 10,
             "ks": {"a": {"a": 0, "k": [0, 0]}, "p": {"a": 0, "k": [52, 52]}, "s": {"a": 0, "k": [100, 100]}, "r": {"a": 0, "k": 0}, "o": {"a": 0, "k": 100}}},
            {"ddd": 0, "ind": 3, "parent": 5, "ty": 1, "nm": "parented-cyan", "ip": 0, "op": 20, "st": 0,
             "sc": "#00ffff", "sw": 4, "sh": 4, "ks": lottie_identity_ks()},
            {"ddd": 0, "ind": 4, "ty": 4, "nm": "blue-ellipse", "ip": 0, "op": 20, "st": 0, "ks": lottie_identity_ks(),
             "shapes": [
                {"ty": "el", "nm": "ellipse", "p": {"a": 0, "k": [32, 48]}, "s": {"a": 0, "k": [20, 10]}},
                {"ty": "fl", "nm": "fill", "c": {"a": 0, "k": [0, 0, 1, 1]}, "o": {"a": 0, "k": 100}, "r": 1}
             ]},
            {"ddd": 0, "ind": 5, "ty": 3, "nm": "null-parent", "ip": 0, "op": 20, "st": 0,
             "ks": {"a": {"a": 0, "k": [0, 0]}, "p": {"a": 0, "k": [0, 8]}, "s": {"a": 0, "k": [100, 100]}, "r": {"a": 0, "k": 0}, "o": {"a": 0, "k": 100}}},
            {"ddd": 0, "ind": 6, "ty": 2, "nm": "magenta-image", "ip": 0, "op": 20, "st": 0, "refId": "img_0",
             "ks": {"a": {"a": 0, "k": [0, 0]}, "p": {"a": 0, "k": [40, 4]}, "s": {"a": 0, "k": [150, 150]}, "r": {"a": 0, "k": 0}, "o": {"a": 0, "k": 100}}},
            {"ddd": 0, "ind": 7, "ty": 0, "nm": "yellow-precomp", "ip": 0, "op": 20, "st": 0, "refId": "comp_0",
             "ks": {"a": {"a": 0, "k": [0, 0]}, "p": {"a": 0, "k": [4, 48]}, "s": {"a": 0, "k": [100, 100]}, "r": {"a": 0, "k": 0}, "o": {"a": 0, "k": 100}}}
        ]
    });
    (doc, dot)
}

#[test]
fn lottie_shapes_images_precomp_parent_and_animation() {
    let (doc, _dot) = lottie_fixture();
    let bytes = serde_json::to_vec(&doc).unwrap();
    let probe = probe_asset(&req_bytes(&bytes, "anim.json", &[], false)).unwrap();
    assert_eq!(probe.format, "lottie");
    assert_eq!(probe.format_version, "5.7.4");

    let res = import_asset(&req_bytes(&bytes, "anim.json", &[], true)).unwrap();
    assert_eq!(res.report.format, "lottie");
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.project.fps, 10);
    assert_eq!(res.project.duration_frames, 20);
    assert!(res.report.layers_created >= 5, "null layer skipped, drawable layers created: {}", res.report.layers_created);
    assert!(res.report.losses.iter().any(|l| l.code == "lottie-vectors-baked-to-bitmaps"));
    assert!(res.report.notes.iter().any(|n| n.contains("Layer order reversed")));

    // Frame 0: red moving rect centered at x=16; ellipse blue; solid green; parented cyan; image magenta; precomp yellow.
    let f0 = render_frame(&res.project, 0).unwrap();
    assert!(near(px(&f0, 16, 32), [255, 0, 0, 255], 2), "red rect at frame0 center: {:?}", px(&f0, 16, 32));
    assert!(near(px(&f0, 32, 48), [0, 0, 255, 255], 2), "blue ellipse: {:?}", px(&f0, 32, 48));
    assert!(near(px(&f0, 55, 55), [0, 255, 0, 255], 2), "green solid: {:?}", px(&f0, 55, 55));
    assert!(near(px(&f0, 2, 10), [0, 255, 255, 255], 2), "parented cyan solid: {:?}", px(&f0, 2, 10));
    assert!(near(px(&f0, 43, 7), [255, 0, 255, 255], 2), "data-URI image layer: {:?}", px(&f0, 43, 7));
    assert!(near(px(&f0, 10, 54), [255, 255, 0, 255], 2), "precomp yellow solid: {:?}", px(&f0, 10, 54));
    assert_eq!(px(&f0, 30, 6)[3], 0, "empty corner transparent");

    // Frame 10: transform keyframe moved the rect to x=48.
    let f10 = render_frame(&res.project, 10).unwrap();
    assert!(near(px(&f10, 48, 32), [255, 0, 0, 255], 2), "rect at frame10 moved to x=48: {:?}", px(&f10, 48, 32));
    assert_eq!(px(&f10, 8, 32)[3], 0, "old rect area is empty after move");

    // Frame 19 active; frame beyond duration unavailable -> sampled only within 0..20.
    let f19 = render_frame(&res.project, 19).unwrap();
    assert!(near(px(&f19, 57, 32), [255, 0, 0, 255], 2), "rect near keyframe end");

    // Layer order reversed: Open2D order 0 = bottom-most (last drawable Lottie layer = precomp yellow).
    let root = res.project.components.iter().find(|c| c.id == res.project.root).unwrap();
    let mut ordered: Vec<&open2d::Layer> = root.layers.iter().collect();
    ordered.sort_by_key(|l| l.order);
    assert_eq!(ordered.first().map(|l| l.name.as_str()), Some("yellow-precomp"), "last Lottie layer becomes bottom-most");
    assert_eq!(ordered.last().map(|l| l.name.as_str()), Some("moving-rect"), "first Lottie layer becomes top-most");

    // Strict rejects missing image asset; non-strict uses magenta placeholder and records loss.
    let mut broken = doc.clone();
    broken["assets"].as_array_mut().unwrap().remove(0);
    let bbytes = serde_json::to_vec(&broken).unwrap();
    let strict = import_asset(&req_bytes(&bbytes, "broken.json", &[], true));
    assert!(strict.is_err(), "strict Lottie rejects missing refId image asset");
    let loose = import_asset(&req_bytes(&bbytes, "broken.json", &[], false)).unwrap();
    assert!(loose.report.losses.iter().any(|l| l.code == "lottie-image-asset-missing"), "non-strict records missing image loss");
    let lf = render_frame(&loose.project, 0).unwrap();
    let ph = px(&lf, 40, 4);
    assert!(ph[0] > 180 && ph[1] < 40 && ph[2] > 180 && ph[3] > 150, "placeholder magenta where image layer would draw: {:?}", ph);

    // Output canvas override scales everything proportionally.
    let mut scaled_req = req_bytes(&bytes, "anim.json", &[], true);
    scaled_req.width = Some(128);
    scaled_req.height = Some(128);
    let scaled = import_asset(&scaled_req).unwrap();
    let sf = render_frame(&scaled.project, 0).unwrap();
    assert_eq!((sf.width, sf.height), (128, 128));
    assert!(near(px(&sf, 32, 64), [255, 0, 0, 255], 2), "rect doubled in 128x128 canvas: {:?}", px(&sf, 32, 64));
    assert!(near(px(&sf, 64, 96), [0, 0, 255, 255], 2), "ellipse doubled in 128x128 canvas");
}

#[test]
fn dotlottie_zip_and_tgs_gzip_end_to_end() {
    let orange_png = encode_png(4, 4, &solid_rgba(4, 4, [255, 128, 0, 255]));
    let anim = json!({
        "v": "5.9.0", "fr": 10, "ip": 0, "op": 10, "w": 32, "h": 32, "nm": "dot-image",
        "assets": [{"id": "img_1", "w": 4, "h": 4, "u": "images/", "p": "dot.png"}],
        "layers": [{"ddd": 0, "ind": 1, "ty": 2, "nm": "orange-img", "ip": 0, "op": 10, "st": 0, "refId": "img_1",
            "ks": {"a": {"a": 0, "k": [0, 0]}, "p": {"a": 0, "k": [8, 8]}, "s": {"a": 0, "k": [100, 100]}, "r": {"a": 0, "k": 0}, "o": {"a": 0, "k": 100}}}]
    });
    let anim_bytes = serde_json::to_vec(&anim).unwrap();
    let manifest = br#"{"version":"1","generator":"batch5-test","animations":[{"id":"anim1","loop":true}]}"#;
    let dotlottie = build_zip(&[
        ("manifest.json", manifest.as_slice()),
        ("animations/anim1.json", &anim_bytes),
        ("images/dot.png", &orange_png),
    ]);
    let probe = probe_asset(&req_bytes(&dotlottie, "sticker.lottie", &[], false)).unwrap();
    assert_eq!(probe.format, "dotlottie");
    assert_eq!(probe.format_version, "1");
    let res = import_asset(&req_bytes(&dotlottie, "sticker.lottie", &[], true)).unwrap();
    assert_eq!(res.report.format, "dotlottie");
    assert_eq!(res.report.achieved_level, "F4");
    assert!(res.report.notes.iter().any(|n| n.contains("anim1")));
    assert!(res.report.dependencies.iter().any(|d| d.kind == "dotlottie-manifest" && d.status == "embedded"));
    let f = render_frame(&res.project, 0).unwrap();
    assert!(near(px(&f, 10, 10), [255, 128, 0, 255], 2), "dotLottie image resolved from ZIP images/: {:?}", px(&f, 10, 10));

    // dotLottie with missing image: strict fails.
    let dot_broken = build_zip(&[
        ("manifest.json", manifest.as_slice()),
        ("animations/anim1.json", &anim_bytes),
    ]);
    assert!(import_asset(&req_bytes(&dot_broken, "sticker.lottie", &[], true)).is_err(), "strict dotLottie rejects missing companion image");

    // TGS: gzip-compressed Lottie JSON with a red shape.
    let red_dot = encode_png(2, 2, &solid_rgba(2, 2, [20, 200, 40, 255]));
    let tgs_doc = json!({
        "v": "5.8.1", "fr": 10, "ip": 0, "op": 10, "w": 32, "h": 32, "nm": "sticker",
        "assets": [{"id": "img_0", "w": 2, "h": 2, "u": "", "p": format!("data:image/png;base64,{}", encode_base64(&red_dot)), "e": 1}],
        "layers": [{"ddd": 0, "ind": 1, "ty": 2, "nm": "green-img", "ip": 0, "op": 10, "st": 0, "refId": "img_0",
            "ks": {"a": {"a": 0, "k": [0, 0]}, "p": {"a": 0, "k": [6, 6]}, "s": {"a": 0, "k": [200, 200]}, "r": {"a": 0, "k": 0}, "o": {"a": 0, "k": 100}}}]
    });
    let tgs_json = serde_json::to_vec(&tgs_doc).unwrap();
    let tgs = gzip_store(&tgs_json);
    let tprobe = probe_asset(&req_bytes(&tgs, "sticker.tgs", &[], false)).unwrap();
    assert_eq!(tprobe.format, "tgs");
    assert_eq!(tprobe.format_version, "5.8.1");
    assert_eq!(tprobe.family, "lottie");
    let tres = import_asset(&req_bytes(&tgs, "sticker.tgs", &[], true)).unwrap();
    assert_eq!(tres.report.format, "tgs");
    assert_eq!(tres.report.achieved_level, "F4");
    assert!(tres.report.notes.iter().any(|n| n.contains("Telegram animated sticker")));
    let tf = render_frame(&tres.project, 0).unwrap();
    assert!(near(px(&tf, 8, 8), [20, 200, 40, 255], 2), "tgs decompressed + rendered: {:?}", px(&tf, 8, 8));
}

#[test]
fn unsupported_lottie_layer_is_honest_and_strict() {
    // Text layer (ty=5) only -> non-strict records loss with no layers; strict errors atomically.
    let doc = json!({
        "v": "5.7.4", "fr": 10, "ip": 0, "op": 10, "w": 32, "h": 32,
        "layers": [{"ddd": 0, "ind": 1, "ty": 5, "nm": "caption", "ip": 0, "op": 10, "st": 0,
            "ks": lottie_identity_ks(),
            "t": {"d": {"k": [{"t": 0, "s": {"s": 12, "t": "hello", "f": "Arial"}}]}}}]
    });
    let bytes = serde_json::to_vec(&doc).unwrap();
    let loose = import_asset(&req_bytes(&bytes, "text.json", &[], false)).unwrap();
    assert!(loose.report.losses.iter().any(|l| l.code == "lottie-layer-type-unsupported"));
    assert_eq!(loose.report.layers_created, 0);
    assert!(loose.report.levels.iter().any(|l| l.level == "F1" && l.status == "not-achieved"));
    let strict = import_asset(&req_bytes(&bytes, "text.json", &[], true));
    assert!(strict.is_err(), "strict Lottie refuses unsupported layer type");
}