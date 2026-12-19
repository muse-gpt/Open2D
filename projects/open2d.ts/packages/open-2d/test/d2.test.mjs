/**
 * A3 + D2 acceptance through `@wae/open-2d`: boneless parametric head with
 * turn/blink/talk/breath, combined corrections, diagnostics and neck attachment.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project } from '../dist/index.js';

const rect = (id, x, y, width, height, fill) => ({
    kind: 'vector',
    id,
    shape: { kind: 'rect', x, y, width, height },
    fill,
});

const close = (a, b) => Math.abs(a - b) < 1e-3;
const apply = (matrix, [x, y]) => [matrix[0] * x + matrix[2] * y + matrix[4], matrix[1] * x + matrix[3] * y + matrix[5]];

function headComponent(id, missingThreeQuarter = false) {
    const noneFrames = Array(4).fill(null);
    const baseFrames = Array(4).fill('head.shape');
    const pupilFrames = Array(4).fill('pupil.shape');
    const threeQuarterRequired = missingThreeQuarter
        ? [
              { layer: 'eyes', element: 'eye.far', parameter: 'blink' },
              { layer: 'mouth', element: 'mouth.closed', parameter: 'talk' },
          ]
        : [
              { layer: 'eyes', element: 'eye.open', parameter: 'blink' },
              { layer: 'mouth', element: 'mouth.closed', parameter: 'talk' },
          ];
    return {
        id,
        name: 'Parametric Head',
        fps: 24,
        durationFrames: 4,
        layers: [
            { id: 'head-base', order: 10, frames: baseFrames, transform: { x: 10, y: 10 } },
            { id: 'pupil', order: 15, frames: pupilFrames, transform: { x: 30, y: 20 } },
            {
                id: 'eyes',
                order: 20,
                frames: noneFrames,
                transform: { x: 30, y: 12 },
                mask: { kind: 'rect', x: 0, y: 0, width: 10, height: 8 },
            },
            { id: 'mouth', order: 25, frames: noneFrames, transform: { x: 30, y: 25 } },
        ],
        elements: [
            rect('head.shape', 0, 0, 20, 20, [240, 220, 200, 255]),
            rect('pupil.shape', 0, 0, 2, 2, [20, 20, 60, 255]),
            rect('eye.open', 2, 8, 4, 2, [30, 30, 30, 255]),
            rect('eye.half', 2, 9, 4, 1, [30, 30, 30, 255]),
            rect('eye.closed', 2, 10, 4, 1, [30, 30, 30, 255]),
            rect('eye.far', 2, 8, 3, 2, [30, 30, 30, 255]),
            rect('mouth.closed', 8, 14, 4, 1, [160, 40, 40, 255]),
            rect('mouth.mid', 8, 13, 4, 2, [160, 40, 40, 255]),
            rect('mouth.open', 8, 12, 4, 3, [160, 40, 40, 255]),
        ],
        drawSlots: [
            { id: 'head-base', order: 10, required: true },
            { id: 'pupil', order: 15, required: true },
            { id: 'eyes', order: 20, required: true },
            { id: 'mouth', order: 25, required: true },
        ],
        drawOrder: [{ id: 'pupil-behind-eyes', before: 'pupil', after: 'eyes', start: 0, end: 4 }],
        parametric: {
            parameters: [
                { id: 'yaw', min: -1, max: 1, neutral: 0 },
                { id: 'pitch', min: -1, max: 1, neutral: 0 },
                { id: 'blink', min: 0, max: 1, neutral: 0 },
                { id: 'talk', min: 0, max: 1, neutral: 0 },
                { id: 'breath', min: 0, max: 1, neutral: 0 },
            ],
            views: [
                {
                    id: 'front',
                    parameter: 'yaw',
                    min: -1,
                    max: 0.5,
                    required: [
                        { layer: 'eyes', element: 'eye.open', parameter: 'blink' },
                        { layer: 'mouth', element: 'mouth.closed', parameter: 'talk' },
                    ],
                },
                {
                    id: 'three-quarter',
                    parameter: 'yaw',
                    min: 0.5,
                    max: 1,
                    required: threeQuarterRequired,
                },
            ],
            layers: [
                {
                    layer: 'head-base',
                    grid: { rest: [[0, 0], [20, 0], [0, 20], [20, 20]] },
                    gridKeys: [
                        { parameter: 'breath', value: 0, offsets: [[0, 0], [0, 0], [0, 0], [0, 0]] },
                        { parameter: 'breath', value: 1, offsets: [[0, -2], [0, -2], [0, 0], [0, 0]] },
                    ],
                },
                {
                    layer: 'pupil',
                    nodes: [
                        {
                            id: 'move',
                            pivot: [0, 0],
                            keys: [
                                { parameter: 'yaw', value: -1, rotation: 0, offset: [3, 0] },
                                { parameter: 'yaw', value: 0, rotation: 0, offset: [0, 0] },
                                { parameter: 'yaw', value: 1, rotation: 0, offset: [-3, 0] },
                                { parameter: 'pitch', value: -1, rotation: 0, offset: [0, 2] },
                                { parameter: 'pitch', value: 0, rotation: 0, offset: [0, 0] },
                                { parameter: 'pitch', value: 1, rotation: 0, offset: [0, -2] },
                            ],
                        },
                        {
                            id: 'tilt',
                            pivot: [1, 0],
                            keys: [
                                { parameter: 'yaw', value: -1, rotation: 0, offset: [0, 0] },
                                { parameter: 'yaw', value: 0, rotation: 0, offset: [0, 0] },
                                { parameter: 'yaw', value: 1, rotation: -10, offset: [0, 0] },
                            ],
                        },
                    ],
                },
                {
                    layer: 'eyes',
                    views: missingThreeQuarter ? ['front'] : [],
                    elements: [
                        { parameter: 'blink', value: 0, element: 'eye.open' },
                        { parameter: 'blink', value: 0.5, element: 'eye.half' },
                        { parameter: 'blink', value: 1, element: 'eye.closed' },
                    ],
                },
                {
                    layer: 'mouth',
                    elements: [
                        { parameter: 'talk', value: 0, element: 'mouth.closed' },
                        { parameter: 'talk', value: 0.5, element: 'mouth.mid' },
                        { parameter: 'talk', value: 1, element: 'mouth.open' },
                    ],
                },
            ],
            corrections: [
                {
                    id: 'yaw-blink-closed',
                    at: { yaw: 1, blink: 1 },
                    layer: 'pupil',
                    nodes: [{ node: 'tilt', rotation: 5, offset: [1, 0] }],
                },
                {
                    id: 'yaw-blink-half-foreshorten',
                    at: { yaw: 1, blink: 0.5 },
                    layer: 'eyes',
                    element: 'eye.closed',
                },
            ],
        },
    };
}

function standaloneHead(missingThreeQuarter = false) {
    const project = Project.create({ name: 'Head', width: 80, height: 60, fps: 24, durationFrames: 4 });
    const data = project.data;
    data.components[0] = headComponent('stage', missingThreeQuarter);
    return Project.fromData(data);
}

const layerOf = (table, key) => table.layers.find((layer) => layer.key === key);
const nodeOf = (table, layerKey, nodeId) => layerOf(table, layerKey).nodes.find((node) => node.id === nodeId);

test('turn, blink, talk, breath, combined correction and clamped diagnostics match hand computations', () => {
    const project = standaloneHead();
    const neutral = project.frameTable(0, { parameters: {} });
    assert.deepEqual(neutral.layers.map((layer) => layer.key), ['head-base', 'pupil', 'eyes', 'mouth']);
    assert.equal(layerOf(neutral, 'eyes').element, 'eye.open');
    assert.equal(layerOf(neutral, 'mouth').element, 'mouth.closed');
    assert.deepEqual(neutral.parameters.stage, { yaw: 0, pitch: 0, blink: 0, talk: 0, breath: 0 });
    assert.equal(neutral.views.stage, 'front');
    assert.deepEqual(nodeOf(neutral, 'pupil', 'move').matrix, [1, 0, 0, 1, 30, 20]);
    assert.deepEqual(layerOf(neutral, 'head-base').mesh, [[10, 10], [30, 10], [10, 30], [30, 30]]);
    assert.deepEqual(layerOf(neutral, 'eyes').mask, { kind: 'rect', x: 0, y: 0, width: 10, height: 8 });

    const turned = project.frameTable(0, { parameters: { yaw: 0.5 } });
    assert.equal(turned.views.stage, 'three-quarter', 'boundary 0.5 belongs to the new view');
    const move = nodeOf(turned, 'pupil', 'move');
    assert.ok(close(move.offset[0], -1.5) && close(move.offset[1], 0));
    assert.ok(close(move.matrix[4], 28.5) && close(move.matrix[5], 20));
    const tilt = nodeOf(turned, 'pupil', 'tilt');
    assert.ok(close(tilt.rotation, -5));
    const pivot = apply(tilt.matrix, [1, 0]);
    assert.ok(close(pivot[0], 31) && close(pivot[1], 20));

    const near = project.frameTable(0, { parameters: { yaw: 0.25 } });
    assert.equal(near.views.stage, 'front');
    assert.ok(close(nodeOf(near, 'pupil', 'move').offset[0], -0.75));
    assert.ok(close(nodeOf(project.frameTable(0, { parameters: { yaw: -1 } }), 'pupil', 'move').offset[0], 3));

    const up = project.frameTable(0, { parameters: { pitch: 1 } });
    assert.deepEqual(nodeOf(up, 'pupil', 'move').offset, [0, -2]);
    const down = project.frameTable(0, { parameters: { pitch: -1 } });
    assert.deepEqual(nodeOf(down, 'pupil', 'move').offset, [0, 2]);

    assert.equal(layerOf(project.frameTable(0, { parameters: { blink: 0.5 } }), 'eyes').element, 'eye.half');
    assert.equal(layerOf(project.frameTable(0, { parameters: { blink: 1 } }), 'eyes').element, 'eye.closed');
    assert.equal(layerOf(project.frameTable(0, { parameters: { talk: 0.5 } }), 'mouth').element, 'mouth.mid');
    assert.equal(layerOf(project.frameTable(0, { parameters: { talk: 1 } }), 'mouth').element, 'mouth.open');

    const breathing = project.frameTable(0, { parameters: { breath: 0.5 } });
    assert.deepEqual(layerOf(breathing, 'head-base').mesh, [[10, 9], [30, 9], [10, 30], [30, 30]]);

    const combined = project.frameTable(0, { parameters: { yaw: 1, blink: 1 } });
    const combinedTilt = nodeOf(combined, 'pupil', 'tilt');
    assert.ok(close(combinedTilt.rotation, -5));
    assert.deepEqual(combinedTilt.offset, [1, 0]);
    const correctedPivot = apply(combinedTilt.matrix, [1, 0]);
    assert.ok(close(correctedPivot[0], 32) && close(correctedPivot[1], 20));
    const plain = nodeOf(project.frameTable(0, { parameters: { yaw: 1, blink: 0 } }), 'pupil', 'tilt');
    assert.ok(close(plain.rotation, -10));
    const plainPivot = apply(plain.matrix, [1, 0]);
    assert.ok(close(plainPivot[0], 31) && close(plainPivot[1], 20));
    assert.equal(layerOf(project.frameTable(0, { parameters: { yaw: 1, blink: 0.5 } }), 'eyes').element, 'eye.closed');
    assert.equal(layerOf(project.frameTable(0, { parameters: { blink: 0.5 } }), 'eyes').element, 'eye.half');

    const clamped = project.frameTable(0, { parameters: { blink: 1.5, yaw: -2 } });
    assert.equal(layerOf(clamped, 'eyes').element, 'eye.closed');
    assert.equal(clamped.parameters.stage.blink, 1);
    assert.equal(clamped.parameters.stage.yaw, -1);
    assert.equal(clamped.diagnostics.length, 2);
    const blinkDiag = clamped.diagnostics.find((diagnostic) => diagnostic.parameter === 'blink');
    assert.equal(blinkDiag.kind, 'parameter_clamped');
    assert.equal(blinkDiag.requested, 1.5);
    assert.equal(blinkDiag.clamped, 1);
    assert.equal(blinkDiag.instance, 'stage');
    const yawDiag = clamped.diagnostics.find((diagnostic) => diagnostic.parameter === 'yaw');
    assert.equal(yawDiag.requested, -2);
    assert.equal(yawDiag.clamped, -1);

    assert.throws(() => project.frameTable(0, { parameters: { sparkle: 1 } }), /invalid_input/);
    assert.throws(() => project.frameTable(0, { parameters: { yaw: Number.NaN } }), /invalid_input/);
});

test('missing per-view piece blocks that view with exact element, view and parameter', () => {
    const project = standaloneHead(true);
    const front = project.frameTable(0, { parameters: { yaw: 0, blink: 0.5 } });
    assert.equal(front.views.stage, 'front');
    assert.equal(layerOf(front, 'eyes').element, 'eye.half');
    assert.throws(
        () => project.frameTable(0, { parameters: { yaw: 0.75, blink: 0.25 } }),
        (error) => {
            assert.match(String(error.message), /missing_piece/);
            assert.match(String(error.message), /eye\.far/);
            assert.match(String(error.message), /three-quarter/);
            assert.match(String(error.message), /blink/);
            return true;
        },
    );
    assert.throws(() => project.frameTable(0, { parameters: { yaw: 0.5, blink: 0.25 } }), /missing_piece/);
    assert.equal(project.frameTable(0, { parameters: { yaw: 0.49, blink: 0.25 } }).views.stage, 'front');
});

test('head attached to the neck applies the neck transform exactly once', () => {
    for (const [label, attachment, expected] of [
        ['bone', { bone: 'neck', offset: [0, 0] }, [28, 21]],
        ['point', { point: 'neck.top', offset: [0, 0] }, [28, 21]],
        ['bone-offset', { bone: 'neck', offset: [3, 4] }, [31, 25]],
        ['point-offset', { point: 'neck.top', offset: [3, 4] }, [31, 25]],
    ]) {
        const project = Project.create({ name: 'Attached', width: 100, height: 80, fps: 24, durationFrames: 4 });
        const data = project.data;
        data.components.push({
            id: 'head',
            fps: 24,
            durationFrames: 4,
            layers: [{ id: 'head-base', order: 10, frames: Array(4).fill('head-shape'), transform: { x: 1, y: 2 } }],
            elements: [rect('head-shape', 0, 0, 10, 10, [240, 220, 200, 255])],
            parametric: { parameters: [{ id: 'yaw', min: -1, max: 1, neutral: 0 }] },
        });
        data.components.push({
            id: 'body',
            fps: 24,
            durationFrames: 4,
            layers: [{ id: 'head-slot', order: 10, frames: Array(4).fill('head-inst') }],
            elements: [
                {
                    kind: 'instance',
                    id: 'head-inst',
                    component: 'head',
                    transform: { x: 2, y: 3 },
                    parameters: { yaw: 0.5 },
                    attachment,
                },
            ],
            skeleton: {
                bones: [
                    { id: 'torso' },
                    { id: 'neck', parent: 'torso', rest: { x: 20, y: 10 } },
                ],
                attachPoints: [{ id: 'neck.top', bone: 'neck', local: [0, 0] }],
            },
        });
        const stage = data.components.find((component) => component.id === 'stage');
        stage.elements.push({ kind: 'instance', id: 'body-inst', component: 'body', transform: { x: 5, y: 6 } });
        stage.layers.push({ id: 'body-layer', order: 10, frames: Array(4).fill('body-inst') });
        const attached = Project.fromData(data);
        const table = attached.frameTable(0);
        assert.equal(table.layers.length, 1);
        const layer = table.layers[0];
        assert.equal(layer.path, 'stage/body-inst/head-inst/head-base');
        assert.equal(layer.key, 'head-base');
        assert.ok(close(layer.matrix[4], expected[0]) && close(layer.matrix[5], expected[1]), `${label}: ${layer.matrix}`);
        const origin = apply(layer.matrix, [0, 0]);
        assert.ok(close(origin[0], expected[0]) && close(origin[1], expected[1]));
        assert.equal(table.parameters['stage/body-inst/head-inst'].yaw, 0.5);
        const pose = table.poses.find((entry) => entry.instance === 'stage/body-inst');
        const neck = pose.bones.find((bone) => bone.id === 'neck');
        assert.deepEqual(neck.world, [1, 0, 0, 1, 20, 10]);
        assert.equal(table.poses.some((entry) => entry.component === 'head'), false, 'head stays boneless');
    }
});
