/**
 * P0 acceptance through `@wae/open-2d`: simultaneous turn/blink/talk with
 * exact triple corrections, inclusive regions and interpolated pose surfaces.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, Runtime } from '../dist/index.js';

const close = (a, b) => Math.abs(a - b) < 1e-3;
const rect = (id, x, y, width, height, fill) => ({
    kind: 'vector',
    id,
    shape: { kind: 'rect', x, y, width, height },
    fill,
});

const pose = (yaw, blink, rotation, offset, gridTop) => ({
    at: { yaw, blink },
    nodes: [{ node: 'sway', rotation, offset }],
    gridOffsets: [gridTop, gridTop, [0, 0], [0, 0]],
});

function headData() {
    return {
        id: 'stage',
        name: 'Correction Surface',
        fps: 24,
        durationFrames: 2,
        elements: [
            rect('head.shape', 0, 0, 10, 10, [240, 220, 200, 255]),
            rect('eye.open', 1, 3, 3, 1.5, [20, 20, 20, 255]),
            rect('eye.closed', 1, 4, 3, 0.5, [20, 20, 20, 255]),
            rect('mouth.closed', 3, 7, 4, 1, [160, 40, 40, 255]),
            rect('mouth.open', 3, 6, 4, 2, [160, 40, 40, 255]),
        ],
        layers: [
            { id: 'head', order: 10, frames: ['head.shape', 'head.shape'] },
            { id: 'eyes', order: 20, frames: [null, null] },
            { id: 'mouth', order: 30, frames: [null, null] },
        ],
        parametric: {
            parameters: [
                { id: 'yaw', min: -1, max: 1, neutral: 0 },
                { id: 'blink', min: 0, max: 1, neutral: 0 },
                { id: 'talk', min: 0, max: 1, neutral: 0 },
            ],
            layers: [
                {
                    layer: 'head',
                    nodes: [
                        {
                            id: 'tilt',
                            pivot: [5, 0],
                            keys: [
                                { parameter: 'yaw', value: -1, rotation: 0, offset: [0, 0] },
                                { parameter: 'yaw', value: 0, rotation: 0, offset: [0, 0] },
                                { parameter: 'yaw', value: 1, rotation: -10, offset: [0, 0] },
                            ],
                        },
                        { id: 'sway', pivot: [0, 0], keys: [] },
                    ],
                    grid: { rest: [[0, 0], [10, 0], [0, 10], [10, 10]] },
                    gridKeys: [],
                },
                {
                    layer: 'eyes',
                    elements: [
                        { parameter: 'blink', value: 0, element: 'eye.open' },
                        { parameter: 'blink', value: 1, element: 'eye.closed' },
                    ],
                },
                {
                    layer: 'mouth',
                    elements: [
                        { parameter: 'talk', value: 0, element: 'mouth.closed' },
                        { parameter: 'talk', value: 1, element: 'mouth.open' },
                    ],
                },
            ],
            corrections: [
                {
                    id: 'combo-exact',
                    at: { yaw: 1, blink: 1, talk: 1 },
                    layer: 'head',
                    nodes: [{ node: 'tilt', rotation: 2, offset: [1, 0] }],
                    gridOffsets: [[0, -1], [0, -1], [0, 0], [0, 0]],
                },
                {
                    id: 'combo-region',
                    region: { yaw: [0.5, 1], blink: [0.5, 1], talk: [0.5, 1] },
                    layer: 'head',
                    nodes: [{ node: 'tilt', rotation: 1.5, offset: [0, 0] }],
                },
                {
                    id: 'combo-poses',
                    layer: 'head',
                    poses: [
                        pose(0.5, 0.5, 0, [0, 0], [0, 0]),
                        pose(0.5, 1, 0, [0, 0], [0, 0]),
                        pose(1, 0.5, 8, [1, 0], [0, -2]),
                        pose(1, 1, 4, [0, 2], [-2, 0]),
                    ],
                },
            ],
        },
    };
}

function correctionsProject() {
    const project = Project.create({ name: 'Corrections', width: 40, height: 40, fps: 24, durationFrames: 2 });
    const data = project.data;
    data.components[0] = headData();
    return Project.fromData(data);
}

const layerOf = (table, key) => table.layers.find((entry) => entry.key === key);
const nodeOf = (table, nodeId) => layerOf(table, 'head').nodes.find((entry) => entry.id === nodeId);

function assertMesh(table, expected) {
    const mesh = layerOf(table, 'head').mesh;
    expected.forEach((point, index) => {
        assert.ok(close(mesh[index][0], point[0]) && close(mesh[index][1], point[1]), `mesh ${index}: ${mesh[index]}`);
    });
}

test('simultaneous parameters and correction surfaces blend deterministically in project and runtime', () => {
    const project = correctionsProject();
    const neutral = project.frameTable(0, { parameters: {} });
    assert.equal(layerOf(neutral, 'eyes').element, 'eye.open');
    assert.equal(layerOf(neutral, 'mouth').element, 'mouth.closed');

    const combined = project.frameTable(0, { parameters: { yaw: 1, blink: 1, talk: 1 } });
    assert.equal(layerOf(combined, 'eyes').element, 'eye.closed');
    assert.equal(layerOf(combined, 'mouth').element, 'mouth.open');
    const tilt = nodeOf(combined, 'tilt');
    assert.ok(close(tilt.rotation, -6.5), `tilt rotation ${tilt.rotation}`);
    assert.deepEqual(tilt.offset, [1, 0]);
    const sway = nodeOf(combined, 'sway');
    assert.ok(close(sway.rotation, 4));
    assert.deepEqual(sway.offset, [0, 2]);
    assertMesh(combined, [[-2, -1], [8, -1], [0, 10], [10, 10]]);

    const blended = project.frameTable(0, { parameters: { yaw: 0.75, blink: 0.75, talk: 0.25 } });
    assert.ok(close(nodeOf(blended, 'tilt').rotation, -7.5));
    assert.deepEqual(nodeOf(blended, 'tilt').offset, [0, 0]);
    assert.ok(close(nodeOf(blended, 'sway').rotation, 3));
    assert.ok(close(nodeOf(blended, 'sway').offset[0], 0.25) && close(nodeOf(blended, 'sway').offset[1], 0.5));
    assertMesh(blended, [[-0.5, -0.5], [9.5, -0.5], [0, 10], [10, 10]]);

    const boundary = project.frameTable(0, { parameters: { yaw: 0.75, blink: 0.75, talk: 0.5 } });
    assert.ok(close(nodeOf(boundary, 'tilt').rotation, -6));
    assert.equal(layerOf(boundary, 'mouth').element, 'mouth.closed');

    const runtime = Runtime.fromProject(project);
    runtime.setParameter('stage', 'yaw', 0.75).setParameter('stage', 'blink', 0.75).setParameter('stage', 'talk', 0.5);
    const runtimeTable = runtime.evaluate(0);
    assert.deepEqual(runtimeTable.layers, boundary.layers);
    assert.deepEqual(runtimeTable.parameters, boundary.parameters);
    assert.deepEqual(runtime.renderPng(0), project.renderPng(0, { parameters: { yaw: 0.75, blink: 0.75, talk: 0.5 } }));
    runtime.destroy();
});

test('incomplete correction pose grids are rejected with a determinable validation error', () => {
    const project = correctionsProject();
    const data = project.data;
    data.components[0].parametric.corrections[2].poses.pop();
    assert.throws(() => Project.fromData(data), /parameter grid needs 4 combinations/);
});
