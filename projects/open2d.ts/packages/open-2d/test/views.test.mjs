/**
 * Parametric views selected by local frame segments through the public SDK.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project } from '../dist/index.js';

const rect = (id, width, height) => ({
    kind: 'vector',
    id,
    shape: { kind: 'rect', x: 0, y: 0, width, height },
    fill: [30, 30, 30, 255],
});

function buildProject(sideKey) {
    const project = Project.create({ name: 'Frame views', width: 64, height: 64, fps: 24, durationFrames: 6 });
    const data = project.data;
    const keys = [{ parameter: 'yaw', value: 0, element: 'eye.open', view: 'front' }];
    if (sideKey) {
        keys.push({ parameter: 'yaw', value: 0, element: 'eye.side', view: 'side' });
    }
    data.components.push({
        id: 'head',
        name: 'Head',
        fps: 24,
        durationFrames: 6,
        layers: [{ id: 'eyes', order: 10, frames: Array(6).fill(null) }],
        elements: [rect('eye.open', 4, 2), rect('eye.side', 3, 2)],
        drawSlots: [{ id: 'eyes', order: 10, required: true }],
        parametric: {
            parameters: [{ id: 'yaw', min: -1, max: 1, neutral: 0 }],
            views: [
                {
                    id: 'front',
                    frames: [0, 3],
                    required: [{ layer: 'eyes', element: 'eye.open', parameter: 'yaw' }],
                },
                {
                    id: 'side',
                    frames: [3, 6],
                    required: [{ layer: 'eyes', element: 'eye.side', parameter: 'yaw' }],
                },
            ],
            layers: [{ layer: 'eyes', elements: keys }],
        },
    });
    const stage = data.components.find((component) => component.id === 'stage');
    stage.elements.push({ kind: 'instance', id: 'head-1', component: 'head' });
    stage.layers = [{ id: 'head-layer', order: 10, frames: Array(6).fill('head-1') }];
    return Project.fromData(data);
}

test('frame segment views switch exactly at the boundary', () => {
    const project = buildProject(true);
    const frame2 = project.frameTable(2);
    assert.equal(frame2.views['stage/head-1'], 'front');
    assert.equal(frame2.layers[0].element, 'eye.open');
    const frame3 = project.frameTable(3);
    assert.equal(frame3.views['stage/head-1'], 'side');
    assert.equal(frame3.layers[0].element, 'eye.side');
    const frame5 = project.frameTable(5);
    assert.equal(frame5.views['stage/head-1'], 'side');
});

test('missing piece in a frame view names view, element, layer and parameter', () => {
    const project = buildProject(false);
    assert.equal(project.frameTable(2).views['stage/head-1'], 'front');
    assert.throws(
        () => project.frameTable(3),
        (error) =>
            error.message.includes('missing_piece') &&
            error.message.includes('eye.side') &&
            error.message.includes('view `side`') &&
            error.message.includes('layer `eyes`') &&
            error.message.includes('`yaw`'),
    );
});
