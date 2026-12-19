/**
 * R1 + A2 + D1 acceptance through `@wae/open-2d`: 2D skeleton poses, garment
 * pieces with local chains, attach points, interval draw order, masks and events.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, Runtime, Session } from '../dist/index.js';

const rect = (id, x, y, width, height, fill) => ({
    kind: 'vector',
    id,
    shape: { kind: 'rect', x, y, width, height },
    fill,
});

const close = (a, b) => Math.abs(a - b) < 1e-4;

function performerProject() {
    const duration = 192;
    const project = Project.create({ name: 'D1', width: 200, height: 160, fps: 24, durationFrames: duration });
    const frames = (id) => Array(duration).fill(id);
    const item = (id, slot, element) => ({ id, slot, element, pivot: [0, 0], revision: '1' });
    project.addComponent({
        id: 'performer',
        name: 'Performer',
        fps: 24,
        durationFrames: duration,
        layers: [
            {
                id: 'upper-arm',
                name: 'Upper arm',
                order: 10,
                frames: frames('upper-arm-shape'),
                binding: { kind: 'bone', bone: 'upper-arm' },
            },
            { id: 'torso', name: 'Torso', order: 20, frames: frames('torso-shape'), binding: { kind: 'bone', bone: 'torso' } },
            { id: 'face', name: 'Face', order: 30, frames: frames('face-shape') },
            {
                id: 'wrist',
                name: 'Wrist',
                order: 25,
                frames: frames('wrist-shape'),
                binding: { kind: 'bone', bone: 'forearm' },
            },
            { id: 'foreground-leaf', name: 'Leaf', order: 1000, frames: frames('leaf-shape') },
        ],
        elements: [
            rect('upper-arm-shape', 0, 0, 8, 30, [120, 120, 200, 255]),
            rect('torso-shape', 10, 10, 30, 50, [90, 140, 90, 255]),
            rect('face-shape', 20, 6, 12, 14, [240, 200, 180, 255]),
            rect('wrist-shape', 0, 0, 6, 8, [230, 180, 140, 255]),
            rect('leaf-shape', 150, 10, 20, 30, [40, 180, 60, 255]),
        ],
        events: [
            { id: 'arm-raise', name: 'arm-raise', frame: 144 },
            { id: 'arm-drop', name: 'arm-drop', frame: 168 },
        ],
        wardrobeSlots: [
            { slot: 'top', order: 15 },
            { slot: 'gloves', order: 27 },
            { slot: 'hat', order: 40 },
        ],
        defaultOutfit: { top: 'outfit.short' },
        skeleton: {
            bones: [
                { id: 'torso', rest: {} },
                { id: 'upper-arm', parent: 'torso', rest: { x: 40, y: 30 } },
                { id: 'forearm', parent: 'upper-arm', rest: { x: 0, y: 40 } },
            ],
            attachPoints: [{ id: 'hand', bone: 'forearm', local: [0, 0] }],
            poseKeys: [
                { frame: 0, name: 'down' },
                { frame: 144, name: 'raised', locals: { forearm: { x: -16, y: -22 } } },
                { frame: 168, name: 'down-again' },
            ],
        },
        drawSlots: [
            { id: 'upper-arm', order: 10, required: true },
            { id: 'torso', order: 20, required: true },
            { id: 'sleeve.back', order: 24 },
            { id: 'wrist', order: 25, required: true },
            { id: 'sleeve.front', order: 26 },
            { id: 'gloves', order: 27 },
            { id: 'face', order: 30, required: true },
            { id: 'foreground-leaf', order: 1000, required: true },
        ],
        drawOrder: [
            { id: 'upper-behind-torso', before: 'upper-arm', after: 'torso' },
            { id: 'sleeve-back-behind-wrist', before: 'sleeve.back', after: 'wrist' },
            { id: 'wrist-behind-sleeve-front', before: 'wrist', after: 'sleeve.front' },
            { id: 'face-behind-wrist-when-raised', before: 'face', after: 'wrist', start: 144, end: 168 },
            { id: 'face-behind-sleeve-when-raised', before: 'face', after: 'sleeve.back', start: 144, end: 168 },
            { id: 'face-behind-gloves-when-raised', before: 'face', after: 'gloves', start: 144, end: 168 },
            { id: 'leaf-after-face', before: 'face', after: 'foreground-leaf' },
            { id: 'leaf-after-sleeve', before: 'sleeve.front', after: 'foreground-leaf' },
            { id: 'leaf-after-wrist', before: 'wrist', after: 'foreground-leaf' },
            { id: 'leaf-after-torso', before: 'torso', after: 'foreground-leaf' },
        ],
    });
    project.addElement('stage', { kind: 'instance', id: 'inst-a', component: 'performer' });
    project.addElement('stage', { kind: 'instance', id: 'inst-b', component: 'performer', transform: { x: 100, y: 0 } });
    project.addLayer('stage', { id: 'layer-a', order: 10, frames: frames('inst-a') });
    project.addLayer('stage', { id: 'layer-b', order: 20, frames: frames('inst-b') });

    project.addWardrobeItem(item('outfit.short', 'top', rect('short-sleeve', 38, 28, 12, 18, [180, 90, 90, 255])));
    project.addWardrobeItem({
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
    });
    project.addWardrobeItem({
        id: 'gloves.default',
        slot: 'gloves',
        pieces: [
            {
                slot: 'gloves',
                element: rect('gloves-shape', 0, 0, 6, 6, [60, 60, 60, 255]),
                binding: { kind: 'attach', point: 'hand' },
            },
        ],
        pivot: [0, 0],
        revision: '1',
    });
    project.addWardrobeItem(item('hat.a', 'hat', rect('hat-a', 22, 0, 8, 6, [0, 200, 200, 255])));
    return project;
}

const keysFor = (table, instance) =>
    table.layers.filter((layer) => layer.instancePath === instance).map((layer) => layer.key);

test('outfit swap with wide sleeves, gloves and hat resolves order, masks, attach points and events', () => {
    const project = performerProject();
    const baseRevision = project.revision;
    const session = Session.create(project, { playhead: 0, selection: 'stage/inst-a' });
    session.beginWardrobe('stage/inst-a');
    session.equip('top', 'outfit.wide');
    session.equip('gloves', 'gloves.default');
    session.equip('hat', 'hat.a');
    session.commitWardrobe();
    assert.equal(session.revision, baseRevision + 1);

    session.beginWardrobe('stage/inst-a');
    assert.throws(() => session.equip('hat', 'outfit.short'), /invalid_input/, 'wrong slot is rejected');
    session.cancelWardrobe();
    assert.equal(session.revision, baseRevision + 1);

    const table143 = session.project().frameTable(143);
    assert.deepEqual(keysFor(table143, 'stage/inst-a'), [
        'upper-arm',
        'torso',
        'sleeve.back',
        'wrist',
        'sleeve.front',
        'gloves',
        'face',
        'slot:hat',
        'foreground-leaf',
    ]);
    const table144 = session.project().frameTable(144);
    const orderA = keysFor(table144, 'stage/inst-a');
    assert.deepEqual(orderA, [
        'upper-arm',
        'torso',
        'face',
        'sleeve.back',
        'wrist',
        'sleeve.front',
        'gloves',
        'slot:hat',
        'foreground-leaf',
    ]);
    assert.deepEqual(keysFor(session.project().frameTable(167), 'stage/inst-a'), orderA);
    assert.deepEqual(keysFor(session.project().frameTable(168), 'stage/inst-a'), keysFor(table143, 'stage/inst-a'));
    assert.deepEqual(keysFor(table144, 'stage/inst-b'), ['upper-arm', 'slot:top', 'torso', 'face', 'wrist', 'foreground-leaf']);
    assert.equal(
        table144.layers.some((layer) => layer.instancePath === 'stage/inst-b' && layer.item === 'outfit.wide'),
        false,
    );

    const sleeveFront = table144.layers.find(
        (layer) => layer.instancePath === 'stage/inst-a' && layer.key === 'sleeve.front',
    );
    assert.equal(sleeveFront.item, 'outfit.wide');
    assert.equal(sleeveFront.slot, 'top');
    assert.deepEqual(sleeveFront.mask, { kind: 'rect', x: 0, y: 0, width: 10, height: 40 });
    assert.ok(close(sleeveFront.x, 26) && close(sleeveFront.y, 18), `sleeve origin ${sleeveFront.x},${sleeveFront.y}`);

    const handA = table144.attachPoints.find(
        (point) => point.instance === 'stage/inst-a' && point.id === 'hand' && point.item === null,
    );
    assert.ok(close(handA.position[0], 24) && close(handA.position[1], 8));
    const handB = table144.attachPoints.find((point) => point.instance === 'stage/inst-b' && point.id === 'hand');
    assert.ok(close(handB.position[0], 124) && close(handB.position[1], 8));
    const cuffTip = table144.attachPoints.find(
        (point) => point.instance === 'stage/inst-a' && point.id === 'cuff.tip' && point.item === 'outfit.wide',
    );
    assert.ok(close(cuffTip.position[0], 27) && close(cuffTip.position[1], 19));
    assert.equal(cuffTip.bone, 'cuff.tip');

    const localBones = table144.localBones.filter(
        (bone) => bone.instance === 'stage/inst-a' && bone.item === 'outfit.wide',
    );
    assert.deepEqual(localBones.map((bone) => bone.id), ['cuff', 'cuff.tip']);
    assert.equal(localBones[0].parent, 'forearm');
    assert.ok(close(localBones[0].art[4], 26) && close(localBones[0].art[5], 8));
    assert.ok(close(localBones[1].art[4], 26) && close(localBones[1].art[5], 18));

    const poseA = table144.poses.find((pose) => pose.instance === 'stage/inst-a');
    assert.equal(poseA.pose, 'raised');
    assert.equal(poseA.poseFrame, 144);
    const forearm = poseA.bones.find((bone) => bone.id === 'forearm');
    assert.ok(close(forearm.world[4], 24) && close(forearm.world[5], 8), 'forearm world origin');

    const table0 = session.project().frameTable(0);
    const hand0 = table0.attachPoints.find((point) => point.instance === 'stage/inst-a' && point.id === 'hand');
    assert.ok(close(hand0.position[0], 40) && close(hand0.position[1], 70));

    // Frame table exposes boundary events and the runtime delivers each instance once.
    assert.deepEqual(table143.events, []);
    assert.deepEqual(
        table144.events.map((event) => [event.instance, event.name]),
        [
            ['stage/inst-a', 'arm-raise'],
            ['stage/inst-b', 'arm-raise'],
        ],
    );
    const runtime = Runtime.fromProject(session.project());
    const events = runtime.advance(192);
    assert.deepEqual(
        events.map((event) => [event.instance, event.name, event.frame]),
        [
            ['stage/inst-a', 'arm-raise', 144],
            ['stage/inst-b', 'arm-raise', 144],
            ['stage/inst-a', 'arm-drop', 168],
            ['stage/inst-b', 'arm-drop', 168],
        ],
    );

    // Reopen keeps frame tables identical.
    const reopened = Project.open(session.project().save());
    for (const frame of [0, 143, 144, 167, 168]) {
        assert.deepEqual(reopened.frameTable(frame), session.project().frameTable(frame));
    }
});

test('outfit keys switch on half-open boundaries and only affect their instance', () => {
    const project = performerProject();
    const data = project.data;
    const stage = data.components.find((component) => component.id === 'stage');
    const instA = stage.elements.find((element) => element.id === 'inst-a');
    instA.wardrobe = {
        assignments: {},
        keys: [{ frame: 137, assignments: { top: 'outfit.wide', hat: 'hat.a', gloves: 'gloves.default' } }],
    };
    const edited = Project.fromData(data);
    const before = edited.frameTable(136);
    const at = edited.frameTable(137);
    assert.equal(keysFor(before, 'stage/inst-a').some((key) => key.startsWith('sleeve.')), false);
    assert.equal(keysFor(at, 'stage/inst-a').includes('sleeve.front'), true);
    assert.equal(keysFor(at, 'stage/inst-b').some((key) => key.startsWith('sleeve.')), false);
});

test('draw order cycles report frame and minimal elements', () => {
    const project = Project.create({ name: 'Cycle', width: 16, height: 16, fps: 24, durationFrames: 6 });
    const data = project.data;
    const stage = data.components.find((component) => component.id === 'stage');
    stage.elements.push(rect('x', 0, 0, 2, 2, [1, 2, 3, 255]));
    stage.layers = [
        { id: 'a', order: 10, frames: Array(6).fill('x') },
        { id: 'b', order: 20, frames: Array(6).fill('x') },
        { id: 'c', order: 30, frames: Array(6).fill('x') },
    ];
    stage.drawSlots = [
        { id: 'a', order: 10, required: true },
        { id: 'b', order: 20, required: true },
        { id: 'c', order: 30, required: true },
    ];
    stage.drawOrder = [
        { id: 'ab', before: 'a', after: 'b', start: 2, end: 4 },
        { id: 'bc', before: 'b', after: 'c', start: 2, end: 4 },
        { id: 'ca', before: 'c', after: 'a', start: 2, end: 4 },
    ];
    const cyclic = Project.fromData(data);
    assert.deepEqual(
        cyclic.frameTable(1).layers.map((layer) => layer.key),
        ['a', 'b', 'c'],
    );
    assert.throws(() => cyclic.frameTable(3), (error) => {
        assert.match(String(error.message), /draw_order_cycle/);
        assert.match(String(error.message), /at frame 3/);
        assert.match(String(error.message), /a -> b -> c -> a/);
        return true;
    });
});

test('invalid skeleton cycles and garment bindings are rejected before publish', () => {
    const project = performerProject();
    const data = project.data;
    const performer = data.components.find((component) => component.id === 'performer');
    performer.skeleton.bones[0].parent = 'forearm';
    assert.throws(() => Project.fromData(data), /invalid_scene/);

    const badGarment = performerProject();
    const garmentData = badGarment.data;
    const wide = garmentData.wardrobe.items.find((item) => item.id === 'outfit.wide');
    wide.pieces[0].binding = { kind: 'rigid', bone: 'ghost' };
    assert.throws(() => Project.fromData(garmentData), /invalid_scene/);

    const badLocal = performerProject();
    const localData = badLocal.data;
    const localWide = localData.wardrobe.items.find((item) => item.id === 'outfit.wide');
    localWide.localBones[0].parent = 'cuff.tip';
    assert.throws(() => Project.fromData(localData), /invalid_scene/);
});
