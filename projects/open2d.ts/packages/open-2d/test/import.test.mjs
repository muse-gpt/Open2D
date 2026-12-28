/**
 * Native third-party format import through `@wae/open-2d` (`Project.importAsset`, `probeAsset`).
 */
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { deflateSync } from 'node:zlib';
import test from 'node:test';

import { Project, Runtime, probeAsset } from '../dist/index.js';

const b64 = (buf) => Buffer.from(buf).toString('base64');

function buildSingleLayerPsd() {
    // 4x4 RGBA PSD with one red layer, raw channel blocks; nested lengths match PSD spec.
    const makeWriter = () => {
        const parts = [];
        return {
            get size() { return parts.reduce((n, b) => n + b.length, 0); },
            u16(v) { const b = Buffer.alloc(2); b.writeUInt16BE(v & 0xffff); parts.push(b); },
            u32(v) { const b = Buffer.alloc(4); b.writeUInt32BE(v >>> 0); parts.push(b); },
            raw(arr) { parts.push(Buffer.from(arr)); },
            toBuf() { return Buffer.concat(parts); },
        };
    };

    const layer = makeWriter();
    layer.u32(0); layer.u32(0); layer.u32(4); layer.u32(4);
    layer.u16(4);
    for (const id of [0, 1, 2, -1]) { layer.u16(id); layer.u32(18); }
    layer.raw('8BIM'); layer.raw('norm'); layer.raw([255, 0, 0, 0]);
    layer.u32(12);
    layer.u32(0); layer.u32(0); layer.raw([3, 65, 98, 99]); // 0 mask len, 0 ranges len, name "Abc"

    const liBody = makeWriter();
    liBody.u16(1);
    liBody.raw(layer.toBuf());
    for (let p = 0; p < 4; p++) {
        liBody.u16(0); // raw compression tag
        const plane = p === 0 || p === 3 ? 255 : 0;
        liBody.raw(Array(16).fill(plane));
    }

    const lm = makeWriter();
    lm.u32(liBody.size);
    lm.raw(liBody.toBuf());
    lm.u32(0); // global layer mask length

    const out = makeWriter();
    out.raw('8BPS'); out.u16(1); out.raw(Buffer.alloc(6));
    out.u16(4); out.u32(4); out.u32(4); out.u16(8); out.u16(3);
    out.u32(0); out.u32(0); // color mode data, image resources
    out.u32(lm.size);
    out.raw(lm.toBuf());
    out.u16(0); // composite raw compression
    for (let p = 0; p < 4; p++) out.raw(Array(16).fill(p === 0 || p === 3 ? 255 : 0));
    return new Uint8Array(out.toBuf());
}

function crc32(buf) {
    let c = 0xffffffff;
    for (const byte of buf) {
        c ^= byte;
        for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0);
    }
    return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
    const len = Buffer.alloc(4); len.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
    const crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(body));
    return Buffer.concat([len, body, crc]);
}

function encodePng(width, height, rgba) {
    const ihdr = Buffer.alloc(13);
    ihdr.writeUInt32BE(width, 0); ihdr.writeUInt32BE(height, 4);
    ihdr[8] = 8; ihdr[9] = 6; ihdr[10] = 0; ihdr[11] = 0; ihdr[12] = 0;
    const raw = Buffer.alloc((width * 4 + 1) * height);
    for (let y = 0; y < height; y++) {
        raw[y * (width * 4 + 1)] = 0;
        Buffer.from(rgba.slice(y * width * 4, (y + 1) * width * 4)).copy(raw, y * (width * 4 + 1) + 1);
    }
    return new Uint8Array(Buffer.concat([
        Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
        pngChunk('IHDR', ihdr),
        pngChunk('IDAT', deflateSync(raw)),
        pngChunk('IEND', Buffer.alloc(0)),
    ]));
}

test('PSD native import ignores extension, achieves F4 and survives save/reopen rendering identically', () => {
    const psd = buildSingleLayerPsd();
    const probe = probeAsset({ name: 'disguised.skel', bytesBase64: b64(psd) });
    assert.equal(probe.format, 'psd');
    assert.equal(probe.confident, true);

    const { project, report } = Project.importAsset({ name: 'disguised.skel', bytesBase64: b64(psd), strict: true });
    assert.equal(report.format, 'psd');
    assert.equal(report.achievedLevel, 'F4');
    assert.equal(report.verifiedRoundtrip, true);
    assert.equal(report.layersCreated, 1);
    assert.equal(project.data.components[0].layers.length, 1);

    const png0 = project.renderPng(0);
    assert.ok(png0.length > 60 && png0[0] === 0x89 && png0[1] === 0x50);
    const reopened = Project.open(project.save());
    assert.deepEqual(reopened.renderPng(0), png0);
});

test('Spine JSON + atlas + PNG page imports editable rig with F4 and strict failure is atomic', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let i = 0; i < 32 * 32; i++) { rgba[i * 4] = 40; rgba[i * 4 + 1] = 220; rgba[i * 4 + 2] = 90; rgba[i * 4 + 3] = 255; }
    const page = encodePng(32, 32, rgba);
    const atlas = [
        'page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false',
        'body', '  bounds: 0, 0, 16, 16', '',
    ].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.2.10', width: 64, height: 64 },
        bones: [{ name: 'root' }],
        slots: [{ name: 's0', bone: 'root', attachment: 'body', color: '808080ff' }],
        skins: [{ name: 'default', attachments: { s0: { body: { type: 'region', path: 'body', width: 16, height: 16 } } } }],
        animations: {
            idle: {
                bones: { root: { rotate: [{ time: 0, value: 0 }, { time: 1, value: 30 }] } },
                slots: { s0: { color: [{ time: 0, color: 'ffffffff' }, { time: 0.5, color: 'ff8000ff' }] } },
            },
        },
    });
    const resourcesBase64 = { 'hero.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };
    const { project, report } = Project.importAsset({
        name: 'hero.json.txt',
        bytesBase64: b64(Buffer.from(spine)),
        resourcesBase64,
        animation: 'idle',
        width: 128,
        height: 128,
        durationFrames: 24,
        strict: true,
    });
    assert.equal(report.format, 'spine-json');
    assert.equal(report.formatVersion, '4.2.10');
    assert.equal(report.achievedLevel, 'F4');
    assert.equal(report.layersCreated, 1);
    const skel = project.data.components[0].skeleton;
    assert.equal(skel.bones.length, 1);
    const tintLayer = project.data.components[0].layers[0];
    assert.ok(Math.abs(tintLayer.tint[0] - 128 / 255) < 1e-3, `setup tint ${tintLayer.tint}`);
    assert.ok(tintLayer.tintKeys.length >= 2, 'slot RGB tint timeline baked');
    assert.deepEqual(tintLayer.tintKeys[0].tint, [1, 1, 1]);
    const lastTint = tintLayer.tintKeys[tintLayer.tintKeys.length - 1].tint;
    assert.ok(Math.abs(lastTint[0] - 1) < 1e-3 && Math.abs(lastTint[1] - 128 / 255) < 1e-3 && lastTint[2] < 1e-3, `last tint ${lastTint}`);
    assert.ok(project.renderPng(0).length > 60);
    assert.notDeepEqual(project.renderPng(0), project.renderPng(12));
    assert.deepEqual(Project.open(project.save()).renderPng(5), project.renderPng(5));

    const incomplete = { ...resourcesBase64 };
    delete incomplete['page.png'];
    assert.throws(() => Project.importAsset({ name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: incomplete, strict: true }));
});

test('Spine twoColor timeline bakes light and dark endpoints through TS API', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let i = 0; i < 32 * 32; i++) { rgba[i * 4] = 230; rgba[i * 4 + 1] = 30; rgba[i * 4 + 2] = 30; rgba[i * 4 + 3] = 255; }
    const page = encodePng(32, 32, rgba);
    const atlas = ['page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false', 'body', '  bounds: 0, 0, 16, 16', ''].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.2.43', width: 64, height: 64 },
        bones: [{ name: 'root' }],
        slots: [{ name: 's0', bone: 'root', attachment: 'body', color: 'ffffffff', dark: 'ff0000' }],
        skins: [{ name: 'default', attachments: { s0: { body: { type: 'region', path: 'body', width: 16, height: 16 } } } }],
        animations: {
            idle: {
                slots: {
                    s0: {
                        twoColor: [
                            { time: 0, light: 'ffffffff', dark: 'ff0000' },
                            { time: 0.5, light: '808080ff', dark: '0000ff' },
                        ],
                    },
                },
            },
        },
    });
    const resourcesBase64 = { 'two-color.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };
    const { project, report } = Project.importAsset({
        name: 'two-color.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64,
        animation: 'idle', width: 128, height: 128, durationFrames: 24, strict: true,
    });
    assert.equal(report.format, 'spine-json');
    assert.equal(report.achievedLevel, 'F4');
    assert.deepEqual(report.losses, []);
    assert.ok(report.notes.some(n => n.includes('Spine two-color tint') && n.includes('1 two-color timeline(s)')));
    const layer = project.data.components[0].layers[0];
    assert.deepEqual(layer.dark, [1, 0, 0]);
    assert.ok(layer.darkKeys.length >= 2, 'animated dark keys baked');
    assert.deepEqual(layer.darkKeys[0].dark, [1, 0, 0]);
    assert.deepEqual(layer.darkKeys[layer.darkKeys.length - 1].dark, [0, 0, 1]);
    assert.notDeepEqual(project.renderPng(0), project.renderPng(12));
    assert.deepEqual(Project.open(project.save()).renderPng(12), project.renderPng(12));
});

test('Spine region attachment maps bitmap top to quad top in TS API', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let y = 0; y < 32; y++) {
        for (let x = 0; x < 32; x++) {
            const i = (y * 32 + x) * 4;
            if (x < 16 && y < 16) { rgba.set(y < 8 ? [230, 30, 30, 255] : [30, 40, 230, 255], i); }
        }
    }
    const page = encodePng(32, 32, rgba);
    const atlas = ['page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false', 'part', '  bounds: 0, 0, 16, 16', ''].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.2.43', width: 64, height: 64 },
        bones: [{ name: 'root' }],
        slots: [{ name: 's0', bone: 'root', attachment: 'part' }],
        skins: [{ name: 'default', attachments: { s0: { part: { type: 'region', path: 'part', width: 16, height: 16 } } } }],
        animations: { idle: {} },
    });
    const { project, report } = Project.importAsset({
        name: 'region-uv.json', bytesBase64: b64(Buffer.from(spine)),
        resourcesBase64: { 'region-uv.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) },
        animation: 'idle', width: 64, height: 64, durationFrames: 1, strict: true,
    });
    assert.equal(report.format, 'spine-json');
    const mesh = project.data.components[0].layers[0].deformers[0].mesh;
    assert.deepEqual(mesh.vertices.map(v => v.uv), [[0, 1], [1, 1], [1, 0], [0, 0]]);
    assert.ok(project.renderPng(0).length > 60);
});

