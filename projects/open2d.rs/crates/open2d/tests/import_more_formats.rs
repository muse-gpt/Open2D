//! Batch-2 format tests: ZIP bundle direct import, ORA OpenRaster, DragonBones JSON,
//! PNG sequences, JPEG/BMP stills, and JSON/Starling texture atlases.
//! All fixtures are hermetic (generated in-memory or in per-test temp directories).

use std::collections::BTreeMap;
use std::path::PathBuf;

use data_binary_zip::{ZipEntry, ZipWriter};
use open2d::import::{ImportAssetRequest, encode_base64, import_asset, probe_asset};
use open2d::{LayerDeformer, Project, render_frame, render_png};
use serde_json::{Value, json};

fn decode_b64(s: &str) -> Vec<u8> {
    // Reuse standard base64 decoding via open2d's dependency-free helper by round-trip:
    // open2d exposes encode_base64, decode manually for test fixtures.
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for ch in clean.bytes() {
        if ch == b'=' { break; }
        let Some(pos) = table.iter().position(|&t| t == ch) else { continue };
        acc = (acc << 6) | pos as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn make_rgba_png(w: u32, h: u32, mut pixel: impl FnMut(u32, u32) -> [u8; 4]) -> Vec<u8> {
    // Use Boost PNG encoder through Open2D's canvas/project? Simpler: write a minimal uncompressed
    // deflate PNG directly (valid PNG with stored deflate blocks + CRC/Adler32).
    let raw_len = (w as usize * 4 + 1) * (h as usize);
    let mut raw = Vec::with_capacity(raw_len);
    for y in 0..h {
        raw.push(0u8); // filter None
        for x in 0..w {
            raw.extend_from_slice(&pixel(x, y));
        }
    }
    let mut idat = Vec::new();
    // zlib header (deflate, 32K window, no preset dict, fastest)
    idat.extend_from_slice(&[0x78, 0x01]);
    let mut offset = 0usize;
    while offset < raw.len() {
        let chunk = (raw.len() - offset).min(65535);
        let is_last = offset + chunk == raw.len();
        idat.push(if is_last { 1u8 } else { 0u8 });
        idat.extend_from_slice(&(chunk as u16).to_le_bytes());
        idat.extend_from_slice(&(!(chunk as u16)).to_le_bytes());
        idat.extend_from_slice(&raw[offset..offset + chunk]);
        offset += chunk;
    }
    // Adler32
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in &raw {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    idat.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let ihdr = |out: &mut Vec<u8>| {
        let mut body = Vec::new();
        body.extend_from_slice(&w.to_be_bytes());
        body.extend_from_slice(&h.to_be_bytes());
        body.extend_from_slice(&[8, 6, 0, 0, 0]);
        write_chunk(out, b"IHDR", &body);
    };
    ihdr(&mut out);
    write_chunk(&mut out, b"IDAT", &idat);
    write_chunk(&mut out, b"IEND", &[]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc_data = tag.to_vec();
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

fn make_bmp_2x2() -> Vec<u8> {
    // 2x2 24-bit BMP: bottom-up rows. Logical top-left = red, top-right = green,
    // bottom-left = blue, bottom-right = white. Padded to 8-byte rows.
    let mut v = Vec::new();
    let file_size = 54 + 16u32;
    v.extend_from_slice(b"BM");
    v.extend_from_slice(&file_size.to_le_bytes());
    v.extend_from_slice(&[0, 0, 0, 0]);
    v.extend_from_slice(&54u32.to_le_bytes());
    v.extend_from_slice(&40u32.to_le_bytes());
    v.extend_from_slice(&2i32.to_le_bytes());
    v.extend_from_slice(&2i32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&24u16.to_le_bytes());
    v.extend_from_slice(&[0; 24]); // compression + resolution + palette
    // Bottom row: blue (BGR 255,0,0), white (255,255,255)
    v.extend_from_slice(&[255, 0, 0, 255, 255, 255, 0, 0]);
    // Top row: red (0,0,255), green (0,255,0)
    v.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
    v
}

fn make_zip(entries: Vec<ZipEntry>) -> Vec<u8> {
    let mut w = ZipWriter::new();
    for e in entries {
        w.push(e);
    }
    w.into_bytes().expect("zip write")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("open2d-b2-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pixel_at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let o = ((y * width + x) as usize) * 4;
    [rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]]
}

fn save_render_png(name: &str, png_bytes: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join("open2d-b2-renders");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("{name}.png"));
    std::fs::write(&p, png_bytes).unwrap();
    p
}

fn spine_fixture_json() -> String {
    json!({
        "skeleton": { "spine": "4.1.0", "x": -20, "y": -20, "width": 40, "height": 40, "images": "" },
        "bones": [ { "name": "root", "length": 20 }, { "name": "arm", "parent": "root", "x": 0, "y": 0 } ],
        "slots": [ { "name": "slotA", "bone": "arm", "attachment": "quadA" } ],
        "skins": [ { "name": "default", "attachments": {
            "slotA": { "quadA": { "type": "region", "width": 24, "height": 24, "path": "partA" } }
        } } ],
        "animations": { "idle": { "bones": { "arm": { "rotate": [ { "time": 0, "value": 0 }, { "time": 1, "value": 45 } ] } } } }
    }).to_string()
}

// ---------------------------------------------------------------------------
// JPEG / BMP
// ---------------------------------------------------------------------------

#[test]
fn jpeg_and_bmp_still_import_decode_and_render() {
    let bmp = make_bmp_2x2();
    let p_bmp = probe_asset(&ImportAssetRequest { name: Some("pix.dat".to_owned()), bytes_base64: Some(encode_base64(&bmp)), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(p_bmp.format, "bmp");
    assert!(p_bmp.confident);
    let r_bmp = import_asset(&ImportAssetRequest { name: Some("pix.bmp".to_owned()), bytes_base64: Some(encode_base64(&bmp)), strict: true, ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(r_bmp.report.format, "bmp");
    assert_eq!(r_bmp.report.achieved_level, "F4");
    assert_eq!(r_bmp.project.assets[0].width, 2);
    assert_eq!(pixel_at(&r_bmp.project.assets[0].rgba, 2, 0, 0)[0..3], [255, 0, 0], "top-left red");
    assert_eq!(pixel_at(&r_bmp.project.assets[0].rgba, 2, 0, 1)[0..3], [0, 0, 255], "bottom-left blue");

    const SAMPLE_JPEG_B64: &str = "/9j/4AAQSkZJRgABAQEAYABgAAD/2wBDAAIBAQEBAQIBAQECAgICAgQDAgICAgUEBAMEBgUGBgYFBgYGBwkIBgcJBwYGCAsICQoKCgoKBggLDAsKDAkKCgr/2wBDAQICAgICAgUDAwUKBwYHCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgr/wAARCAAgACADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwD4vooor+Uz/fwKKKKAPkOiiiv+qg/5rwooooA//9k=";
    let jpeg = decode_b64(SAMPLE_JPEG_B64);
    let p_jpg = probe_asset(&ImportAssetRequest { name: Some("x.bin".to_owned()), bytes_base64: Some(encode_base64(&jpeg)), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(p_jpg.format, "jpeg", "probe should recognize JPEG magic");
    let r_jpg = import_asset(&ImportAssetRequest { name: Some("x.jpg".to_owned()), bytes_base64: Some(encode_base64(&jpeg)), strict: true, ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(r_jpg.report.format, "jpeg");
    assert_eq!(r_jpg.report.achieved_level, "F4");
    let asset = &r_jpg.project.assets[0];
    assert_eq!((asset.width, asset.height), (32, 32));
    let top_px = pixel_at(&asset.rgba, 32, 16, 4);
    let bot_px = pixel_at(&asset.rgba, 32, 16, 28);
    assert!(top_px[0] > 200 && top_px[2] < 60, "JPEG top should decode red, got {top_px:?}");
    assert!(bot_px[2] > 200 && bot_px[0] < 60, "JPEG bottom should decode blue, got {bot_px:?}");
}

// ---------------------------------------------------------------------------
// ZIP bundle direct import
// ---------------------------------------------------------------------------

#[test]
fn zip_bundle_direct_import_lazy_members_entry_and_path_safety() {
    let page = make_rgba_png(32, 32, |_, _| [120, 200, 60, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let mut entries = vec![
        ZipEntry::deflated("charA/hero.json", spine_fixture_json().into_bytes()),
        ZipEntry::deflated("charA/hero.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("charA/page.png", page.clone()),
        ZipEntry::stored("../evil_escape.png", page.clone()),
        ZipEntry::stored("C:/drive_abs.png", page.clone()),
    ];
    for i in 0..80 {
        entries.push(ZipEntry::deflated(format!("images/extra_{i:03}.png"), make_rgba_png(32, 32, |x, y| [(x * 8) as u8, (y * 8) as u8, 100, 255])));
    }
    let zip_bytes = make_zip(entries);
    let dir = temp_dir("zip-import");
    let zip_path = dir.join("bundle.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();

    let probe = probe_asset(&ImportAssetRequest { path: Some(zip_path.to_string_lossy().into_owned()), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(probe.format, "spine-json", "probe through ZIP bundle: {}", probe.detail);

    let res = import_asset(&ImportAssetRequest {
        path: Some(zip_path.to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("zip main asset import");
    assert_eq!(res.report.format, "spine-json");
    assert!(res.report.achieved_level == "F4", "levels: {:?}", res.report.levels);
    assert!(res.report.levels.iter().any(|l| l.level == "F1" && l.status == "achieved"), "F1 achieved");
    assert!(res.report.dependencies.iter().any(|d| d.kind == "source-archive"));
    assert!(res.project.assets.iter().any(|a| a.width == 24 || a.rgba.len() > 64), "atlas sub-region extracted");

    // Specific entry selection: import a specific PNG member inside the ZIP.
    let png_res = import_asset(&ImportAssetRequest {
        path: Some(zip_path.to_string_lossy().into_owned()),
        entry: Some("charA/page.png".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("zip entry png");
    assert_eq!(png_res.report.format, "png");
    assert_eq!(png_res.project.assets.len(), 1);

    // Non-existent or traversal entries fail atomically with Err.
    for bad_entry in ["../evil_escape.png", "C:/drive_abs.png", "missing/does-not-exist.json"] {
        let r = import_asset(&ImportAssetRequest {
            path: Some(zip_path.to_string_lossy().into_owned()),
            entry: Some(bad_entry.to_owned()),
            strict: false,
            ..ImportAssetRequest::default()
        });
        assert!(r.is_err(), "entry `{bad_entry}` must fail atomically");
    }

    // In-memory ZIP bytes work too.
    let mem_res = import_asset(&ImportAssetRequest {
        name: Some("mem-bundle.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("charA/hero.json".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("in-memory zip bytes");
    assert_eq!(mem_res.report.format, "spine-json");

    // Pure editor .spine files are not runtime assets and report clearly.
    let only_spine = make_zip(vec![
        ZipEntry::stored("editor/project.spine", spine_project_fixture("3.8.7", "c072_00")),
        ZipEntry::stored("tools/tool.exe", vec![b'M', b'Z', 0x90, 0x00]),
    ]);
    let r_none = import_asset(&ImportAssetRequest {
        name: Some("editor-only.zip".to_owned()),
        bytes_base64: Some(encode_base64(&only_spine)),
        strict: true,
        ..ImportAssetRequest::default()
    });
    let err_text = format!("{:?}", r_none.expect_err("editor .spine only zip must error instead of faking import"));
    assert!(err_text.contains("no importable 2D asset member"), "error: {err_text}");
    assert!(err_text.contains("editor 3.8.7") && err_text.contains("c072_00"), "error should inspect .spine metadata: {err_text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Raw-DEFLATE stored block carrying `payload` verbatim (valid RFC 1951 framing for test fixtures).
fn raw_deflate_stored(payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() <= 65535);
    let mut out = vec![0x01];
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(&(!(payload.len() as u16)).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Minimal `.spine` author-project envelope: raw DEFLATE around the header metadata
/// `byte0, b0, 20, b0, 20 + editor version + 02 01 01 + high-bit-terminated skeleton name`.
fn spine_project_fixture(editor: &str, skeleton: &str) -> Vec<u8> {
    let mut payload = vec![0x0f, 0xb0, 0x20, 0xb0, 0x20];
    payload.extend_from_slice(editor.as_bytes());
    payload.extend_from_slice(&[0x02, 0x01, 0x01]);
    let bytes = skeleton.as_bytes();
    payload.extend_from_slice(&bytes[..bytes.len() - 1]);
    payload.push(bytes[bytes.len() - 1] | 0x80);
    raw_deflate_stored(&payload)
}

fn spine_37_skel_bytes(hash: &str) -> Vec<u8> {
    struct B(Vec<u8>);
    impl B {
        fn u8(&mut self, v: u8) { self.0.push(v); }
        fn f32(&mut self, v: f32) { self.0.extend_from_slice(&v.to_be_bytes()); }
        fn i32(&mut self, v: i32) { self.0.extend_from_slice(&v.to_be_bytes()); }
        fn varint(&mut self, mut v: u32) {
            loop {
                if v & !0x7f == 0 { self.0.push(v as u8); break; }
                self.0.push(((v & 0x7f) | 0x80) as u8);
                v >>= 7;
            }
        }
        fn string(&mut self, s: Option<&str>) {
            match s {
                None => self.varint(0),
                Some("") => self.varint(1),
                Some(s) => {
                    self.varint((s.len() + 1) as u32);
                    self.0.extend_from_slice(s.as_bytes());
                }
            }
        }
    }
    let mut w = B(Vec::new());
    w.string(Some(hash));
    w.string(Some("3.7.93"));
    w.f32(100.0);
    w.f32(100.0);
    w.u8(0);
    w.varint(1);
    w.string(Some("root"));
    w.f32(0.0); w.f32(0.0); w.f32(10.0); w.f32(1.0); w.f32(1.0); w.f32(0.0); w.f32(0.0); w.f32(50.0); w.varint(0);
    w.varint(1);
    w.string(Some("s1")); w.varint(0); w.i32(0x7f_ff_ff_ff); w.i32(-1); w.string(Some("quad")); w.varint(0);
    w.varint(0); w.varint(0); w.varint(0);
    w.varint(1); w.varint(0); w.varint(1);
    w.string(Some("quad")); w.string(None); w.u8(0); w.string(None);
    w.f32(0.0); w.f32(0.0); w.f32(0.0); w.f32(1.0); w.f32(1.0); w.f32(16.0); w.f32(16.0); w.i32(-1);
    w.varint(0);
    w.varint(0);
    w.varint(0);
    w.0
}

#[test]
fn spine_editor_project_probe_and_f0_import_are_metadata_only() {
    let bytes = spine_project_fixture("3.8.7", "c072_00");
    let probe = probe_asset(&ImportAssetRequest {
        name: Some("renamed.bin".to_owned()),
        bytes_base64: Some(encode_base64(&bytes)),
        ..ImportAssetRequest::default()
    })
    .expect("probe .spine envelope");
    assert_eq!(probe.format, "spine-project");
    assert_eq!(probe.format_version, "3.8.7");
    assert_eq!(probe.family, "spine");
    assert!(probe.confident);
    assert!(probe.detail.contains("c072_00"), "{}", probe.detail);

    let strict_err = import_asset(&ImportAssetRequest {
        name: Some("project.spine".to_owned()),
        bytes_base64: Some(encode_base64(&bytes)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect_err("strict mode must refuse author project as runtime skeleton");
    let strict_text = format!("{strict_err:?}");
    assert!(strict_text.contains("not a runtime skeleton export"), "{strict_text}");
    assert!(strict_text.contains("c072_00"), "{strict_text}");

    let imported = import_asset(&ImportAssetRequest {
        name: Some("project.spine".to_owned()),
        bytes_base64: Some(encode_base64(&bytes)),
        ..ImportAssetRequest::default()
    })
    .expect("non-strict returns F0 metadata project");
    assert_eq!(imported.report.format, "spine-project");
    assert_eq!(imported.report.format_version, "3.8.7");
    assert_eq!(imported.report.achieved_level, "F0");
    assert_eq!(imported.report.layers_created, 0);
    assert_eq!(imported.report.assets_created, 0);
    assert!(imported.report.notes.iter().any(|n| n.contains("c072_00") && n.contains("editor 3.8.7")), "{:?}", imported.report.notes);
    assert!(imported.report.losses.iter().any(|l| l.code == "spine-project-not-runtime-export"));
}

#[test]
fn spine_project_imports_sibling_runtime_export_and_renders_animation() {
    let page = make_rgba_png(32, 32, |_, _| [20, 220, 40, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("hero.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
    ]);
    let res = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources.clone(),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("companion runtime export beside .spine imports and renders");
    assert_eq!(res.report.format, "spine-project");
    assert_eq!(res.report.format_version, "3.8.7");
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.project.name, "hero.spine");
    assert!(res.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "hero.json" && d.detail.contains("spine-json")), "{:?}", res.report.dependencies);
    assert!(res.report.notes.iter().any(|n| n.contains("companion runtime export `hero.json`") && n.contains("Spine 4.1.0")), "{:?}", res.report.notes);
    assert!(res.report.notes.iter().any(|n| n.contains("private `.spine` payload")), "{:?}", res.report.notes);
    let f0 = render_frame(&res.project, 0).unwrap();
    let f15 = render_frame(&res.project, 15).unwrap();
    assert!(f0.pixels.chunks_exact(4).any(|p| p[3] > 0), "frame 0 paints pixels");
    assert_ne!(f0.pixels, f15.pixels, "rotation animation changes pixels");
    assert!(f0.pixels.chunks_exact(4).any(|p| p[1] > 150 && p[0] < 80), "green atlas texture rendered");
    let reopened = Project::open(&res.project.save().unwrap()).unwrap();
    assert_eq!(render_frame(&reopened, 15).unwrap().pixels, f15.pixels, "project roundtrip preserves render");

    // Filesystem path: user selects the `.spine` file while runtime export sits beside it.
    let dir = temp_dir("spine-project-path");
    std::fs::write(dir.join("hero.spine"), &spine).unwrap();
    std::fs::write(dir.join("hero.json"), rig.as_bytes()).unwrap();
    std::fs::write(dir.join("hero.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("page.png"), &page).unwrap();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(dir.join("hero.spine").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("path-selected .spine resolves sibling export");
    assert_eq!(by_path.report.format, "spine-project");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spine_project_zip_entry_resolves_archived_companions_and_reports_malformed_export() {
    let page = make_rgba_png(32, 32, |_, _| [220, 40, 180, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();
    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/hero.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/page.png", page.clone()),
    ]);
    let by_entry = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("pack/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("ZIP member .spine pairs with sibling export members");
    assert_eq!(by_entry.report.format, "spine-project");
    assert_eq!(by_entry.report.achieved_level, "F4");
    assert_eq!(by_entry.project.name, "hero.spine");
    let frame = render_frame(&by_entry.project, 0).unwrap();
    assert!(frame.pixels.chunks_exact(4).any(|p| p[3] > 0), "ZIP-archived project paints pixels");

    // Same-stem companion exists but is not a valid Spine export: strict refuses with diagnostics.
    let bad_resources: BTreeMap<String, String> = BTreeMap::from([
        ("hero.json".to_owned(), encode_base64(b"{ not spine json")),
        ("hero.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
    ]);
    let err = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: bad_resources.clone(),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect_err("malformed companion must fail atomically in strict mode");
    let err_text = format!("{err:?}");
    assert!(err_text.contains("no usable companion export was found") && err_text.contains("Spine JSON parse failed"), "{err_text}");
    let fallback = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: bad_resources,
        ..ImportAssetRequest::default()
    }).expect("non-strict keeps F0 metadata project with diagnostic");
    assert_eq!(fallback.report.achieved_level, "F0");
    assert!(fallback.report.notes.iter().any(|n| n.contains("Spine JSON parse failed")), "{:?}", fallback.report.notes);
}

#[test]
fn spine_project_nested_folder_resolves_ancestor_companion_for_zip_and_disk() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // Real archive layout: project stays in a nested folder, runtime export sits one level above.
    let nested_zip = make_zip(vec![
        ZipEntry::deflated("pack/hero/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/hero.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/page.png", page.clone()),
    ]);
    let by_ancestor = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&nested_zip)),
        entry: Some("pack/hero/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("nested ZIP .spine resolves companion in its parent archive directory");
    assert_eq!(by_ancestor.report.format, "spine-project");
    assert_eq!(by_ancestor.report.achieved_level, "F4");
    assert_eq!(by_ancestor.project.name, "hero.spine");
    assert!(
        by_ancestor.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../hero.json"),
        "{:?}",
        by_ancestor.report.dependencies
    );
    assert!(by_ancestor.report.notes.iter().any(|n| n.contains("ancestor folder (`../hero.json`)")), "{:?}", by_ancestor.report.notes);
    let f0 = render_frame(&by_ancestor.project, 0).unwrap();
    let f15 = render_frame(&by_ancestor.project, 15).unwrap();
    assert!(f0.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted at project-relative scale");
    assert_ne!(f0.pixels, f15.pixels, "animation from ancestor export changes pixels");

    // Sibling single export fallback also works when the nested project stem differs from the export stem.
    let fallback_zip = make_zip(vec![
        ZipEntry::deflated("pack/hero/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/other.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/other.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/page.png", page.clone()),
    ]);
    let by_single_export = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&fallback_zip)),
        entry: Some("pack/hero/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("nested ZIP .spine pairs with the parent's single runtime export");
    assert_eq!(by_single_export.report.achieved_level, "F4");
    assert!(
        by_single_export.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../other.json"),
        "{:?}",
        by_single_export.report.dependencies
    );
    assert_eq!(render_frame(&by_single_export.project, 15).unwrap().pixels, f15.pixels);

    // Filesystem path outside the selected file's folder: rebased loader reads parent atlas + page PNGs.
    let dir = temp_dir("spine-project-nested-path");
    std::fs::create_dir_all(dir.join("pack").join("hero")).unwrap();
    std::fs::write(dir.join("pack").join("hero").join("hero.spine"), &spine).unwrap();
    std::fs::write(dir.join("pack").join("hero.json"), rig.as_bytes()).unwrap();
    std::fs::write(dir.join("pack").join("hero.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("pack").join("page.png"), &page).unwrap();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(dir.join("pack").join("hero").join("hero.spine").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("path-selected nested .spine resolves ancestor export directory");
    assert_eq!(by_path.report.format, "spine-project");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert!(
        by_path.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../hero.json"),
        "{:?}",
        by_path.report.dependencies
    );
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spine_project_child_export_folder_resolves_companion_for_memory_zip_and_disk() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // Project root keeps the `.spine`; official runtime export lives in a child `export/` folder.
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("export/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("export/hero.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("export/page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_resources = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("child export folder in resourcesBase64 resolves companion");
    assert_eq!(by_resources.report.format, "spine-project");
    assert_eq!(by_resources.report.achieved_level, "F4");
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "export/hero.json"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(by_resources.report.notes.iter().any(|n| n.contains("child export folder (`export/hero.json`)")), "{:?}", by_resources.report.notes);
    let f15 = render_frame(&by_resources.project, 15).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from child export folder");

    // ZIP with `.spine` at pack root and runtime export in pack/export.
    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/export/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/export/hero.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/export/page.png", page.clone()),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("pack/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ZIP child export folder resolves companion");
    assert_eq!(by_zip.report.format, "spine-project");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(
        by_zip.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "export/hero.json"),
        "{:?}",
        by_zip.report.dependencies
    );
    assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);

    // Disk project root with a child export directory.
    let dir = temp_dir("spine-project-child-export");
    std::fs::create_dir_all(dir.join("export")).unwrap();
    std::fs::write(dir.join("hero.spine"), &spine).unwrap();
    std::fs::write(dir.join("export").join("hero.json"), rig.as_bytes()).unwrap();
    std::fs::write(dir.join("export").join("hero.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("export").join("page.png"), &page).unwrap();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(dir.join("hero.spine").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("disk child export folder resolves companion");
    assert_eq!(by_path.report.format, "spine-project");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert!(
        by_path.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "export/hero.json"),
        "{:?}",
        by_path.report.dependencies
    );
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spine_project_resolves_sibling_export_folder_and_unique_atlas_for_memory_zip_and_disk() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // `characters/hero/hero.spine` + sibling export folder `characters/exports/` whose atlas keeps
    // a different filename (`rig_sheet.atlas`): unique sibling atlas fallback must find it.
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("characters/exports/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("characters/exports/rig_sheet.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("characters/exports/page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_resources = import_asset(&ImportAssetRequest {
        name: Some("characters/hero/hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("sibling export folder in resources resolves companion and unique atlas");
    assert_eq!(by_resources.report.format, "spine-project");
    assert_eq!(by_resources.report.achieved_level, "F4");
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/hero.json"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "rig_sheet.atlas"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(by_resources.report.notes.iter().any(|n| n.contains("sibling export folder (`../exports/hero.json`)")), "{:?}", by_resources.report.notes);
    assert!(by_resources.report.notes.iter().any(|n| n.contains("only `.atlas`/`.atlas.txt`")), "{:?}", by_resources.report.notes);
    let f15 = render_frame(&by_resources.project, 15).unwrap();
    let f0 = render_frame(&by_resources.project, 0).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from sibling export folder");
    assert_ne!(f0.pixels, f15.pixels, "animation from sibling export changes pixels");

    // Same layout packed in a ZIP archive.
    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/characters/hero/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/characters/exports/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/characters/exports/rig_sheet.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/characters/exports/page.png", page.clone()),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("pack/characters/hero/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ZIP sibling export folder resolves companion");
    assert_eq!(by_zip.report.format, "spine-project");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(
        by_zip.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/hero.json"),
        "{:?}",
        by_zip.report.dependencies
    );
    assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);

    // Disk layout: project folder and export folder are siblings under `characters/`.
    let dir = temp_dir("spine-project-sibling-export");
    std::fs::create_dir_all(dir.join("characters").join("hero")).unwrap();
    std::fs::create_dir_all(dir.join("characters").join("exports")).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("hero.spine"), &spine).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("hero.json"), rig.as_bytes()).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("rig_sheet.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("page.png"), &page).unwrap();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(dir.join("characters").join("hero").join("hero.spine").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("path-selected nested .spine resolves sibling export folder");
    assert_eq!(by_path.report.format, "spine-project");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert!(
        by_path.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/hero.json"),
        "{:?}",
        by_path.report.dependencies
    );
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spine_project_sibling_export_subfolder_resolves_for_memory_zip_and_disk() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // `characters/hero/hero.spine` + sibling export root with one wrapper folder:
    // `characters/exports/hero/hero.json` (+ atlas + page PNG) inside that wrapper.
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("characters/exports/hero/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("characters/exports/hero/rig_sheet.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("characters/exports/hero/page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_resources = import_asset(&ImportAssetRequest {
        name: Some("characters/hero/hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("sibling export subfolder in resources resolves companion");
    assert_eq!(by_resources.report.format, "spine-project");
    assert_eq!(by_resources.report.achieved_level, "F4");
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/hero/hero.json"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "rig_sheet.atlas"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(by_resources.report.notes.iter().any(|n| n.contains("sibling export folder (`../exports/hero/hero.json`)")), "{:?}", by_resources.report.notes);
    let f15 = render_frame(&by_resources.project, 15).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from sibling export subfolder");

    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/characters/hero/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/characters/exports/hero/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/characters/exports/hero/rig_sheet.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/characters/exports/hero/page.png", page.clone()),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("pack/characters/hero/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ZIP sibling export subfolder resolves companion");
    assert_eq!(by_zip.report.format, "spine-project");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(
        by_zip.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/hero/hero.json"),
        "{:?}",
        by_zip.report.dependencies
    );
    assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);

    let dir = temp_dir("spine-project-sibling-subfolder");
    std::fs::create_dir_all(dir.join("characters").join("hero")).unwrap();
    std::fs::create_dir_all(dir.join("characters").join("exports").join("hero")).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("hero.spine"), &spine).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("hero").join("hero.json"), rig.as_bytes()).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("hero").join("rig_sheet.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("hero").join("page.png"), &page).unwrap();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(dir.join("characters").join("hero").join("hero.spine").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("path-selected nested .spine resolves sibling export subfolder");
    assert_eq!(by_path.report.format, "spine-project");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert!(
        by_path.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/hero/hero.json"),
        "{:?}",
        by_path.report.dependencies
    );
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spine_project_resolves_project_side_atlas_when_export_folder_has_none() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // Project root keeps `.spine`, atlas and page PNG while only the runtime skeleton is exported
    // into `export/`: the export folder has no atlas, so the project-side atlas must be used.
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("export/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("rig_sheet.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_resources = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("project-side atlas resolves when child export folder has no atlas");
    assert_eq!(by_resources.report.format, "spine-project");
    assert_eq!(by_resources.report.achieved_level, "F4");
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "export/hero.json"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "rig_sheet.atlas"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(by_resources.report.notes.iter().any(|n| n.contains("beside the `.spine` project")), "{:?}", by_resources.report.notes);
    let f15 = render_frame(&by_resources.project, 15).unwrap();
    let f0 = render_frame(&by_resources.project, 0).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from project-side atlas");
    assert_ne!(f0.pixels, f15.pixels, "animation still evaluated with project-side atlas");

    // Deep disk layout: nested author project beside a sibling export folder that holds only the
    // runtime export; atlas + page PNG stay beside the `.spine` project.
    let dir = temp_dir("spine-project-project-atlas");
    std::fs::create_dir_all(dir.join("characters").join("hero")).unwrap();
    std::fs::create_dir_all(dir.join("characters").join("exports").join("hero")).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("hero.spine"), &spine).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("rig_sheet.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("page.png"), &page).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("hero").join("hero.json"), rig.as_bytes()).unwrap();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(dir.join("characters").join("hero").join("hero.spine").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("disk-companion import resolves project-side atlas through shared ancestor view");
    assert_eq!(by_path.report.format, "spine-project");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert!(
        by_path.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/hero/hero.json"),
        "{:?}",
        by_path.report.dependencies
    );
    assert!(
        by_path.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "rig_sheet.atlas"),
        "{:?}",
        by_path.report.dependencies
    );
    assert!(by_path.report.notes.iter().any(|n| n.contains("beside the `.spine` project")), "{:?}", by_path.report.notes);
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);

    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/characters/hero/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/characters/hero/rig_sheet.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/characters/hero/page.png", page.clone()),
        ZipEntry::deflated("pack/characters/exports/hero/hero.json", rig.as_bytes().to_vec()),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("pack/characters/hero/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ZIP companion import resolves project-side atlas");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(by_zip.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/hero/hero.json"));
    assert!(by_zip.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "rig_sheet.atlas"));
    assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spine_project_explicit_atlas_path_resolves_relative_to_spine_project_or_root() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // Explicit `atlasPath` is documented relative to the main `.spine` directory (or a root-relative
    // key), not relative to a sibling runtime export folder that has no atlas of its own.
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("export/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("hero.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_resources = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        atlas_path: Some("hero.atlas".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("explicit atlasPath relative to the .spine directory resolves project-side atlas");
    assert_eq!(by_resources.report.format, "spine-project");
    assert_eq!(by_resources.report.achieved_level, "F4");
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "hero.atlas" && d.status == "present"),
        "{:?}",
        by_resources.report.dependencies
    );
    let f15 = render_frame(&by_resources.project, 15).unwrap();

    let root_resources: BTreeMap<String, String> = BTreeMap::from([
        ("export/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("art/hero.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("art/page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_root_key = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: root_resources,
        atlas_path: Some("art/hero.atlas".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("explicit root-relative atlasPath resolves project-side atlas");
    assert_eq!(by_root_key.report.format, "spine-project");
    assert_eq!(by_root_key.report.achieved_level, "F4");
    assert!(
        by_root_key.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "art/hero.atlas" && d.status == "present"),
        "{:?}",
        by_root_key.report.dependencies
    );
    assert_eq!(render_frame(&by_root_key.project, 15).unwrap().pixels, f15.pixels);

    // Disk nested layout with sibling export: relative path resolves against `characters/hero`,
    // while a root-relative key resolves against the loader's shared ancestor view.
    let dir = temp_dir("spine-project-explicit-atlas");
    std::fs::create_dir_all(dir.join("characters").join("hero")).unwrap();
    std::fs::create_dir_all(dir.join("characters").join("exports").join("hero")).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("hero.spine"), &spine).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("hero.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("page.png"), &page).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("hero").join("hero.json"), rig.as_bytes()).unwrap();
    let spine_path = dir.join("characters").join("hero").join("hero.spine").to_string_lossy().into_owned();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(spine_path.clone()),
        atlas_path: Some("hero.atlas".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("disk explicit atlasPath relative to project directory resolves sibling export companion");
    assert_eq!(by_path.report.format, "spine-project");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert!(
        by_path.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "hero.atlas" && d.status == "present"),
        "{:?}",
        by_path.report.dependencies
    );
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);
    let by_path_root_key = import_asset(&ImportAssetRequest {
        path: Some(spine_path),
        atlas_path: Some("hero/hero.atlas".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("disk explicit root-relative atlasPath resolves through shared ancestor view");
    assert_eq!(by_path_root_key.report.achieved_level, "F4");
    assert_eq!(render_frame(&by_path_root_key.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);

    // ZIP layout: both project-relative and archive root-relative explicit atlas paths resolve.
    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/characters/hero/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/characters/hero/hero.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/characters/hero/page.png", page.clone()),
        ZipEntry::deflated("pack/characters/exports/hero/hero.json", rig.as_bytes().to_vec()),
    ]);
    for atlas_path in ["hero.atlas", "pack/characters/hero/hero.atlas"] {
        let by_zip = import_asset(&ImportAssetRequest {
            name: Some("pack.zip".to_owned()),
            bytes_base64: Some(encode_base64(&zip_bytes)),
            entry: Some("pack/characters/hero/hero.spine".to_owned()),
            atlas_path: Some(atlas_path.to_owned()),
            strict: true,
            ..ImportAssetRequest::default()
        })
        .unwrap_or_else(|e| panic!("ZIP explicit atlasPath `{atlas_path}` failed: {e}"));
        assert_eq!(by_zip.report.achieved_level, "F4");
        assert!(
            by_zip.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.status == "present"),
            "{:?}",
            by_zip.report.dependencies
        );
        assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);
    }

    // Explicit path stays authoritative: if it does not exist, do not silently replace it with a
    // different derived atlas name in the export folder.
    let wrong_resources: BTreeMap<String, String> = BTreeMap::from([
        ("export/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("export/hero.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("export/page.png".to_owned(), encode_base64(&page)),
    ]);
    let err = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: wrong_resources,
        atlas_path: Some("missing.atlas".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .err()
    .expect("missing explicit atlasPath must not fall back to a derived atlas");
    assert!(err.to_string().contains("Spine import requires `.atlas`"), "{err}");
}

#[test]
fn spine_project_searches_deeper_bounded_export_subfolders() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // Child export nested three levels below the `.spine`: `export/mobile/hero/hero.json`.
    let child_resources: BTreeMap<String, String> = BTreeMap::from([
        ("export/mobile/hero/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("export/mobile/hero/rig_sheet.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("export/mobile/hero/page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_child = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: child_resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("three-level child export folder resolves companion");
    assert_eq!(by_child.report.format, "spine-project");
    assert_eq!(by_child.report.achieved_level, "F4");
    assert!(
        by_child.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "export/mobile/hero/hero.json"),
        "{:?}",
        by_child.report.dependencies
    );
    assert!(by_child.report.notes.iter().any(|n| n.contains("child export folder (`export/mobile/hero/hero.json`)")), "{:?}", by_child.report.notes);
    let f15 = render_frame(&by_child.project, 15).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from deep child export");
    assert_ne!(render_frame(&by_child.project, 0).unwrap().pixels, f15.pixels);

    // Sibling export root nested two levels: `characters/exports/mobile/hero/hero.json`.
    let sibling_resources: BTreeMap<String, String> = BTreeMap::from([
        ("characters/exports/mobile/hero/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("characters/exports/mobile/hero/rig_sheet.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("characters/exports/mobile/hero/page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_sibling = import_asset(&ImportAssetRequest {
        name: Some("characters/hero/hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: sibling_resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("two-level nested sibling export subfolder resolves companion");
    assert_eq!(by_sibling.report.format, "spine-project");
    assert_eq!(by_sibling.report.achieved_level, "F4");
    assert!(
        by_sibling.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/mobile/hero/hero.json"),
        "{:?}",
        by_sibling.report.dependencies
    );
    assert!(by_sibling.report.notes.iter().any(|n| n.contains("sibling export folder (`../exports/mobile/hero/hero.json`)")), "{:?}", by_sibling.report.notes);
    assert_eq!(render_frame(&by_sibling.project, 15).unwrap().pixels, f15.pixels);

    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/characters/hero/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/characters/exports/mobile/hero/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/characters/exports/mobile/hero/rig_sheet.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/characters/exports/mobile/hero/page.png", page.clone()),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("pack/characters/hero/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ZIP two-level nested sibling export resolves companion");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(by_zip.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/mobile/hero/hero.json"));
    assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);

    let dir = temp_dir("spine-project-deeper-export");
    std::fs::create_dir_all(dir.join("characters").join("hero")).unwrap();
    std::fs::create_dir_all(dir.join("characters").join("exports").join("mobile").join("hero")).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("hero.spine"), &spine).unwrap();
    let export_dir = dir.join("characters").join("exports").join("mobile").join("hero");
    std::fs::write(export_dir.join("hero.json"), rig.as_bytes()).unwrap();
    std::fs::write(export_dir.join("rig_sheet.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(export_dir.join("page.png"), &page).unwrap();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(dir.join("characters").join("hero").join("hero.spine").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("disk two-level nested sibling export resolves companion");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert!(by_path.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../exports/mobile/hero/hero.json"));
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spine_project_pairs_renamed_file_via_spine_header_skeleton_name() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    // `.spine` header skeleton name is `c072_00`, but the project file itself is renamed to `hero.spine`.
    let spine = spine_project_fixture("3.8.7", "c072_00");
    let rig = spine_fixture_json();
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("c072_00.json".to_owned(), encode_base64(rig.as_bytes())),
        ("c072_00.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
        // Second valid export stem in the same directory: uniqueness guessing cannot decide.
        ("decoy.json".to_owned(), encode_base64(rig.as_bytes())),
    ]);
    let by_resources = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("renamed .spine pairs by envelope skeleton name even with a decoy export");
    assert_eq!(by_resources.report.format, "spine-project");
    assert_eq!(by_resources.report.format_version, "3.8.7");
    assert_eq!(by_resources.report.achieved_level, "F4");
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "c072_00.json"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "c072_00.atlas"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(
        by_resources.report.notes.iter().any(|n| n.contains("header skeleton name `c072_00`") && n.contains("project file stem `hero` differs")),
        "{:?}",
        by_resources.report.notes
    );
    let f15 = render_frame(&by_resources.project, 15).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from header-matched companion");
    assert_ne!(render_frame(&by_resources.project, 0).unwrap().pixels, f15.pixels);

    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/c072_00.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/c072_00.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/page.png", page.clone()),
        ZipEntry::deflated("pack/decoy.json", rig.as_bytes().to_vec()),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("pack/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ZIP renamed .spine pairs by envelope skeleton name");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(by_zip.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "c072_00.json"));
    assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);

    let dir = temp_dir("spine-project-renamed-header");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("hero.spine"), &spine).unwrap();
    std::fs::write(dir.join("c072_00.json"), rig.as_bytes()).unwrap();
    std::fs::write(dir.join("c072_00.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("page.png"), &page).unwrap();
    std::fs::write(dir.join("decoy.json"), rig.as_bytes()).unwrap();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(dir.join("hero.spine").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("disk renamed .spine pairs by envelope skeleton name");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert!(by_path.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "c072_00.json"));
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spine_project_resolves_mixed_case_export_atlas_and_page_in_resources_and_zip() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();
    // Windows-authored exports often carry uppercase export/atlas/page names while the atlas text
    // still references lowercase pages. A second unrelated atlas blocks the unique-atlas fallback,
    // so the name-derived atlas must resolve case-insensitively to HERO.ATLAS (not by uniqueness).
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("HERO.JSON".to_owned(), encode_base64(rig.as_bytes())),
        ("HERO.ATLAS".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("PAGE.PNG".to_owned(), encode_base64(&page)),
        ("EXTRA.ATLAS".to_owned(), encode_base64(atlas_text.as_bytes())),
    ]);
    let by_resources = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("mixed-case export, atlas and page resolve from in-memory resources");
    assert_eq!(by_resources.report.format, "spine-project");
    assert_eq!(by_resources.report.achieved_level, "F4");
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "HERO.JSON"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "HERO.ATLAS"),
        "{:?}",
        by_resources.report.dependencies
    );
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "texture-page" && d.path == "PAGE.PNG"),
        "{:?}",
        by_resources.report.dependencies
    );
    let f15 = render_frame(&by_resources.project, 15).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from uppercase PAGE.PNG");
    assert_ne!(render_frame(&by_resources.project, 0).unwrap().pixels, f15.pixels);

    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/HERO.JSON", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/HERO.ATLAS", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/PAGE.PNG", page.clone()),
        ZipEntry::deflated("pack/EXTRA.ATLAS", atlas_text.as_bytes().to_vec()),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("pack/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("mixed-case export, atlas and page resolve from case-sensitive ZIP members");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(
        by_zip.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "HERO.JSON"),
        "{:?}",
        by_zip.report.dependencies
    );
    assert!(by_zip.report.dependencies.iter().any(|d| d.kind == "spine-atlas" && d.path == "HERO.ATLAS"), "{:?}", by_zip.report.dependencies);
    assert!(by_zip.report.dependencies.iter().any(|d| d.kind == "texture-page" && d.path == "pack/PAGE.PNG"), "{:?}", by_zip.report.dependencies);
    assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);
}

#[test]
fn spine_json_accepts_utf8_bom_for_direct_import_and_project_companion() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();
    let mut bom_rig = vec![0xEF, 0xBB, 0xBF];
    bom_rig.extend_from_slice(rig.as_bytes());

    // Direct runtime JSON import: the content probe already strips a UTF-8 BOM, so the actual
    // skeleton parser must strip it too.
    let direct_resources: BTreeMap<String, String> = BTreeMap::from([
        ("rig.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
    ]);
    let direct = import_asset(&ImportAssetRequest {
        name: Some("rig.json".to_owned()),
        bytes_base64: Some(encode_base64(&bom_rig)),
        resources_base64: direct_resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("UTF-8 BOM Spine JSON imports directly");
    assert_eq!(direct.report.format, "spine-json");
    assert_eq!(direct.report.achieved_level, "F4");
    let f15 = render_frame(&direct.project, 15).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from direct BOM JSON");
    assert_ne!(render_frame(&direct.project, 0).unwrap().pixels, f15.pixels);

    // `.spine` project whose companion runtime JSON was re-saved with a UTF-8 BOM.
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("hero.json".to_owned(), encode_base64(&bom_rig)),
        ("hero.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_resources = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("BOM companion JSON pairs with .spine project in resources");
    assert_eq!(by_resources.report.format, "spine-project");
    assert_eq!(by_resources.report.achieved_level, "F4");
    assert!(by_resources.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "hero.json"), "{:?}", by_resources.report.dependencies);
    assert_eq!(render_frame(&by_resources.project, 15).unwrap().pixels, f15.pixels);

    // Renamed companion JSON (different stem) exercises the global single-export fallback's
    // JSON validity probe, which must also accept the BOM.
    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/export/Character.json", bom_rig.clone()),
        ZipEntry::deflated("pack/export/sheet.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/export/page.png", page.clone()),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        entry: Some("pack/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("BOM renamed companion JSON pairs through ZIP fallback");
    assert_eq!(by_zip.report.format, "spine-project");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(
        by_zip.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "export/Character.json"),
        "{:?}",
        by_zip.report.dependencies
    );
    assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);
}

#[test]
fn spine_json_accepts_utf16_bom_for_direct_import_and_project_companion() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();
    let utf16_rig = |little_endian: bool| -> Vec<u8> {
        let mut out = if little_endian { vec![0xFF, 0xFE] } else { vec![0xFE, 0xFF] };
        for unit in rig.encode_utf16() {
            let bytes = if little_endian { unit.to_le_bytes() } else { unit.to_be_bytes() };
            out.extend_from_slice(&bytes);
        }
        out
    };

    for little_endian in [true, false] {
        let encoded_rig = utf16_rig(little_endian);
        // Direct runtime JSON import: content probing and parsing must decode BOM-marked UTF-16.
        let direct_resources: BTreeMap<String, String> = BTreeMap::from([
            ("rig.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
            ("page.png".to_owned(), encode_base64(&page)),
        ]);
        let direct = import_asset(&ImportAssetRequest {
            name: Some("rig.json".to_owned()),
            bytes_base64: Some(encode_base64(&encoded_rig)),
            resources_base64: direct_resources,
            strict: true,
            ..ImportAssetRequest::default()
        })
        .unwrap_or_else(|e| panic!("UTF-16 Spine JSON (le={little_endian}) direct import failed: {e}"));
        assert_eq!(direct.report.format, "spine-json");
        assert_eq!(direct.report.achieved_level, "F4");
        let f15 = render_frame(&direct.project, 15).unwrap();
        assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from direct UTF-16 JSON");
        assert_ne!(render_frame(&direct.project, 0).unwrap().pixels, f15.pixels);

        // `.spine` project whose companion runtime JSON is UTF-16 with BOM.
        let resources: BTreeMap<String, String> = BTreeMap::from([
            ("hero.json".to_owned(), encode_base64(&encoded_rig)),
            ("hero.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
            ("page.png".to_owned(), encode_base64(&page)),
        ]);
        let by_resources = import_asset(&ImportAssetRequest {
            name: Some("hero.spine".to_owned()),
            bytes_base64: Some(encode_base64(&spine)),
            resources_base64: resources,
            strict: true,
            ..ImportAssetRequest::default()
        })
        .unwrap_or_else(|e| panic!("UTF-16 companion JSON (le={little_endian}) project import failed: {e}"));
        assert_eq!(by_resources.report.format, "spine-project");
        assert_eq!(by_resources.report.achieved_level, "F4");
        assert!(
            by_resources.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "hero.json"),
            "{:?}",
            by_resources.report.dependencies
        );
        assert_eq!(render_frame(&by_resources.project, 15).unwrap().pixels, f15.pixels);

        // Renamed companion JSON (different stem) exercises the global single-export fallback's
        // JSON validity probe, and archive auto-entry selection must also accept UTF-16 companion.
        let zip_bytes = make_zip(vec![
            ZipEntry::deflated("pack/hero.spine", spine.clone()),
            ZipEntry::deflated("pack/export/Character.json", encoded_rig),
            ZipEntry::deflated("pack/export/sheet.atlas", atlas_text.as_bytes().to_vec()),
            ZipEntry::deflated("pack/export/page.png", page.clone()),
        ]);
        for entry in [Some("pack/hero.spine".to_owned()), None] {
            let by_zip = import_asset(&ImportAssetRequest {
                name: Some("pack.zip".to_owned()),
                bytes_base64: Some(encode_base64(&zip_bytes)),
                entry: entry.clone(),
                strict: true,
                ..ImportAssetRequest::default()
            })
            .unwrap_or_else(|e| panic!("UTF-16 renamed ZIP companion (le={little_endian}, entry={entry:?}) failed: {e}"));
            assert_eq!(by_zip.report.format, "spine-project");
            assert_eq!(by_zip.report.achieved_level, "F4");
            assert!(
                by_zip.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "export/Character.json"),
                "{:?}",
                by_zip.report.dependencies
            );
            assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);
        }
    }
}

#[test]
fn spine_project_side_page_prefers_project_dir_over_same_name_previews() {
    let blue_page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let green_decoy = make_rgba_png(32, 32, |_, _| [0, 255, 0, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // Author project keeps its page PNG beside `.spine`; atlas/runtime export live in a sibling
    // export folder. A same-named preview under an alphabetically earlier folder must not shadow
    // the project's own page through the global basename fallback.
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("a-preview/page.png".to_owned(), encode_base64(&green_decoy)),
        ("characters/exports/hero/hero.json".to_owned(), encode_base64(rig.as_bytes())),
        ("characters/exports/hero/hero.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("characters/hero/page.png".to_owned(), encode_base64(&blue_page)),
    ]);
    let by_resources = import_asset(&ImportAssetRequest {
        name: Some("characters/hero/hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("project-side page resolves with same-name preview present");
    assert_eq!(by_resources.report.format, "spine-project");
    assert_eq!(by_resources.report.achieved_level, "F4");
    assert!(
        by_resources.report.dependencies.iter().any(|d| d.kind == "texture-page" && d.path == "characters/hero/page.png"),
        "{:?}",
        by_resources.report.dependencies
    );
    let f0 = render_frame(&by_resources.project, 0).unwrap();
    let f15 = render_frame(&by_resources.project, 15).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue project-side page painted");
    assert!(!f15.pixels.chunks_exact(4).any(|p| p[1] > 180 && p[0] < 80 && p[2] < 80 && p[3] > 0), "green decoy preview must not be sampled");
    assert_ne!(f0.pixels, f15.pixels);

    let dir = temp_dir("spine-project-side-page");
    std::fs::create_dir_all(dir.join("characters").join("hero")).unwrap();
    std::fs::create_dir_all(dir.join("characters").join("exports").join("hero")).unwrap();
    std::fs::create_dir_all(dir.join("characters").join("a-preview")).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("hero.spine"), &spine).unwrap();
    std::fs::write(dir.join("characters").join("hero").join("page.png"), &blue_page).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("hero").join("hero.json"), rig.as_bytes()).unwrap();
    std::fs::write(dir.join("characters").join("exports").join("hero").join("hero.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("characters").join("a-preview").join("page.png"), &green_decoy).unwrap();
    let by_path = import_asset(&ImportAssetRequest {
        path: Some(dir.join("characters").join("hero").join("hero.spine").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("disk project-side page resolves with same-name preview present");
    assert_eq!(by_path.report.achieved_level, "F4");
    assert!(
        by_path.report.dependencies.iter().any(|d| d.kind == "texture-page" && d.path == "hero/page.png"),
        "{:?}",
        by_path.report.dependencies
    );
    assert_eq!(render_frame(&by_path.project, 15).unwrap().pixels, f15.pixels);

    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/a-preview/page.png", green_decoy.clone()),
        ZipEntry::deflated("pack/characters/hero/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/characters/hero/page.png", blue_page.clone()),
        ZipEntry::deflated("pack/characters/exports/hero/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/characters/exports/hero/hero.atlas", atlas_text.as_bytes().to_vec()),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ZIP project-side page resolves with same-name preview present");
    assert_eq!(by_zip.report.format, "spine-project");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(
        by_zip.report.dependencies.iter().any(|d| d.kind == "texture-page" && d.path == "pack/characters/hero/page.png"),
        "{:?}",
        by_zip.report.dependencies
    );
    assert_eq!(render_frame(&by_zip.project, 15).unwrap().pixels, f15.pixels);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zip_path_import_stays_confined_to_archive_members() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();
    let dir = temp_dir("zip-path-confinement");
    std::fs::create_dir_all(&dir).unwrap();
    // Real companion export files sit next to the selected archive on disk; a ZIP import must
    // never read them to fill missing archive members.
    std::fs::write(dir.join("hero.json"), rig.as_bytes()).unwrap();
    std::fs::write(dir.join("hero.atlas"), atlas_text.as_bytes()).unwrap();
    std::fs::write(dir.join("page.png"), &page).unwrap();

    let only_spine = make_zip(vec![ZipEntry::deflated("hero.spine", spine.clone())]);
    std::fs::write(dir.join("only-spine.zip"), &only_spine).unwrap();
    let error = import_asset(&ImportAssetRequest {
        path: Some(dir.join("only-spine.zip").to_string_lossy().into_owned()),
        entry: Some("hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect_err("ZIP path import must not pair with companion files outside the archive");
    assert!(error.to_string().contains("no usable companion export was found"), "{error}");

    let no_atlas = make_zip(vec![
        ZipEntry::deflated("hero.spine", spine.clone()),
        ZipEntry::deflated("hero.json", rig.as_bytes().to_vec()),
    ]);
    std::fs::write(dir.join("no-atlas.zip"), &no_atlas).unwrap();
    let error = import_asset(&ImportAssetRequest {
        path: Some(dir.join("no-atlas.zip").to_string_lossy().into_owned()),
        entry: Some("hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect_err("ZIP path import must not use an atlas from the archive's parent directory");
    assert!(error.to_string().contains("Spine import requires `.atlas`"), "{error}");

    let no_page = make_zip(vec![
        ZipEntry::deflated("hero.spine", spine.clone()),
        ZipEntry::deflated("hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("hero.atlas", atlas_text.as_bytes().to_vec()),
    ]);
    std::fs::write(dir.join("no-page.zip"), &no_page).unwrap();
    let error = import_asset(&ImportAssetRequest {
        path: Some(dir.join("no-page.zip").to_string_lossy().into_owned()),
        entry: Some("hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect_err("ZIP path import must not use an atlas page from the archive's parent directory");
    assert!(error.to_string().contains("Missing Spine atlas page texture `page.png`"), "{error}");

    let complete = make_zip(vec![
        ZipEntry::deflated("pack/hero.spine", spine),
        ZipEntry::deflated("pack/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/hero.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/page.png", page),
    ]);
    std::fs::write(dir.join("complete.zip"), &complete).unwrap();
    let ok = import_asset(&ImportAssetRequest {
        path: Some(dir.join("complete.zip").to_string_lossy().into_owned()),
        entry: Some("pack/hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("self-contained ZIP path import still resolves its own members");
    assert_eq!(ok.report.format, "spine-project");
    assert_eq!(ok.report.achieved_level, "F4");
    assert!(render_frame(&ok.project, 15).unwrap().pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zip_auto_entry_prefers_single_spine_project_with_companion() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    let bundle = make_zip(vec![
        ZipEntry::deflated("pack/hero.spine", spine.clone()),
        ZipEntry::deflated("pack/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/hero.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/page.png", page.clone()),
    ]);
    let probe = probe_asset(&ImportAssetRequest {
        name: Some("project.zip".to_owned()),
        bytes_base64: Some(encode_base64(&bundle)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("probe ZIP with one .spine project and companion");
    assert_eq!(probe.format, "spine-project", "{:?}", probe.detail);
    assert_eq!(probe.format_version, "3.8.7");
    let imported = import_asset(&ImportAssetRequest {
        name: Some("project.zip".to_owned()),
        bytes_base64: Some(encode_base64(&bundle)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("auto-import ZIP with one .spine project and companion");
    assert_eq!(imported.report.format, "spine-project");
    assert_eq!(imported.report.format_version, "3.8.7");
    assert_eq!(imported.report.achieved_level, "F4");
    assert_eq!(imported.project.name, "hero.spine");
    assert!(
        imported.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "hero.json"),
        "{:?}",
        imported.report.dependencies
    );
    let f15 = render_frame(&imported.project, 15).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from auto-selected project");
    assert_ne!(render_frame(&imported.project, 0).unwrap().pixels, f15.pixels);

    // Renamed project file: header skeleton name still finds the companion for auto-selection.
    let renamed = spine_project_fixture("3.8.7", "c072_00");
    let renamed_bundle = make_zip(vec![
        ZipEntry::deflated("pack/hero.spine", renamed),
        ZipEntry::deflated("pack/c072_00.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/c072_00.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/page.png", page.clone()),
    ]);
    let renamed_import = import_asset(&ImportAssetRequest {
        name: Some("renamed.zip".to_owned()),
        bytes_base64: Some(encode_base64(&renamed_bundle)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("auto-import renamed .spine project through header skeleton companion");
    assert_eq!(renamed_import.report.format, "spine-project");
    assert_eq!(renamed_import.report.achieved_level, "F4");
    assert_eq!(render_frame(&renamed_import.project, 15).unwrap().pixels, f15.pixels);

    // Two `.spine` projects with companions stay ambiguous and keep generic runtime selection.
    let ambiguous = make_zip(vec![
        ZipEntry::deflated("pack/heroA.spine", spine_project_fixture("3.8.7", "heroA")),
        ZipEntry::deflated("pack/heroA.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/heroA.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/heroB.spine", spine_project_fixture("3.8.7", "heroB")),
        ZipEntry::deflated("pack/heroB.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("pack/heroB.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("pack/page.png", page),
    ]);
    let ambiguous_import = import_asset(&ImportAssetRequest {
        name: Some("ambiguous.zip".to_owned()),
        bytes_base64: Some(encode_base64(&ambiguous)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ambiguous multi-project ZIP falls back to runtime selection");
    assert_eq!(ambiguous_import.report.format, "spine-json");
    assert_eq!(ambiguous_import.report.achieved_level, "F4");
}

#[test]
fn zip_top_level_sibling_export_and_renamed_unique_export_spine_project() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let rig = spine_fixture_json();
    let spine = spine_project_fixture("3.8.7", "hero");

    // Project folder and export folder are top-level siblings. Before the virtual ancestor-sibling
    // fix the ZIP scope scan never looked at siblings of a top-level project directory.
    let same_stem = make_zip(vec![
        ZipEntry::deflated("project/hero.spine", spine.clone()),
        ZipEntry::deflated("export/hero.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("export/hero.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("export/page.png", page.clone()),
    ]);
    let same_import = import_asset(&ImportAssetRequest {
        name: Some("same-stem.zip".to_owned()),
        bytes_base64: Some(encode_base64(&same_stem)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("top-level sibling export resolved through ZIP virtual ancestor scopes");
    assert_eq!(same_import.report.format, "spine-project");
    assert_eq!(same_import.report.achieved_level, "F4");
    assert_eq!(same_import.project.name, "hero.spine");
    assert!(
        same_import.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../export/hero.json"),
        "{:?}",
        same_import.report.dependencies
    );
    let blue = render_frame(&same_import.project, 15).unwrap();
    assert!(blue.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0));

    // Sibling export folder has a differently named single Spine export: both auto-selection and
    // explicit `.spine` entry pair it through the bounded unique-export fallback.
    let unique = make_zip(vec![
        ZipEntry::deflated("project/c072_00.spine", spine.clone()),
        ZipEntry::deflated("export/Character.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("export/Character.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("export/page.png", page.clone()),
    ]);
    let probe = probe_asset(&ImportAssetRequest {
        name: Some("unique.zip".to_owned()),
        bytes_base64: Some(encode_base64(&unique)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("probe ZIP with unique renamed sibling export");
    assert_eq!(probe.format, "spine-project", "{}", probe.detail);
    assert_eq!(probe.format_version, "3.8.7");
    let auto = import_asset(&ImportAssetRequest {
        name: Some("unique.zip".to_owned()),
        bytes_base64: Some(encode_base64(&unique)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("auto-import single .spine project with unique renamed sibling export");
    assert_eq!(auto.report.format, "spine-project");
    assert_eq!(auto.report.achieved_level, "F4");
    assert_eq!(auto.project.name, "c072_00.spine");
    assert!(
        auto.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "../export/Character.json"),
        "{:?}",
        auto.report.dependencies
    );
    assert_eq!(render_frame(&auto.project, 15).unwrap().pixels, blue.pixels);
    let explicit = import_asset(&ImportAssetRequest {
        name: Some("unique.zip".to_owned()),
        bytes_base64: Some(encode_base64(&unique)),
        entry: Some("project/c072_00.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("explicit .spine entry with unique renamed sibling export");
    assert_eq!(explicit.report.format, "spine-project");
    assert_eq!(explicit.report.achieved_level, "F4");

    // Two differently named Spine exports across sibling folders are ambiguous: auto-selection
    // must not claim the `.spine` project just because a project is present.
    let ambiguous_exports = make_zip(vec![
        ZipEntry::deflated("project/hero.spine", spine),
        ZipEntry::deflated("exportA/characterA.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("exportB/characterB.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("exportA/characterA.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("exportA/page.png", page),
    ]);
    let ambiguous_import = import_asset(&ImportAssetRequest {
        name: Some("ambiguous-exports.zip".to_owned()),
        bytes_base64: Some(encode_base64(&ambiguous_exports)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ambiguous sibling exports keep generic runtime selection");
    assert_eq!(ambiguous_import.report.format, "spine-json");
    assert_eq!(ambiguous_import.report.achieved_level, "F4");
}

#[test]
fn spine_project_unique_export_fallback_covers_renamed_child_export_and_rejects_ambiguity() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // Child export folder contains a single Spine export with a different stem and an extra
    // unrelated JSON: the real Spine JSON still wins as the only export stem.
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("export/Character.json".to_owned(), encode_base64(rig.as_bytes())),
        ("export/notes.json".to_owned(), encode_base64(br#"{"note":"not a spine export"}"#)),
        ("export/sheet.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("export/page.png".to_owned(), encode_base64(&page)),
    ]);
    let renamed = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("single renamed export in child folder pairs with project");
    assert_eq!(renamed.report.format, "spine-project");
    assert_eq!(renamed.report.achieved_level, "F4");
    assert!(
        renamed.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "export/Character.json"),
        "{:?}",
        renamed.report.dependencies
    );
    assert!(renamed.report.notes.iter().any(|n| n.contains("child export folder (`export/Character.json`)")), "{:?}", renamed.report.notes);
    assert!(render_frame(&renamed.project, 15).unwrap().pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0));

    // Two differently named exports in descendant folders are ambiguous: strict refuses to guess.
    let ambiguous: BTreeMap<String, String> = BTreeMap::from([
        ("export/Character.json".to_owned(), encode_base64(rig.as_bytes())),
        ("export/notes.json".to_owned(), encode_base64(br#"{"note":"not a spine export"}"#)),
        ("export/sheet.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("export/page.png".to_owned(), encode_base64(&page)),
        ("other/Other.json".to_owned(), encode_base64(rig.as_bytes())),
        ("other/sheet.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("other/page.png".to_owned(), encode_base64(&page)),
    ]);
    let err = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: ambiguous.clone(),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect_err("ambiguous descendant exports must not be guessed in strict mode");
    assert!(format!("{err:?}").contains("no usable companion export was found"), "{err:?}");
    let fallback = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: ambiguous,
        ..ImportAssetRequest::default()
    })
    .expect("non-strict keeps F0 metadata project for ambiguous descendant exports");
    assert_eq!(fallback.report.achieved_level, "F0");
    assert!(fallback.report.losses.iter().any(|l| l.code == "spine-project-not-runtime-export"));
}

#[test]
fn spine_project_single_renamed_local_export_ignores_unrelated_json_manifests() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // The project directory has one renamed Spine export (`Character.json`) alongside unrelated
    // manifest/package JSON. Those must not split the export groups or block the unique export.
    let resources: BTreeMap<String, String> = BTreeMap::from([
        ("Character.json".to_owned(), encode_base64(rig.as_bytes())),
        ("manifest.json".to_owned(), encode_base64(br#"{"name":"launcher","entry":"index.html"}"#)),
        ("package.json".to_owned(), encode_base64(br#"{"name":"asset-pack","version":"1.0.0"}"#)),
        ("Character.atlas".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
    ]);
    let imported = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: resources.clone(),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("unique renamed local export pairs despite unrelated manifest/package JSON");
    assert_eq!(imported.report.format, "spine-project");
    assert_eq!(imported.report.achieved_level, "F4");
    assert!(
        imported.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "Character.json"),
        "{:?}",
        imported.report.dependencies
    );
    let blue = render_frame(&imported.project, 15).unwrap();
    assert!(blue.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0));

    let bundle = make_zip(vec![
        ZipEntry::deflated("hero.spine", spine.clone()),
        ZipEntry::deflated("Character.json", rig.as_bytes().to_vec()),
        ZipEntry::deflated("manifest.json", br#"{"name":"launcher","entry":"index.html"}"#.to_vec()),
        ZipEntry::deflated("package.json", br#"{"name":"asset-pack","version":"1.0.0"}"#.to_vec()),
        ZipEntry::deflated("Character.atlas", atlas_text.as_bytes().to_vec()),
        ZipEntry::deflated("page.png", page.clone()),
    ]);
    let probe = probe_asset(&ImportAssetRequest {
        name: Some("with-manifests.zip".to_owned()),
        bytes_base64: Some(encode_base64(&bundle)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("probe ZIP equivalent");
    assert_eq!(probe.format, "spine-project");
    let auto = import_asset(&ImportAssetRequest {
        name: Some("with-manifests.zip".to_owned()),
        bytes_base64: Some(encode_base64(&bundle)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ZIP auto-import pairs unique renamed local export despite unrelated JSON manifests");
    assert_eq!(auto.report.format, "spine-project");
    assert_eq!(auto.report.achieved_level, "F4");
    assert_eq!(render_frame(&auto.project, 15).unwrap().pixels, blue.pixels);
    let explicit = import_asset(&ImportAssetRequest {
        name: Some("with-manifests.zip".to_owned()),
        bytes_base64: Some(encode_base64(&bundle)),
        entry: Some("hero.spine".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("explicit ZIP .spine entry pairs unique renamed local export despite unrelated manifests");
    assert_eq!(explicit.report.format, "spine-project");
    assert_eq!(explicit.report.achieved_level, "F4");

    // Two real Spine exports beside unrelated JSON stay ambiguous in strict mode.
    let mut ambiguous = resources;
    ambiguous.insert("Other.json".to_owned(), encode_base64(rig.as_bytes()));
    let err = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: ambiguous,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect_err("two local Spine exports must remain ambiguous");
    assert!(format!("{err:?}").contains("no usable companion export was found"), "{err:?}");
}

#[test]
fn spine_project_supports_official_json_txt_atlas_txt_and_skel_bytes_exports() {
    let page = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let spine = spine_project_fixture("3.8.7", "hero");
    let rig = spine_fixture_json();

    // Official Spine export naming: `.json.txt` + `.atlas.txt` beside `.spine`.
    let json_txt_resources: BTreeMap<String, String> = BTreeMap::from([
        ("hero.json.txt".to_owned(), encode_base64(rig.as_bytes())),
        ("hero.atlas.txt".to_owned(), encode_base64(atlas_text.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_json_txt = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: json_txt_resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect(".json.txt/.atlas.txt companion export imports");
    assert_eq!(by_json_txt.report.format, "spine-project");
    assert_eq!(by_json_txt.report.achieved_level, "F4");
    assert!(
        by_json_txt.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "hero.json.txt"),
        "{:?}",
        by_json_txt.report.dependencies
    );
    let f0 = render_frame(&by_json_txt.project, 0).unwrap();
    assert!(f0.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue atlas page painted from .atlas.txt");

    // Official binary export naming: `.skel.bytes` + `.atlas.txt`.
    let atlas_text_quad = atlas_text.replacen("partA", "quad", 1);
    let skel_txt_resources: BTreeMap<String, String> = BTreeMap::from([
        ("hero.skel.bytes".to_owned(), encode_base64(&spine_37_skel_bytes("hero"))),
        ("hero.atlas.txt".to_owned(), encode_base64(atlas_text_quad.as_bytes())),
        ("page.png".to_owned(), encode_base64(&page)),
    ]);
    let by_skel_bytes = import_asset(&ImportAssetRequest {
        name: Some("hero.spine".to_owned()),
        bytes_base64: Some(encode_base64(&spine)),
        resources_base64: skel_txt_resources,
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect(".skel.bytes/.atlas.txt companion export imports");
    assert_eq!(by_skel_bytes.report.format, "spine-project");
    assert_eq!(by_skel_bytes.report.achieved_level, "F4");
    assert!(
        by_skel_bytes.report.dependencies.iter().any(|d| d.kind == "spine-companion-export" && d.path == "hero.skel.bytes"),
        "{:?}",
        by_skel_bytes.report.dependencies
    );
    assert!(render_frame(&by_skel_bytes.project, 0).unwrap().pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0));

    // ZIP auto-selection recognizes `.skel.bytes` main entry and `.atlas.txt` sidecar.
    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("pack/hero.skel.bytes", spine_37_skel_bytes("hero")),
        ZipEntry::deflated("pack/hero.atlas.txt", atlas_text_quad.as_bytes().to_vec()),
        ZipEntry::deflated("pack/page.png", page),
    ]);
    let by_zip = import_asset(&ImportAssetRequest {
        name: Some("pack.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_bytes)),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("ZIP auto-selects .skel.bytes and loads .atlas.txt");
    assert_eq!(by_zip.report.format, "spine-skel");
    assert_eq!(by_zip.report.achieved_level, "F4");
    assert!(render_frame(&by_zip.project, 0).unwrap().pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0));
}

#[test]
fn zip_prefers_same_hash_supported_skel_over_derived_spine_json() {
    let derived_json = json!({
        "skeleton": { "hash": "hash", "spine": "4.1.0", "x": -8, "y": -8, "width": 16, "height": 16, "images": "" },
        "bones": [ { "name": "root" } ],
        "slots": [ { "name": "s1", "bone": "root", "attachment": "quad" } ],
        "skins": [ { "name": "default", "attachments": {
            "s1": { "quad": { "type": "region", "path": "quad", "width": 16, "height": 16, "scaleX": 2.0, "scaleY": 2.0 } }
        } } ],
        "animations": {}
    }).to_string();
    let zip_same = make_zip(vec![
        ZipEntry::deflated("hero/hero.json", derived_json.clone().into_bytes()),
        ZipEntry::deflated("hero/hero.skel", spine_37_skel_bytes("hash")),
    ]);
    let probe = probe_asset(&ImportAssetRequest {
        name: Some("bundle.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_same)),
        ..ImportAssetRequest::default()
    })
    .expect("probe bundle");
    assert_eq!(probe.format, "spine-skel");
    assert!(probe.detail.contains("hero.skel"), "probe detail: {}", probe.detail);
    let imported = import_asset(&ImportAssetRequest {
        name: Some("bundle.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_same)),
        ..ImportAssetRequest::default()
    })
    .expect("import bundle");
    assert_eq!(imported.report.format, "spine-skel");
    assert_eq!(imported.report.format_version, "3.7.93");
    assert_eq!(imported.report.layers_created, 1);

    let zip_other = make_zip(vec![
        ZipEntry::deflated("hero/hero.json", derived_json.into_bytes()),
        ZipEntry::deflated("hero/hero.skel", spine_37_skel_bytes("different-hash")),
    ]);
    let imported_other = import_asset(&ImportAssetRequest {
        name: Some("bundle.zip".to_owned()),
        bytes_base64: Some(encode_base64(&zip_other)),
        ..ImportAssetRequest::default()
    })
    .expect("import bundle with mismatched skel");
    assert_eq!(imported_other.report.format, "spine-json");
    assert_eq!(imported_other.report.format_version, "4.1.0");
}

#[test]
fn zip_nested_spine_atlas_page_prefers_package_parent_over_same_named_preview() {
    // Mirrors real collection archives: `<pkg>/新建文件夹/hero.json` + `.atlas` reference `hero.png`
    // stored one level up at `<pkg>/hero.png`, while a preview image with the same basename lives in
    // `0目录/hero.png` with different dimensions. The preview must never shadow the real atlas page.
    let real_page = make_rgba_png(32, 32, |_, _| [20, 220, 40, 255]);
    let preview = make_rgba_png(16, 16, |_, _| [220, 20, 40, 255]);
    let atlas_text = "hero.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let zip_bytes = make_zip(vec![
        ZipEntry::deflated("0目录/hero.png", preview),
        ZipEntry::deflated("pkg/hero.png", real_page),
        ZipEntry::deflated("pkg/新建文件夹/hero.json", spine_fixture_json().into_bytes()),
        ZipEntry::deflated("pkg/新建文件夹/hero.atlas", atlas_text.as_bytes().to_vec()),
    ]);
    let dir = temp_dir("zip-nested-atlas-page");
    let zip_path = dir.join("bundle.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();
    let res = import_asset(&ImportAssetRequest {
        path: Some(zip_path.to_string_lossy().into_owned()),
        entry: Some("pkg/新建文件夹/hero.json".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("nested spine zip import");
    assert!(!res.report.losses.iter().any(|l| l.code == "atlas-page-size-mismatch"), "real 32x32 page must be chosen, losses: {:?}", res.report.losses);
    let page = res.report.dependencies.iter().find(|d| d.kind == "texture-page").expect("texture-page dependency");
    assert_eq!(page.path, "pkg/hero.png", "atlas page must resolve to package parent, not 0目录 preview");
    assert!(page.detail.contains("32x32"), "decoded page must be the 32x32 atlas page: {}", page.detail);
    let region = res.project.assets.iter().find(|a| a.width == 24 && a.height == 24).expect("24x24 region extracted");
    let px = pixel_at(&region.rgba, 24, 0, 0);
    assert!(px[1] > 150 && px[0] < 100, "extracted region must come from the green real page, got {px:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spine_disk_nested_atlas_page_uses_unique_case_insensitive_basename_fallback() {
    let blue = make_rgba_png(32, 32, |_, _| [30, 90, 230, 255]);
    let atlas_text = "page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n";
    let dir = temp_dir("spine-disk-casefold-page");
    std::fs::create_dir_all(dir.join("atlas")).unwrap();
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    std::fs::write(dir.join("atlas/hero.json"), spine_fixture_json()).unwrap();
    std::fs::write(dir.join("atlas/hero.atlas"), atlas_text).unwrap();
    // Atlas declares `page.png`, the real page sits in a sibling subtree with uppercase name.
    std::fs::write(dir.join("textures/PAGE.PNG"), &blue).unwrap();
    let res = import_asset(&ImportAssetRequest {
        path: Some(dir.join("atlas/hero.json").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect("disk nested page resolves through unique case-insensitive traversal");
    assert_eq!(res.report.format, "spine-json");
    assert_eq!(res.report.achieved_level, "F4");
    let page = res.report.dependencies.iter().find(|d| d.kind == "texture-page").expect("texture-page dependency");
    assert!(page.path.ends_with("textures/PAGE.PNG"), "resolved texture path: {}", page.path);
    let f15 = render_frame(&res.project, 15).unwrap();
    assert!(f15.pixels.chunks_exact(4).any(|p| p[2] > 180 && p[0] < 80 && p[3] > 0), "blue nested page painted");

    // A second case-fold variant in another subtree is ambiguous: strict must not guess one.
    std::fs::create_dir_all(dir.join("textures_alt")).unwrap();
    std::fs::write(dir.join("textures_alt/page.PNG"), &blue).unwrap();
    let err = import_asset(&ImportAssetRequest {
        path: Some(dir.join("atlas/hero.json").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    })
    .expect_err("ambiguous case-fold disk pages must fail strict mode");
    assert!(format!("{err:?}").contains("Missing Spine atlas page texture `page.png`"), "{err:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// ORA OpenRaster
// ---------------------------------------------------------------------------

#[test]
fn ora_layers_compose_in_correct_z_order_and_strict_missing_src_errors() {
    // OpenRaster XML order is TOP first. Top layer = red square on upper-left 16x16; bottom = blue full canvas.
    let red = make_rgba_png(16, 16, |_, _| [255, 0, 0, 255]);
    let blue = make_rgba_png(32, 32, |_, _| [0, 0, 255, 255]);
    let stack_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<image w="32" h="32" xres="72" yres="72" version="0.0.3">
  <stack name="root">
    <layer name="TopRed" src="data/top.png" x="0" y="0" opacity="1.0" visibility="visible"/>
    <stack name="group" opacity="1.0">
      <layer name="BottomBlue" src="data/bottom.png" x="0" y="0" composite-op="svg:multiply"/>
    </stack>
  </stack>
</image>"#;
    let mut zw = ZipWriter::new();
    zw.push(ZipEntry::deflated("stack.xml", stack_xml.as_bytes().to_vec()));
    zw.push(ZipEntry::deflated("data/top.png", red));
    zw.push(ZipEntry::deflated("data/bottom.png", blue));
    let ora_bytes = make_zip(zw.entries().to_vec());

    let dir = temp_dir("ora");
    let ora_path = dir.join("sample.ora");
    std::fs::write(&ora_path, &ora_bytes).unwrap();

    let probe = probe_asset(&ImportAssetRequest { path: Some(ora_path.to_string_lossy().into_owned()), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(probe.format, "ora");

    let res = import_asset(&ImportAssetRequest {
        path: Some(ora_path.to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("ORA import");
    assert_eq!(res.report.format, "ora");
    assert_eq!(res.report.achieved_level, "F4");
    let layers = &res.project.components[0].layers;
    assert_eq!(layers.len(), 2);
    let top = layers.iter().find(|l| l.name == "TopRed").unwrap();
    let bottom = layers.iter().find(|l| l.name == "BottomBlue").unwrap();
    assert!(bottom.order < top.order, "bottom order {} must be < top order {}", bottom.order, top.order);

    let frame = render_frame(&res.project, 0).unwrap();
    let tl = pixel_at(&frame.pixels, frame.width, 8, 8);
    let br = pixel_at(&frame.pixels, frame.width, 26, 26);
    assert_eq!(tl[0..3], [255, 0, 0], "top-left (covered by top red layer) must render red, got {tl:?}");
    assert_eq!(br[0..3], [0, 0, 255], "bottom-right (uncovered blue bottom layer) must render blue, got {br:?}");
    let png = render_png(&res.project, 0).unwrap();
    save_render_png("ora-layer-order", &png);
    assert!(res.report.losses.iter().any(|l| l.code == "blend-mode-normalized"));

    // Strict mode fails atomically when a referenced layer PNG is absent.
    let mut zw_bad = ZipWriter::new();
    zw_bad.push(ZipEntry::deflated("stack.xml", stack_xml.as_bytes().to_vec()));
    zw_bad.push(ZipEntry::deflated("data/top.png", make_rgba_png(16, 16, |_, _| [255, 0, 0, 255])));
    let bad_ora = make_zip(zw_bad.entries().to_vec());
    let r_bad = import_asset(&ImportAssetRequest {
        name: Some("missing.ora".to_owned()),
        bytes_base64: Some(encode_base64(&bad_ora)),
        strict: true,
        ..ImportAssetRequest::default()
    });
    assert!(r_bad.is_err(), "strict ORA with missing PNG must fail");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// PNG sequence frame batch (T1-Seq)
// ---------------------------------------------------------------------------

#[test]
fn png_sequence_merges_into_one_layer_and_renders_ordered_frames() {
    let dir = temp_dir("png-seq");
    let colors = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 0, 255]];
    let seqs = [(0u32, 0usize), (1, 1), (2, 2), (4, 3)];
    for (num, cidx) in seqs {
        let png = make_rgba_png(16, 16, move |_, _| colors[cidx]);
        std::fs::write(dir.join(format!("walk_{num:02}.png")), png).unwrap();
    }
    // A single unrelated numeric PNG must NOT merge into the sequence.
    let solo = make_rgba_png(8, 8, |_, _| [10, 20, 30, 255]);
    std::fs::write(dir.join("solo_01.png"), &solo).unwrap();

    let res = import_asset(&ImportAssetRequest {
        path: Some(dir.join("walk_01.png").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("png sequence import");
    assert_eq!(res.report.format, "png");
    assert_eq!(res.report.layers_created, 1, "sequence must merge into a single Layer");
    assert_eq!(res.report.assets_created, 4);
    assert_eq!(res.project.duration_frames, 4);
    let frames = &res.project.components[0].layers[0].frames;
    assert_eq!(frames.len(), 4);
    assert!(frames.windows(2).all(|w| w[0] != w[1]), "each sequence frame switches element");

    for (f, expected_rgb) in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]].iter().enumerate() {
        let fr = render_frame(&res.project, f as u32).unwrap();
        assert_eq!(pixel_at(&fr.pixels, fr.width, 8, 8)[0..3], *expected_rgb, "frame {f} color mismatch");
    }
    assert!(res.report.notes.iter().any(|n| n.contains("0..=4") && n.contains("missing index slots: 1")), "notes report range & missing: {:?}", res.report.notes);

    let solo_res = import_asset(&ImportAssetRequest {
        path: Some(dir.join("solo_01.png").to_string_lossy().into_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).unwrap();
    assert_eq!(solo_res.report.assets_created, 1, "isolated numeric-named PNG must not be merged");
    assert!(!solo_res.report.notes.iter().any(|n| n.contains("T1-Seq")));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Texture atlases (JSON SubTexture rotated/trimmed, TexturePacker, Starling XML)
// ---------------------------------------------------------------------------

#[test]
fn json_and_starling_atlas_rotated_trim_pixel_restoration() {
    // Page 32x32. Packed block for rotated region at (x=4,y=4), packed 3x2 (packed_w=3, packed_h=2):
    // upright is 2x3: rows [R,G], [B,Y], [C,M].
    // Our rotation unpack: (ix,iy) -> original (ox=iy, oy=packed_w-1-ix) -> packed rows [C,B,R] and [M,Y,G].
    let r = [255, 0, 0, 255];
    let g = [0, 255, 0, 255];
    let b = [0, 0, 255, 255];
    let y = [255, 255, 0, 255];
    let c = [0, 255, 255, 255];
    let m = [255, 0, 255, 255];
    let packed_rows = [[c, b, r], [m, y, g]];
    let page = make_rgba_png(32, 32, |x, py| {
        if x >= 4 && x < 7 && py >= 4 && py < 6 {
            packed_rows[(py - 4) as usize][(x - 4) as usize]
        } else if x >= 16 && x < 20 && py >= 4 && py < 8 {
            [50, 150, 200, 255]
        } else {
            [0, 0, 0, 0]
        }
    });
    let page_name = "page.png";
    let atlas_json = json!({
        "imagePath": page_name,
        "SubTexture": [
            { "name": "hero", "x": 4, "y": 4, "width": 3, "height": 2, "rotated": true, "frameWidth": 5, "frameHeight": 6, "frameX": -2, "frameY": -1 },
            { "name": "star", "x": 16, "y": 4, "width": 4, "height": 4 }
        ]
    }).to_string();

    let mut resources = BTreeMap::new();
    resources.insert(page_name.to_owned(), encode_base64(&page));
    let p = probe_asset(&ImportAssetRequest { name: Some("tex.json".to_owned()), bytes_base64: Some(encode_base64(atlas_json.as_bytes())), resources_base64: resources.clone(), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(p.format, "texture-atlas-json");

    let res = import_asset(&ImportAssetRequest {
        name: Some("hero_tex.json".to_owned()),
        bytes_base64: Some(encode_base64(atlas_json.as_bytes())),
        resources_base64: resources.clone(),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("atlas json import");
    assert_eq!(res.report.format, "texture-atlas-json");
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.report.layers_created, 2);
    assert!(res.report.levels.iter().any(|l| l.level == "F1" && l.status == "achieved"));
    // Find 5x6 hero asset (untrimmed original canvas).
    let hero_asset = res.project.assets.iter().find(|a| a.width == 5 && a.height == 6).expect("hero 5x6 untrimmed canvas");
    assert_eq!(pixel_at(&hero_asset.rgba, 5, 2, 1), r, "unrotated (0,0) at trimmed offset (2,1)");
    assert_eq!(pixel_at(&hero_asset.rgba, 5, 3, 1), g, "unrotated (1,0)");
    assert_eq!(pixel_at(&hero_asset.rgba, 5, 2, 2), b, "unrotated (0,1)");
    assert_eq!(pixel_at(&hero_asset.rgba, 5, 3, 2), y, "unrotated (1,1)");
    assert_eq!(pixel_at(&hero_asset.rgba, 5, 2, 3), c, "unrotated (0,2)");
    assert_eq!(pixel_at(&hero_asset.rgba, 5, 3, 3), m, "unrotated (1,2)");
    assert_eq!(pixel_at(&hero_asset.rgba, 5, 0, 0)[3], 0, "trim margin transparent");

    // Starling XML with the same regions produces equivalent restored pixel canvases.
    let starling_xml = r#"<TextureAtlas imagePath="page.png">
        <SubTexture name="hero" x="4" y="4" width="3" height="2" rotated="true" frameWidth="5" frameHeight="6" frameX="-2" frameY="-1"/>
        <SubTexture name="star" x="16" y="4" width="4" height="4"/>
    </TextureAtlas>"#;
    let px = probe_asset(&ImportAssetRequest { name: Some("tex.xml".to_owned()), bytes_base64: Some(encode_base64(starling_xml.as_bytes())), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(px.format, "starling-atlas");
    let sx = import_asset(&ImportAssetRequest {
        name: Some("starling.xml".to_owned()),
        bytes_base64: Some(encode_base64(starling_xml.as_bytes())),
        resources_base64: resources.clone(),
        strict: true,
        ..ImportAssetRequest::default()
    }).unwrap();
    assert_eq!(sx.report.format, "starling-atlas");
    let shero = sx.project.assets.iter().find(|a| a.width == 5 && a.height == 6).unwrap();
    assert_eq!(pixel_at(&shero.rgba, 5, 2, 1), r);
    assert_eq!(pixel_at(&shero.rgba, 5, 3, 3), m);

    // TexturePacker `frames` map format.
    let tp = json!({
        "frames": {
            "spriteA": { "frame": { "x": 16, "y": 4, "w": 4, "h": 4 }, "rotated": false, "sourceSize": { "w": 4, "h": 4 }, "spriteSourceSize": { "x": 0, "y": 0, "w": 4, "h": 4 } }
        },
        "meta": { "image": "page.png" }
    }).to_string();
    let tpr = import_asset(&ImportAssetRequest {
        name: Some("tp.json".to_owned()),
        bytes_base64: Some(encode_base64(tp.as_bytes())),
        resources_base64: resources,
        strict: true,
        ..ImportAssetRequest::default()
    }).unwrap();
    assert_eq!(tpr.report.format, "texture-atlas-json");
    assert_eq!(tpr.project.assets.len(), 1);
    assert_eq!(pixel_at(&tpr.project.assets[0].rgba, 4, 1, 1), [50, 150, 200, 255]);
}

// ---------------------------------------------------------------------------
// DragonBones JSON native armature import
// ---------------------------------------------------------------------------

fn dragonbones_fixture(with_textures: bool, include_armature_display: bool) -> (String, String, Vec<u8>) {
    // Texture atlas page 64x64: `bodyFront` at (0,0) 32x32 red-orange, `bodyAlt` at (32,0) 32x32 blue, `armMesh` at (0,32) 32x32 green.
    let page = make_rgba_png(64, 64, |x, y| {
        if x < 32 && y < 32 { [220, 80, 30, 255] }
        else if x >= 32 && y < 32 { [30, 80, 220, 255] }
        else if y >= 32 && x < 32 { [40, 200, 90, 255] }
        else { [160, 120, 200, 255] }
    });
    let tex_json = json!({
        "name": "hero_tex",
        "imagePath": "hero_tex.png",
        "SubTexture": [
            { "name": "bodyFront", "x": 0, "y": 0, "width": 32, "height": 32 },
            { "name": "bodyAlt", "x": 32, "y": 0, "width": 32, "height": 32 },
            { "name": "armMesh", "x": 0, "y": 32, "width": 32, "height": 32 }
        ]
    }).to_string();

    // Weighted mesh 4-vertex quad for arm bone (raw bone index 1).
    // With slotPose = identity and bonePose = identity (q_b = v_local), component rest = rest_world[arm] * v_local.
    // Local vertices around origin (-12..12, -12..12) in slot/arm space.
    let mut displays_arm_slot = vec![
        json!({
            "name": "armMesh", "type": "mesh",
            "vertices": [-12, -12, 12, -12, 12, 12, -12, 12],
            "uvs": [0, 0, 1, 0, 1, 1, 0, 1],
            "triangles": [0, 1, 2, 0, 2, 3],
            "slotPose": [1, 0, 0, 1, 0, 0],
            "bonePose": [1, 1, 0, 0, 1, 0, 0],
            "weights": [1, 1, 1, 1, 1, 1, 1, 1]
        })
    ];
    if include_armature_display {
        displays_arm_slot.push(json!({ "name": "childArm", "type": "armature" }));
    }

    let ske = json!({
        "version": "5.5",
        "frameRate": 24,
        "name": "hero",
        "armature": [ {
            "name": "HeroArmature",
            "aabb": { "x": -60, "y": -120, "width": 120, "height": 160 },
            "bone": [
                { "name": "root", "transform": { "x": 0, "y": 0 } },
                { "name": "arm", "parent": "root", "transform": { "x": 0, "y": -40, "rotate": 10 } }
            ],
            "slot": [
                { "name": "body", "parent": "root", "displayIndex": 0 },
                { "name": "armSlot", "parent": "arm", "displayIndex": 0 }
            ],
            "skin": [ {
                "name": "default",
                "slot": [
                    { "name": "body", "display": [
                        { "name": "bodyFront", "type": "image", "pivot": { "x": 0.5, "y": 0.5 } },
                        { "name": "bodyAlt", "type": "image" }
                    ] },
                    { "name": "armSlot", "display": displays_arm_slot }
                ]
            } ],
            "animation": [
                {
                    "name": "wave",
                    "duration": 12,
                    "playTimes": 0,
                    "bone": [
                        { "name": "arm", "rotateFrame": [
                            { "duration": 6, "rotate": 0, "tweenEasing": 0 },
                            { "duration": 6, "rotate": 90 }
                        ] },
                        { "name": "root", "translateFrame": [
                            { "duration": 6, "x": 0, "y": 0 },
                            { "duration": 6, "x": 5, "y": -2 }
                        ] }
                    ],
                    "slot": [
                        { "name": "body", "displayFrame": [
                            { "duration": 6, "value": 0 },
                            { "duration": 6, "value": 1 }
                        ] }
                    ],
                    "frame": [
                        { "duration": 6, "event": { "name": "hit", "int": 1 } },
                        { "duration": 6 }
                    ]
                },
                { "name": "idle", "duration": 8 }
            ]
        } ]
    });
    let _ = with_textures;
    (ske.to_string(), tex_json, page)
}

#[test]
fn dragonbones_full_import_f1_f2_f4_bake_switch_and_render() {
    let (ske_text, tex_text, page_png) = dragonbones_fixture(true, false);
    let mut res_map = BTreeMap::new();
    res_map.insert("hero_ske.json".to_owned(), encode_base64(ske_text.as_bytes()));
    res_map.insert("hero_tex.json".to_owned(), encode_base64(tex_text.as_bytes()));
    res_map.insert("hero_tex.png".to_owned(), encode_base64(&page_png));

    let req = ImportAssetRequest {
        name: Some("hero_ske.json".to_owned()),
        bytes_base64: Some(encode_base64(ske_text.as_bytes())),
        resources_base64: res_map,
        animation: Some("wave".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    };
    let probe = probe_asset(&req).unwrap();
    assert_eq!(probe.format, "dragonbones-json");

    let res = import_asset(&req).expect("DragonBones import");
    assert_eq!(res.report.format, "dragonbones-json");
    assert!(res.report.levels.iter().any(|l| l.level == "F1" && l.status == "achieved"), "F1 levels: {:?} losses: {:?}", res.report.levels, res.report.losses);
    assert!(res.report.levels.iter().any(|l| l.level == "F2" && l.status == "achieved"));
    assert_eq!(res.report.achieved_level, "F4");
    assert!(res.report.verified_roundtrip);

    let comp = &res.project.components[0];
    let skel = comp.skeleton.as_ref().expect("skeleton imported");
    assert_eq!(skel.bones.len(), 2);
    assert!(!skel.pose_keys.is_empty(), "pose keys baked");
    // Check rotation delta at last key frame vs frame 0 on arm bone.
    let arm_bone = skel.bones.iter().find(|b| b.id.contains("arm")).unwrap();
    let rot_f0 = skel.pose_keys[0].locals[&arm_bone.id].rotation;
    let last = skel.pose_keys.len() - 1;
    let rot_last = skel.pose_keys[last].locals[&arm_bone.id].rotation;
    assert!((rot_last - rot_f0 - 90.0).abs() < 1.0, "arm rotation delta expected ~90 deg, got {rot_f0} -> {rot_last}");

    // Slot display switching: body has 2 display layers; at frame 0 only display 0 exposed, at last frame only display 1.
    let body_layers: Vec<_> = comp.layers.iter().filter(|l| l.name.starts_with("body")).collect();
    assert_eq!(body_layers.len(), 2, "body slot has 2 attachment layers");
    let active_body_at = |f: usize| body_layers.iter().filter(|l| l.frames.get(f).and_then(|x| x.as_deref()).is_some()).count();
    assert_eq!(active_body_at(0), 1, "exactly 1 body attachment active at frame 0");
    assert_eq!(active_body_at(last), 1, "exactly 1 body attachment active at last frame");
    let f0_active_id = body_layers.iter().find(|l| l.frames[0].is_some()).unwrap().id.clone();
    let fl_active_id = body_layers.iter().find(|l| l.frames[last].is_some()).unwrap().id.clone();
    assert_ne!(f0_active_id, fl_active_id, "different attachment element shown after displayFrame switch");

    assert!(comp.events.iter().any(|e| e.name == "hit"), "DragonBones event imported");

    let f0 = render_frame(&res.project, 0).unwrap();
    let fl = render_frame(&res.project, last as u32).unwrap();
    assert!(f0.pixels.chunks_exact(4).any(|p| p[3] > 0), "frame 0 paints pixels");
    assert_ne!(f0.pixels, fl.pixels, "animation changes rendered pixels");
    assert!(f0.pixels.chunks_exact(4).all(|p| !(p[0] == 255 && p[1] == 0 && p[2] == 255 && p[3] == 255)), "no magenta placeholder pixels");
    save_render_png("dragonbones-f0", &render_png(&res.project, 0).unwrap());
    save_render_png("dragonbones-flast", &render_png(&res.project, last as u32).unwrap());

    let reopened = Project::open(&res.project.save().unwrap()).unwrap();
    assert_eq!(render_frame(&reopened, last as u32).unwrap().pixels, fl.pixels, "roundtrip pixel identity");
}

#[test]
fn dragonbones_strict_missing_texture_errors_and_legacy_weights_supported() {
    let (ske_text, _tex, _png) = dragonbones_fixture(false, false);
    // Missing atlas and loose textures: strict must Err atomically.
    let r_strict = import_asset(&ImportAssetRequest {
        name: Some("hero_ske.json".to_owned()),
        bytes_base64: Some(encode_base64(ske_text.as_bytes())),
        strict: true,
        ..ImportAssetRequest::default()
    });
    assert!(r_strict.is_err(), "strict DB import without textures must Err");

    // Non-strict: honest F1 not-achieved with placeholder-texture loss.
    let r_loose = import_asset(&ImportAssetRequest {
        name: Some("hero_ske.json".to_owned()),
        bytes_base64: Some(encode_base64(ske_text.as_bytes())),
        strict: false,
        ..ImportAssetRequest::default()
    }).unwrap();
    assert!(!r_loose.report.levels.iter().any(|l| l.level == "F1" && l.status == "achieved"));
    assert!(r_loose.report.losses.iter().any(|l| l.code == "placeholder-texture"));

    // Legacy weighted mesh format: `bones` + `weights` interleaved with vertex pairs.
    let mut val: Value = serde_json::from_str(&ske_text).unwrap();
    let disp = &mut val["armature"][0]["skin"][0]["slot"][1]["display"][0];
    *disp = json!({
        "name": "armMesh", "type": "mesh",
        "vertices": [-8.0, -8.0, 8.0, -8.0, 8.0, 8.0, -8.0, 8.0],
        "uvs": [0, 0, 1, 0, 1, 1, 0, 1],
        "triangles": [0, 1, 2, 0, 2, 3],
        "bones": [1],
        "weights": [1, 0, 1.0, 1, 0, 1.0, 1, 0, 1.0, 1, 0, 1.0]
    });
    let mut res_map = BTreeMap::new();
    res_map.insert("hero_tex.json".to_owned(), encode_base64(_tex.as_bytes()));
    res_map.insert("hero_tex.png".to_owned(), encode_base64(&_png));
    let legacy = import_asset(&ImportAssetRequest {
        name: Some("hero_ske.json".to_owned()),
        bytes_base64: Some(encode_base64(val.to_string().as_bytes())),
        resources_base64: res_map,
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("legacy weights DB import");
    assert!(legacy.report.levels.iter().any(|l| l.level == "F1" && l.status == "achieved"));
    assert!(legacy.project.components[0].layers.iter().any(|l| matches!(l.deformers.first(), Some(LayerDeformer::Mesh { .. }))));

    // Nested child armature display must be honest and withhold F1.
    let (nested_text, tex_text, page_png) = dragonbones_fixture(true, true);
    let mut nested_res = BTreeMap::new();
    nested_res.insert("hero_tex.json".to_owned(), encode_base64(tex_text.as_bytes()));
    nested_res.insert("hero_tex.png".to_owned(), encode_base64(&page_png));
    let nested = import_asset(&ImportAssetRequest {
        name: Some("hero_ske.json".to_owned()),
        bytes_base64: Some(encode_base64(nested_text.as_bytes())),
        resources_base64: nested_res,
        strict: false,
        ..ImportAssetRequest::default()
    }).unwrap();
    assert!(!nested.report.levels.iter().any(|l| l.level == "F1" && l.status == "achieved"), "nested armature display must withhold F1");
    assert!(nested.report.losses.iter().any(|l| l.code == "dragonbones-armature-display-unmapped"));
}

// Minimal store-only ZIP writer that lets us write raw non-UTF8 (GBK) member name bytes
// with general purpose flag = 0 (no UTF-8 flag), matching Chinese Windows archivers.
fn make_raw_name_zip(name_bytes: &[u8], content: &[u8]) -> Vec<u8> {
    let crc = crc32(content);
    let size = content.len() as u32;
    let nlen = name_bytes.len() as u16;
    let mut out = Vec::new();
    // Local file header (30 bytes + name)
    out.extend_from_slice(&0x04034b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0u16.to_le_bytes()); // flag: NO utf-8 bit
    out.extend_from_slice(&0u16.to_le_bytes()); // method: store
    out.extend_from_slice(&0u16.to_le_bytes()); // mod time
    out.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&nlen.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // extra len
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(content);
    let cd_offset = out.len() as u32;
    // Central directory header
    out.extend_from_slice(&0x02014b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes()); // version made by
    out.extend_from_slice(&20u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0u16.to_le_bytes()); // flag
    out.extend_from_slice(&0u16.to_le_bytes()); // method
    out.extend_from_slice(&0u16.to_le_bytes()); // time
    out.extend_from_slice(&0x5421u16.to_le_bytes()); // date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&nlen.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // extra
    out.extend_from_slice(&0u16.to_le_bytes()); // comment
    out.extend_from_slice(&0u16.to_le_bytes()); // disk start
    out.extend_from_slice(&0u16.to_le_bytes()); // internal attr
    out.extend_from_slice(&0u32.to_le_bytes()); // external attr
    out.extend_from_slice(&0u32.to_le_bytes()); // local header offset
    out.extend_from_slice(name_bytes);
    let cd_size = (out.len() as u32) - cd_offset;
    // EOCD
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // disk numbers
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn zip_gbk_non_utf8_member_names_decode_to_utf8_for_entry_matching() {
    // GBK bytes of "素材/贴图红.png" without UTF-8 flag.
    let gbk_name: Vec<u8> = "cbd8b2c42fccf9cdbcbaec2e706e67".as_bytes().chunks_exact(2).map(|p| {
        u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap()
    }).collect();
    let png = make_rgba_png(12, 12, |_, _| [200, 30, 40, 255]);
    let zip_bytes = make_raw_name_zip(&gbk_name, &png);
    let dir = temp_dir("gbk-zip");
    let zp = dir.join("gbk素材包.zip");
    std::fs::write(&zp, &zip_bytes).unwrap();

    let res = import_asset(&ImportAssetRequest {
        path: Some(zp.to_string_lossy().into_owned()),
        entry: Some("素材/贴图红.png".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("UTF-8 entry path must match GBK-encoded ZIP member name");
    assert_eq!(res.project.assets[0].width, 12);
    assert_eq!(pixel_at(&res.project.assets[0].rgba, 12, 6, 6), [200, 30, 40, 255]);

    // Chinese basename-only entry selection also resolves via by_bare index.
    let res2 = import_asset(&ImportAssetRequest {
        path: Some(zp.to_string_lossy().into_owned()),
        entry: Some("贴图红.png".to_owned()),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("GBK basename lookup");
    assert_eq!(res2.project.assets[0].width, 12);
    let _ = std::fs::remove_dir_all(&dir);
}
