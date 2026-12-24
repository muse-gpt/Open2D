/**
 * A4 / X1 acceptance through `@wae/open-2d`: runtime publish validation,
 * package contents, runtime outfit/parameter switching, independent instances,
 * destruction and version/dependency rejection.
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
const clone = (value) => JSON.parse(JSON.stringify(value));
const frames = (element, duration) => Array(duration).fill(element);

function combinedProject() {
    const duration = 192;
    const project = Project.create({ name: 'A4 Combined', width: 240, height: 140, fps: 24, durationFrames: duration });
    const data = project.data;
    data.components.push({
        id: 'performer',
        name: 'Performer',
        fps: 24,
        durationFrames: duration,
        layers: [
            { id: 'upper-arm', order: 10, frames: frames('upper-arm-shape', duration), binding: { kind: 'bone', bone: 'upper-arm' } },
            { id: 'torso', order: 20, frames: frames('torso-shape', duration), binding: { kind: 'bone', bone: 'torso' } },
            { id: 'face', order: 30, frames: frames('face-shape', duration) },
            { id: 'wrist', order: 25, frames: frames('wrist-shape', duration), binding: { kind: 'bone', bone: 'forearm' } },
        ],
        elements: [
            rect('upper-arm-shape', 0, 0, 8, 30, [120, 120, 200, 255]),
            rect('torso-shape', 10, 10, 30, 50, [90, 140, 90, 255]),
            rect('face-shape', 20, 6, 12, 14, [240, 200, 180, 255]),
            rect('wrist-shape', 0, 0, 6, 8, [230, 180, 140, 255]),
        ],
        wardrobeSlots: [{ slot: 'top', order: 15 }],
        defaultOutfit: { top: 'outfit.short' },
        skeleton: {
            bones: [
                { id: 'torso' },
                { id: 'upper-arm', parent: 'torso', rest: { x: 40, y: 30 } },
                { id: 'forearm', parent: 'upper-arm', rest: { x: 0, y: 40 } },
            ],
            attachPoints: [{ id: 'hand', bone: 'forearm', local: [0, 0] }],
        },
        drawSlots: [
            { id: 'upper-arm', order: 10, required: true },
            { id: 'torso', order: 20, required: true },
            { id: 'sleeve.back', order: 24 },
            { id: 'wrist', order: 25, required: true },
            { id: 'sleeve.front', order: 26 },
            { id: 'face', order: 30, required: true },
        ],
        drawOrder: [{ id: 'upper-behind-torso', before: 'upper-arm', after: 'torso' }],
        handFixes: [
            {
                id: 'cuff-fix',
                name: 'Old sleeve cuff retouch',
                item: 'outfit.short',
                start: 150,
                end: 154,
                points: [[0, 0], [2, 1]],
                color: [240, 240, 240, 255],
                width: 1,
            },
        ],
    });
    data.components.push({
        id: 'head',
        name: 'Head',
        fps: 24,
        durationFrames: duration,
        layers: [{ id: 'eyes', order: 10, frames: Array(duration).fill(null), transform: { x: 30, y: 12 } }],
        elements: [
            rect('eye.open', 2, 8, 4, 2, [30, 30, 30, 255]),
            rect('eye.closed', 2, 10, 4, 1, [30, 30, 30, 255]),
            rect('eye.far', 2, 8, 3, 2, [30, 30, 30, 255]),
        ],
        drawSlots: [{ id: 'eyes', order: 10, required: true }],
        parametric: {
            parameters: [
                { id: 'yaw', min: -1, max: 1, neutral: 0 },
                { id: 'blink', min: 0, max: 1, neutral: 0 },
            ],
            views: [
                { id: 'front', parameter: 'yaw', min: -1, max: 0.5, required: [{ layer: 'eyes', element: 'eye.open', parameter: 'blink' }] },
                { id: 'three-quarter', parameter: 'yaw', min: 0.5, max: 1, required: [{ layer: 'eyes', element: 'eye.far', parameter: 'blink' }] },
            ],
            layers: [
                {
                    layer: 'eyes',
                    elements: [
                        { parameter: 'blink', value: 0, element: 'eye.open' },
                        { parameter: 'blink', value: 1, element: 'eye.closed' },
                    ],
                },
            ],
        },
    });
    data.wardrobe.items = [
        {
            id: 'outfit.short',
            slot: 'top',
            element: rect('short-sleeve', 38, 28, 12, 18, [180, 90, 90, 255]),
            pivot: [0, 0],
            revision: '1',
        },
        {
            id: 'outfit.wide',
            slot: 'top',
            pieces: [
                {
                    slot: 'sleeve.back',
                    element: rect('sleeve-back', 0, 0, 10, 40, [140, 70, 140, 255]),
                    binding: { kind: 'rigid', bone: 'upper-arm' },
                    transform: { x: 0, y: 30 },
                },
                {
                    slot: 'sleeve.front',
                    element: rect('sleeve-front', 0, 0, 12, 42, [200, 100, 200, 255]),
                    binding: { kind: 'local-bone', bone: 'cuff.tip' },
                    mask: { kind: 'rect', x: 0, y: 0, width: 10, height: 40 },
                },
            ],
            localBones: [
                { id: 'cuff', parent: 'forearm', rest: { x: 2, y: 0 } },
                { id: 'cuff.tip', parent: 'cuff', rest: { x: 0, y: 10 } },
            ],
            attachPoints: [{ id: 'cuff.tip', bone: 'cuff.tip', local: [1, 1] }],
            pivot: [0, 0],
            revision: '1',
        },
    ];
    const stage = data.components.find((component) => component.id === 'stage');
    stage.elements.push({
        kind: 'instance',
        id: 'inst-a',
        component: 'performer',
        wardrobe: {
            assignments: {},
            keys: [{ frame: 137, assignments: { top: 'outfit.wide' } }],
        },
    });
    stage.elements.push({ kind: 'instance', id: 'inst-b', component: 'performer', transform: { x: 120, y: 0 } });
    stage.elements.push({
        kind: 'instance',
        id: 'head-inst',
        component: 'head',
        transform: { x: 160, y: 10 },
        parameters: { yaw: 0.25, blink: 0.5 },
    });
    stage.layers = [
        { id: 'role-a', order: 10, frames: frames('inst-a', duration) },
        { id: 'role-b', order: 20, frames: frames('inst-b', duration) },
        { id: 'head-layer', order: 30, frames: frames('head-inst', duration) },
    ];
    stage.events = [10, 20, 30, 40].map((frame) => ({ id: `e${frame}`, name: `e${frame}`, frame }));
    return Project.fromData(data);
}

function runtimeProject() {
    const duration = 60;
    const project = Project.create({ name: 'Runtime', width: 100, height: 60, fps: 24, durationFrames: duration });
    const data = project.data;
    data.components.push({
        id: 'role',
        fps: 24,
        durationFrames: duration,
        layers: [{ id: 'body', order: 20, frames: frames('body-shape', duration) }],
        elements: [rect('body-shape', 0, 0, 10, 20, [200, 200, 200, 255])],
        wardrobeSlots: [{ slot: 'top', order: 15 }],
        defaultOutfit: { top: 'outfit.short' },
    });
    data.wardrobe.items = [
        { id: 'outfit.short', slot: 'top', element: rect('short-sleeve', 0, 0, 5, 5, [180, 90, 90, 255]), pivot: [0, 0] },
        { id: 'outfit.wide', slot: 'top', element: rect('wide-sleeve', 0, 0, 5, 8, [100, 100, 200, 255]), pivot: [0, 0] },
    ];
    const stage = data.components.find((component) => component.id === 'stage');
    stage.elements.push({ kind: 'instance', id: 'inst-a', component: 'role' });
    stage.elements.push({ kind: 'instance', id: 'inst-b', component: 'role', transform: { x: 50, y: 0 } });
    stage.layers = [
        { id: 'layer-a', order: 10, frames: frames('inst-a', duration) },
        { id: 'layer-b', order: 20, frames: frames('inst-b', duration) },
    ];
    stage.events = [10, 20, 30, 40].map((frame) => ({ id: `e${frame}`, name: `e${frame}`, frame }));
    return Project.fromData(data);
}

function runtimeParamProject() {
    const duration = 8;
    const project = Project.create({ name: 'Param Runtime', width: 60, height: 60, fps: 24, durationFrames: duration });
    const data = project.data;
    data.components[0] = {
        id: 'stage',
        name: 'Head',
        fps: 24,
        durationFrames: duration,
        layers: [{ id: 'eyes', order: 10, frames: Array(duration).fill(null), transform: { x: 10, y: 10 } }],
        elements: [rect('eye.open', 0, 0, 4, 2, [30, 30, 30, 255]), rect('eye.closed', 0, 0, 4, 1, [30, 30, 30, 255])],
        events: [{ id: 'tick-2', name: 'tick', frame: 2 }],
        parametric: {
            parameters: [
                { id: 'yaw', min: -1, max: 1, neutral: 0 },
                { id: 'blink', min: 0, max: 1, neutral: 0 },
            ],
            layers: [
                {
                    layer: 'eyes',
                    elements: [
                        { parameter: 'blink', value: 0, element: 'eye.open' },
                        { parameter: 'blink', value: 1, element: 'eye.closed' },
                    ],
                },
            ],
        },
    };
    return Project.fromData(data);
}

const itemOf = (table, instance) =>
    table.layers.find((layer) => layer.instancePath === instance && layer.key === 'slot:top')?.item ?? null;

test('publish validation packs outfits, masks, deformers and chains and reports losses and missing pieces', () => {
    const project = combinedProject();
    const report = project.validatePublish({ startFrame: 0, endFrame: 192 });
    assert.equal(report.framesChecked, 192);
    assert.deepEqual(report.actionRange, [0, 192]);
    assert.deepEqual(report.package.actionRange, [0, 192]);
    for (const capability of ['wardrobe', 'skeleton', 'parametric', 'draw-order', 'hand-fix', 'masks', 'events']) {
        assert.ok(report.requiredCapabilities.includes(capability), `capability ${capability}: ${report.requiredCapabilities}`);
    }
    const packageData = report.package;
    assert.deepEqual(packageData.wardrobe.items.map((item) => item.id), ['outfit.short', 'outfit.wide']);
    const wide = packageData.wardrobe.items.find((item) => item.id === 'outfit.wide');
    assert.equal(wide.pieces.length, 2);
    assert.ok(wide.pieces.some((piece) => piece.mask));
    assert.equal(wide.localBones.length, 2);
    assert.equal(wide.attachPoints.length, 1);
    const performer = packageData.components.find((component) => component.id === 'performer');
    assert.ok(performer.skeleton);
    assert.equal(performer.drawOrder.length, 1);
    assert.equal(performer.handFixes.length, 1);
    const head = packageData.components.find((component) => component.id === 'head');
    assert.equal(head.parametric.parameters.length, 2);
    assert.equal(head.parametric.views.length, 2);
    assert.equal(head.parametric.layers.length, 1);

    assert.equal(report.losses.length, 1);
    const loss = report.losses[0];
    assert.equal(loss.kind, 'hand-fix-invalid');
    assert.equal(loss.fix, 'cuff-fix');
    assert.equal(loss.instance, 'stage/inst-a');
    assert.equal(loss.item, 'outfit.short');
    assert.deepEqual(loss.frames, [150, 154]);
    assert.deepEqual(loss.ranges, [[150, 154]]);
    assert.match(loss.message, /cuff-fix/);
    assert.match(loss.message, /stage\/inst-a/);

    const before = project.validatePublish({ startFrame: 0, endFrame: 150 });
    assert.equal(before.framesChecked, 150);
    assert.deepEqual(before.package.actionRange, [0, 150]);
    assert.deepEqual(before.losses, []);
    const scoped = project.validatePublish({ startFrame: 150, endFrame: 154 });
    assert.equal(scoped.framesChecked, 4);
    assert.deepEqual(scoped.losses[0].ranges, [[150, 154]]);
    assert.throws(() => project.validatePublish({ startFrame: 10, endFrame: 10 }), /invalid_input/);
    assert.throws(() => project.validatePublish({ startFrame: 0, endFrame: 193 }), /invalid_input/);

    const missingPieceData = clone(project.data);
    const missingStage = missingPieceData.components.find((component) => component.id === 'stage');
    missingStage.elements.find((element) => element.id === 'head-inst').parameters.yaw = 0.75;
    const missingPiece = Project.fromData(missingPieceData);
    assert.throws(
        () => missingPiece.validatePublish({ startFrame: 0, endFrame: 48 }),
        (error) => {
            assert.match(String(error.message), /missing_piece/);
            assert.match(String(error.message), /eye\.far/);
            assert.match(String(error.message), /three-quarter/);
            assert.match(String(error.message), /blink/);
            return true;
        },
    );

    const missingSlotData = clone(project.data);
    const performerData = missingSlotData.components.find((component) => component.id === 'performer');
    performerData.drawSlots.find((slot) => slot.id === 'sleeve.front').required = true;
    const missingSlot = Project.fromData(missingSlotData);
    assert.throws(
        () => missingSlot.validatePublish({ startFrame: 0, endFrame: 192 }),
        (error) => {
            assert.match(String(error.message), /missing_piece/);
            assert.match(String(error.message), /sleeve\.front/);
            assert.match(String(error.message), /performer/);
            assert.match(String(error.message), /stage\/inst-a/);
            return true;
        },
    );
});

test('runtime outfit switching keeps cursor and events and destroying A leaves B alive', () => {
    const project = runtimeProject();
    const packageData = project.publish();
    const packageJson = JSON.stringify(packageData);
    const a = Runtime.fromPackage(packageJson);
    const b = Runtime.fromPackage(packageJson);

    assert.deepEqual(a.advance(15).map((event) => event.id), ['e10']);
    assert.equal(a.position, 15);
    const logBefore = clone(a.log);

    a.equipOutfit('stage/inst-a', 'top', 'outfit.wide');
    assert.equal(a.position, 15, 'outfit switch keeps cursor');
    assert.deepEqual(a.log, logBefore, 'outfit switch keeps event log');
    const table15 = a.evaluate(15);
    assert.equal(itemOf(table15, 'stage/inst-a'), 'outfit.wide');
    assert.equal(itemOf(table15, 'stage/inst-b'), 'outfit.short');
    const bTable = b.evaluate(15);
    assert.equal(itemOf(bTable, 'stage/inst-a'), 'outfit.short');
    assert.equal(itemOf(bTable, 'stage/inst-b'), 'outfit.short');
    assert.equal(itemOf(project.frameTable(15), 'stage/inst-a'), 'outfit.short');

    assert.deepEqual(a.advance(25).map((event) => event.id), ['e20'], 'events are not replayed');
    assert.equal(a.log.length, 2);

    a.equipOutfit('stage/inst-a', 'top', null);
    const unequipped = a.evaluate(25);
    assert.equal(itemOf(unequipped, 'stage/inst-a'), null);
    assert.equal(itemOf(unequipped, 'stage/inst-b'), 'outfit.short');
    assert.equal(a.position, 25);
    assert.equal(a.log.length, 2);

    assert.throws(() => a.equipOutfit('stage/inst-a', 'hat', 'outfit.wide'), /invalid_input/);
    assert.throws(() => a.equipOutfit('stage/inst-a', 'top', 'ghost'), /not_found/);
    assert.throws(() => a.equipOutfit('stage/nope', 'top', 'outfit.short'), /not_found/);
    assert.equal(a.position, 25);

    assert.deepEqual(b.advance(25).map((event) => event.id), ['e10', 'e20']);

    a.destroy();
    assert.equal(a.destroyed, true);
    for (const action of [
        () => a.advance(30),
        () => a.seek(5),
        () => a.evaluate(5),
        () => a.scrub(5),
        () => a.hitTest(1, 1),
        () => a.equipOutfit('stage/inst-a', 'top', 'outfit.short'),
    ]) {
        assert.throws(action, /destroyed/);
    }
    assert.deepEqual(b.advance(35).map((event) => event.id), ['e30']);
    assert.equal(itemOf(b.evaluate(35), 'stage/inst-b'), 'outfit.short');
    const fresh = Runtime.fromPackage(packageJson);
    assert.deepEqual(fresh.advance(45).map((event) => event.id), ['e10', 'e20', 'e30', 'e40']);
    assert.deepEqual(fresh.evaluate(15), project.frameTable(15));
});

test('runtime parameters drive parametric preview without resetting cursor or events', () => {
    const project = runtimeParamProject();
    const runtime = Runtime.fromProject(project);
    assert.deepEqual(runtime.advance(3).map((event) => event.id), ['tick-2']);
    assert.equal(runtime.position, 3);
    const logBefore = clone(runtime.log);

    runtime.setParameter('stage', 'blink', 1);
    assert.equal(runtime.position, 3);
    assert.deepEqual(runtime.log, logBefore);
    assert.equal(runtime.evaluate(3).layers[0].element, 'eye.closed');
    assert.equal(runtime.evaluate(0).layers[0].element, 'eye.closed');

    runtime.setParameter('stage', 'blink', 1.5);
    const clamped = runtime.evaluate(3);
    assert.equal(clamped.layers[0].element, 'eye.closed');
    assert.equal(clamped.diagnostics.length, 1);
    assert.equal(clamped.diagnostics[0].requested, 1.5);
    assert.equal(clamped.diagnostics[0].clamped, 1);
    assert.throws(() => runtime.setParameter('stage', 'sparkle', 1), /invalid_input/);
    assert.throws(() => runtime.setParameter('stage', 'blink', Number.NaN), /invalid_input/);
    assert.equal(runtime.position, 3);

    runtime.destroy();
    assert.throws(() => runtime.setParameter('stage', 'blink', 0), /destroyed/);
    assert.throws(() => runtime.evaluate(0), /destroyed/);
});

test('package version and dependency validation rejects missing or incompatible assets with clear codes', () => {
    const projectData = combinedProject().data;
    projectData.assets.push({ id: 'dot', width: 1, height: 1, rgba: [255, 0, 0, 255] });
    const performer = projectData.components.find((component) => component.id === 'performer');
    performer.elements.push({ kind: 'bitmap', id: 'dot', asset: 'dot', x: 0, y: 0, width: 2, height: 2 });
    const project = Project.fromData(projectData);
    const packageData = project.validatePublish({ startFrame: 0, endFrame: 192 }).package;
    assert.ok(packageData.requiredCapabilities.includes('assets'));
    Runtime.fromPackage(clone(packageData));

    const wrongSchema = clone(packageData);
    wrongSchema.schema = 'open-2d.runtime/v1';
    assert.throws(() => Runtime.fromPackage(wrongSchema), /incompatible/);

    const wrongCapability = clone(packageData);
    wrongCapability.requiredCapabilities.push('quantum-canvas');
    assert.throws(
        () => Runtime.fromPackage(wrongCapability),
        (error) => {
            assert.match(String(error.message), /incompatible/);
            assert.match(String(error.message), /quantum-canvas/);
            return true;
        },
    );

    const badRange = clone(packageData);
    badRange.actionRange = [10, 5];
    assert.throws(() => Runtime.fromPackage(badRange), /incompatible/);

    const missingAsset = clone(packageData);
    missingAsset.assets = [];
    assert.throws(
        () => Runtime.fromPackage(missingAsset),
        (error) => {
            assert.match(String(error.message), /missing_dependency/);
            assert.match(String(error.message), /dot/);
            return true;
        },
    );

    const missingComponent = clone(packageData);
    missingComponent.components = missingComponent.components.filter((component) => component.id !== 'performer');
    assert.throws(
        () => Runtime.fromPackage(missingComponent),
        (error) => {
            assert.match(String(error.message), /missing_dependency/);
            assert.match(String(error.message), /performer/);
            return true;
        },
    );

    const missingItem = clone(packageData);
    missingItem.wardrobe.items = missingItem.wardrobe.items.filter((item) => item.id !== 'outfit.short');
    assert.throws(
        () => Runtime.fromPackage(missingItem),
        (error) => {
            assert.match(String(error.message), /missing_dependency/);
            assert.match(String(error.message), /outfit\.short/);
            return true;
        },
    );
});

test('disabled runtime falls back to base pose, rejects mutation and leaves peers alone', () => {
    const project = runtimeProject();
    const packageJson = JSON.stringify(project.publish());
    const a = Runtime.fromPackage(packageJson);
    const b = Runtime.fromPackage(packageJson);

    a.equipOutfit('stage/inst-a', 'top', 'outfit.wide');
    assert.equal(itemOf(a.evaluate(15), 'stage/inst-a'), 'outfit.wide');

    a.disable();
    assert.equal(a.disabled, true);
    assert.equal(itemOf(a.evaluate(15), 'stage/inst-a'), 'outfit.short', 'disabled evaluation uses the base pose');
    assert.equal(itemOf(a.evaluate(15), 'stage/inst-b'), 'outfit.short');

    for (const action of [
        () => a.advance(20),
        () => a.seek(5),
        () => a.equipOutfit('stage/inst-a', 'top', 'outfit.short'),
        () => a.setParameter('stage/inst-a', 'yaw', 0.5),
        () => a.click(1, 1),
    ]) {
        assert.throws(action, /disabled/);
    }
    assert.equal(a.position, 0);

    assert.equal(itemOf(b.evaluate(15), 'stage/inst-b'), 'outfit.short', 'peer instance is unaffected');

    a.enable();
    assert.equal(a.disabled, false);
    assert.equal(itemOf(a.evaluate(15), 'stage/inst-a'), 'outfit.wide', 'held override returns after enable');
});

test('checkpoint restore keeps cursor, log and overrides without replaying events', () => {
    const project = runtimeProject();
    const packageJson = JSON.stringify(project.publish());
    const a = Runtime.fromPackage(packageJson);

    assert.deepEqual(a.advance(20).map((event) => event.id), ['e10', 'e20']);
    a.equipOutfit('stage/inst-a', 'top', 'outfit.wide');
    const checkpoint = a.checkpoint();

    assert.deepEqual(a.advance(30).map((event) => event.id), ['e30']);
    a.equipOutfit('stage/inst-a', 'top', 'outfit.short');
    assert.equal(a.position, 30);
    assert.equal(a.log.length, 3);

    a.restore(checkpoint);
    assert.equal(a.position, 20);
    assert.equal(a.log.length, 2);
    assert.equal(itemOf(a.evaluate(15), 'stage/inst-a'), 'outfit.wide');

    assert.deepEqual(a.advance(30).map((event) => event.id), ['e30'], 'no past event replays after restore');
    assert.equal(a.log.length, 3);

    const fresh = Runtime.fromPackage(packageJson);
    fresh.advance(20);
    fresh.equipOutfit('stage/inst-a', 'top', 'outfit.wide');
    assert.deepEqual(a.evaluate(15), fresh.evaluate(15));
});
