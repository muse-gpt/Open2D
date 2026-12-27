use open2d::import::{encode_base64, import_asset, probe_asset, ImportAssetRequest};
use open2d::render_frame;

fn pixel_at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let o = ((y * width + x) * 4) as usize;
    [rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]]
}

// ---- zlib stored-block compressor (RFC 1950/1951, no external crate needed) ----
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
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
    } else {
        let chunks: Vec<&[u8]> = data.chunks(65535).collect();
        for (i, ch) in chunks.iter().enumerate() {
            let is_last = i + 1 == chunks.len();
            out.push(if is_last { 1 } else { 0 });
            let len = ch.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(ch);
        }
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

#[allow(dead_code)]
struct AseBuilder {
    width: u16,
    height: u16,
    depth: u16,
    speed: u16,
    flags: u32,
    transparent: u8,
    layers: Vec<Vec<u8>>, // layer chunk payloads
    frames: Vec<Vec<u8>>, // each frame is Vec of encoded chunk bytes
    palette_chunks: Vec<u8>,
}

fn push_u16(v: &mut Vec<u8>, n: u16) {
    v.extend_from_slice(&n.to_le_bytes());
}
fn push_i16(v: &mut Vec<u8>, n: i16) {
    v.extend_from_slice(&n.to_le_bytes());
}
fn push_u32(v: &mut Vec<u8>, n: u32) {
    v.extend_from_slice(&n.to_le_bytes());
}
fn push_str(v: &mut Vec<u8>, s: &str) {
    push_u16(v, s.len() as u16);
    v.extend_from_slice(s.as_bytes());
}

fn make_chunk(ctype: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    push_u32(&mut out, (payload.len() + 6) as u32);
    push_u16(&mut out, ctype);
    out.extend_from_slice(payload);
    out
}

fn layer_chunk(flags: u16, kind: u16, level: u16, blend: u16, opacity: u8, name: &str, tileset_id: u32) -> Vec<u8> {
    let mut p = Vec::new();
    push_u16(&mut p, flags);
    push_u16(&mut p, kind);
    push_u16(&mut p, level);
    push_u16(&mut p, 0);
    push_u16(&mut p, 0);
    push_u16(&mut p, blend);
    p.push(opacity);
    p.extend_from_slice(&[0, 0, 0]);
    push_str(&mut p, name);
    if kind == 2 {
        push_u32(&mut p, tileset_id);
    }
    make_chunk(0x2004, &p)
}

fn cel_chunk(layer_idx: u16, x: i16, y: i16, opacity: u8, z: i16, content: CelSpec, precise: Option<(f32, f32)>) -> Vec<u8> {
    let mut p = Vec::new();
    push_u16(&mut p, layer_idx);
    push_i16(&mut p, x);
    push_i16(&mut p, y);
    p.push(opacity);
    let ctype = match content {
        CelSpec::Raw { .. } => 0,
        CelSpec::Linked(_) => 1,
        CelSpec::Compressed { .. } => 2,
        CelSpec::Tilemap { .. } => 3,
    };
    push_u16(&mut p, ctype);
    push_i16(&mut p, z);
    p.extend_from_slice(&[0; 5]);
    match content {
        CelSpec::Raw { w, h, rgba } => {
            push_u16(&mut p, w);
            push_u16(&mut p, h);
            p.extend_from_slice(&rgba);
        }
        CelSpec::Linked(frame) => push_u16(&mut p, frame),
        CelSpec::Compressed { w, h, rgba } => {
            push_u16(&mut p, w);
            push_u16(&mut p, h);
            p.extend_from_slice(&zlib_store(&rgba));
        }
        CelSpec::Tilemap { w_tiles, h_tiles, masks, words } => {
            push_u16(&mut p, w_tiles);
            push_u16(&mut p, h_tiles);
            push_u16(&mut p, 32);
            for m in masks {
                push_u32(&mut p, m);
            }
            p.extend_from_slice(&[0; 10]);
            p.extend_from_slice(&zlib_store(&words));
        }
    }
    let mut out = make_chunk(0x2005, &p);
    if let Some((w, h)) = precise {
        let mut ep = Vec::new();
        push_u32(&mut ep, 1);
        ep.extend_from_slice(&((4i32 << 16) as u32).to_le_bytes());
        ep.extend_from_slice(&((4i32 << 16) as u32).to_le_bytes());
        ep.extend_from_slice(&(((w as i32) << 16) as u32).to_le_bytes());
        ep.extend_from_slice(&(((h as i32) << 16) as u32).to_le_bytes());
        ep.extend_from_slice(&[0; 16]);
        out.extend_from_slice(&make_chunk(0x2006, &ep));
    }
    out
}

#[allow(dead_code)]
enum CelSpec {
    Raw { w: u16, h: u16, rgba: Vec<u8> },
    Linked(u16),
    Compressed { w: u16, h: u16, rgba: Vec<u8> },
    Tilemap { w_tiles: u16, h_tiles: u16, masks: [u32; 4], words: Vec<u8> },
}

fn tags_chunk(tags: &[(u16, u16, u8, &str)]) -> Vec<u8> {
    let mut p = Vec::new();
    push_u16(&mut p, tags.len() as u16);
    p.extend_from_slice(&[0; 8]);
    for &(from, to, dir, name) in tags {
        push_u16(&mut p, from);
        push_u16(&mut p, to);
        p.push(dir);
        push_u16(&mut p, 0); // repeat
        p.extend_from_slice(&[0; 6]);
        p.extend_from_slice(&[255, 0, 0]);
        p.push(0);
        push_str(&mut p, name);
    }
    make_chunk(0x2018, &p)
}

fn solid_rgba(w: u32, h: u32, c: [u8; 4]) -> Vec<u8> {
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..w * h {
        v.extend_from_slice(&c);
    }
    v
}

fn build_ase(
    w: u16,
    h: u16,
    depth: u16,
    flags: u32,
    transparent: u8,
    durations: &[u16],
    layer_chunks: &[Vec<u8>],
    frame_cels: Vec<Vec<Vec<u8>>>,
    extra_frame0_chunks: Vec<Vec<u8>>,
) -> Vec<u8> {
    let mut frames_bin: Vec<u8> = Vec::new();
    let frame_count = durations.len();
    for f in 0..frame_count {
        let mut fbody = Vec::new();
        if f == 0 {
            for lc in layer_chunks {
                fbody.extend_from_slice(lc);
            }
            for c in &extra_frame0_chunks {
                fbody.extend_from_slice(c);
            }
        }
        for cel in &frame_cels[f] {
            fbody.extend_from_slice(cel);
        }
        let mut fheader = Vec::new();
        let total_size = 16 + fbody.len();
        push_u32(&mut fheader, total_size as u32);
        push_u16(&mut fheader, 0xF1FA);
        let mut real_chunks = 0u32;
        let mut off = 0usize;
        while off + 6 <= fbody.len() {
            let cs = u32::from_le_bytes([fbody[off], fbody[off + 1], fbody[off + 2], fbody[off + 3]]) as usize;
            if cs < 6 { break; }
            off += cs;
            real_chunks += 1;
        }
        push_u16(&mut fheader, real_chunks as u16);
        push_u16(&mut fheader, durations[f]);
        push_u16(&mut fheader, 0);
        push_u32(&mut fheader, real_chunks);
        frames_bin.extend_from_slice(&fheader);
        frames_bin.extend_from_slice(&fbody);
    }

    let total_file = 128 + frames_bin.len();
    let mut out = vec![0u8; 128];
    out[0..4].copy_from_slice(&(total_file as u32).to_le_bytes());
    out[4..6].copy_from_slice(&0xA5E0u16.to_le_bytes());
    out[6..8].copy_from_slice(&(frame_count as u16).to_le_bytes());
    out[8..10].copy_from_slice(&w.to_le_bytes());
    out[10..12].copy_from_slice(&h.to_le_bytes());
    out[12..14].copy_from_slice(&depth.to_le_bytes());
    out[14..18].copy_from_slice(&flags.to_le_bytes());
    out[18..20].copy_from_slice(&100u16.to_le_bytes());
    out[28] = transparent;
    out[32..34].copy_from_slice(&0u16.to_le_bytes());
    out[34] = 1;
    out[35] = 1;
    out.extend_from_slice(&frames_bin);
    out
}

#[allow(dead_code)]
fn fbody_chunk_count(layer_chunks: &[Vec<u8>], f: usize, extra: &[Vec<u8>], cels: &[Vec<u8>]) -> usize {
    let mut n = extra.len() + cels.len();
    if f == 0 {
        n += layer_chunks.len();
    }
    n
}

fn request_for(bytes: &[u8], name: &str) -> ImportAssetRequest {
    ImportAssetRequest {
        name: Some(name.to_owned()),
        bytes_base64: Some(encode_base64(bytes)),
        strict: true,
        ..ImportAssetRequest::default()
    }
}

#[test]
fn aseprite_rgba_group_linked_zlib_precise_and_tags() {
    // Layer layout:
    // idx0: bg (level 0, normal)
    // idx1: grp (level 0, group, opacity 128)
    // idx2: top (level 1, inside grp)
    // idx3: fg (level 0, normal)
    let layers = vec![
        layer_chunk(1, 0, 0, 0, 255, "bg", 0),
        layer_chunk(1, 1, 0, 0, 128, "grp", 0),
        layer_chunk(1, 0, 1, 0, 255, "top", 0),
        layer_chunk(1, 0, 0, 0, 255, "fg", 0),
    ];

    let f0 = vec![
        cel_chunk(0, 0, 0, 255, 0, CelSpec::Compressed { w: 32, h: 24, rgba: solid_rgba(32, 24, [0, 0, 255, 255]) }, None),
        cel_chunk(2, 4, 4, 255, 0, CelSpec::Compressed { w: 4, h: 4, rgba: solid_rgba(4, 4, [0, 255, 0, 255]) }, Some((8.0, 8.0))),
        cel_chunk(3, 20, 14, 255, 0, CelSpec::Compressed { w: 4, h: 4, rgba: solid_rgba(4, 4, [255, 255, 0, 255]) }, None),
    ];
    // Frame 1: bg linked to frame 0, fg linked to frame 0, top new red cel at (8,8)
    let f1 = vec![
        cel_chunk(0, 0, 0, 255, 0, CelSpec::Linked(0), None),
        cel_chunk(2, 8, 8, 255, 0, CelSpec::Compressed { w: 4, h: 4, rgba: solid_rgba(4, 4, [255, 0, 0, 255]) }, None),
        cel_chunk(3, 20, 14, 255, 0, CelSpec::Linked(0), None),
    ];
    let extra0 = vec![tags_chunk(&[(0, 1, 0, "idle"), (1, 1, 0, "blink")])];
    let ase = build_ase(32, 24, 32, 3, 0, &[100, 100], &layers, vec![f0, f1], extra0);

    // Rename extension to .bin to prove content-based detection.
    let pr = probe_asset(&ImportAssetRequest { name: Some("sprite.bin".to_owned()), bytes_base64: Some(encode_base64(&ase)), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(pr.format, "aseprite");
    assert!(pr.confident);

    let res = import_asset(&request_for(&ase, "hero.aseprite")).unwrap();
    assert_eq!(res.report.format, "aseprite");
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.report.layers_created, 3, "group flattened, 3 normal layers kept");
    assert_eq!(res.report.animations.len(), 2);
    assert!(res.report.animations[0].imported && !res.report.animations[1].imported);
    assert_eq!(res.project.fps, 10, "gcd(100,100)=100ms -> 10 fps exact");
    assert_eq!(res.project.duration_frames, 2);
    assert!(res.report.verified_roundtrip);

    let top_layer = res.project.components[0].layers.iter().find(|l| l.name == "top").unwrap();
    assert!((top_layer.opacity - 128.0 / 255.0).abs() < 1e-4, "group opacity folded into top layer: {}", top_layer.opacity);
    assert_eq!(top_layer.frames.len(), 2);

    let fr0 = render_frame(&res.project, 0).unwrap();
    // fg yellow at (20,14) 4x4 -> pixel (21,15) exact yellow (fg outside group)
    assert_eq!(pixel_at(&fr0.pixels, fr0.width, 21, 15), [255, 255, 0, 255], "fg yellow at f0");
    assert_eq!(pixel_at(&fr0.pixels, fr0.width, 30, 2), [0, 0, 255, 255], "bg blue uncovered corner");
    // top layer green cel scaled by Cel Extra from 4x4 to 8x8 at (4,4) -> (10,10) is inside, (12,12) outside
    let inside_top = pixel_at(&fr0.pixels, fr0.width, 10, 10);
    assert!(inside_top[1] > 120 && inside_top[1] < 150, "scaled green cel blended with group opacity: {inside_top:?}");
    assert_eq!(pixel_at(&fr0.pixels, fr0.width, 13, 13), [0, 0, 255, 255], "outside precise bounds stays blue");

    let fr1 = render_frame(&res.project, 1).unwrap();
    assert_eq!(pixel_at(&fr1.pixels, fr1.width, 21, 15), [255, 255, 0, 255], "linked fg still yellow at f1");
    let red_at_f1 = pixel_at(&fr1.pixels, fr1.width, 9, 9);
    assert!(red_at_f1[0] > 120 && red_at_f1[2] < 150, "new red cel visible at f1: {red_at_f1:?}");
    // Element asset size reflects uncompressed 4x4 cel
    let top_asset_count = res.project.assets.iter().filter(|a| a.width == 4 && a.height == 4).count();
    assert!(top_asset_count >= 2, "top frame assets cached properly: {}", top_asset_count);

    // Select second tag `blink` -> source range only frame 1
    let mut req_blink = request_for(&ase, "hero.aseprite");
    req_blink.animation = Some("blink".to_owned());
    let rb = import_asset(&req_blink).unwrap();
    assert_eq!(rb.project.duration_frames, 1);
    assert!(rb.report.animations[1].imported && !rb.report.animations[0].imported);
    let rb_fr = render_frame(&rb.project, 0).unwrap();
    let red_b = pixel_at(&rb_fr.pixels, rb_fr.width, 9, 9);
    assert!(red_b[0] > 120 && red_b[2] < 150, "blink tag selects source frame 1 content: {red_b:?}");

    // Unknown tag strict -> Err atomically
    let mut req_bad = request_for(&ase, "hero.aseprite");
    req_bad.animation = Some("nonexistent".to_owned());
    assert!(import_asset(&req_bad).is_err());
}

#[test]
fn aseprite_indexed_old_palette_transparent_index() {
    let layers = vec![
        layer_chunk(1 | 8, 0, 0, 0, 255, "Background", 0), // flags bit 8 = background
        layer_chunk(1, 0, 0, 0, 255, "Sprite", 0),
    ];
    // Old palette 0x0004: 1 packet skip=1 (index 0 untouched -> black), count=2 colors: idx1=red, idx2=green
    let mut pal_p = Vec::new();
    push_u16(&mut pal_p, 1);
    pal_p.push(1); // skip index 0
    pal_p.push(2); // 2 colors
    pal_p.extend_from_slice(&[255, 0, 0]); // idx 1
    pal_p.extend_from_slice(&[0, 255, 0]); // idx 2
    let pal_chunk = make_chunk(0x0004, &pal_p);

    // 4x2 sprite. transparent index = 2 (green index reused as transparency on non-bg layers).
    // Background pixels [0,1,2,1] -> idx0 black, idx1 red, idx2 green (not transparent on bg!), idx1 red
    let bg_raw = vec![0u8, 1, 2, 1, 1, 1, 1, 1]; // 4x2 rows: row0 [0,1,2,1], row1 [1,1,1,1]
    // Sprite pixels [2,2,2,2] -> transparent everywhere on top layer
    let sp_raw = vec![2u8; 8];
    let make_cel8 = |li: u16, data: &[u8]| {
        let mut p = Vec::new();
        push_u16(&mut p, li);
        push_i16(&mut p, 0);
        push_i16(&mut p, 0);
        p.push(255);
        push_u16(&mut p, 2);
        push_i16(&mut p, 0);
        p.extend_from_slice(&[0; 5]);
        push_u16(&mut p, 4);
        push_u16(&mut p, 2);
        p.extend_from_slice(&zlib_store(data));
        make_chunk(0x2005, &p)
    };
    let ase = build_ase(4, 2, 8, 1, 2, &[120], &layers, vec![vec![make_cel8(0, &bg_raw), make_cel8(1, &sp_raw)]], vec![pal_chunk]);
    let res = import_asset(&request_for(&ase, "indexed.ase")).unwrap();
    assert_eq!(res.report.achieved_level, "F4");
    let bg_asset = res.project.assets.iter().find(|a| a.width == 4 && a.height == 2).unwrap();
    assert_eq!(&bg_asset.rgba[0..4], &[0, 0, 0, 255], "idx 0 black");
    assert_eq!(&bg_asset.rgba[4..8], &[255, 0, 0, 255], "idx 1 red via skipped packet cursor");
    assert_eq!(&bg_asset.rgba[8..12], &[0, 255, 0, 255], "background layer keeps green color even at transparent index");
    // Top sprite asset has alpha 0 everywhere because index 2 is transparent
    let sp_asset = res.project.assets.iter().find(|a| a.width == 4 && a.height == 2 && a.rgba.chunks_exact(4).all(|px| px[3] == 0)).unwrap();
    assert!(sp_asset.rgba.iter().skip(3).step_by(4).all(|&a| a == 0), "non-background transparent index produces alpha 0");
    let fr = render_frame(&res.project, 0).unwrap();
    assert_eq!((fr.width, fr.height), (4, 2));
    assert!(fr.pixels.iter().skip(3).step_by(4).all(|&a| a == 255), "background covers full canvas so final alpha is opaque");
}

#[test]
fn aseprite_tilemap_composition_and_flips() {
    // 2x2 tile size. Tileset has 2 tiles vertically stacked (tile_w=2, tile_h=2, num_tiles=2):
    // tile0 (id=1, because flags bit4 set means id 0 is empty! Let's use flags=2|4 so empty tile is id 0):
    //   tile0 (empty slot 0, 4 pixels magenta - should never be drawn since empty_id_zero)
    //   tile1 (id=1): asymmetric red/green: (0,0)R (1,0)G / (0,1)B (1,1)W
    // So num_tiles=2, row0 is empty placeholder, row1 is our pattern.
    let mut ts_pixels = Vec::new();
    ts_pixels.extend_from_slice(&solid_rgba(2, 2, [255, 0, 255, 255]));
    ts_pixels.extend_from_slice(&[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]);
    let mut ts_p = Vec::new();
    push_u32(&mut ts_p, 7); // tileset id 7
    push_u32(&mut ts_p, 2 | 4); // embedded image + tile id 0 is empty
    push_u32(&mut ts_p, 2); // num_tiles
    push_u16(&mut ts_p, 2); // tile_w
    push_u16(&mut ts_p, 2); // tile_h
    push_u16(&mut ts_p, 1); // base index (UI only)
    ts_p.extend_from_slice(&[0; 14]);
    push_str(&mut ts_p, "Tiles");
    push_u32(&mut ts_p, (ts_pixels.len() + 0) as u32); // zlib length filled below
    let comp_ts = zlib_store(&ts_pixels);
    let clen_pos = ts_p.len() - 4;
    ts_p[clen_pos..clen_pos + 4].copy_from_slice(&(comp_ts.len() as u32).to_le_bytes());
    ts_p.extend_from_slice(&comp_ts);
    let ts_chunk = make_chunk(0x2023, &ts_p);

    let layers = vec![layer_chunk(1, 2, 0, 0, 255, "TileLayer", 7)];
    // 3 tiles wide x 1 tall: cell0 = tile 1 plain, cell1 = tile 1 X-flipped, cell2 = tile 0 (empty)
    let words = {
        let mut w = Vec::new();
        w.extend_from_slice(&1u32.to_le_bytes());
        w.extend_from_slice(&(1u32 | (1 << 16)).to_le_bytes()); // bit 16 = x flip in default Aseprite masks (test mask below uses explicit)
        w.extend_from_slice(&0u32.to_le_bytes());
        w
    };
    // Use masks: id_mask=0xffff, x_mask=0x10000, y_mask=0x20000, diag_mask=0x40000
    let masks = [0x0000ffff, 0x00010000, 0x00020000, 0x00040000];
    let _ = words;
    let mut tw = Vec::new();
    tw.extend_from_slice(&1u32.to_le_bytes());
    tw.extend_from_slice(&(1u32 | 0x00010000).to_le_bytes());
    tw.extend_from_slice(&0u32.to_le_bytes());
    let cel = cel_chunk(0, 0, 0, 255, 0, CelSpec::Tilemap { w_tiles: 3, h_tiles: 1, masks, words: tw }, None);
    let ase = build_ase(6, 2, 32, 1, 0, &[50], &layers, vec![vec![cel]], vec![ts_chunk]);

    let res = import_asset(&request_for(&ase, "tiles.aseprite")).unwrap();
    assert_eq!(res.report.layers_created, 1);
    let tm_asset = &res.project.assets[0];
    assert_eq!((tm_asset.width, tm_asset.height), (6, 2));
    let px = |x: u32, y: u32| pixel_at(&tm_asset.rgba, 6, x, y);
    // Cell 0 tile 1 unflipped: (0,0)=R (1,0)=G / (0,1)=B (1,1)=W
    assert_eq!(px(0, 0), [255, 0, 0, 255]);
    assert_eq!(px(1, 0), [0, 255, 0, 255]);
    assert_eq!(px(0, 1), [0, 0, 255, 255]);
    // Cell 1 tile 1 X-flipped: (2,0) should be G (from x=1), (3,0) should be R (from x=0)
    assert_eq!(px(2, 0), [0, 255, 0, 255], "x-flip right of flipped tile gets original left green");
    assert_eq!(px(3, 0), [255, 0, 0, 255], "x-flip left of flipped tile gets original right red");
    // Cell 2 tile 0 is empty -> alpha 0
    assert_eq!(px(4, 0)[3], 0, "empty tile id 0 stays transparent");
}

#[test]
fn aseprite_strict_corrupt_atomic_error() {
    let ase = build_ase(
        8, 8, 32, 1, 0, &[100],
        &[layer_chunk(1, 0, 0, 0, 255, "L", 0)],
        vec![vec![cel_chunk(0, 0, 0, 255, 0, CelSpec::Compressed { w: 2, h: 2, rgba: solid_rgba(2, 2, [10, 20, 30, 255]) }, None)]],
        vec![],
    );
    // Corrupt zlib stream byte inside cel payload
    let mut bad = ase.clone();
    let pos = bad.windows(2).position(|w| w == [0x78, 0x01]).expect("zlib header present");
    bad[pos + 5] ^= 0xff;
    bad[pos + 6] ^= 0xff;
    let mut req = request_for(&bad, "broken.aseprite");
    assert!(import_asset(&req).is_err(), "corrupted compressed cel must fail strict import");

    // Empty pixel layer only
    let empty_ase = build_ase(8, 8, 32, 1, 0, &[100], &[layer_chunk(1, 0, 0, 0, 255, "Empty", 0)], vec![vec![]], vec![]);
    req = request_for(&empty_ase, "empty.aseprite");
    assert!(import_asset(&req).is_err(), "strict rejects document without pixel layers");
}


// ---------------- GIF / APNG ----------------
use std::collections::HashMap;
use data_checksum::crc32;
use data_compression::{DeflateLevel, Zlib};

struct LzwEncoder {
    min_code_size: u8,
}

impl LzwEncoder {
    fn encode(&self, pixels: &[u8]) -> Vec<u8> {
        let clear = 1u16 << self.min_code_size;
        let end = clear + 1;
        let mut table = HashMap::<Vec<u8>, u16>::new();
        for i in 0..clear {
            table.insert(vec![i as u8], i as u16);
        }
        let mut width = (self.min_code_size + 1) as u32;
        let mut next_code = end + 1;
        let mut out: Vec<u8> = Vec::new();
        let mut buf: u32 = 0;
        let mut bits: u32 = 0;
        let emit = |code: u16, w: u32, out: &mut Vec<u8>, buf: &mut u32, bits: &mut u32| {
            *buf |= u32::from(code) << *bits;
            *bits += w;
            while *bits >= 8 {
                out.push(*buf as u8);
                *buf >>= 8;
                *bits -= 8;
            }
        };
        emit(clear, width, &mut out, &mut buf, &mut bits);
        if pixels.is_empty() {
            emit(end, width, &mut out, &mut buf, &mut bits);
            if bits > 0 { out.push(buf as u8); }
            return out;
        }
        let mut cur = vec![pixels[0]];
        for &k in &pixels[1..] {
            let mut wk = cur.clone();
            wk.push(k);
            if table.contains_key(&wk) {
                cur = wk;
            } else {
                let code = table[&cur];
                emit(code, width, &mut out, &mut buf, &mut bits);
                if next_code < 4096 {
                    table.insert(wk, next_code);
                    next_code += 1;
                    if next_code > (1u16 << width) && width < 12 {
                        width += 1;
                    }
                } else {
                    // Dictionary full: emit CLEAR at current 12-bit width, then reset.
                    emit(clear, width, &mut out, &mut buf, &mut bits);
                    table.clear();
                    for i in 0..clear {
                        table.insert(vec![i as u8], i as u16);
                    }
                    next_code = end + 1;
                    width = (self.min_code_size + 1) as u32;
                }
                cur = vec![k];
            }
        }
        emit(table[&cur], width, &mut out, &mut buf, &mut bits);
        emit(end, width, &mut out, &mut buf, &mut bits);
        if bits > 0 { out.push(buf as u8); }
        out
    }
}

fn gif_sub_blocks(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for ch in data.chunks(255) {
        out.push(ch.len() as u8);
        out.extend_from_slice(ch);
    }
    out.push(0);
    out
}

struct GifFrameSpec {
    left: u16,
    top: u16,
    w: u16,
    h: u16,
    indices: Vec<u8>,
    interlace: bool,
    disposal: u8,
    transparent: Option<u8>,
    delay_cs: u16,
    lct: Option<Vec<[u8; 3]>>,
}

fn build_gif(w: u16, h: u16, gct: &[[u8; 3]], frames: &[GifFrameSpec], loop_count: Option<u16>) -> Vec<u8> {
    let mut out = b"GIF89a".to_vec();
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    // GCT flag + size bits: find N such that 2^(N+1) >= gct.len()
    let mut n = 0u8;
    while (1usize << (n + 1)) < gct.len() { n += 1; }
    out.push(0x80 | n);
    out.push(0); // bg index
    out.push(0); // aspect
    for i in 0..(1usize << (n + 1)) {
        let c = gct.get(i).copied().unwrap_or([0, 0, 0]);
        out.extend_from_slice(&c);
    }
    if let Some(lc) = loop_netscape_bytes(loop_count) {
        out.extend_from_slice(&lc);
    }
    for fr in frames {
        // GCE
        let gpacked = ((fr.disposal & 7) << 2) | if fr.transparent.is_some() { 1 } else { 0 };
        out.extend_from_slice(&[0x21, 0xF9, 4, gpacked]);
        out.extend_from_slice(&fr.delay_cs.to_le_bytes());
        out.push(fr.transparent.unwrap_or(0));
        out.push(0);
        // Image descriptor
        out.push(0x2C);
        out.extend_from_slice(&fr.left.to_le_bytes());
        out.extend_from_slice(&fr.top.to_le_bytes());
        out.extend_from_slice(&fr.w.to_le_bytes());
        out.extend_from_slice(&fr.h.to_le_bytes());
        let ip = (if fr.interlace { 0x40 } else { 0 }) | if fr.lct.is_some() { 0x80 | 1 } else { 0 };
        out.push(ip);
        if let Some(lct) = &fr.lct {
            for i in 0..4 {
                out.extend_from_slice(&lct.get(i).copied().unwrap_or([0, 0, 0]));
            }
        }
        let mcs: u8 = if gct.len() <= 4 { 2 } else { 3 };
        out.push(mcs);
        let comp = LzwEncoder { min_code_size: mcs }.encode(&fr.indices);
        out.extend_from_slice(&gif_sub_blocks(&comp));
    }
    out.push(0x3B);
    out
}

fn loop_netscape_bytes(lc: Option<u16>) -> Option<Vec<u8>> {
    lc.map(|l| {
        let mut v = vec![0x21, 0xFF, 11];
        v.extend_from_slice(b"NETSCAPE2.0");
        v.extend_from_slice(&[3, 1]);
        v.extend_from_slice(&l.to_le_bytes());
        v.push(0);
        v
    })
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

fn encode_png_rgba(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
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
    out.extend_from_slice(&png_chunk(b"IDAT", &Zlib::encode(&raw, DeflateLevel::Default)));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

fn asset_pixel(res: &open2d::ImportAssetResult, idx: usize, aw: u32, x: u32, y: u32) -> [u8; 4] {
    pixel_at(&res.project.assets[idx].rgba, aw, x, y)
}

#[test]
fn gif_lzw_codewidth_interlace_disposal_and_loop() {
    // 64x64 canvas to force LZW code-width growth beyond 3..9 bits.
    let mut gct = vec![[0, 0, 0]];
    for i in 1..8u8 { gct.push([i * 30, (7 - i) * 30, 60]); }

    // Frame 0: full-canvas varied pattern covering 0..7 so dictionary grows past 4095 -> triggers CLEAR reset.
    let mut f0_idx = Vec::with_capacity(64 * 64);
    for y in 0..64u32 {
        for x in 0..64u32 {
            let v = ((x * 3 + y * 7 + (x ^ y)) % 8) as u8;
            f0_idx.push(v);
        }
    }
    // Expected canvas0 = palette[f0_idx]
    // Frame 1: rect (10, 10, 8, 8) all palette index 1 (yellow-ish) with transparent index 3 mixed, disposal=2 (background).
    let mut f1_idx = Vec::with_capacity(64);
    for i in 0..64 {
        f1_idx.push(if i % 5 == 0 { 3 } else { 1 });
    }
    // Frame 2: rect (20, 20, 4, 4) filled with idx 2, disposal=1 (none), and interlace test on frame 3.
    let f2_idx = vec![2u8; 16];
    // Frame 3: interlaced 8x8 pattern with distinct row colors: row r gets index (r % 4) + 2 (2..5).
    let mut f3_normal = Vec::new();
    for y in 0..8u32 {
        for _ in 0..8 { f3_normal.push(((y % 4) + 2) as u8); }
    }
    // Convert normal rows into 4-pass interlaced order: pass rows 0,4 -> then 2 -> then 1,3,5,7
    let row_order = [0usize, 4, 2, 6, 1, 3, 5, 7];
    let mut f3_interleaved = Vec::new();
    for &r in &row_order {
        for x in 0..8 {
            f3_interleaved.push(f3_normal[r * 8 + x]);
        }
    }

    let gif = build_gif(64, 64, &gct, &[
        GifFrameSpec { left: 0, top: 0, w: 64, h: 64, indices: f0_idx.clone(), interlace: false, disposal: 1, transparent: None, delay_cs: 10, lct: None },
        GifFrameSpec { left: 10, top: 10, w: 8, h: 8, indices: f1_idx.clone(), interlace: false, disposal: 2, transparent: Some(3), delay_cs: 10, lct: None },
        GifFrameSpec { left: 20, top: 20, w: 4, h: 4, indices: f2_idx.clone(), interlace: false, disposal: 1, transparent: None, delay_cs: 10, lct: None },
        GifFrameSpec { left: 0, top: 40, w: 8, h: 8, indices: f3_interleaved, interlace: true, disposal: 1, transparent: None, delay_cs: 10, lct: None },
    ], Some(0));

    let probe = probe_asset(&ImportAssetRequest { name: Some("anim.dat".to_owned()), bytes_base64: Some(encode_base64(&gif)), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(probe.format, "gif");

    let res = import_asset(&request_for(&gif, "anim.gif")).unwrap();
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.project.duration_frames, 4, "uniform 100ms delays map 1:1 to 10 fps");
    assert_eq!(res.project.fps, 10);
    assert!(res.project.loops, "NETSCAPE loop 0 means loop forever");
    assert_eq!(res.report.layers_created, 1);

    // Asset 0 (frame 0 composited): verify 64x64 LZW decode exact against f0_idx mapping!
    assert_eq!(res.project.assets.len(), 4);
    let a0 = &res.project.assets[0];
    assert_eq!((a0.width, a0.height), (64, 64));
    let mut exact_matches = 0usize;
    for i in 0..(64 * 64) {
        let idx = f0_idx[i] as usize;
        let expected = [gct[idx][0], gct[idx][1], gct[idx][2], 255];
        let got = pixel_at(&a0.rgba, 64, (i % 64) as u32, (i / 64) as u32);
        if got == expected { exact_matches += 1; }
    }
    assert_eq!(exact_matches, 64 * 64, "every pixel of full-canvas 64x64 GIF frame matches LZW-decoded palette index");

    // Asset 1 (frame 1): at (10,10) non-transparent index 1 applied; (11,10) is i=1 not %5==0 -> index 1;
    // transparent index 3 at (10+0,10+0)? i=0 -> idx 3 transparent -> keeps canvas0 pixel at (10,10)!
    assert_eq!(asset_pixel(&res, 1, 64, 10, 10), pixel_at(&a0.rgba, 64, 10, 10), "transparent index 3 leaves underlying pixel untouched");
    assert_eq!(asset_pixel(&res, 1, 64, 11, 10), [gct[1][0], gct[1][1], gct[1][2], 255], "index 1 painted at (11,10)");

    // Frame 1 had disposal=2 (BACKGROUND): frame 2 must have cleared rect (10..18, 10..18) to transparent!
    assert_eq!(asset_pixel(&res, 2, 64, 11, 10)[3], 0, "disposal 2 cleared prior rect to transparent alpha");
    assert_eq!(asset_pixel(&res, 2, 64, 21, 21), [gct[2][0], gct[2][1], gct[2][2], 255], "frame 2 local rect painted");
    // Unrelated area (50, 50) preserved from canvas:
    assert_eq!(asset_pixel(&res, 2, 64, 50, 50), pixel_at(&a0.rgba, 64, 50, 50));

    // Frame 3 interlaced: rows 40..48 painted at x 0..8 with index (row%4)+2.
    for (r, color_idx) in [(0usize, 2usize), (1, 3), (2, 4), (3, 5), (4, 2), (7, 5)] {
        let expected = [gct[color_idx][0], gct[color_idx][1], gct[color_idx][2], 255];
        assert_eq!(asset_pixel(&res, 3, 64, 3, 40 + r as u32), expected, "interlace row {r} mapped to correct scanline");
    }

    // Render via Open2D pipeline to verify end-to-end compositing.
    let rf = render_frame(&res.project, 0).unwrap();
    assert_eq!((rf.width, rf.height), (64, 64));

    // GIF without NETSCAPE loop -> loops=false only if num_plays==1? We set loops = loop_netscape != Some(1), so None -> true.
    // Test explicit single-play loop=1:
    let gif_once = build_gif(8, 8, &gct, &[GifFrameSpec { left: 0, top: 0, w: 8, h: 8, indices: vec![1; 64], interlace: false, disposal: 0, transparent: None, delay_cs: 5, lct: None }], Some(1));
    let r_once = import_asset(&request_for(&gif_once, "once.gif")).unwrap();
    assert!(!r_once.project.loops, "NETSCAPE loop count 1 (play once) disables looping");
    assert_eq!(r_once.report.achieved_level, "F4");
}

#[test]
fn gif_corrupt_strict_atomic_error() {
    // Truncated LZW sub-block causing too few pixels on strict mode
    let mut gif = b"GIF89a".to_vec();
    gif.extend_from_slice(&8u16.to_le_bytes());
    gif.extend_from_slice(&8u16.to_le_bytes());
    gif.extend_from_slice(&[0x80, 0, 0]);
    gif.extend_from_slice(&[0, 0, 0, 255, 0, 0]); // 2 colors
    gif.extend_from_slice(&[0x2c, 0, 0, 0, 0, 8, 0, 8, 0, 0, 2]);
    // Single byte sub-block with nonsense bits, then terminator
    gif.extend_from_slice(&[1, 0x04, 0, 0x3b]);
    let r = import_asset(&request_for(&gif, "bad.gif"));
    assert!(r.is_err(), "corrupt LZW producing insufficient pixels must error atomically");
}

#[test]
fn apng_over_source_dispose_and_loop() {
    // 32x32 canvas, 3 animation frames (first fcTL before IDAT -> default image is part of animation).
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&32u32.to_be_bytes());
    ihdr.extend_from_slice(&32u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);

    let actl_data = {
        let mut v = Vec::new();
        v.extend_from_slice(&3u32.to_be_bytes()); // num_frames
        v.extend_from_slice(&1u32.to_be_bytes()); // num_plays = 1 -> loop false
        v
    };
    let fctl = |seq: u32, w: u32, h: u32, x: u32, y: u32, disp: u8, blend: u8| {
        let mut v = Vec::new();
        v.extend_from_slice(&seq.to_be_bytes());
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&x.to_be_bytes());
        v.extend_from_slice(&y.to_be_bytes());
        v.extend_from_slice(&1u16.to_be_bytes()); // delay_num = 1
        v.extend_from_slice(&10u16.to_be_bytes()); // delay_den = 10 -> 100ms
        v.push(disp);
        v.push(blend);
        v
    };
    let fdat = |seq: u32, zdata: &[u8]| {
        let mut v = seq.to_be_bytes().to_vec();
        v.extend_from_slice(zdata);
        png_chunk(b"fdAT", &v)
    };
    let raw_solid = |w: u32, h: u32, c: [u8; 4]| {
        let mut raw = Vec::new();
        for _ in 0..h {
            raw.push(0);
            for _ in 0..w { raw.extend_from_slice(&c); }
        }
        raw
    };

    // Frame 0: full canvas opaque red, dispose_op=1 (BACKGROUND).
    let z0 = Zlib::encode(&raw_solid(32, 32, [255, 0, 0, 255]), DeflateLevel::Default);
    // Frame 1: (0..16, 0..16) semi-transparent green OVER, dispose_op=0.
    let z1 = Zlib::encode(&raw_solid(16, 16, [0, 255, 0, 128]), DeflateLevel::Default);
    // Frame 2: after frame1 dispose_op=0 (so green overlay stays!), draw (16..32, 0..16) transparent pixels via SOURCE
    // to prove SOURCE replaces alpha=0 and previous frame's disposal=0 leaves overlay intact.
    let z2 = Zlib::encode(&raw_solid(16, 16, [10, 20, 30, 0]), DeflateLevel::Default);

    let mut apng = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    apng.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    apng.extend_from_slice(&png_chunk(b"acTL", &actl_data));
    apng.extend_from_slice(&png_chunk(b"fcTL", &fctl(0, 32, 32, 0, 0, 1, 0)));
    apng.extend_from_slice(&png_chunk(b"IDAT", &z0));
    apng.extend_from_slice(&png_chunk(b"fcTL", &fctl(1, 16, 16, 0, 0, 0, 1)));
    apng.extend_from_slice(&fdat(2, &z1));
    apng.extend_from_slice(&png_chunk(b"fcTL", &fctl(3, 16, 16, 16, 0, 0, 0)));
    apng.extend_from_slice(&fdat(4, &z2));
    apng.extend_from_slice(&png_chunk(b"IEND", &[]));

    let probe = probe_asset(&ImportAssetRequest { name: Some("anim.png".to_owned()), bytes_base64: Some(encode_base64(&apng)), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(probe.format, "apng", "APNG detected by acTL chunk, not extension or generic PNG header");

    let res = import_asset(&request_for(&apng, "anim.png")).unwrap();
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.report.format, "apng");
    assert!(!res.project.loops, "num_plays=1 disables project looping");
    assert_eq!(res.project.assets.len(), 3, "APNG 100ms frames map 1:1 at 10 fps");

    // Asset 0: full red
    assert_eq!(asset_pixel(&res, 0, 32, 0, 0), [255, 0, 0, 255]);
    assert_eq!(asset_pixel(&res, 0, 32, 20, 20), [255, 0, 0, 255]);

    // Asset 1: frame 0 had dispose=1 BACKGROUND, so rect (0..32, 0..32) was CLEARED before frame 1!
    // Frame 1 drew (0..16, 0..16) OVER transparent -> blended semi-green with alpha ~128 over transparent = pure green with alpha 128!
    let px1 = asset_pixel(&res, 1, 32, 4, 4);
    assert!(px1[3] >= 125 && px1[3] <= 130 && px1[1] > 250, "frame 0 disposal BACKGROUND cleared canvas before frame 1: {px1:?}");
    // Outside (16..32, 0..16) remains cleared transparent:
    assert_eq!(asset_pixel(&res, 1, 32, 20, 20)[3], 0, "previous frame disposal cleared full prior rect");

    // Asset 2: frame 1 dispose=0 -> frame 1 green area kept, frame 2 SOURCE transparent replaces (16..32,0..16) -> alpha 0 anyway.
    assert!(asset_pixel(&res, 2, 32, 4, 4)[1] > 250, "frame 1 pixels kept under dispose=0");

    // Also test APNG default image NOT part of animation (IDAT before first fcTL):
    let mut apng_skip_poster = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    apng_skip_poster.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    apng_skip_poster.extend_from_slice(&png_chunk(b"acTL", &{ let mut v = Vec::new(); v.extend_from_slice(&1u32.to_be_bytes()); v.extend_from_slice(&0u32.to_be_bytes()); v }));
    apng_skip_poster.extend_from_slice(&png_chunk(b"IDAT", &Zlib::encode(&raw_solid(32, 32, [0, 0, 255, 255]), DeflateLevel::Default)));
    apng_skip_poster.extend_from_slice(&png_chunk(b"fcTL", &fctl(0, 32, 32, 0, 0, 0, 0)));
    apng_skip_poster.extend_from_slice(&fdat(1, &Zlib::encode(&raw_solid(32, 32, [0, 255, 0, 255]), DeflateLevel::Default)));
    apng_skip_poster.extend_from_slice(&png_chunk(b"IEND", &[]));
    let r2 = import_asset(&request_for(&apng_skip_poster, "poster.png")).unwrap();
    assert_eq!(r2.project.assets.len(), 1, "poster IDAT outside fcTL is not counted as animation frame");
    assert_eq!(asset_pixel(&r2, 0, 32, 5, 5), [0, 255, 0, 255], "single anim frame is green, not blue poster");
    assert!(r2.project.loops, "num_plays=0 means infinite loop");

    // Plain static PNG still probes as "png" (not apng):
    let plain_png = encode_png_rgba(8, 8, &vec![100u8; 8 * 8 * 4]);
    let p_probe = probe_asset(&ImportAssetRequest { name: Some("plain.png".to_owned()), bytes_base64: Some(encode_base64(&plain_png)), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(p_probe.format, "png");
}


fn centroid_of(rgba: &[u8], w: u32, target: [u8; 3]) -> (f64, f64, usize) {
    let h = rgba.len() as u32 / (w * 4);
    let mut sx = 0.0;
    let mut sy = 0.0;
    let mut n = 0usize;
    for y in 0..h {
        for x in 0..w {
            let p = pixel_at(rgba, w, x, y);
            if p[3] > 200 && p[0].abs_diff(target[0]) < 20 && p[1].abs_diff(target[1]) < 20 && p[2].abs_diff(target[2]) < 20 {
                sx += x as f64;
                sy += y as f64;
                n += 1;
            }
        }
    }
    if n == 0 { (0.0, 0.0, 0) } else { (sx / n as f64, sy / n as f64, n) }
}

#[test]
fn scml_bone_pivot_rotation_and_baked_motion() {
    let red = encode_png_rgba(24, 24, &solid_rgba(24, 24, [230, 20, 20, 255]));
    let blue = encode_png_rgba(24, 24, &solid_rgba(24, 24, [20, 40, 230, 255]));
    let scml = r##"<?xml version="1.0"?>
<spriter_data version="1.0" scml_version="1.0">
  <folder id="0" name="parts">
    <file id="0" name="red.png" width="24" height="24" pivot_x="0" pivot_y="0.5"/>
    <file id="1" name="blue.png" width="24" height="24" pivot_x="0.5" pivot_y="0.5"/>
  </folder>
  <entity id="0" name="hero">
    <bones>
      <bone id="0" name="root"/>
      <bone id="1" name="arm" parent="0"/>
    </bones>
    <animations>
      <animation id="0" name="wave" length="1000" looping="true">
        <mainline>
          <key id="0" time="0">
            <bone_ref id="b0" parent="0" timeline="10"/>
            <bone_ref id="b1" parent="1" timeline="11"/>
            <object_ref id="o0" parent="b1" timeline="20"/>
          </key>
          <key id="1" time="500">
            <bone_ref id="b0" parent="0" timeline="10"/>
            <bone_ref id="b1" parent="1" timeline="11"/>
            <object_ref id="o0" parent="b1" timeline="20"/>
          </key>
        </mainline>
        <timeline id="10" name="root" object_type="bone">
          <key id="0" time="0"><bone x="0" y="0" angle="0"/></key>
        </timeline>
        <timeline id="11" name="arm" object_type="bone">
          <key id="0" time="0"><bone x="40" y="0" angle="0"/></key>
          <key id="1" time="500"><bone x="40" y="0" angle="90"/></key>
        </timeline>
        <timeline id="20" name="armSprite" object_type="obj">
          <key id="0" time="0"><object folder="0" line="1" x="12" y="0" angle="0"/></key>
        </timeline>
      </animation>
      <animation id="1" name="idle" length="400" looping="false">
        <mainline><key id="0" time="0"><bone_ref id="b0" parent="0" timeline="10"/></key></mainline>
      </animation>
    </animations>
  </entity>
</spriter_data>"##;

    let mut resources = std::collections::BTreeMap::new();
    resources.insert("red.png".to_owned(), encode_base64(&red));
    resources.insert("blue.png".to_owned(), encode_base64(&blue));

    let probe = probe_asset(&ImportAssetRequest { name: Some("hero.bin".to_owned()), bytes_base64: Some(encode_base64(scml.as_bytes())), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(probe.format, "spriter-scml", "{:?}", probe);

    let req = ImportAssetRequest {
        name: Some("hero.scml".to_owned()),
        bytes_base64: Some(encode_base64(scml.as_bytes())),
        resources_base64: resources.clone(),
        strict: true,
        fps: Some(20),
        animation: Some("wave".to_owned()),
        ..ImportAssetRequest::default()
    };
    let res = import_asset(&req).expect("SCML strict import should succeed");
    assert_eq!(res.report.achieved_level, "F4");
    assert_eq!(res.report.layers_created, 1);
    assert_eq!(res.report.format, "spriter-scml");
    assert_eq!(res.report.animations.len(), 2);
    assert!(res.report.animations[0].imported);
    assert!(!res.report.animations[1].imported);
    assert!(res.report.verified_roundtrip);
    let sk = res.project.components[0].skeleton.as_ref().expect("skeleton present");
    assert!(sk.bones.len() >= 3, "root, arm and sprite virtual bone expected, got {}", sk.bones.len());

    let f0 = render_frame(&res.project, 0).unwrap();
    let (x0, y0, n0) = centroid_of(&f0.pixels, f0.width, [20, 40, 230]);
    assert!(n0 > 200, "expected visible blue sprite on frame 0, got {n0} pixels");

    let f6 = render_frame(&res.project, 6).unwrap();
    let (x6, y6, n6) = centroid_of(&f6.pixels, f6.width, [20, 40, 230]);
    assert!(n6 > 120, "expected visible blue sprite on frame 6, got {n6} pixels");
    assert!(y6 < y0 - 5.0, "sprite should rotate upward from frame 0 to frame 6: y0={y0} y6={y6} (x0={x0} x6={x6})");
    assert!(x6 < x0 - 0.5, "sprite center x should move toward the rotating pivot: x0={x0} x6={x6}");

    let bad_anim = ImportAssetRequest { animation: Some("missing-anim".to_owned()), strict: false, ..req.clone() };
    assert!(import_asset(&bad_anim).is_err());
    let bad_entity = ImportAssetRequest { animation: None, entry: Some("missing-entity".to_owned()), strict: false, ..req.clone() };
    assert!(import_asset(&bad_entity).is_err());
}

#[test]
fn scml_attachment_switch_and_strict_missing_texture() {
    let red = encode_png_rgba(24, 24, &solid_rgba(24, 24, [230, 20, 20, 255]));
    let blue = encode_png_rgba(24, 24, &solid_rgba(24, 24, [20, 40, 230, 255]));
    let scml = r##"<spriter_data version="1.0">
  <folder id="0"><file id="0" name="red.png" width="24" height="24"/><file id="1" name="blue.png" width="24" height="24"/></folder>
  <entity id="0" name="switcher">
    <bones><bone id="0" name="root"/></bones>
    <animations>
      <animation id="0" name="swap" length="1000" looping="false">
        <mainline>
          <key id="0" time="0"><bone_ref id="b0" parent="0" timeline="10"/><object_ref id="o0" parent="b0" timeline="20"/></key>
          <key id="1" time="500"><bone_ref id="b0" parent="0" timeline="10"/><object_ref id="o1" parent="b0" timeline="20"/></key>
        </mainline>
        <timeline id="10" object_type="bone"><key id="0" time="0"><bone x="0" y="0" angle="0"/></key></timeline>
        <timeline id="20" object_type="obj">
          <key id="0" time="0"><object folder="0" line="0" x="0" y="0"/></key>
          <key id="1" time="500"><object folder="0" line="1" x="0" y="0"/></key>
        </timeline>
      </animation>
    </animations>
  </entity>
</spriter_data>"##;
    let mut resources = std::collections::BTreeMap::new();
    resources.insert("red.png".to_owned(), encode_base64(&red));
    resources.insert("blue.png".to_owned(), encode_base64(&blue));
    let res = import_asset(&ImportAssetRequest {
        name: Some("swap.scml".to_owned()),
        bytes_base64: Some(encode_base64(scml.as_bytes())),
        resources_base64: resources,
        strict: true,
        fps: Some(20),
        ..ImportAssetRequest::default()
    }).expect("attachment switch import");
    assert_eq!(res.report.layers_created, 2, "two attachment keys should produce two independently editable layers");

    let f0 = render_frame(&res.project, 0).unwrap();
    assert!(centroid_of(&f0.pixels, f0.width, [230, 20, 20]).2 > 200, "frame 0 should show red attachment");
    assert_eq!(centroid_of(&f0.pixels, f0.width, [20, 40, 230]).2, 0, "frame 0 should hide blue attachment");

    let f19 = render_frame(&res.project, res.project.duration_frames - 1).unwrap();
    assert!(centroid_of(&f19.pixels, f19.width, [20, 40, 230]).2 > 200, "last frame should show blue attachment");
    assert_eq!(centroid_of(&f19.pixels, f19.width, [230, 20, 20]).2, 0, "last frame should hide red attachment");

    let mut only_red = std::collections::BTreeMap::new();
    only_red.insert("red.png".to_owned(), encode_base64(&red));
    let strict_req = ImportAssetRequest {
        name: Some("swap.scml".to_owned()),
        bytes_base64: Some(encode_base64(scml.as_bytes())),
        resources_base64: only_red.clone(),
        strict: true,
        ..ImportAssetRequest::default()
    };
    assert!(import_asset(&strict_req).is_err(), "strict must fail when a SCML texture is missing");
    let loose_req = ImportAssetRequest { strict: false, ..strict_req };
    let loose = import_asset(&loose_req).expect("non-strict placeholder import");
    assert!(loose.report.losses.iter().any(|l| l.code == "placeholder-texture"));
    let f1 = loose.report.levels.iter().find(|l| l.level == "F1").unwrap();
    assert_eq!(f1.status, "not-achieved", "placeholder texture must not claim F1");
}

#[test]
fn plist_atlas_rotated_trim_and_strict_missing_page() {
    let mut page = solid_rgba(64, 32, [0, 0, 0, 0]);
    for y in 0..16u32 {
        for x in 0..16u32 {
            let o = ((y * 64 + x) * 4) as usize;
            page[o..o + 4].copy_from_slice(&[220, 10, 10, 255]);
        }
    }
    for y in 0..16u32 {
        for x in 0..8u32 {
            let o = ((y * 64 + (32 + x)) * 4) as usize;
            page[o..o + 4].copy_from_slice(&[10, 30, 230, 255]);
        }
    }
    let png = encode_png_rgba(64, 32, &page);
    let plist = r##"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple Computer//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>frames</key>
  <dict>
    <key>a.png</key>
    <dict>
      <key>frame</key><string>{{0,0},{16,16}}</string>
      <key>sourceSize</key><string>{32,32}</string>
      <key>offset</key><string>{0,0}</string>
      <key>rotated</key><false/>
    </dict>
    <key>b.png</key>
    <dict>
      <key>frame</key><string>{{32,0},{8,16}}</string>
      <key>rotated</key><true/>
      <key>sourceSize</key><string>{16,8}</string>
    </dict>
  </dict>
  <key>metadata</key>
  <dict>
    <key>realTextureFileName</key><string>sheet.png</string>
  </dict>
</dict>
</plist>"##;

    let mut res_map = std::collections::BTreeMap::new();
    res_map.insert("sheet.png".to_owned(), encode_base64(&png));
    let probe = probe_asset(&ImportAssetRequest { name: Some("pack.plist".to_owned()), bytes_base64: Some(encode_base64(plist.as_bytes())), resources_base64: res_map.clone(), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(probe.format, "plist-atlas", "{:?}", probe);

    let out = import_asset(&ImportAssetRequest {
        name: Some("pack.plist".to_owned()),
        bytes_base64: Some(encode_base64(plist.as_bytes())),
        resources_base64: res_map,
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("plist strict import");
    assert_eq!(out.report.format, "plist-atlas");
    assert_eq!(out.report.layers_created, 2);
    let aw_a = out.project.assets[0].width;
    let ah_a = out.project.assets[0].height;
    assert_eq!((aw_a, ah_a), (32, 32), "sourceSize should be restored");
    assert_eq!(pixel_at(&out.project.assets[0].rgba, aw_a, 12, 12), [220, 10, 10, 255]);
    assert_eq!(pixel_at(&out.project.assets[0].rgba, aw_a, 28, 28)[3], 0, "outside trim area transparent");
    let aw_b = out.project.assets[1].width;
    let ah_b = out.project.assets[1].height;
    assert!(aw_b >= 16 && ah_b >= 8);
    let (_, _, nblue) = centroid_of(&out.project.assets[1].rgba, aw_b, [10, 30, 230]);
    assert!(nblue >= 16 * 8 - 8, "rotated blue region should restore 16x8 blue pixels, got {nblue}");

    let strict_missing = ImportAssetRequest {
        name: Some("pack.plist".to_owned()),
        bytes_base64: Some(encode_base64(plist.as_bytes())),
        strict: true,
        ..ImportAssetRequest::default()
    };
    assert!(import_asset(&strict_missing).is_err(), "strict plist without page PNG must fail atomically");
}

#[test]
fn sparrow_xml_rotate_attribute_supported() {
    let mut page = solid_rgba(32, 32, [0, 0, 0, 0]);
    for y in 0..16u32 {
        for x in 0..8u32 {
            let o = ((y * 32 + (x + 4)) * 4) as usize;
            page[o..o + 4].copy_from_slice(&[200, 40, 40, 255]);
        }
    }
    let png = encode_png_rgba(32, 32, &page);
    let xml = r##"<TextureAtlas imagePath="sparrow.png"><SubTexture name="sp" x="4" y="0" width="8" height="16" rotate="true" frameWidth="16" frameHeight="8"/></TextureAtlas>"##;
    let mut res_map = std::collections::BTreeMap::new();
    res_map.insert("sparrow.png".to_owned(), encode_base64(&png));
    let out = import_asset(&ImportAssetRequest {
        name: Some("sparrow.xml".to_owned()),
        bytes_base64: Some(encode_base64(xml.as_bytes())),
        resources_base64: res_map,
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("Sparrow XML with rotate=true should import");
    assert_eq!(out.report.format, "starling-atlas");
    assert_eq!(out.report.layers_created, 1);
    let aw = out.project.assets[0].width;
    assert!(out.project.assets[0].width >= 16 && out.project.assets[0].height >= 8);
    assert!(centroid_of(&out.project.assets[0].rgba, aw, [200, 40, 40]).2 >= 100);
}

#[test]
fn svg_layered_non_square_css_inline_and_strict() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100">
  <rect id="bg" x="0" y="0" width="200" height="100" fill="#00ff00"/>
  <rect id="red-box" x="20" y="20" width="50" height="40" fill="#ff0000"/>
  <g id="blue-group" opacity="0.5"><rect x="120" y="40" width="30" height="30" fill="#0000ff"/></g>
</svg>"##;
    let probe = probe_asset(&ImportAssetRequest { name: Some("art.dat".to_owned()), bytes_base64: Some(encode_base64(svg.as_bytes())), ..ImportAssetRequest::default() }).unwrap();
    assert_eq!(probe.format, "svg", "{:?}", probe);

    let out = import_asset(&ImportAssetRequest {
        name: Some("art.svg".to_owned()),
        bytes_base64: Some(encode_base64(svg.as_bytes())),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("SVG strict layered import");
    assert_eq!(out.report.format, "svg");
    assert_eq!(out.report.layers_created, 3, "expected 3 independent SVG layers");
    assert_eq!(out.project.width, 200);
    assert_eq!(out.project.height, 100);
    assert!((out.project.components[0].layers[2].opacity - 0.5).abs() < 1e-3);

    let frame = render_frame(&out.project, 0).unwrap();
    let p_bg = pixel_at(&frame.pixels, frame.width, 5, 95);
    assert!(p_bg[1] > 230 && p_bg[0] < 20, "bottom-left corner must be pure green background (no square stretch): {p_bg:?}");
    let p_red = pixel_at(&frame.pixels, frame.width, 45, 40);
    assert!(p_red[0] > 230 && p_red[1] < 20, "red box must render at (45,40) on 200x100 canvas: {p_red:?}");
    let p_blue = pixel_at(&frame.pixels, frame.width, 135, 55);
    assert!(p_blue[2] >= 115 && p_blue[2] <= 140 && p_blue[1] >= 115 && p_blue[1] <= 140 && p_blue[0] < 20, "blue group at 0.5 opacity over green must blend to ~(0,128,128) at (135,55): {p_blue:?}");

    let css_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 80 40">
  <style>.paint { fill: #ff0000; }</style>
  <g id="layer-root">
    <rect id="one" class="paint" x="5" y="5" width="25" height="30"/>
    <rect id="two" class="paint" x="45" y="5" width="25" height="30"/>
  </g>
</svg>"##;
    let out2 = import_asset(&ImportAssetRequest {
        name: Some("css.svg".to_owned()),
        bytes_base64: Some(encode_base64(css_svg.as_bytes())),
        strict: true,
        ..ImportAssetRequest::default()
    }).expect("CSS inline SVG import");
    assert_eq!(out2.report.layers_created, 2, "single wrapper <g> should be unwrapped into its two child layers");
    let f2 = render_frame(&out2.project, 0).unwrap();
    let c1 = pixel_at(&f2.pixels, f2.width, 15, 20);
    let c2 = pixel_at(&f2.pixels, f2.width, 55, 20);
    assert!(c1[0] > 230 && c1[1] < 20, "CSS class fill not inlined on first rect: {c1:?}");
    assert!(c2[0] > 230 && c2[1] < 20, "CSS class fill not inlined on second rect: {c2:?}");

    let empty_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><defs/></svg>"##;
    assert!(import_asset(&ImportAssetRequest { name: Some("empty.svg".to_owned()), bytes_base64: Some(encode_base64(empty_svg.as_bytes())), strict: true, ..ImportAssetRequest::default() }).is_err());
}