test('Spine clipping attachment bakes a stage-space polygon mask track through TS API', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let i = 0; i < 32 * 32; i++) { rgba[i * 4] = 30; rgba[i * 4 + 1] = 180; rgba[i * 4 + 2] = 240; rgba[i * 4 + 3] = 255; }
    const page = encodePng(32, 32, rgba);
    const atlas = ['page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false', 'body', '  bounds: 0, 0, 32, 32', ''].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.2.10', width: 64, height: 64 },
        bones: [{ name: 'root' }],
        slots: [{ name: 'clip', bone: 'root', attachment: 'shape' }, { name: 'body', bone: 'root', attachment: 'part' }],
        skins: [{
            name: 'default',
            attachments: {
                clip: { shape: { type: 'clipping', end: 'body', vertexCount: 4, vertices: [-2, -2, 2, -2, 2, 2, -2, 2] } },
                body: { part: { type: 'region', path: 'body', width: 32, height: 32 } },
            },
        }],
        animations: { idle: { bones: { root: { translate: [{ time: 0, x: 0, y: 0 }, { time: 1, x: 8, y: 0 }] } } } },
    });
    const resourcesBase64 = { 'clip.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };
    const { project, report } = Project.importAsset({
        name: 'clip.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64,
        animation: 'idle', width: 128, height: 128, durationFrames: 24, strict: true,
    });
    assert.equal(report.format, 'spine-json');
    assert.equal(report.achievedLevel, 'F4');
    assert.ok(report.notes.some(n => n.includes('Spine clipping') && n.includes('stage-space polygon masks on 1 layer(s)')));
    assert.ok(!report.losses.some(l => l.code === 'spine-non-renderable-attachment'));
    const layer = project.data.components[0].layers.find(l => l.id === 'spine-body-part');
    assert.equal(layer.maskSpace, 'stage');
    assert.equal(layer.mask.kind, 'polygon');
    assert.ok(layer.maskKeys.length >= 2, 'bone-driven clipping polygon sampled over frames');
    assert.notDeepEqual(layer.maskKeys[0].points, layer.maskKeys[layer.maskKeys.length - 1].points);
    const draw = project.frameTable(0).layers.find(l => l.layer === 'spine-body-part');
    assert.equal(draw.maskSpace, 'stage');
    assert.equal(draw.mask.kind, 'polygon');
    assert.deepEqual(Project.open(project.save()).renderPng(5), project.renderPng(5));
});

test('Spine path constraint follows an animated path through TS API', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let i = 0; i < 32 * 32; i++) { rgba[i * 4] = 240; rgba[i * 4 + 1] = 90; rgba[i * 4 + 2] = 40; rgba[i * 4 + 3] = 255; }
    const page = encodePng(32, 32, rgba);
    const atlas = ['page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false', 'body', '  bounds: 0, 0, 16, 16', ''].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.2.10', width: 256, height: 256 },
        bones: [{ name: 'root' }, { name: 'follower', parent: 'root', length: 8, x: 0 }],
        slots: [
            { name: 'pathSlot', bone: 'root', attachment: 'path1' },
            { name: 'body', bone: 'follower', attachment: 'body' },
        ],
        skins: [{
            name: 'default',
            attachments: {
                pathSlot: { path1: { type: 'path', closed: false, constantSpeed: true, lengths: [], vertexCount: 6, vertices: [0, 0, 100, 0, 100, 0, 200, 0, 200, 0, 300, 0] } },
                body: { body: { type: 'region', path: 'body', width: 16, height: 16 } },
            },
        }],
        path: [{ name: 'follow', bones: ['follower'], target: 'pathSlot', positionMode: 'fixed', spacingMode: 'fixed', rotateMode: 'chain', position: 0, spacing: 0, mixRotate: 0, mixX: 1, mixY: 1 }],
        animations: { idle: { path: { follow: { position: [{ time: 0, position: 0 }, { time: 1, position: 80 }] } } } },
    });
    const resourcesBase64 = { 'path.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };
    const { project, report } = Project.importAsset({
        name: 'path.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64,
        animation: 'idle', width: 256, height: 256, durationFrames: 24, strict: true,
    });
    assert.equal(report.format, 'spine-json');
    assert.equal(report.achievedLevel, 'F4');
    assert.ok(report.notes.some(n => n.includes('1 Path constraints solved')));
    assert.ok(!report.losses.some(l => l.code === 'spine-path-constraints-not-solved' || l.code === 'constraint-timeline-unmapped'));
    assert.ok(!report.losses.some(l => l.code === 'spine-non-renderable-attachment'));
    assert.notDeepEqual(project.renderPng(0), project.renderPng(18));
    assert.deepEqual(Project.open(project.save()).renderPng(9), project.renderPng(9));
});

test('Live2D motion3 parameter tracks and .moc3 F0-only honesty through TS API', () => {
    const motion = JSON.stringify({
        Version: 3, Meta: { Duration: 1, Fps: 30 },
        Curves: [{ Target: 'Parameter', Id: 'ParamAngleX', Segments: [0, 0, 0, 1, 20] }],
    });
    const m = Project.importAsset({ name: 'a.motion3.json', bytesBase64: b64(Buffer.from(motion)) });
    assert.equal(m.report.achievedLevel, 'F4');
    assert.equal(m.report.parametersCreated, 1);

    const mocBytes = Buffer.concat([Buffer.from('MOC3'), Buffer.from([4, 1, 2])]);
    const moc = Project.importAsset({ name: 'hero.bin', bytesBase64: b64(mocBytes) });
    assert.equal(moc.report.format, 'live2d-moc3');
    assert.equal(moc.report.achievedLevel, 'F0');
    assert.equal(moc.report.layersCreated, 0);
    assert.throws(() => Project.importAsset({ name: 'hero.moc3', bytesBase64: b64(mocBytes), strict: true }));
});


function buildStoreZip(files) {
    // files: array of [name, Uint8Array bytes]; stored (method 0), UTF-8 flag 0x0800.
    const localParts = [];
    const cdParts = [];
    let offset = 0;
    for (const [name, content] of files) {
        const nameBuf = Buffer.from(name, 'utf8');
        const data = Buffer.from(content);
        const crc = crc32(data);
        const lh = Buffer.alloc(30);
        lh.writeUInt32LE(0x04034b50, 0); lh.writeUInt16LE(20, 4); lh.writeUInt16LE(0x0800, 6);
        lh.writeUInt16LE(0, 8); lh.writeUInt32LE(0, 10); lh.writeUInt32LE(crc, 14);
        lh.writeUInt32LE(data.length, 18); lh.writeUInt32LE(data.length, 22);
        lh.writeUInt16LE(nameBuf.length, 26); lh.writeUInt16LE(0, 28);
        const local = Buffer.concat([lh, nameBuf, data]);
        localParts.push(local);

        const ch = Buffer.alloc(46);
        ch.writeUInt32LE(0x02014b50, 0); ch.writeUInt16LE(20, 4); ch.writeUInt16LE(20, 6);
        ch.writeUInt16LE(0x0800, 8); ch.writeUInt16LE(0, 10); ch.writeUInt32LE(0, 12);
        ch.writeUInt32LE(crc, 16); ch.writeUInt32LE(data.length, 20); ch.writeUInt32LE(data.length, 24);
        ch.writeUInt16LE(nameBuf.length, 28); ch.writeUInt16LE(0, 30); ch.writeUInt16LE(0, 32);
        ch.writeUInt16LE(0, 34); ch.writeUInt16LE(0, 36); ch.writeUInt32LE(0, 38); ch.writeUInt32LE(offset, 42);
        cdParts.push(Buffer.concat([ch, nameBuf]));
        offset += local.length;
    }
    const cdBuf = Buffer.concat(cdParts);
    const eocd = Buffer.alloc(22);
    eocd.writeUInt32LE(0x06054b50, 0); eocd.writeUInt16LE(files.length, 8); eocd.writeUInt16LE(files.length, 10);
    eocd.writeUInt32LE(cdBuf.length, 12); eocd.writeUInt32LE(offset, 16);
    return new Uint8Array(Buffer.concat([...localParts, cdBuf, eocd]));
}

test('Batch-2 ZIP bundle entry selection and ORA through TS API', () => {
    const redPng = encodePng(16, 16, Array.from({ length: 256 }, () => [255, 0, 0, 255]).flat());
    const bluePng = encodePng(16, 16, Array.from({ length: 256 }, () => [0, 0, 255, 255]).flat());
    const stackXml = '<image w="16" h="16"><stack><layer name="top" src="data/r.png" x="0" y="0"/><layer name="bottom" src="data/b.png" x="0" y="0"/></stack></image>';
    const oraZip = buildStoreZip([
        ['stack.xml', Buffer.from(stackXml, 'utf8')],
        ['data/r.png', redPng],
        ['data/b.png', bluePng],
    ]);
    const ora = Project.importAsset({ name: 'layered.ora', bytesBase64: b64(oraZip), strict: true });
    assert.equal(ora.report.format, 'ora');
    assert.equal(ora.report.achievedLevel, 'F4');
    assert.equal(ora.report.layersCreated, 2);
    assert.equal(ora.project.data.components[0].layers.length, 2);

    const bundle = buildStoreZip([
        ['img/pic.png', bluePng],
        ['img/pic2.png', redPng],
    ]);
    const byEntry = Project.importAsset({ name: 'bundle.zip', bytesBase64: b64(bundle), entry: 'img/pic2.png', strict: true });
    assert.equal(byEntry.report.format, 'png');
    assert.throws(() => Project.importAsset({ name: 'bundle.zip', bytesBase64: b64(bundle), entry: 'not-here.png' }));
});

