/**
 * A1 acceptance through the public `@wae/open-2d` package:
 * nested time mapping, rendering, runtime packages, scrubbing and loop events.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, Runtime } from '../dist/index.js';

const rect = (id, x, y, width, height, fill) => ({
    kind: 'vector',
    id,
    shape: { kind: 'rect', x, y, width, height },
    fill,
});

function pngSize(bytes) {
    assert.deepEqual([...bytes.slice(0, 8)], [137, 80, 78, 71, 13, 10, 26, 10], 'PNG signature');
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    return { width: view.getUint32(16), height: view.getUint32(20) };
}

test('vector and bitmap layers render real PNG frames and the runtime package renders identically', () => {
    const project = Project.create({ name: 'Render', width: 8, height: 8, fps: 24, durationFrames: 2 });
    project.addAsset({ id: 'dot', width: 2, height: 2, rgba: Array.from({ length: 16 }, (_, index) => (index % 4 === 3 ? 255 : index % 4 === 1 ? 255 : 0)) });
    project.addElement('stage', rect('card', 1, 1, 3, 2, [255, 0, 0, 255]));
    project.addElement('stage', { kind: 'bitmap', id: 'tile', asset: 'dot', x: 5, y: 4, width: 2, height: 2 });
    project.addLayer('stage', { id: 'card-layer', order: 10, frames: ['card', 'card'] });
    project.addLayer('stage', { id: 'tile-layer', order: 20, frames: ['tile', 'tile'] });

    const table = project.frameTable(0);
    assert.deepEqual(table.layers.map((layer) => layer.path), ['stage/card-layer', 'stage/tile-layer']);
    assert.equal(table.layers[0].kind, 'vector');
    assert.deepEqual(table.layers[0].fill, [255, 0, 0, 255]);
    assert.equal(table.layers[1].kind, 'bitmap');

    const png = project.renderPng(0);
    assert.deepEqual(pngSize(png), { width: 8, height: 8 });
    assert.ok(png.length > 64, 'PNG carries image data');
    assert.deepEqual(project.renderPng(0), png, 'rendering is deterministic');

    const runtime = Runtime.fromProject(project);
    assert.deepEqual(runtime.renderPng(0), png, 'published package renders the same bytes');
    assert.deepEqual(runtime.evaluate(1), project.frameTable(1));
});

test('nested components map 24 fps parent frames to 12 fps child exposures with two phases', () => {
    const project = Project.create({ name: 'Nested', width: 32, height: 24, fps: 24, durationFrames: 8 });
    project.addComponent({
        id: 'pose',
        fps: 12,
        durationFrames: 4,
        loops: true,
        elements: [
            rect('a', 0, 0, 2, 2, [1, 0, 0, 255]),
            rect('b', 0, 0, 2, 2, [2, 0, 0, 255]),
            rect('c', 0, 0, 2, 2, [3, 0, 0, 255]),
            rect('d', 0, 0, 2, 2, [4, 0, 0, 255]),
        ],
        layers: [{ id: 'pose-layer', order: 10, frames: ['a', 'b', 'c', 'd'] }],
    });
    project.addElement('stage', { kind: 'instance', id: 'inst-a', component: 'pose', timeOffset: 0 });
    project.addElement('stage', {
        kind: 'instance',
        id: 'inst-b',
        component: 'pose',
        timeOffset: 2,
        transform: { x: 10, y: 20 },
    });
    project.addLayer('stage', { id: 'layer-a', order: 10, frames: Array(8).fill('inst-a') });
    project.addLayer('stage', { id: 'layer-b', order: 20, frames: Array(8).fill('inst-b') });

    const expected = [
        [0, 'a', 'c'],
        [1, 'a', 'c'],
        [2, 'b', 'd'],
        [3, 'b', 'd'],
    ];
    for (const [frame, first, second] of expected) {
        const table = project.frameTable(frame);
        assert.equal(table.layers.length, 2);
        assert.equal(table.layers[0].path, 'stage/inst-a/pose-layer');
        assert.equal(table.layers[1].path, 'stage/inst-b/pose-layer');
        assert.equal(table.layers[0].element, first);
        assert.equal(table.layers[1].element, second);
        assert.equal(table.layers[0].sourceFrame, Math.floor(frame / 2), 'parent 0,1,2,3 maps to child 0,0,1,1');
        assert.equal(table.layers[1].sourceFrame, (Math.floor(frame / 2) + 2) % 4, 'second instance is out of phase');
        assert.equal(table.layers[0].instancePath, 'stage/inst-a');
        assert.equal(table.layers[1].instancePath, 'stage/inst-b');
    }
    assert.deepEqual(project.frameTable(2).layers[1].matrix, [1, 0, 0, 1, 10, 20]);
    const wrapped = project.frameTable(4);
    assert.equal(wrapped.layers[0].sourceFrame, 2);
    assert.equal(wrapped.layers[1].sourceFrame, 0);
    assert.equal(wrapped.layers[0].element, 'c');
    assert.equal(wrapped.layers[1].element, 'a');
});

test('tween, per-instance override, mask, hit region and click jump follow hand-computed values', () => {
    const project = Project.create({ name: 'Stage', width: 32, height: 24, fps: 24, durationFrames: 6 });
    project.addComponent({
        id: 'badge',
        fps: 24,
        durationFrames: 6,
        elements: [rect('fill-me', 0, 0, 2, 2, [0, 0, 255, 255])],
        layers: [{ id: 'badge-layer', order: 10, frames: Array(6).fill('fill-me') }],
    });
    project.addElement('stage', rect('box', 0, 0, 2, 2, [255, 0, 0, 255]));
    project.addElement('stage', {
        kind: 'instance',
        id: 'inst-a',
        component: 'badge',
        transform: { x: 5, y: 6 },
        overrides: [{ layer: 'badge-layer', fill: [0, 255, 0, 255] }],
    });
    project.addElement('stage', { kind: 'instance', id: 'inst-b', component: 'badge' });
    project.addLayer('stage', {
        id: 'mover',
        order: 10,
        frames: Array(6).fill('box'),
        mask: { kind: 'rect', x: 0, y: 0, width: 2, height: 2 },
    });
    project.setLayerTween('stage', 'mover', {
        keys: [
            { frame: 0, transform: { x: 0, y: 0 } },
            { frame: 4, transform: { x: 40, y: 20 } },
        ],
    });
    project.addLayer('stage', { id: 'layer-a', order: 20, frames: Array(6).fill('inst-a') });
    project.addLayer('stage', { id: 'layer-b', order: 30, frames: Array(6).fill('inst-b') });
    project.addLabel('stage', { name: 'after', frame: 4 });
    project.addEvent('stage', { id: 'ev-late', name: 'late', frame: 5 });
    project.addHitRegion('stage', {
        id: 'play',
        name: 'Play',
        rect: { x: 0, y: 0, width: 10, height: 10 },
        action: { kind: 'jump', label: 'after' },
    });

    const table = project.frameTable(2);
    assert.equal(table.layers.length, 3, 'mover first, then the two badge instances');
    assert.equal(table.layers[0].path, 'stage/mover');
    assert.equal(table.layers[0].x, 20);
    assert.equal(table.layers[0].y, 10);
    assert.deepEqual(table.layers[0].matrix, [1, 0, 0, 1, 20, 10]);
    assert.deepEqual(table.layers[0].mask, { kind: 'rect', x: 0, y: 0, width: 2, height: 2 });
    assert.deepEqual(table.layers[1].fill, [0, 255, 0, 255]);
    assert.deepEqual(table.layers[2].fill, [0, 0, 255, 255]);
    assert.deepEqual(table.layers[1].matrix, [1, 0, 0, 1, 5, 6]);
    assert.deepEqual(table.layers[2].matrix, [1, 0, 0, 1, 0, 0]);
    assert.equal(project.frameTable(4).layers[0].x, 40);

    const runtime = Runtime.fromProject(project);
    assert.equal(runtime.hitTest(5, 5)?.id, 'play');
    assert.equal(runtime.hitTest(20, 5), null);
    const click = runtime.click(5, 5);
    assert.equal(click.jumped, true);
    assert.equal(click.position, 4);
    assert.equal(click.frame, 4);
    assert.equal(click.hit?.targetFrame, 4);
    assert.deepEqual(runtime.log, [], 'clicking does not emit a timeline event');
    const events = runtime.advance(5);
    assert.deepEqual(events.map((event) => event.id), ['ev-late']);
});

test('save, reopen and runtime package keep frame tables, layer order and event logs identical', () => {
    const project = Project.create({ name: 'Rich', width: 40, height: 24, fps: 24, durationFrames: 8, loops: true });
    project.addComponent({
        id: 'child',
        fps: 12,
        durationFrames: 4,
        loops: true,
        elements: [rect('draw-a', 0, 0, 4, 4, [10, 20, 30, 255]), rect('draw-b', 0, 0, 4, 4, [40, 50, 60, 255])],
        layers: [{ id: 'child-layer', order: 10, frames: ['draw-a', 'draw-a', 'draw-b', 'draw-b'] }],
    });
    project.addElement('stage', rect('hero', 0, 0, 6, 6, [200, 10, 10, 255]));
    project.addElement('stage', { kind: 'instance', id: 'inst-a', component: 'child', timeOffset: 0, transform: { x: 8, y: 0 } });
    project.addElement('stage', { kind: 'instance', id: 'inst-b', component: 'child', timeOffset: 2, transform: { x: 18, y: 4 } });
    project.addLayer('stage', {
        id: 'hero-layer',
        order: 10,
        frames: Array(8).fill('hero'),
        mask: { kind: 'rect', x: 0, y: 0, width: 4, height: 6 },
    });
    project.addLayer('stage', { id: 'a-layer', order: 20, frames: Array(8).fill('inst-a') });
    project.addLayer('stage', { id: 'b-layer', order: 30, frames: Array(8).fill('inst-b') });
    project.addLabel('stage', { name: 'seam', frame: 0 });
    project.addEvent('stage', { id: 'ev-mid', name: 'mid', frame: 2 });
    project.addEvent('stage', { id: 'ev-seam', name: 'seam', frame: 0 });
    project.addHitRegion('stage', { id: 'jump', name: 'Jump', rect: { x: 20, y: 0, width: 8, height: 8 }, action: { kind: 'jump', frame: 6 } });

    const saved = project.save();
    const reopened = Project.open(saved);
    assert.deepEqual(reopened.data, project.data);
    const before = Array.from({ length: 8 }, (_, frame) => project.frameTable(frame));
    const after = Array.from({ length: 8 }, (_, frame) => reopened.frameTable(frame));
    assert.deepEqual(after, before, 'frame tables and layer order survive reopen');
    assert.deepEqual(
        before.map((table) => table.layers.map((layer) => layer.path)),
        after.map((table) => table.layers.map((layer) => layer.path)),
    );

    const steps = [1, 2, 4.5, 8, 9, 16];
    const run = (target) => {
        const runtime = Runtime.fromProject(target);
        const delivered = steps.flatMap((step) => runtime.advance(step));
        return { delivered, log: runtime.log, tables: before };
    };
    const original = run(project);
    const reopenedRun = run(reopened);
    assert.deepEqual(reopenedRun.delivered, original.delivered, 'event log matches after reopen');
    assert.deepEqual(reopenedRun.log, original.log);

    const packageData = project.publish();
    assert.equal('revision' in packageData, false, 'runtime package carries no editor revision');
    const standalone = Runtime.fromPackage(JSON.stringify(packageData));
    for (let frame = 0; frame < 8; frame += 1) {
        assert.deepEqual(standalone.evaluate(frame), project.frameTable(frame), `package frame ${frame} matches project`);
    }
    const standaloneRun = Runtime.fromPackage(JSON.parse(JSON.stringify(packageData)));
    const delivered = steps.flatMap((step) => standaloneRun.advance(step));
    assert.deepEqual(delivered, original.delivered);
    assert.deepEqual(standaloneRun.log, original.log);
});

test('scrubbing and seeking are side-effect free while forward advance is half-open', () => {
    const project = Project.create({ name: 'Events', width: 16, height: 16, fps: 24, durationFrames: 6 });
    project.addEvent('stage', { id: 'e0', name: 'start', frame: 0 });
    project.addEvent('stage', { id: 'e2', name: 'mid', frame: 2 });
    project.addEvent('stage', { id: 'e4', name: 'late', frame: 4 });
    const runtime = Runtime.fromProject(project);

    assert.equal(runtime.scrub(3).frame, 3);
    assert.equal(runtime.position, 0);
    assert.equal(runtime.frame, 0);
    assert.deepEqual(runtime.log, []);
    assert.equal(runtime.evaluate(5).frame, 5);
    assert.equal(runtime.position, 0);
    assert.deepEqual(runtime.log, []);

    const table = runtime.seek(2);
    assert.equal(table.frame, 2);
    assert.equal(runtime.position, 2);
    assert.deepEqual(runtime.log, [], 'seek emits nothing');

    assert.deepEqual(runtime.advance(4).map((event) => event.id), ['e4'], 'interval (2, 4] excludes frame 2');
    assert.deepEqual(runtime.advance(4), []);
    assert.deepEqual(runtime.advance(5), []);
    assert.equal(runtime.log.length, 1);

    assert.deepEqual(runtime.advance(1), [], 'backward advance is a silent rewind');
    assert.equal(runtime.position, 1);
    assert.equal(runtime.log.length, 1);
    assert.deepEqual(runtime.advance(2).map((event) => event.id), ['e2']);

    runtime.seek(0);
    assert.deepEqual(runtime.advance(2).map((event) => event.id), ['e2'], 'frame 0 event stays outside (0, now]');
});

test('loop seam events are de-duplicated by cycle identity across step boundaries', () => {
    const project = Project.create({ name: 'Loop', width: 16, height: 16, fps: 24, durationFrames: 4, loops: true });
    project.addEvent('stage', { id: 'seam', name: 'seam', frame: 0 });
    project.addEvent('stage', { id: 'mid', name: 'mid', frame: 2 });
    const runtime = Runtime.fromProject(project);

    const collected = [1, 2, 3, 4, 4, 5, 6, 8].flatMap((target) => runtime.advance(target));
    assert.deepEqual(
        collected.map((event) => [event.id, event.cycle, event.at]),
        [
            ['mid', 0, 2],
            ['seam', 1, 4],
            ['mid', 1, 6],
            ['seam', 2, 8],
        ],
    );
    const identities = new Set(collected.map((event) => `${event.id}:${event.cycle}`));
    assert.equal(identities.size, collected.length, 'cycle/event identities are unique');
    assert.equal(runtime.frame, 0);
    assert.equal(runtime.cycle, 2);

    const jumper = Runtime.fromProject(project);
    const events = jumper.advance(9);
    assert.deepEqual(
        events.map((event) => [event.id, event.cycle, event.at]),
        [
            ['mid', 0, 2],
            ['seam', 1, 4],
            ['mid', 1, 6],
            ['seam', 2, 8],
        ],
    );
    assert.equal(jumper.frame, 1);
    assert.equal(jumper.cycle, 2);
    assert.equal(project.frameTable(4).frame, 0);
    assert.equal(project.frameTable(4).cycle, 1);
});
