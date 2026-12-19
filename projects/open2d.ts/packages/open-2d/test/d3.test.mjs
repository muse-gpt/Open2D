/**
 * D3 acceptance through `@wae/open-2d`: combined 24 fps 192-frame stage with
 * twos body exposure, camera on ones, outfit switch, draw order, hand-fix
 * invalidation, undo, jump evaluation and cold runtime parity.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, Runtime, Session } from '../dist/index.js';

const DURATION = 192;
const rect = (id, x, y, width, height, fill) => ({
    kind: 'vector',
    id,
    shape: { kind: 'rect', x, y, width, height },
    fill,
});
const frames = (element) => Array(DURATION).fill(element);
const close = (a, b) => Math.abs(a - b) < 1e-3;

function performerComponent() {
    const raised = { x: -16, y: -22 };
    const elements = [
        rect('upper-arm-shape', 0, 0, 8, 30, [120, 120, 200, 255]),
        rect('face-shape', 20, 6, 12, 14, [240, 200, 180, 255]),
        rect('wrist-shape', 0, 0, 6, 8, [230, 180, 140, 255]),
    ];
    const torsoFrames = [];
    for (let frame = 0; frame < DURATION; frame += 1) {
        const even = frame - (frame % 2);
        const id = `pose-${even}`;
        if (frame === even) {
            elements.push(rect(id, 10, 10, 30, 50, [90, 140, 90, 255]));
        }
        torsoFrames.push(id);
    }
    const poseKeys = [];
    for (let even = 0; even < DURATION; even += 2) {
        const locals = even >= 144 && even < 168 ? { forearm: raised } : {};
        poseKeys.push({ frame: even, name: `pose-${even}`, locals });
    }
    return {
        id: 'performer',
        name: 'Performer',
        fps: 24,
        durationFrames: DURATION,
        layers: [
            { id: 'upper-arm', order: 10, frames: frames('upper-arm-shape'), binding: { kind: 'bone', bone: 'upper-arm' } },
            { id: 'torso', order: 20, frames: torsoFrames, binding: { kind: 'bone', bone: 'torso' } },
            { id: 'face', order: 30, frames: frames('face-shape') },
            { id: 'wrist', order: 25, frames: frames('wrist-shape'), binding: { kind: 'bone', bone: 'forearm' } },
        ],
        elements,
        wardrobeSlots: [{ slot: 'top', order: 15 }],
        defaultOutfit: { top: 'outfit.short' },
        skeleton: {
            bones: [
                { id: 'torso' },
                { id: 'upper-arm', parent: 'torso', rest: { x: 40, y: 30 } },
                { id: 'forearm', parent: 'upper-arm', rest: { x: 0, y: 40 } },
            ],
            attachPoints: [{ id: 'hand', bone: 'forearm', local: [0, 0] }],
            poseKeys,
        },
        drawSlots: [
            { id: 'upper-arm', order: 10, required: true },
            { id: 'torso', order: 20, required: true },
            { id: 'sleeve.back', order: 24 },
            { id: 'wrist', order: 25, required: true },
            { id: 'sleeve.front', order: 26 },
            { id: 'face', order: 30, required: true },
        ],
        drawOrder: [
            { id: 'upper-behind-torso', before: 'upper-arm', after: 'torso' },
            { id: 'sleeve-back-behind-wrist', before: 'sleeve.back', after: 'wrist' },
            { id: 'wrist-behind-sleeve-front', before: 'wrist', after: 'sleeve.front' },
            { id: 'face-behind-wrist-raised', before: 'face', after: 'wrist', start: 144, end: 168 },
            { id: 'face-behind-sleeve-raised', before: 'face', after: 'sleeve.back', start: 144, end: 168 },
        ],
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
            {
                id: 'long-fix',
                name: 'Long retouch across the switch',
                item: 'outfit.short',
                start: 130,
                end: 160,
                points: [[1, 1], [3, 1]],
                color: [240, 240, 240, 255],
                width: 1,
            },
        ],
    };
}

function d3Project() {
    const project = Project.create({ name: '回头应答', width: 240, height: 140, fps: 24, durationFrames: DURATION });
    const data = project.data;
    data.components.push(performerComponent());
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
    stage.elements.push(rect('camera-line', 0, 130, 30, 2, [10, 10, 10, 255]));
    stage.elements.push(rect('leaf-shape', 20, 2, 16, 10, [40, 180, 60, 255]));
    stage.elements.push({ kind: 'instance', id: 'inst-a', component: 'performer' });
    stage.elements.push({ kind: 'instance', id: 'inst-b', component: 'performer', transform: { x: 120, y: 0 } });
    stage.layers = [
        {
            id: 'camera',
            order: 5,
            frames: frames('camera-line'),
            tween: {
                keys: [
                    { frame: 0, transform: { x: 0, y: 0 } },
                    { frame: 191, transform: { x: 191, y: 0 } },
                ],
            },
        },
        { id: 'role-a', order: 10, frames: frames('inst-a') },
        { id: 'role-b', order: 20, frames: frames('inst-b') },
        { id: 'foreground-leaf', order: 30, frames: frames('leaf-shape') },
    ];
    stage.drawSlots = [
        { id: 'camera', order: 5, required: true },
        { id: 'role-a', order: 10, required: true },
        { id: 'role-b', order: 20, required: true },
        { id: 'foreground-leaf', order: 30, required: true },
    ];
    stage.drawOrder = [
        { id: 'leaf-after-a', before: 'role-a', after: 'foreground-leaf' },
        { id: 'leaf-after-b', before: 'role-b', after: 'foreground-leaf' },
        { id: 'leaf-after-camera', before: 'camera', after: 'foreground-leaf' },
    ];
    stage.events = [];
    for (const beat of [0, 24, 48, 72, 96, 120, 144, 168]) {
        stage.events.push({ id: `beat-${beat}`, name: 'beat', frame: beat, payload: { beat } });
    }
    stage.events.push({ id: 'answer', name: 'answer', frame: 148, payload: { line: 'here' } });
    return Project.fromData(data);
}

function sessionWithSwitch(project) {
    const baseRevision = project.revision;
    const session = Session.create(project, { playhead: 0, selection: 'stage/inst-a' });
    session.beginWardrobe('stage/inst-a');
    const draft = session.equipAt(137, 'top', 'outfit.wide');
    assert.equal(draft.keys.length, 1);
    assert.deepEqual(draft.keys[0], { frame: 137, end: null, assignments: { top: 'outfit.wide' } });
    session.commitWardrobe();
    return { session, baseRevision };
}

const pathsFor = (table, instance) =>
    table.layers.filter((layer) => layer.instancePath === instance).map((layer) => layer.path);

test('combined stage resolves hand-computed frame table, order, masks, poses and undo', () => {
    const project = d3Project();
    const pre = project.frameTable(137);
    assert.deepEqual(pathsFor(pre, 'stage/inst-a'), [
        'stage/inst-a/upper-arm',
        'stage/inst-a/slot/top',
        'stage/inst-a/torso',
        'stage/inst-a/wrist',
        'stage/inst-a/face',
    ]);

    const { session, baseRevision } = sessionWithSwitch(project);
    assert.equal(session.revision, baseRevision + 1);
    assert.equal(session.playhead, 0);
    assert.equal(session.selection, 'stage/inst-a');
    assert.equal(session.canUndo, true);

    const bodyElements = [];
    const poseFrames = [];
    const cameraX = [];
    for (let frame = 0; frame < 4; frame += 1) {
        const table = session.project().frameTable(frame);
        const torso = table.layers.find((layer) => layer.path === 'stage/inst-a/torso');
        bodyElements.push(torso.element);
        poseFrames.push(table.poses.find((pose) => pose.instance === 'stage/inst-a').poseFrame);
        cameraX.push(table.layers.find((layer) => layer.key === 'camera').x);
    }
    assert.deepEqual(bodyElements, ['pose-0', 'pose-0', 'pose-2', 'pose-2']);
    assert.deepEqual(poseFrames, [0, 0, 2, 2]);
    cameraX.forEach((value, index) => assert.ok(close(value, index), `camera on ones ${value}`));

    const table136 = session.project().frameTable(136);
    const table137 = session.project().frameTable(137);
    const torso136 = table136.layers.find((layer) => layer.path === 'stage/inst-a/torso');
    const torso137 = table137.layers.find((layer) => layer.path === 'stage/inst-a/torso');
    assert.equal(torso136.element, 'pose-136');
    assert.equal(torso137.element, 'pose-136');
    const pose136 = table136.poses.find((pose) => pose.instance === 'stage/inst-a');
    const pose137 = table137.poses.find((pose) => pose.instance === 'stage/inst-a');
    assert.equal(pose136.poseFrame, 136);
    assert.equal(pose137.poseFrame, 136);
    assert.equal(pose136.pose, 'pose-136');
    assert.equal(pose137.pose, 'pose-136');
    assert.ok(close(table136.layers.find((layer) => layer.key === 'camera').x, 136));
    assert.ok(close(table137.layers.find((layer) => layer.key === 'camera').x, 137));
    assert.deepEqual(
        table136.layers.filter((layer) => layer.instancePath === 'stage/inst-a').map((layer) => layer.item),
        [null, 'outfit.short', null, null, null],
    );
    assert.deepEqual(pathsFor(table137, 'stage/inst-a'), [
        'stage/inst-a/upper-arm',
        'stage/inst-a/torso',
        'stage/inst-a/piece/sleeve.back',
        'stage/inst-a/wrist',
        'stage/inst-a/piece/sleeve.front',
        'stage/inst-a/face',
    ]);
    assert.deepEqual(pathsFor(table137, 'stage/inst-b'), [
        'stage/inst-b/upper-arm',
        'stage/inst-b/slot/top',
        'stage/inst-b/torso',
        'stage/inst-b/wrist',
        'stage/inst-b/face',
    ]);
    assert.equal(
        table137.layers.some(
            (layer) =>
                layer.instancePath === 'stage/inst-a' &&
                (layer.item === 'outfit.short' || layer.element === 'short-sleeve'),
        ),
        false,
    );

    const table152 = session.project().frameTable(152);
    assert.deepEqual(
        table152.layers.map((layer) => layer.path),
        [
            'stage/camera',
            'stage/inst-a/upper-arm',
            'stage/inst-a/torso',
            'stage/inst-a/face',
            'stage/inst-a/piece/sleeve.back',
            'stage/inst-a/wrist',
            'stage/inst-a/piece/sleeve.front',
            'stage/inst-b/upper-arm',
            'stage/inst-b/slot/top',
            'stage/inst-b/torso',
            'stage/inst-b/face',
            'stage/inst-b/wrist',
            'stage/foreground-leaf',
        ],
    );
    assert.deepEqual(pathsFor(table152, 'stage/inst-a'), [
        'stage/inst-a/upper-arm',
        'stage/inst-a/torso',
        'stage/inst-a/face',
        'stage/inst-a/piece/sleeve.back',
        'stage/inst-a/wrist',
        'stage/inst-a/piece/sleeve.front',
    ]);
    const sleeveFront = table152.layers.find((layer) => layer.path === 'stage/inst-a/piece/sleeve.front');
    assert.equal(sleeveFront.item, 'outfit.wide');
    assert.equal(sleeveFront.slot, 'top');
    assert.deepEqual(sleeveFront.mask, { kind: 'rect', x: 0, y: 0, width: 10, height: 40 });
    assert.ok(close(sleeveFront.x, 26) && close(sleeveFront.y, 18));
    assert.deepEqual(
        table152.layers.filter((layer) => layer.instancePath === 'stage/inst-b').map((layer) => layer.item),
        [null, 'outfit.short', null, null, null],
    );

    const pose152 = table152.poses.find((pose) => pose.instance === 'stage/inst-a');
    assert.equal(pose152.poseFrame, 152);
    assert.equal(pose152.pose, 'pose-152');
    const forearm = pose152.bones.find((bone) => bone.id === 'forearm');
    assert.ok(close(forearm.world[4], 24) && close(forearm.world[5], 8));
    const wristA = table152.layers.find((layer) => layer.path === 'stage/inst-a/wrist');
    const wristB = table152.layers.find((layer) => layer.path === 'stage/inst-b/wrist');
    assert.ok(close(wristA.x, 24) && close(wristA.y, 8));
    assert.ok(close(wristB.x, 144) && close(wristB.y, 8));
    const handA = table152.attachPoints.find((point) => point.instance === 'stage/inst-a' && point.id === 'hand');
    const handB = table152.attachPoints.find((point) => point.instance === 'stage/inst-b' && point.id === 'hand');
    assert.ok(close(handA.position[0], 24) && close(handA.position[1], 8));
    assert.ok(close(handB.position[0], 144) && close(handB.position[1], 8));
    const cuffTip = table152.attachPoints.find((point) => point.instance === 'stage/inst-a' && point.id === 'cuff.tip');
    assert.ok(close(cuffTip.position[0], 27) && close(cuffTip.position[1], 19));

    const table168 = session.project().frameTable(168);
    assert.deepEqual(pathsFor(table168, 'stage/inst-a'), [
        'stage/inst-a/upper-arm',
        'stage/inst-a/torso',
        'stage/inst-a/piece/sleeve.back',
        'stage/inst-a/wrist',
        'stage/inst-a/piece/sleeve.front',
        'stage/inst-a/face',
    ]);
    const table170 = session.project().frameTable(170);
    const pose170 = table170.poses.find((pose) => pose.instance === 'stage/inst-a');
    assert.equal(pose170.poseFrame, 170);
    const forearm170 = pose170.bones.find((bone) => bone.id === 'forearm');
    assert.ok(close(forearm170.world[4], 40) && close(forearm170.world[5], 70));

    // Hand-fix invalidation ranges.
    const reportA = session.handFixReport('stage/inst-a', 'cuff-fix');
    assert.deepEqual(reportA.frameRange, [150, 154]);
    assert.deepEqual(reportA.invalidRanges, [[150, 154]]);
    assert.deepEqual(reportA.validRanges, []);
    const reportB = session.handFixReport('stage/inst-b', 'cuff-fix');
    assert.deepEqual(reportB.validRanges, [[150, 154]]);
    assert.deepEqual(reportB.invalidRanges, []);
    const longA = session.handFixReport('stage/inst-a', 'long-fix');
    assert.deepEqual(longA.validRanges, [[130, 137]]);
    assert.deepEqual(longA.invalidRanges, [[137, 160]]);
    assert.deepEqual(session.handFixReport('stage/inst-b', 'long-fix').validRanges, [[130, 160]]);
    assert.deepEqual(
        table152.fixes.map((fix) => [fix.instance, fix.id, fix.valid]),
        [
            ['stage/inst-a', 'cuff-fix', false],
            ['stage/inst-a', 'long-fix', false],
            ['stage/inst-b', 'cuff-fix', true],
            ['stage/inst-b', 'long-fix', true],
        ],
    );
    assert.deepEqual(
        session.project().frameTable(149).fixes.map((fix) => fix.id),
        ['long-fix', 'long-fix'],
    );
    assert.deepEqual(
        session.project().frameTable(154).fixes.map((fix) => fix.id),
        ['long-fix', 'long-fix'],
    );

    // One transaction is one undo and one redo.
    session.undo();
    assert.equal(session.revision, baseRevision);
    assert.deepEqual(pathsFor(session.project().frameTable(137), 'stage/inst-a'), pathsFor(pre, 'stage/inst-a'));
    assert.deepEqual(session.handFixReport('stage/inst-a', 'cuff-fix').validRanges, [[150, 154]]);
    assert.equal(session.canUndo, false);
    assert.equal(session.canRedo, true);
    session.redo();
    assert.equal(session.revision, baseRevision + 1);
    assert.deepEqual(pathsFor(session.project().frameTable(137), 'stage/inst-a'), [
        'stage/inst-a/upper-arm',
        'stage/inst-a/torso',
        'stage/inst-a/piece/sleeve.back',
        'stage/inst-a/wrist',
        'stage/inst-a/piece/sleeve.front',
        'stage/inst-a/face',
    ]);
    assert.deepEqual(session.handFixReport('stage/inst-a', 'cuff-fix').invalidRanges, [[150, 154]]);
});

test('jump evaluation equals sequential playback and cold reopen has no duplicate events', () => {
    const project = d3Project();
    const { session } = sessionWithSwitch(project);
    const edited = session.project();
    const packageData = edited.publish();
    const standalone = Runtime.fromPackage(JSON.stringify(packageData));

    const sequential = [standalone.evaluate(0)];
    for (let frame = 1; frame <= DURATION; frame += 1) {
        standalone.advance(frame);
        sequential.push(standalone.evaluate(Math.min(frame, DURATION - 1)));
    }
    const events = standalone.log;
    assert.equal(events.length, 8);
    assert.deepEqual(
        events.map((event) => [event.id, event.frame, event.at]),
        [
            ['beat-24', 24, 24],
            ['beat-48', 48, 48],
            ['beat-72', 72, 72],
            ['beat-96', 96, 96],
            ['beat-120', 120, 120],
            ['beat-144', 144, 144],
            ['answer', 148, 148],
            ['beat-168', 168, 168],
        ],
    );
    assert.equal(new Set(events.map((event) => `${event.id}:${event.cycle}:${event.at}`)).size, events.length);

    for (const frame of [136, 137, 152, 170]) {
        assert.deepEqual(standalone.evaluate(frame), sequential[frame], `jump ${frame}`);
        assert.deepEqual(edited.frameTable(frame), sequential[frame]);
        const jumper = Runtime.fromPackage(JSON.stringify(packageData));
        jumper.seek(190);
        assert.deepEqual(jumper.seek(frame), sequential[frame]);
        assert.deepEqual(jumper.log, []);
    }

    const reopened = Project.open(edited.save());
    const reopenedPackage = reopened.publish();
    const cold = Runtime.fromPackage(JSON.stringify(packageData));
    for (const frame of [0, 2, 136, 137, 143, 144, 152, 167, 168, 170, 191]) {
        const reference = edited.frameTable(frame);
        assert.deepEqual(reopened.frameTable(frame), reference);
        assert.deepEqual(Runtime.fromPackage(reopenedPackage).evaluate(frame), reference);
        assert.deepEqual(cold.evaluate(frame), reference);
    }
    const coldTable = cold.evaluate(152);
    assert.equal(
        coldTable.layers.some((layer) => layer.instancePath === 'stage/inst-a' && layer.item === 'outfit.short'),
        false,
        'cold replay has no old-sleeve residue',
    );
    assert.equal(coldTable.fixes.filter((fix) => fix.instance === 'stage/inst-a' && !fix.valid).length, 2);

    const coldRuntime = Runtime.fromPackage(JSON.stringify(packageData));
    const coldEvents = [12.5, 24, 48.5, 72, 96, 120.5, 144, 148, 168, 192].flatMap((step) =>
        coldRuntime.advance(step),
    );
    assert.deepEqual(coldEvents, events);
    assert.deepEqual(coldRuntime.log, events);
    const identities = new Set(coldEvents.map((event) => `${event.id}:${event.cycle}:${event.at}`));
    assert.equal(identities.size, coldEvents.length, 'no duplicate events after cold restart');
    assert.deepEqual(reopenedPackage, packageData);
});