test('Batch-2 DragonBones JSON F1/F2/F4 and strict missing-texture atomic error through TS API', () => {
    const page = encodePng(16, 16, Array.from({ length: 256 }, () => [90, 180, 60, 255]).flat());
    const texJson = JSON.stringify({ imagePath: 'tex.png', SubTexture: [{ name: 'part', x: 0, y: 0, width: 16, height: 16 }] });
    const ske = JSON.stringify({
        version: '5.5', frameRate: 24,
        armature: [{
            name: 'A', aabb: { x: -32, y: -32, width: 64, height: 64 },
            bone: [{ name: 'root', transform: { x: 0, y: 0 } }],
            slot: [{ name: 's1', parent: 'root', displayIndex: 0 }],
            skin: [{ name: 'default', slot: [{ name: 's1', display: [{ name: 'part', type: 'image' }] }] }],
            animation: [{ name: 'spin', duration: 8, bone: [{ name: 'root', rotateFrame: [{ duration: 4, rotate: 0 }, { duration: 4, rotate: 45 }] }] }],
        }],
    });
    const ok = Project.importAsset({
        name: 'hero_ske.json', bytesBase64: b64(Buffer.from(ske)),
        resourcesBase64: { 'tex.json': b64(Buffer.from(texJson)), 'tex.png': b64(page) },
        strict: true,
    });
    assert.equal(ok.report.format, 'dragonbones-json');
    assert.ok(ok.report.levels.some(l => l.level === 'F1' && l.status === 'achieved'));
    assert.ok(ok.report.levels.some(l => l.level === 'F2' && l.status === 'achieved'));
    assert.equal(ok.report.achievedLevel, 'F4');
    assert.throws(() => Project.importAsset({ name: 'hero_ske.json', bytesBase64: b64(Buffer.from(ske)), strict: true }));
});


// --- Batch-3 format imports: Aseprite, GIF/APNG, Spriter SCML, plist/Sparrow, SVG ---
const B3_ASE_RGBA_B64 = 'CgIAAOClAwBgAEAAIAABAAAAeAAAAAAAAAAAAAAAAAAAAAEBAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADtAAAA+vEFAHgAAAAFAAAAIgAAAAQgAwAAAAAAAAAAAAAA/wAAAAoAYmFja2dyb3VuZB0AAAAEIAMAAAAAAAAAAAAAAP8AAAAFAGFjdG9yQQAAAAUgAAAKAAoA/wIAAAAAAAAAAEAALAB42u3DQQkAAAgEsDqX2LdNzxzCBstso6qqqqqqqqqqqqq+eJ2WAIc1AAAABSABABAAFgD/AgAAAAAAAAAAFgAWAHja+3pC7v/XUTyKR/EoHsWjeBQPKAYAJ0VkdCgAAAAYIAEAAAAAAAAAAAAAAAIAAAEAAAAAAAAA/wAAAAUAc2xpZGVdAAAA+vECAHgAAAACAAAAGAAAAAUgAAAKAAoA/wEAAAAAAAAAAAAANQAAAAUgAQAuABYA/wIAAAAAAAAAABYAFgB42vt6Qu7/11E8ikfxKB7Fo3gUDygGACdFZHRAAAAA+vECAHgAAAACAAAAGAAAAAUgAAAKAAoA/wEAAAAAAAAAAAAAGAAAAAUgAQBKABYA/wEAAAAAAAAAAAAA';
const B3_ASE_IDX_B64 = 'BgUAAOClAQAgACAACAABAAAAeAAAAAAAAAAAAAAAAAAEAAEBAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACGBAAA+vEDAHgAAAADAAAAJQAAAAQgAwAAAAAAAAAAAAAA/wAAAA0AaW5kZXhlZF9sYXllchoEAAAFIAAAAAAAAP8AAAAAAAAAAAAgACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAQEBAQEBAQECAgICAgICAgAAAAAAAAAAAAAAAAAAAAABAQEBAQEBAQICAgICAgICAAAAAAAAAAAAAAAAAAAAAAEBAQEBAQEBAgICAgICAgIAAAAAAAAAAAAAAAAAAAAAAQEBAQEBAQECAgICAgICAgAAAAAAAAAAAAAAAAAAAAABAQEBAQEBAQICAgICAgICAAAAAAAAAAAAAAAAAAAAAAEBAQEBAQEBAgICAgICAgIAAAAAAAAAAAAAAAAAAAAAAQEBAQEBAQECAgICAgICAgAAAAAAAAAAAAAAAAAAAAABAQEBAQEBAQICAgICAgICAAAAAAAAAAAAAAAAAAAAAAEBAQEBAQEBAwMDAwMDAwMAAAAAAAAAAAAAAAAAAAAAAQEBAQEBAQEDAwMDAwMDAwAAAAAAAAAAAAAAAAAAAAABAQEBAQEBAQMDAwMDAwMDAAAAAAAAAAAAAAAAAAAAAAEBAQEBAQEBAwMDAwMDAwMAAAAAAAAAAAAAAAAAAAAAAQEBAQEBAQEDAwMDAwMDAwAAAAAAAAAAAAAAAAAAAAABAQEBAQEBAQMDAwMDAwMDAAAAAAAAAAAAAAAAAAAAAAEBAQEBAQEBAwMDAwMDAwMAAAAAAAAAAAAAAAAAAAAAAQEBAQEBAQEDAwMDAwMDAwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADcAAAAZIAQAAAAAAAAAAwAAAAAAAAAAAAAAAAAAAAAAAQDmHh7/AwByZWQAAB7IKP8AAB485v8=';

function encodeGifClearCodes(width, height, frames, palette, delayCs) {
    // minCodeSize = 2 (clear=4, eoi=5), emit [clear, pixel] per pixel so code width never grows.
    const out = [...Buffer.from('GIF89a')];
    const u16 = (v) => { out.push(v & 0xff, (v >> 8) & 0xff); };
    u16(width); u16(height); out.push(0x81, 0, 0); // GCT of 4 entries
    for (let i = 0; i < 4; i++) out.push(...(palette[i] || [0, 0, 0]));
    out.push(0x21, 0xff, 11, ...Buffer.from('NETSCAPE2.0'), 3, 1, 0, 0, 0); // loop forever
    for (const indices of frames) {
        out.push(0x21, 0xf9, 4, 0x04, delayCs & 0xff, (delayCs >> 8) & 0xff, 0, 0); // disposal=1
        out.push(0x2c); u16(0); u16(0); u16(width); u16(height); out.push(0);
        const codes = [];
        for (const idx of indices) codes.push(4, idx);
        codes.push(5);
        const bytes = [];
        let bitBuf = 0, bitCnt = 0;
        for (const code of codes) {
            bitBuf |= code << bitCnt; bitCnt += 3;
            while (bitCnt >= 8) { bytes.push(bitBuf & 0xff); bitBuf >>= 8; bitCnt -= 8; }
        }
        if (bitCnt > 0) bytes.push(bitBuf & 0xff);
        out.push(2); // min code size
        for (let o = 0; o < bytes.length; o += 255) {
            const slice = bytes.slice(o, o + 255);
            out.push(slice.length, ...slice);
        }
        out.push(0);
    }
    out.push(0x3b);
    return Uint8Array.from(out);
}

function encodeApng2Frames(width, height, rgba0, rgba1) {
    const chunk = (type, data) => pngChunk(type, data);
    const ihdr = Buffer.alloc(13);
    ihdr.writeUInt32BE(width, 0); ihdr.writeUInt32BE(height, 4);
    ihdr[8] = 8; ihdr[9] = 6;
    const fctl = (seq, delayNum) => {
        const b = Buffer.alloc(26);
        b.writeUInt32BE(seq, 0); b.writeUInt32BE(width, 4); b.writeUInt32BE(height, 8);
        b.writeUInt32BE(0, 12); b.writeUInt32BE(0, 16);
        b.writeUInt16BE(delayNum, 20); b.writeUInt16BE(10, 22);
        b[24] = 0; b[25] = 0;
        return b;
    };
    const raw0 = Buffer.alloc((width * 4 + 1) * height);
    const raw1 = Buffer.alloc((width * 4 + 1) * height);
    for (let y = 0; y < height; y++) {
        Buffer.from(rgba0.slice(y * width * 4, (y + 1) * width * 4)).copy(raw0, y * (width * 4 + 1) + 1);
        Buffer.from(rgba1.slice(y * width * 4, (y + 1) * width * 4)).copy(raw1, y * (width * 4 + 1) + 1);
    }
    const fdatData = Buffer.alloc(4); fdatData.writeUInt32BE(2, 0);
    const fdat = Buffer.concat([fdatData, deflateSync(raw1)]);
    const actl = Buffer.alloc(8); actl.writeUInt32BE(2, 0); actl.writeUInt32BE(0, 4);
    return new Uint8Array(Buffer.concat([
        Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
        chunk('IHDR', ihdr),
        chunk('acTL', actl),
        chunk('fcTL', fctl(0, 1)),
        chunk('IDAT', deflateSync(raw0)),
        chunk('fcTL', fctl(1, 1)),
        chunk('fdAT', fdat),
        chunk('IEND', Buffer.alloc(0)),
    ]));
}

test('Batch-3 Aseprite (RGBA compressed/linked layers and indexed palette) and GIF/APNG through TS API', () => {
    const aseRgba = Buffer.from(B3_ASE_RGBA_B64, 'base64');
    assert.equal(probeAsset({ name: 'hero.bin', bytesBase64: b64(aseRgba) }).format, 'aseprite');
    const aseRes = Project.importAsset({ name: 'py_rgba_layers.aseprite', bytesBase64: b64(aseRgba), strict: true });
    assert.equal(aseRes.report.format, 'aseprite');
    assert.equal(aseRes.report.achievedLevel, 'F4');
    assert.equal(aseRes.report.verifiedRoundtrip, true);
    const aseReopened = Project.open(aseRes.project.save());
    for (const f of [0, 6, 14]) {
        assert.deepEqual(aseReopened.renderPng(f), aseRes.project.renderPng(f));
    }

    const idxRes = Project.importAsset({ name: 'py_indexed.aseprite', bytesBase64: B3_ASE_IDX_B64, strict: true });
    assert.equal(idxRes.report.format, 'aseprite');
    assert.equal(idxRes.report.achievedLevel, 'F4');
    const idxAsset = idxRes.project.data.assets.find(a => a.width === 32 && a.height === 32);
    assert.ok(idxAsset);
    const hasColor = (target) => {
        for (let i = 0; i + 4 <= idxAsset.rgba.length; i += 4) {
            if (idxAsset.rgba[i] === target[0] && idxAsset.rgba[i + 1] === target[1]
                && idxAsset.rgba[i + 2] === target[2] && idxAsset.rgba[i + 3] === target[3]) return true;
        }
        return false;
    };
    assert.ok(hasColor([230, 30, 30, 255]) && hasColor([30, 200, 40, 255]) && hasColor([30, 60, 230, 255]));

    const red = Array(64).fill([220, 40, 40, 255]).flat();
    const green = Array(64).fill([30, 200, 60, 255]).flat();
    const gifBytes = encodeGifClearCodes(8, 8, [
        Array(64).fill(0), Array(64).fill(1), Array(64).fill(2),
    ], [[220, 40, 40], [30, 200, 60], [30, 60, 220]], 10);
    const gifRes = Project.importAsset({ name: 'loop.gif', bytesBase64: b64(gifBytes), strict: true });
    assert.equal(gifRes.report.format, 'gif');
    assert.equal(gifRes.report.achievedLevel, 'F4');
    const gifRe = Project.open(gifRes.project.save());
    for (const f of [0, 1, 2]) assert.deepEqual(gifRe.renderPng(f), gifRes.project.renderPng(f));

    const apngBytes = encodeApng2Frames(8, 8, red, green);
    assert.equal(probeAsset({ name: 'anim.png', bytesBase64: b64(apngBytes) }).format, 'apng');
    const apngRes = Project.importAsset({ name: 'anim.png', bytesBase64: b64(apngBytes), strict: true });
    assert.equal(apngRes.report.format, 'apng');
    assert.equal(apngRes.report.achievedLevel, 'F4');
    assert.deepEqual(Project.open(apngRes.project.save()).renderPng(1), apngRes.project.renderPng(1));
});

