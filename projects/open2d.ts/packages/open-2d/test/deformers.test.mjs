/**
 * P0 acceptance through `@wae/open-2d`: bitmap UV meshes and composable
 * deformer stacks evaluated identically in projects and runtime packages.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, Runtime } from '../dist/index.js';

const close = (a, b) => Math.abs(a - b) < 1e-3;
const assertPoint = (actual, expected, label) => {
    assert.ok(
        close(actual[0], expected[0]) && close(actual[1], expected[1]),
        `${label}: expected ${JSON.stringify(expected)} got ${JSON.stringify(actual)}`,
    );
};

const quadMesh = (rest) => ({
    vertices: [
        { rest: rest[0], uv: [0, 0] },
        { rest: rest[1], uv: [1, 0] },
        { rest: rest[2], uv: [0, 1] },
        { rest: rest[3], uv: [1, 1] },
    ],
    triangles: [
        [0, 1, 2],
        [2, 1, 3],
    ],
});

const quadrantAsset = () => {
    const rgba = [];
    for (let y = 0; y < 5; y += 1) {
        for (let x = 0; x < 5; x += 1) {
            const color = y <= 1 ? (x <= 1 ? [255, 0, 0, 255] : [0, 255, 0, 255]) : y >= 3 ? (x <= 1 ? [0, 0, 255, 255] : [255, 255, 255, 255]) : [128, 128, 128, 255];
            rgba.push(...color);
        }
    }
    return { id: 'quadrants', width: 5, height: 5, rgba };
};

const solidAsset = () => ({ id: 'solid', width: 2, height: 2, rgba: Array(4).fill(0).flatMap(() => [255, 0, 0, 255]) });

function meshProject() {
    const project = Project.create({ name: 'Mesh', width: 32, height: 32, fps: 24, durationFrames: 2 });
    const data = project.data;
    data.assets.push(quadrantAsset());
    data.components[0].elements.push({ kind: 'bitmap', id: 'cel.bitmap', asset: 'quadrants', x: 0, y: 0, width: 5, height: 5 });
    data.components[0].layers.push({
        id: 'cel',
        order: 10,
        frames: ['cel.bitmap', 'cel.bitmap'],
        transform: { x: 5, y: 5 },
        deformers: [{ kind: 'mesh', mesh: quadMesh([[0, 0], [2, 0], [0, 2], [2, 2]]) }],
    });
    return Project.fromData(data);
}

test('bitmap uv mesh warps vertices, publishes mesh capability and matches runtime rendering', () => {
    const project = meshProject();
    const table = project.frameTable(0);
    const layer = table.layers.find((entry) => entry.key === 'cel');
    const mesh = layer.uvMesh;
    assert.ok(mesh, 'uvMesh is exposed in the frame table');
    const expected = [[5, 5], [7, 5], [5, 7], [7, 7]];
    expected.forEach((point, index) => assertPoint(mesh.vertices[index], point, `vertex ${index}`));
    assert.deepEqual(mesh.uvs, [[0, 0], [1, 0], [0, 1], [1, 1]]);
    assert.deepEqual(mesh.triangles, [[0, 1, 2], [2, 1, 3]]);

    const packageData = project.publish();
    assert.ok(packageData.requiredCapabilities.includes('mesh'));
    const runtime = Runtime.fromProject(project);
    assert.deepEqual(runtime.evaluate(0).layers[0].uvMesh, mesh);
    assert.deepEqual(runtime.renderPng(0), project.renderPng(0), 'project and runtime pixels agree');
    runtime.destroy();

    const reopened = Project.open(project.save());
    assert.deepEqual(reopened.frameTable(0).layers[0].uvMesh, mesh);
    assert.deepEqual(reopened.renderPng(0), project.renderPng(0));
});

test('public setLayerMesh and setLayerDeformers commands validate and update layer stacks', () => {
    const project = Project.create({ name: 'Edits', width: 32, height: 32, fps: 24, durationFrames: 2 });
    const data = project.data;
    data.assets.push(quadrantAsset());
    data.components[0].elements.push({ kind: 'bitmap', id: 'cel.bitmap', asset: 'quadrants', x: 0, y: 0, width: 5, height: 5 });
    data.components[0].layers.push({ id: 'cel', order: 10, frames: ['cel.bitmap', 'cel.bitmap'] });
    const editable = Project.fromData(data);
    editable.setLayerMesh('stage', 'cel', quadMesh([[0, 0], [4, 0], [0, 4], [4, 4]]));
    const mesh = editable.frameTable(0).layers[0].uvMesh;
    expectedVertices(mesh.vertices, [[0, 0], [4, 0], [0, 4], [4, 4]]);
    assert.equal(editable.revision, 1);
    editable.setLayerDeformers('stage', 'cel', [
        { kind: 'mesh', mesh: quadMesh([[0, 0], [2, 0], [0, 2], [2, 2]]) },
        { kind: 'transform', transform: { x: 3, y: 4, rotation: 0, scale: 1 }, pivot: [0, 0] },
    ]);
    expectedVertices(editable.frameTable(0).layers[0].uvMesh.vertices, [[3, 4], [5, 4], [3, 6], [5, 6]]);
    editable.setLayerMesh('stage', 'cel', null);
    assert.equal(editable.frameTable(0).layers[0].uvMesh, null);

    const bad = project.data;
    bad.assets.push(quadrantAsset());
    bad.components[0].elements.push({ kind: 'bitmap', id: 'cel.bitmap', asset: 'quadrants', x: 0, y: 0, width: 5, height: 5 });
    bad.components[0].layers.push({
        id: 'cel',
        order: 10,
        frames: ['cel.bitmap', 'cel.bitmap'],
        deformers: [{ kind: 'mesh', mesh: { vertices: [{ rest: [0, 0], uv: [0, 0] }, { rest: [2, 0], uv: [1.5, 0] }, { rest: [0, 2], uv: [0, 1] }], triangles: [[0, 1, 2]] } }],
    });
    assert.throws(() => Project.fromData(bad), /outside 0\.\.=1/);
});

function expectedVertices(actual, expected) {
    expected.forEach((point, index) => assertPoint(actual[index], point, `vertex ${index}`));
}

function rigComponent() {
    const armWeight = [{ bone: 'arm', weight: 1 }];
    return {
        id: 'rig',
        name: 'Rig',
        fps: 24,
        durationFrames: 4,
        elements: [{ kind: 'bitmap', id: 'cape.bitmap', asset: 'solid', x: 0, y: 0, width: 2, height: 2 }],
        layers: [
            {
                id: 'cape',
                order: 10,
                frames: Array(4).fill('cape.bitmap'),
                transform: { x: 10, y: 0 },
                deformers: [
                    { kind: 'mesh', mesh: quadMesh([[0, 0], [2, 0], [0, 2], [2, 2]]) },
                    { kind: 'skin', weights: [armWeight, armWeight, armWeight, armWeight] },
                    { kind: 'parametric', grid: true, nodes: ['sway'] },
                    { kind: 'transform', transform: { x: 1, y: 0, rotation: 0, scale: 1 }, pivot: [0, 0] },
                ],
            },
        ],
        skeleton: {
            bones: [
                { id: 'root', rest: {} },
                { id: 'arm', parent: 'root', rest: { x: 10, y: 0 }, pivot: [0, 0] },
            ],
            poseKeys: [{ frame: 0, name: 'arm-up', locals: { arm: { x: 10, y: 0, rotation: 90, scale: 1 } } }],
        },
        parametric: {
            parameters: [{ id: 'wave', min: 0, max: 1, neutral: 0 }],
            layers: [
                {
                    layer: 'cape',
                    nodes: [
                        {
                            id: 'sway',
                            pivot: [0, 0],
                            keys: [
                                { parameter: 'wave', value: 0, rotation: 0, offset: [0, 0] },
                                { parameter: 'wave', value: 1, rotation: 0, offset: [1, 0] },
                            ],
                        },
                    ],
                    grid: { rest: [[0, 0], [2, 0], [0, 2], [2, 2]] },
                    gridKeys: [
                        { parameter: 'wave', value: 0, offsets: [[0, 0], [0, 0], [0, 0], [0, 0]] },
                        { parameter: 'wave', value: 1, offsets: [[0, -2], [0, -2], [0, 0], [0, 0]] },
                    ],
                },
            ],
        },
    };
}

test('deformer stack combines mesh, skin, parametric deformation and nested parent transform once', () => {
    const project = Project.create({ name: 'Nested', width: 64, height: 48, fps: 24, durationFrames: 4 });
    const data = project.data;
    data.assets.push(solidAsset());
    data.components.push(rigComponent());
    const stage = data.components[0];
    stage.elements.push({
        kind: 'instance',
        id: 'inst',
        component: 'rig',
        transform: { x: 40, y: 10, rotation: 90 },
        parameters: { wave: 0.5 },
    });
    stage.layers.push({ id: 'layer-inst', order: 10, frames: Array(4).fill('inst') });
    const nested = Project.fromData(data);
    const table = nested.frameTable(0);
    assert.equal(table.layers.length, 1);
    assert.equal(table.layers[0].path, 'stage/inst/cape');
    const expected = [[41, 21.5], [39, 21.5], [40, 19.5], [38, 19.5]];
    expected.forEach((point, index) => assertPoint(table.layers[0].uvMesh.vertices[index], point, `composed vertex ${index}`));
    const runtime = Runtime.fromProject(nested);
    assert.deepEqual(runtime.evaluate(0).layers[0].uvMesh, table.layers[0].uvMesh);
    assert.deepEqual(runtime.renderPng(0), nested.renderPng(0));
    runtime.destroy();

    const bad = structuredClone(data);
    bad.components.find((component) => component.id === 'rig').layers[0].deformers[1].weights.pop();
    assert.throws(() => Project.fromData(bad), /weight lists/);
});
