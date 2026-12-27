/**
 * Native third-party format import through `@wae/open-2d` (`Project.importAsset`, `probeAsset`).
 */
import assert from 'node:assert/strict';
import { deflateSync } from 'node:zlib';
import test from 'node:test';

import { Project, probeAsset } from '../dist/index.js';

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
        slots: [{ name: 's0', bone: 'root', attachment: 'body' }],
        skins: [{ name: 'default', attachments: { s0: { body: { type: 'region', path: 'body', width: 16, height: 16 } } } }],
        animations: { idle: { bones: { root: { rotate: [{ time: 0, value: 0 }, { time: 1, value: 30 }] } } } },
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
    assert.ok(project.renderPng(0).length > 60);
    assert.deepEqual(Project.open(project.save()).renderPng(5), project.renderPng(5));

    const incomplete = { ...resourcesBase64 };
    delete incomplete['page.png'];
    assert.throws(() => Project.importAsset({ name: 'hero.json', bytesBase64: b64(Buffer.from(spine)), resourcesBase64: incomplete, strict: true }));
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