test('Batch-3 Spriter SCML, plist atlas, Sparrow rotate and SVG layered import through TS API', () => {
    const tex = encodePng(32, 16, Array.from({ length: 512 }, () => [210, 90, 30, 255]).flat());
    const scml = `<?xml version="1.0"?><spriter_data version="1.0" scml_version="1.0">
      <folder id="0"><file id="0" name="part.png" width="32" height="16" pivot_x="0.25" pivot_y="0.5"/></folder>
      <entity id="0" name="e0"><bones><bone id="0" name="root"/><bone id="1" name="arm" parent="0"/></bones>
      <animations><animation id="0" name="wave" length="1000" looping="true">
        <mainline>
          <key id="0" time="0"><bone_ref id="0" timeline="0"/><bone_ref id="1" parent="0" timeline="1"/><object_ref id="2" parent="1" timeline="2"/></key>
          <key id="1" time="1000"><bone_ref id="0" timeline="0"/><bone_ref id="1" parent="0" timeline="1"/><object_ref id="2" parent="1" timeline="2"/></key>
        </mainline>
        <timeline id="0" object_type="bone"><key id="0" time="0"><bone x="0" y="0" angle="0"/></key></timeline>
        <timeline id="1" object_type="bone"><key id="0" time="0"><bone x="8" y="0" angle="0"/></key><key id="1" time="1000"><bone x="8" y="0" angle="90"/></key></timeline>
        <timeline id="2" object_type="obj"><key id="0" time="0"><object folder="0" line="0" x="0" y="0"/></key></timeline>
      </animation></animations></entity></spriter_data>`;
    const scmlOk = Project.importAsset({
        name: 'rig.scml', bytesBase64: b64(Buffer.from(scml)),
        resourcesBase64: { 'part.png': b64(tex) }, strict: true,
    });
    assert.equal(scmlOk.report.format, 'spriter-scml');
    assert.equal(scmlOk.report.achievedLevel, 'F4');
    assert.ok(scmlOk.report.levels.some(l => l.level === 'F2' && l.status === 'achieved'));
    assert.notDeepEqual(scmlOk.project.renderPng(0), scmlOk.project.renderPng(10));
    assert.deepEqual(Project.open(scmlOk.project.save()).renderPng(10), scmlOk.project.renderPng(10));
    assert.throws(() => Project.importAsset({
        name: 'rig.scml', bytesBase64: b64(Buffer.from(scml)), strict: true,
    }));
    // SCML ZIP auto-main entry selection
    const scmlZip = buildStoreZip([['part.png', tex], ['rig.scml', Buffer.from(scml)]]);
    const scmlZipRes = Project.importAsset({ name: 'rig-bundle.zip', bytesBase64: b64(scmlZip), strict: true });
    assert.equal(scmlZipRes.report.format, 'spriter-scml');

    const sheet = encodePng(64, 32, Array.from({ length: 2048 }, (_, i) => {
        const px = i % 64; return px < 32 ? [220, 30, 30, 255] : [30, 30, 220, 255];
    }).flat());
    const plistXml = `<?xml version="1.0"?><plist version="1.0"><dict><key>frames</key><dict>
      <key>a.png</key><dict><key>frame</key><string>{{0,0},{32,32}}</string><key>sourceSize</key><string>{40,40}</string></dict>
      <key>b.png</key><dict><key>frame</key><string>{{32,0},{32,16}}</string><key>rotated</key><true/></dict>
    </dict><key>metadata</key><dict><key>textureFileName</key><string>sheet.png</string></dict></dict></plist>`;
    const plistRes = Project.importAsset({
        name: 'atlas.plist', bytesBase64: b64(Buffer.from(plistXml)),
        resourcesBase64: { 'sheet.png': b64(sheet) }, strict: true,
    });
    assert.equal(plistRes.report.format, 'plist-atlas');
    assert.equal(plistRes.report.layersCreated, 2);
    assert.throws(() => Project.importAsset({
        name: 'atlas.plist', bytesBase64: b64(Buffer.from(plistXml)), strict: true,
    }));

    const sparrowXml = `<TextureAtlas imagePath="sheet.png"><SubTexture name="r" x="32" y="0" width="16" height="32" rotate="true"/></TextureAtlas>`;
    const sparrowRes = Project.importAsset({
        name: 'sparrow.xml', bytesBase64: b64(Buffer.from(sparrowXml)),
        resourcesBase64: { 'sheet.png': b64(sheet) }, strict: true,
    });
    assert.equal(sparrowRes.report.format, 'starling-atlas');

    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180" viewBox="0 0 320 180">
      <defs><linearGradient id="g"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient></defs>
      <style>.accent { fill: #00ff00; }</style>
      <rect width="320" height="180" fill="url(#g)"/>
      <circle class="accent" cx="80" cy="90" r="30"/>
      <g opacity="0.8"><rect x="200" y="40" width="60" height="80" fill="#222222"/></g>
    </svg>`;
    assert.equal(probeAsset({ name: 'scene.svg', bytesBase64: b64(Buffer.from(svg)) }).format, 'svg');
    const svgRes = Project.importAsset({ name: 'scene.svg', bytesBase64: b64(Buffer.from(svg)), strict: true });
    assert.equal(svgRes.report.format, 'svg');
    assert.equal(svgRes.report.layersCreated, 3);
    assert.equal(svgRes.report.achievedLevel, 'F4');
    assert.deepEqual(Project.open(svgRes.project.save()).renderPng(0), svgRes.project.renderPng(0));
});

test('Spine Editor .spine project pairs with companion runtime export and ZIP members through TS API', () => {
    const header = Buffer.concat([
        Buffer.from([0x0f, 0xb0, 0x20, 0xb0, 0x20]),
        Buffer.from('3.8.7'),
        Buffer.from([0x02, 0x01, 0x01]),
        Buffer.from([0x68, 0x65, 0x72, 0x6f | 0x80]),
    ]);
    const spine = new Uint8Array(5 + header.length);
    spine[0] = 0x01;
    spine[1] = header.length & 0xff;
    spine[2] = (header.length >> 8) & 0xff;
    spine[3] = (~header.length) & 0xff;
    spine[4] = ((~header.length) >> 8) & 0xff;
    spine.set(header, 5);

    const rig = JSON.stringify({
        skeleton: { spine: '4.1.0', x: -20, y: -20, width: 40, height: 40, images: '' },
        bones: [{ name: 'root' }, { name: 'arm', parent: 'root' }],
        slots: [{ name: 'slotA', bone: 'arm', attachment: 'quadA' }, { name: 'slotBlend', bone: 'root', attachment: 'quadA', blend: 'additive' }],
        skins: [{ name: 'default', attachments: { slotA: { quadA: { type: 'region', width: 24, height: 24, path: 'partA' } }, slotBlend: { quadA: { type: 'region', width: 24, height: 24, path: 'partA' } } } }],
        animations: { idle: { bones: { arm: { rotate: [{ time: 0, value: 0 }, { time: 1, value: 45 }] } } } },
    });
    const atlas = 'page.png\nsize: 32,32\nformat: RGBA8888\nfilter: Linear,Linear\nrepeat: none\npartA\n  xy: 4, 4\n  size: 24, 24\n  orig: 24, 24\n  offset: 0, 0\n  index: -1\n';
    const page = encodePng(32, 32, Array.from({ length: 32 * 32 * 4 }, (_, i) => [40, 200, 60, 255][i % 4]));
    const resourcesBase64 = { 'hero.json': b64(Buffer.from(rig)), 'hero.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };

    assert.equal(probeAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)) }).format, 'spine-project');
    const res = Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64, strict: true });
    assert.equal(res.report.format, 'spine-project');
    assert.equal(res.report.formatVersion, '3.8.7');
    assert.equal(res.report.achievedLevel, 'F4');
    assert.ok(res.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'hero.json'));
    assert.ok(res.report.notes.some(n => n.includes('companion runtime export `hero.json`') && n.includes('private `.spine` payload')));
    assert.ok(res.report.notes.some(n => n.includes('Spine slot blend modes') && n.includes('1 layer(s) use add/multiply/screen')));
    assert.equal(res.project.frameTable(0).layers.find(l => l.layer === 'spine-slotBlend-quadA').blend, 'add');
    assert.notDeepEqual(res.project.renderPng(0), res.project.renderPng(15));
    assert.deepEqual(Project.open(res.project.save()).renderPng(15), res.project.renderPng(15));

    const txtResources = {
        'hero.json.txt': b64(Buffer.from(rig)),
        'hero.atlas.txt': b64(Buffer.from(atlas)),
        'page.png': b64(page),
    };
    const resTxt = Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: txtResources, strict: true });
    assert.equal(resTxt.report.format, 'spine-project');
    assert.equal(resTxt.report.achievedLevel, 'F4');
    assert.ok(resTxt.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'hero.json.txt'));
    assert.ok(resTxt.report.dependencies.some(d => d.kind === 'spine-atlas' && d.path === 'hero.atlas.txt'));
    assert.deepEqual(resTxt.project.renderPng(15), res.project.renderPng(15));

    const txtBundle = buildStoreZip([
        ['pack/hero.spine', spine],
        ['pack/hero.json.txt', Buffer.from(rig)],
        ['pack/hero.atlas.txt', Buffer.from(atlas)],
        ['pack/page.png', page],
    ]);
    const txtZip = Project.importAsset({ name: 'pack.zip', bytesBase64: b64(txtBundle), entry: 'pack/hero.spine', strict: true });
    assert.equal(txtZip.report.format, 'spine-project');
    assert.equal(txtZip.report.achievedLevel, 'F4');
    assert.ok(txtZip.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'hero.json.txt'));
    assert.deepEqual(txtZip.project.renderPng(15), res.project.renderPng(15));

    const childResources = {
        'export/hero.json': b64(Buffer.from(rig)),
        'export/hero.atlas': b64(Buffer.from(atlas)),
        'export/page.png': b64(page),
    };
    const resChild = Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: childResources, strict: true });
    assert.equal(resChild.report.format, 'spine-project');
    assert.equal(resChild.report.achievedLevel, 'F4');
    assert.ok(resChild.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'export/hero.json'));
    assert.deepEqual(resChild.project.renderPng(15), res.project.renderPng(15));

    const childBundle = buildStoreZip([
        ['pack/hero.spine', spine],
        ['pack/export/hero.json', Buffer.from(rig)],
        ['pack/export/hero.atlas', Buffer.from(atlas)],
        ['pack/export/page.png', page],
    ]);
    const childZip = Project.importAsset({ name: 'pack.zip', bytesBase64: b64(childBundle), entry: 'pack/hero.spine', strict: true });
    assert.equal(childZip.report.format, 'spine-project');
    assert.equal(childZip.report.achievedLevel, 'F4');
    assert.ok(childZip.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'export/hero.json'));
    assert.deepEqual(childZip.project.renderPng(15), res.project.renderPng(15));

    const siblingResources = {
        'characters/exports/hero.json': b64(Buffer.from(rig)),
        'characters/exports/rig_sheet.atlas': b64(Buffer.from(atlas)),
        'characters/exports/page.png': b64(page),
    };
    const resSibling = Project.importAsset({ name: 'characters/hero/hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: siblingResources, strict: true });
    assert.equal(resSibling.report.format, 'spine-project');
    assert.equal(resSibling.report.achievedLevel, 'F4');
    assert.ok(resSibling.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === '../exports/hero.json'));
    assert.ok(resSibling.report.dependencies.some(d => d.kind === 'spine-atlas' && d.path === 'rig_sheet.atlas'));
    assert.ok(resSibling.report.notes.some(n => n.includes('sibling export folder (`../exports/hero.json`)')));
    assert.deepEqual(resSibling.project.renderPng(15), res.project.renderPng(15));

    const siblingBundle = buildStoreZip([
        ['pack/characters/hero/hero.spine', spine],
        ['pack/characters/exports/hero.json', Buffer.from(rig)],
        ['pack/characters/exports/hero.atlas', Buffer.from(atlas)],
        ['pack/characters/exports/page.png', page],
    ]);
    const siblingZip = Project.importAsset({ name: 'sibling.zip', bytesBase64: b64(siblingBundle), entry: 'pack/characters/hero/hero.spine', strict: true });
    assert.equal(siblingZip.report.format, 'spine-project');
    assert.equal(siblingZip.report.achievedLevel, 'F4');
    assert.ok(siblingZip.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === '../exports/hero.json'));
    assert.deepEqual(siblingZip.project.renderPng(15), res.project.renderPng(15));

    // Sibling export root with one wrapper folder per character: `exports/hero/hero.json`.
    const nestedSiblingResources = {
        'characters/exports/hero/hero.json': b64(Buffer.from(rig)),
        'characters/exports/hero/rig_sheet.atlas': b64(Buffer.from(atlas)),
        'characters/exports/hero/page.png': b64(page),
    };
    const resNestedSibling = Project.importAsset({ name: 'characters/hero/hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: nestedSiblingResources, strict: true });
    assert.equal(resNestedSibling.report.format, 'spine-project');
    assert.equal(resNestedSibling.report.achievedLevel, 'F4');
    assert.ok(resNestedSibling.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === '../exports/hero/hero.json'));
    assert.ok(resNestedSibling.report.notes.some(n => n.includes('sibling export folder (`../exports/hero/hero.json`)')));
    assert.deepEqual(resNestedSibling.project.renderPng(15), res.project.renderPng(15));

    const nestedSiblingBundle = buildStoreZip([
        ['pack/characters/hero/hero.spine', spine],
        ['pack/characters/exports/hero/hero.json', Buffer.from(rig)],
        ['pack/characters/exports/hero/rig_sheet.atlas', Buffer.from(atlas)],
        ['pack/characters/exports/hero/page.png', page],
    ]);
    const nestedSiblingZip = Project.importAsset({ name: 'nested-sibling.zip', bytesBase64: b64(nestedSiblingBundle), entry: 'pack/characters/hero/hero.spine', strict: true });
    assert.equal(nestedSiblingZip.report.format, 'spine-project');
    assert.equal(nestedSiblingZip.report.achievedLevel, 'F4');
    assert.ok(nestedSiblingZip.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === '../exports/hero/hero.json'));
    assert.deepEqual(nestedSiblingZip.project.renderPng(15), res.project.renderPng(15));

    // Export folder carries only the runtime skeleton; atlas and page PNG stay beside the `.spine`.
    const projectAtlasResources = {
        'characters/exports/hero/hero.json': b64(Buffer.from(rig)),
        'characters/hero/rig_sheet.atlas': b64(Buffer.from(atlas)),
        'characters/hero/page.png': b64(page),
    };
    const resProjectAtlas = Project.importAsset({ name: 'characters/hero/hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: projectAtlasResources, strict: true });
    assert.equal(resProjectAtlas.report.format, 'spine-project');
    assert.equal(resProjectAtlas.report.achievedLevel, 'F4');
    assert.ok(resProjectAtlas.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === '../exports/hero/hero.json'));
    assert.ok(resProjectAtlas.report.dependencies.some(d => d.kind === 'spine-atlas' && d.path === 'rig_sheet.atlas'));
    assert.ok(resProjectAtlas.report.notes.some(n => n.includes('beside the `.spine` project')));
    assert.deepEqual(resProjectAtlas.project.renderPng(15), res.project.renderPng(15));
    // Explicit atlasPath resolves relative to the `.spine` author project directory (or as a
    // root-relative key) even when the runtime companion export lives in a sibling folder.
    const explicitProjectAtlas = Project.importAsset({
        name: 'characters/hero/hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: projectAtlasResources,
        atlasPath: 'rig_sheet.atlas', strict: true,
    });
    assert.equal(explicitProjectAtlas.report.format, 'spine-project');
    assert.equal(explicitProjectAtlas.report.achievedLevel, 'F4');
    assert.ok(explicitProjectAtlas.report.dependencies.some(d => d.kind === 'spine-atlas' && d.path === 'rig_sheet.atlas'));
    assert.deepEqual(explicitProjectAtlas.project.renderPng(15), res.project.renderPng(15));
    const explicitRootAtlas = Project.importAsset({
        name: 'characters/hero/hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: projectAtlasResources,
        atlasPath: 'characters/hero/rig_sheet.atlas', strict: true,
    });
    assert.equal(explicitRootAtlas.report.achievedLevel, 'F4');
    assert.deepEqual(explicitRootAtlas.project.renderPng(15), res.project.renderPng(15));
    // Explicit atlasPath stays authoritative instead of falling back to another derived atlas.
    assert.throws(() => Project.importAsset({
        name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)),
        resourcesBase64: { 'export/hero.json': b64(Buffer.from(rig)), 'export/hero.atlas': b64(Buffer.from(atlas)), 'export/page.png': b64(page) },
        atlasPath: 'missing.atlas', strict: true,
    }), /Spine import requires `\.atlas`/);

    // A same-named preview image under an alphabetically earlier folder must not shadow the page
    // PNG kept beside the `.spine` author project when the atlas lives in the sibling export folder.
    const greenRgba = new Uint8Array(32 * 32 * 4);
    for (let i = 0; i < 32 * 32; i++) { greenRgba[i * 4 + 1] = 255; greenRgba[i * 4 + 3] = 255; }
    const decoyPage = encodePng(32, 32, greenRgba);
    const pagePriorityResources = {
        'a-preview/page.png': b64(decoyPage),
        'characters/exports/hero/hero.json': b64(Buffer.from(rig)),
        'characters/exports/hero/hero.atlas': b64(Buffer.from(atlas)),
        'characters/hero/page.png': b64(page),
    };
    const pagePriority = Project.importAsset({
        name: 'characters/hero/hero.spine', bytesBase64: b64(Buffer.from(spine)),
        resourcesBase64: pagePriorityResources, strict: true,
    });
    assert.equal(pagePriority.report.format, 'spine-project');
    assert.equal(pagePriority.report.achievedLevel, 'F4');
    assert.ok(pagePriority.report.dependencies.some(d => d.kind === 'texture-page' && d.path === 'characters/hero/page.png'));
    assert.deepEqual(pagePriority.project.renderPng(15), res.project.renderPng(15));
    const pagePriorityZip = buildStoreZip([
        ['pack/a-preview/page.png', decoyPage],
        ['pack/characters/hero/hero.spine', spine],
        ['pack/characters/hero/page.png', page],
        ['pack/characters/exports/hero/hero.json', Buffer.from(rig)],
        ['pack/characters/exports/hero/hero.atlas', Buffer.from(atlas)],
    ]);
    const pagePriorityByZip = Project.importAsset({ name: 'page-priority.zip', bytesBase64: b64(pagePriorityZip), strict: true });
    assert.equal(pagePriorityByZip.report.format, 'spine-project');
    assert.equal(pagePriorityByZip.report.achievedLevel, 'F4');
    assert.ok(pagePriorityByZip.report.dependencies.some(d => d.kind === 'texture-page' && d.path === 'pack/characters/hero/page.png'));
    assert.deepEqual(pagePriorityByZip.project.renderPng(15), res.project.renderPng(15));

    // Deeper bounded export layouts: three-level child export and two-level sibling wrapper.
    const deepChildResources = {
        'export/mobile/hero/hero.json': b64(Buffer.from(rig)),
        'export/mobile/hero/rig_sheet.atlas': b64(Buffer.from(atlas)),
        'export/mobile/hero/page.png': b64(page),
    };
    const resDeepChild = Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: deepChildResources, strict: true });
    assert.equal(resDeepChild.report.format, 'spine-project');
    assert.equal(resDeepChild.report.achievedLevel, 'F4');
    assert.ok(resDeepChild.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'export/mobile/hero/hero.json'));
    assert.deepEqual(resDeepChild.project.renderPng(15), res.project.renderPng(15));

    const deepSiblingResources = {
        'characters/exports/mobile/hero/hero.json': b64(Buffer.from(rig)),
        'characters/exports/mobile/hero/rig_sheet.atlas': b64(Buffer.from(atlas)),
        'characters/exports/mobile/hero/page.png': b64(page),
    };
    const resDeepSibling = Project.importAsset({ name: 'characters/hero/hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: deepSiblingResources, strict: true });
    assert.equal(resDeepSibling.report.format, 'spine-project');
    assert.equal(resDeepSibling.report.achievedLevel, 'F4');
    assert.ok(resDeepSibling.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === '../exports/mobile/hero/hero.json'));
    assert.deepEqual(resDeepSibling.project.renderPng(15), res.project.renderPng(15));

    // Renamed project file pairs through the `.spine` envelope skeleton name even with a decoy export.
    const c072Header = Buffer.concat([
        Buffer.from([0x0f, 0xb0, 0x20, 0xb0, 0x20]),
        Buffer.from('3.8.7'),
        Buffer.from([0x02, 0x01, 0x01]),
        Buffer.from('c072_0'),
        Buffer.from([0x30 | 0x80]),
    ]);
    const renamedSpine = new Uint8Array(5 + c072Header.length);
    renamedSpine[0] = 0x01;
    renamedSpine[1] = c072Header.length & 0xff;
    renamedSpine[2] = (c072Header.length >> 8) & 0xff;
    renamedSpine[3] = (~c072Header.length) & 0xff;
    renamedSpine[4] = ((~c072Header.length) >> 8) & 0xff;
    renamedSpine.set(c072Header, 5);
    const renamedHeaderResources = {
        'c072_00.json': b64(Buffer.from(rig)),
        'c072_00.atlas': b64(Buffer.from(atlas)),
        'page.png': b64(page),
        'decoy.json': b64(Buffer.from(rig)),
    };
    const resRenamedHeader = Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(renamedSpine)), resourcesBase64: renamedHeaderResources, strict: true });
    assert.equal(resRenamedHeader.report.format, 'spine-project');
    assert.equal(resRenamedHeader.report.achievedLevel, 'F4');
    assert.ok(resRenamedHeader.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'c072_00.json'));
    assert.ok(resRenamedHeader.report.notes.some(n => n.includes('header skeleton name `c072_00`') && n.includes('project file stem `hero` differs')));
    assert.deepEqual(resRenamedHeader.project.renderPng(15), res.project.renderPng(15));

    const renamedResources = {
        'export/Character.json': b64(Buffer.from(rig)),
        'export/notes.json': b64(Buffer.from('{"note":"not a spine export"}')),
        'export/sheet.atlas': b64(Buffer.from(atlas)),
        'export/page.png': b64(page),
    };
    const resRenamed = Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: renamedResources, strict: true });
    assert.equal(resRenamed.report.format, 'spine-project');
    assert.equal(resRenamed.report.achievedLevel, 'F4');
    assert.ok(resRenamed.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'export/Character.json'));
    assert.ok(resRenamed.report.notes.some(n => n.includes('child export folder (`export/Character.json`)')));
    assert.deepEqual(resRenamed.project.renderPng(15), res.project.renderPng(15));

    const bundle = buildStoreZip([
        ['pack/hero.spine', spine],
        ['pack/hero.json', Buffer.from(rig)],
        ['pack/hero.atlas', Buffer.from(atlas)],
        ['pack/page.png', page],
    ]);
    const byEntry = Project.importAsset({ name: 'pack.zip', bytesBase64: b64(bundle), entry: 'pack/hero.spine', strict: true });
    assert.equal(byEntry.report.format, 'spine-project');
    assert.equal(byEntry.report.achievedLevel, 'F4');
    assert.deepEqual(byEntry.project.renderPng(15), res.project.renderPng(15));

    const nestedBundle = buildStoreZip([
        ['pack/hero/hero.spine', spine],
        ['pack/hero.json', Buffer.from(rig)],
        ['pack/hero.atlas', Buffer.from(atlas)],
        ['pack/page.png', page],
    ]);
    const nested = Project.importAsset({ name: 'nested.zip', bytesBase64: b64(nestedBundle), entry: 'pack/hero/hero.spine', strict: true });
    assert.equal(nested.report.format, 'spine-project');
    assert.equal(nested.report.achievedLevel, 'F4');
    assert.ok(nested.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === '../hero.json'));
    assert.deepEqual(nested.project.renderPng(15), res.project.renderPng(15));

    // Windows-authored exports may mix letter case across skeleton, atlas and page names.
    const mixedCaseResources = {
        'HERO.JSON': b64(Buffer.from(rig)),
        'HERO.ATLAS': b64(Buffer.from(atlas)),
        'PAGE.PNG': b64(page),
        'EXTRA.ATLAS': b64(Buffer.from(atlas)),
    };
    const resMixedCase = Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: mixedCaseResources, strict: true });
    assert.equal(resMixedCase.report.format, 'spine-project');
    assert.equal(resMixedCase.report.achievedLevel, 'F4');
    assert.ok(resMixedCase.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'HERO.JSON'));
    assert.ok(resMixedCase.report.dependencies.some(d => d.kind === 'spine-atlas' && d.path === 'HERO.ATLAS'));
    assert.ok(resMixedCase.report.dependencies.some(d => d.kind === 'texture-page' && d.path === 'PAGE.PNG'));
    assert.deepEqual(resMixedCase.project.renderPng(15), res.project.renderPng(15));

    const mixedCaseBundle = buildStoreZip([
        ['pack/hero.spine', spine],
        ['pack/HERO.JSON', Buffer.from(rig)],
        ['pack/HERO.ATLAS', Buffer.from(atlas)],
        ['pack/PAGE.PNG', page],
        ['pack/EXTRA.ATLAS', Buffer.from(atlas)],
    ]);
    const mixedCaseZip = Project.importAsset({ name: 'mixed-case.zip', bytesBase64: b64(mixedCaseBundle), entry: 'pack/hero.spine', strict: true });
    assert.equal(mixedCaseZip.report.format, 'spine-project');
    assert.equal(mixedCaseZip.report.achievedLevel, 'F4');
    assert.ok(mixedCaseZip.report.dependencies.some(d => d.kind === 'spine-atlas' && d.path === 'HERO.ATLAS'));
    assert.ok(mixedCaseZip.report.dependencies.some(d => d.kind === 'texture-page' && d.path === 'pack/PAGE.PNG'));
    assert.deepEqual(mixedCaseZip.project.renderPng(15), res.project.renderPng(15));

    // A ZIP with one `.spine` project and a matching companion export auto-selects the project entry.
    const autoProjectBundle = buildStoreZip([
        ['pack/hero.spine', spine],
        ['pack/hero.json', Buffer.from(rig)],
        ['pack/hero.atlas', Buffer.from(atlas)],
        ['pack/page.png', page],
    ]);
    const autoProbe = probeAsset({ name: 'auto-project.zip', bytesBase64: b64(autoProjectBundle) });
    assert.equal(autoProbe.format, 'spine-project');
    assert.equal(autoProbe.formatVersion, '3.8.7');
    const autoProject = Project.importAsset({ name: 'auto-project.zip', bytesBase64: b64(autoProjectBundle), strict: true });
    assert.equal(autoProject.report.format, 'spine-project');
    assert.equal(autoProject.report.formatVersion, '3.8.7');
    assert.equal(autoProject.report.achievedLevel, 'F4');
    assert.ok(autoProject.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'hero.json'));
    assert.deepEqual(autoProject.project.renderPng(15), res.project.renderPng(15));

    // Top-level ZIP sibling folders: `.spine` project in `project/`, export in `export/`.
    const topSiblingBundle = buildStoreZip([
        ['project/hero.spine', spine],
        ['export/hero.json', Buffer.from(rig)],
        ['export/hero.atlas', Buffer.from(atlas)],
        ['export/page.png', page],
    ]);
    const topSiblingImport = Project.importAsset({ name: 'sibling.zip', bytesBase64: b64(topSiblingBundle), strict: true });
    assert.equal(topSiblingImport.report.format, 'spine-project');
    assert.equal(topSiblingImport.report.achievedLevel, 'F4');
    assert.ok(topSiblingImport.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === '../export/hero.json'));
    assert.deepEqual(topSiblingImport.project.renderPng(15), res.project.renderPng(15));

    // Unique differently named export in a top-level sibling folder pairs for auto and explicit entry.
    const topUniqueBundle = buildStoreZip([
        ['project/hero.spine', spine],
        ['export/Character.json', Buffer.from(rig)],
        ['export/Character.atlas', Buffer.from(atlas)],
        ['export/page.png', page],
    ]);
    assert.equal(probeAsset({ name: 'unique.zip', bytesBase64: b64(topUniqueBundle) }).format, 'spine-project');
    const topUniqueAuto = Project.importAsset({ name: 'unique.zip', bytesBase64: b64(topUniqueBundle), strict: true });
    assert.equal(topUniqueAuto.report.format, 'spine-project');
    assert.equal(topUniqueAuto.report.achievedLevel, 'F4');
    assert.ok(topUniqueAuto.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === '../export/Character.json'));
    assert.deepEqual(topUniqueAuto.project.renderPng(15), res.project.renderPng(15));
    const topUniqueExplicit = Project.importAsset({ name: 'unique.zip', bytesBase64: b64(topUniqueBundle), entry: 'project/hero.spine', strict: true });
    assert.equal(topUniqueExplicit.report.format, 'spine-project');
    assert.equal(topUniqueExplicit.report.achievedLevel, 'F4');

    // Unrelated manifest/package JSON beside the single renamed export must not block pairing.
    const manifestResources = {
        'Character.json': b64(Buffer.from(rig)),
        'manifest.json': b64(Buffer.from(JSON.stringify({ name: 'launcher', entry: 'index.html' }))),
        'package.json': b64(Buffer.from(JSON.stringify({ name: 'asset-pack', version: '1.0.0' }))),
        'Character.atlas': b64(Buffer.from(atlas)),
        'page.png': b64(page),
    };
    const manifestDirect = Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: manifestResources, strict: true });
    assert.equal(manifestDirect.report.format, 'spine-project');
    assert.equal(manifestDirect.report.achievedLevel, 'F4');
    assert.ok(manifestDirect.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'Character.json'));
    assert.deepEqual(manifestDirect.project.renderPng(15), res.project.renderPng(15));
    const manifestBundle = buildStoreZip([
        ['hero.spine', spine],
        ['Character.json', Buffer.from(rig)],
        ['manifest.json', Buffer.from(JSON.stringify({ name: 'launcher', entry: 'index.html' }))],
        ['package.json', Buffer.from(JSON.stringify({ name: 'asset-pack', version: '1.0.0' }))],
        ['Character.atlas', Buffer.from(atlas)],
        ['page.png', page],
    ]);
    assert.equal(probeAsset({ name: 'with-manifests.zip', bytesBase64: b64(manifestBundle) }).format, 'spine-project');
    const manifestAuto = Project.importAsset({ name: 'with-manifests.zip', bytesBase64: b64(manifestBundle), strict: true });
    assert.equal(manifestAuto.report.format, 'spine-project');
    assert.equal(manifestAuto.report.achievedLevel, 'F4');
    assert.deepEqual(manifestAuto.project.renderPng(15), res.project.renderPng(15));
    const manifestExplicit = Project.importAsset({ name: 'with-manifests.zip', bytesBase64: b64(manifestBundle), entry: 'hero.spine', strict: true });
    assert.equal(manifestExplicit.report.format, 'spine-project');
    assert.equal(manifestExplicit.report.achievedLevel, 'F4');
    const ambiguousManifestResources = { ...manifestResources, 'Other.json': b64(Buffer.from(rig)) };
    assert.throws(() => Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: ambiguousManifestResources, strict: true }), /no usable companion export/);

    // Disk nested texture outside the atlas directory uses unique ASCII case-insensitive basename fallback.
    const pageDir = mkdtempSync(join(tmpdir(), 'open2d-spine-casefold-'));
    try {
        mkdirSync(join(pageDir, 'atlas'));
        mkdirSync(join(pageDir, 'textures'));
        writeFileSync(join(pageDir, 'atlas', 'hero.json'), rig);
        writeFileSync(join(pageDir, 'atlas', 'hero.atlas'), atlas);
        writeFileSync(join(pageDir, 'textures', 'PAGE.PNG'), page);
        const casefoldRes = Project.importAsset({ path: join(pageDir, 'atlas', 'hero.json'), strict: true });
        assert.equal(casefoldRes.report.format, 'spine-json');
        assert.equal(casefoldRes.report.achievedLevel, 'F4');
        assert.ok(casefoldRes.report.dependencies.some(d => d.kind === 'texture-page' && d.path.endsWith('textures/PAGE.PNG')));
        assert.deepEqual(casefoldRes.project.renderPng(15), res.project.renderPng(15));
        mkdirSync(join(pageDir, 'textures_alt'));
        writeFileSync(join(pageDir, 'textures_alt', 'page.PNG'), page);
        assert.throws(() => Project.importAsset({ path: join(pageDir, 'atlas', 'hero.json'), strict: true }), /Missing Spine atlas page texture/);
    } finally {
        rmSync(pageDir, { recursive: true, force: true });
    }

    const topAmbiguousExports = buildStoreZip([
        ['project/hero.spine', spine],
        ['exportA/a.json', Buffer.from(rig)],
        ['exportA/a.atlas', Buffer.from(atlas)],
        ['exportB/b.json', Buffer.from(rig)],
        ['exportA/page.png', page],
    ]);
    const topAmbiguousSibling = Project.importAsset({ name: 'ambiguous-sibling.zip', bytesBase64: b64(topAmbiguousExports), strict: true });
    assert.equal(topAmbiguousSibling.report.format, 'spine-json');
    assert.equal(topAmbiguousSibling.report.achievedLevel, 'F4');

    const ambiguousBundle = buildStoreZip([
        ['pack/a.spine', spine],
        ['pack/a.json', Buffer.from(rig)],
        ['pack/a.atlas', Buffer.from(atlas)],
        ['pack/b.spine', spine],
        ['pack/b.json', Buffer.from(rig)],
        ['pack/b.atlas', Buffer.from(atlas)],
        ['pack/page.png', page],
    ]);
    const ambiguousImport = Project.importAsset({ name: 'ambiguous.zip', bytesBase64: b64(ambiguousBundle), strict: true });
    assert.equal(ambiguousImport.report.format, 'spine-json');
    assert.equal(ambiguousImport.report.achievedLevel, 'F4');

    // UTF-8 BOM on runtime Spine JSON (direct import and companion).
    const bomRig = Buffer.concat([Buffer.from([0xEF, 0xBB, 0xBF]), Buffer.from(rig)]);
    const directBom = Project.importAsset({ name: 'rig.json', bytesBase64: b64(bomRig), resourcesBase64: { 'rig.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) }, strict: true });
    assert.equal(directBom.report.format, 'spine-json');
    assert.equal(directBom.report.achievedLevel, 'F4');
    assert.deepEqual(directBom.project.renderPng(15), res.project.renderPng(15));
    const bomResources = { 'hero.json': b64(bomRig), 'hero.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };
    const resBom = Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: bomResources, strict: true });
    assert.equal(resBom.report.format, 'spine-project');
    assert.equal(resBom.report.achievedLevel, 'F4');
    assert.ok(resBom.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'hero.json'));
    assert.deepEqual(resBom.project.renderPng(15), res.project.renderPng(15));

    // BOM-marked UTF-16LE/BE runtime Spine JSON (direct import, companion pairing and ZIP auto entry).
    const utf16Rig = (littleEndian) => {
        const body = Buffer.from(rig, 'utf16le');
        if (littleEndian) return Buffer.concat([Buffer.from([0xFF, 0xFE]), body]);
        const be = Buffer.alloc(body.length);
        for (let i = 0; i < body.length; i += 2) {
            be[i] = body[i + 1];
            be[i + 1] = body[i];
        }
        return Buffer.concat([Buffer.from([0xFE, 0xFF]), be]);
    };
    for (const littleEndian of [true, false]) {
        const encodedRig = utf16Rig(littleEndian);
        const directUtf16 = Project.importAsset({ name: 'rig.json', bytesBase64: b64(encodedRig), resourcesBase64: { 'rig.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) }, strict: true });
        assert.equal(directUtf16.report.format, 'spine-json');
        assert.equal(directUtf16.report.achievedLevel, 'F4');
        assert.deepEqual(directUtf16.project.renderPng(15), res.project.renderPng(15));
        const resUtf16 = Project.importAsset({
            name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)),
            resourcesBase64: { 'hero.json': b64(encodedRig), 'hero.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) },
            strict: true,
        });
        assert.equal(resUtf16.report.format, 'spine-project');
        assert.equal(resUtf16.report.achievedLevel, 'F4');
        assert.ok(resUtf16.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'hero.json'));
        assert.deepEqual(resUtf16.project.renderPng(15), res.project.renderPng(15));
        const utf16Zip = buildStoreZip([
            ['pack/hero.spine', spine],
            ['pack/export/Character.json', encodedRig],
            ['pack/export/sheet.atlas', Buffer.from(atlas)],
            ['pack/export/page.png', page],
        ]);
        const zipUtf16 = Project.importAsset({ name: 'utf16.zip', bytesBase64: b64(utf16Zip), strict: true });
        assert.equal(zipUtf16.report.format, 'spine-project');
        assert.equal(zipUtf16.report.achievedLevel, 'F4');
        assert.ok(zipUtf16.report.dependencies.some(d => d.kind === 'spine-companion-export' && d.path === 'export/Character.json'));
        assert.deepEqual(zipUtf16.project.renderPng(15), res.project.renderPng(15));
    }

    // A selected ZIP path is self-contained: sibling export files on disk must not fill missing members.
    const zipDir = mkdtempSync(join(tmpdir(), 'open2d-zip-confine-'));
    try {
        writeFileSync(join(zipDir, 'hero.json'), rig);
        writeFileSync(join(zipDir, 'hero.atlas'), atlas);
        writeFileSync(join(zipDir, 'page.png'), page);
        const onlySpineZip = join(zipDir, 'only-spine.zip');
        writeFileSync(onlySpineZip, buildStoreZip([['hero.spine', spine]]));
        assert.throws(() => Project.importAsset({ path: onlySpineZip, entry: 'hero.spine', strict: true }), /no usable companion export was found/);
        const noAtlasZip = join(zipDir, 'no-atlas.zip');
        writeFileSync(noAtlasZip, buildStoreZip([['hero.spine', spine], ['hero.json', Buffer.from(rig)]]));
        assert.throws(() => Project.importAsset({ path: noAtlasZip, entry: 'hero.spine', strict: true }), /Spine import requires `\.atlas`/);
        const noPageZip = join(zipDir, 'no-page.zip');
        writeFileSync(noPageZip, buildStoreZip([['hero.spine', spine], ['hero.json', Buffer.from(rig)], ['hero.atlas', Buffer.from(atlas)]]));
        assert.throws(() => Project.importAsset({ path: noPageZip, entry: 'hero.spine', strict: true }), /Missing Spine atlas page texture `page\.png`/);
        const completeZip = join(zipDir, 'complete.zip');
        writeFileSync(completeZip, buildStoreZip([['pack/hero.spine', spine], ['pack/hero.json', Buffer.from(rig)], ['pack/hero.atlas', Buffer.from(atlas)], ['pack/page.png', page]]));
        const okZip = Project.importAsset({ path: completeZip, entry: 'pack/hero.spine', strict: true });
        assert.equal(okZip.report.format, 'spine-project');
        assert.equal(okZip.report.achievedLevel, 'F4');
        assert.deepEqual(okZip.project.renderPng(15), res.project.renderPng(15));
    } finally {
        rmSync(zipDir, { recursive: true, force: true });
    }

    assert.throws(() => Project.importAsset({ name: 'hero.spine', bytesBase64: b64(Buffer.from(spine)), strict: true }));
});

test('Spine clipping attachment deform timeline moves weighted clip vertices through TS API', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let i = 0; i < 32 * 32; i++) { rgba[i * 4] = 30; rgba[i * 4 + 1] = 180; rgba[i * 4 + 2] = 240; rgba[i * 4 + 3] = 255; }
    const page = encodePng(32, 32, rgba);
    const atlas = ['page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false', 'body', '  bounds: 0, 0, 32, 32', ''].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.2.10', width: 64, height: 64, fps: 30 },
        bones: [{ name: 'root' }],
        slots: [{ name: 'clip', bone: 'root', attachment: 'shape' }, { name: 'body', bone: 'root', attachment: 'part' }],
        skins: [{
            name: 'default',
            attachments: {
                clip: { shape: { type: 'clipping', end: 'body', vertexCount: 4, vertices: [1, 0, -2, -2, 1, 1, 0, 2, -2, 1, 1, 0, 2, 2, 1, 1, 0, -2, 2, 1] } },
                body: { part: { type: 'region', path: 'body', width: 32, height: 32 } },
            },
        }],
        animations: { grow: { attachments: { default: { clip: { shape: { deform: [{ time: 0.5, vertices: [4, 0, 4, 0, 4, 0, 4, 0] }] } } } } } },
    });
    const resourcesBase64 = { 'clip.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };
    const { project, report } = Project.importAsset({
        name: 'clip-deform.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64,
        animation: 'grow', width: 128, height: 128, durationFrames: 24, strict: true,
    });
    assert.equal(report.format, 'spine-json');
    assert.equal(report.achievedLevel, 'F4');
    assert.ok(report.notes.some(n => n.includes('Spine clipping deform: 1 deform timeline(s) applied to clipping polygon vertices per frame')));
    assert.ok(!report.losses.some(l => l.code === 'deform-timeline-unmapped' || l.code === 'spine-clipping-invalid'));
    const layer = project.data.components[0].layers.find(l => l.id === 'spine-body-part');
    assert.equal(layer.maskSpace, 'stage');
    const minX = pts => Math.min(...pts.map(p => p[0]));
    const before = layer.maskKeys.find(k => k.frame === 0);
    const after = layer.maskKeys.find(k => k.frame === 15);
    assert.ok(before && after, 'deform before/after keys exist');
    assert.ok(Math.abs((minX(after.points) - minX(before.points)) - 4) < 0.01, 'clip deform shifts polygon +4 on X');
    assert.notDeepEqual(project.renderPng(0), project.renderPng(20));
    assert.deepEqual(Project.open(project.save()).renderPng(20), project.renderPng(20));
});

test('Spine allAnimations concatenates clips with labels and runtime playLabel loops/switches', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let i = 0; i < 32 * 32; i++) { rgba[i * 4] = 220; rgba[i * 4 + 1] = 40; rgba[i * 4 + 2] = 60; rgba[i * 4 + 3] = 255; }
    const page = encodePng(32, 32, rgba);
    const atlas = ['page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false', 'quad', '  bounds: 0, 0, 16, 16', ''].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.1.24', x: -32, y: -32, width: 64, height: 64, fps: 10 },
        bones: [{ name: 'root' }, { name: 'moving', parent: 'root' }],
        slots: [{ name: 's', bone: 'moving', attachment: 'q' }],
        skins: [{ name: 'default', attachments: { s: { q: { type: 'region', path: 'quad', width: 16, height: 16 } } } }],
        animations: {
            idle: { bones: { moving: { translate: [{ time: 0, x: 0, y: 0 }, { time: 0.1, x: 0, y: 0 }] } } },
            wave: { bones: { moving: { translate: [{ time: 0, x: 24, y: 0 }, { time: 0.1, x: 24, y: 0 }] } } },
        },
    });
    const { project, report } = Project.importAsset({
        name: 'multi.json', bytesBase64: b64(Buffer.from(spine)),
        resourcesBase64: { 'multi.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) },
        allAnimations: true, width: 64, height: 64, fps: 10, strict: true,
    });
    assert.equal(report.achievedLevel, 'F4');
    assert.equal(project.data.durationFrames, 4, '2 clips x 2 frames each');
    assert.ok(report.animations.every(a => a.imported), 'all clips retained');
    assert.deepEqual(project.data.components[0].labels.map(l => [l.name, l.frame]), [['idle', 0], ['wave', 2]]);
    assert.notDeepEqual(project.renderPng(0), project.renderPng(2), 'clips render distinct poses');

    const runtime = Runtime.fromProject(project);
    runtime.playLabel('wave');
    assert.equal(runtime.frame, 2);
    assert.deepEqual(runtime.info().clip, { label: 'wave', start: 2, end: 4 });
    runtime.advance(5);
    assert.equal(runtime.frame, 3, 'clip wraps inside [2,4)');
    assert.equal(runtime.cycle, 1);
    runtime.advance(6);
    assert.equal(runtime.frame, 2, 'clip seam returns to clip start');
    assert.equal(runtime.cycle, 2);
    runtime.playLabel('idle');
    assert.equal(runtime.frame, 0);
    runtime.clearClip();
    assert.equal(runtime.info().clip, null);
    assert.throws(() => runtime.playLabel('missing'), /not_found/);
    runtime.destroy();
    assert.throws(() => Project.importAsset({
        name: 'bad.json', bytesBase64: b64(Buffer.from(spine)),
        resourcesBase64: { 'multi.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) },
        allAnimations: true, durationFrames: 2, width: 64, height: 64, fps: 10, strict: true,
    }), /durationFrames/);
});

test('Spine setupPose imports static base pose without sampling animations', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let y = 0; y < 32; y++) for (let x = 0; x < 32; x++) {
        const i = (y * 32 + x) * 4;
        rgba[i] = 220; rgba[i + 1] = 40; rgba[i + 2] = 60; rgba[i + 3] = 255;
    }
    const page = encodePng(32, 32, rgba);
    const atlas = ['page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false', 'quad', '  bounds: 0, 0, 16, 16', ''].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.1.24', x: -16, y: -16, width: 32, height: 32, fps: 30 },
        bones: [{ name: 'root' }],
        slots: [{ name: 's', bone: 'root', attachment: 'q' }],
        skins: [{ name: 'default', attachments: { s: { q: { type: 'region', path: 'quad', width: 16, height: 16 } } } }],
        animations: { idle: { bones: { root: { translate: [{ time: 0, x: 24, y: 0 }, { time: 0.5, x: 24, y: 0 }] } } } },
    });
    const resourcesBase64 = { 'hero.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };
    const { project, report } = Project.importAsset({
        name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64,
        setupPose: true, width: 64, height: 64, fps: 20, strict: true,
    });
    assert.equal(project.data.durationFrames, 1);
    assert.equal(project.loops, false);
    assert.deepEqual(project.data.components[0].labels, []);
    assert.equal(project.data.components[0].layers.length, 1);
    assert.equal(project.data.components[0].layers[0].frames.length, 1);
    assert.ok(report.animations.every(a => !a.imported), 'setupPose leaves source animations unsampled');
    assert.ok(report.levels.every(l => l.level !== 'F2' || l.status !== 'achieved'), 'setupPose does not claim F2');
    assert.ok(report.levels.some(l => l.level === 'F4' && l.status === 'achieved'));
    assert.ok(report.notes.some(n => n.includes('Spine setup pose')));
    assert.ok(report.notes.some(n => n.includes('origin=(32, 32)')), 'note uses actual computed origin');
    const animated = Project.importAsset({
        name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64,
        animation: 'idle', width: 64, height: 64, fps: 20, strict: true,
    });
    assert.notDeepEqual(project.renderPng(0), animated.project.renderPng(0), 'setup pose differs from animated frame 0');
    assert.deepEqual(Project.open(project.save()).renderPng(0), project.renderPng(0));
    for (const conflict of [{ animation: 'idle' }, { allAnimations: true }, { durationFrames: 2 }]) {
        assert.throws(() => Project.importAsset({
            name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64,
            setupPose: true, width: 64, height: 64, fps: 20, strict: true, ...conflict,
        }), /setupPose/);
    }
});

test('Spine requested skin selects named skin and rejects unknown skin with candidates', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let y = 0; y < 32; y++) for (let x = 0; x < 32; x++) {
        const i = (y * 32 + x) * 4;
        if (x < 16) { rgba[i] = 230; rgba[i + 1] = 30; rgba[i + 2] = 30; } else { rgba[i] = 30; rgba[i + 1] = 40; rgba[i + 2] = 230; }
        rgba[i + 3] = 255;
    }
    const page = encodePng(32, 32, rgba);
    const atlas = ['page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false', 'quad', '  bounds: 0, 0, 16, 16', 'alt', '  bounds: 16, 0, 16, 16', ''].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.1.24', x: -16, y: -16, width: 32, height: 32, fps: 30 },
        bones: [{ name: 'root' }],
        slots: [{ name: 's', bone: 'root', attachment: 'q' }],
        skins: [
            { name: '00', attachments: { s: { q: { type: 'region', path: 'quad', width: 16, height: 16 } } } },
            { name: '01', attachments: { s: { q: { type: 'region', path: 'alt', width: 16, height: 16 } } } },
        ],
        animations: {},
    });
    const resourcesBase64 = { 'hero.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };
    const auto = Project.importAsset({ name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64, width: 32, height: 32, strict: true });
    assert.ok(auto.report.notes.some(n => n.includes('active skin `00` selected as most complete')));
    const picked = Project.importAsset({ name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64, skin: '01', width: 32, height: 32, strict: true });
    assert.ok(picked.report.notes.some(n => n.includes('active skin `01` selected by request')));
    assert.notDeepEqual(picked.project.renderPng(0), auto.project.renderPng(0), 'skin 01 renders blue atlas half, default 00 red half');
    assert.throws(() => Project.importAsset({ name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64, skin: 'missing', width: 32, height: 32, strict: true }), /Spine skin `missing` not found/);
});

test('Spine skins list bakes switchable variants and Runtime.setSkin switches render', () => {
    const rgba = new Uint8Array(32 * 32 * 4);
    for (let y = 0; y < 32; y++) for (let x = 0; x < 32; x++) {
        const i = (y * 32 + x) * 4;
        if (x < 16) { rgba[i] = 230; rgba[i + 1] = 30; rgba[i + 2] = 30; } else { rgba[i] = 30; rgba[i + 1] = 40; rgba[i + 2] = 230; }
        rgba[i + 3] = 255;
    }
    const page = encodePng(32, 32, rgba);
    const atlas = ['page.png', 'size: 32, 32', 'format: RGBA8888', 'pma: false', 'quad', '  bounds: 0, 0, 16, 16', 'alt', '  bounds: 16, 0, 16, 16', ''].join('\n');
    const spine = JSON.stringify({
        skeleton: { spine: '4.1.24', x: -16, y: -16, width: 32, height: 32, fps: 30 },
        bones: [{ name: 'root' }],
        slots: [{ name: 's', bone: 'root', attachment: 'q' }],
        skins: [
            { name: '00', attachments: { s: { q: { type: 'region', path: 'quad', width: 16, height: 16 } } } },
            { name: '01', attachments: { s: { q: { type: 'region', path: 'alt', width: 16, height: 16 } } } },
        ],
        animations: {},
    });
    const resourcesBase64 = { 'hero.atlas': b64(Buffer.from(atlas)), 'page.png': b64(page) };
    const imported = Project.importAsset({
        name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64,
        skins: ['00', '01'], width: 32, height: 32, strict: true,
    });
    assert.ok(imported.report.notes.some(n => n.includes('2 imported as switchable layer variants')));
    const layers = imported.project.data.components[0].layers;
    assert.equal(layers.length, 2);
    assert.deepEqual(layers.map(layer => layer.skin), ['00', '01'], 'initial skin is baked first so it is the default active skin');
    assert.notDeepEqual(imported.project.renderPng(0, { skins: { stage: '00' } }), imported.project.renderPng(0, { skins: { stage: '01' } }), 'skin overrides render red vs blue atlas halves');

    const runtime = Runtime.fromProject(imported.project);
    const initial = runtime.renderPng(0);
    runtime.setSkin('stage', '01');
    const switched = runtime.renderPng(0);
    assert.equal(runtime.info().skins?.stage, '01');
    assert.notDeepEqual(switched, initial, 'runtime skin switch changes rendered pixels');
    assert.notDeepEqual(switched, imported.project.renderPng(0, { skins: { stage: '00' } }));
    assert.throws(() => runtime.setSkin('stage', 'missing'), /invalid_input/);
    assert.throws(() => Project.importAsset({
        name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64,
        skins: ['01'], skin: '00', width: 32, height: 32, strict: true,
    }), /is not listed in `skins`/);
});
