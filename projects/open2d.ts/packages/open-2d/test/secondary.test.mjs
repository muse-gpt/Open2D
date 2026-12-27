/**
 * Secondary-motion tracks exposed through `@wae/open-2d` commands, frame tables
 * and published runtime packages.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, Runtime } from '../dist/index.js';

function makeProject() {
    const project = Project.create({ name: 'secondary-ts', width: 64, height: 64, fps: 24, durationFrames: 24 });
    project.addAsset({ id: 'tex', width: 2, height: 2, rgba: Array(16).fill(255) });
    const data = project.data;
    const stage = data.components.find((component) => component.id === 'stage');
    stage.skeleton = {
        bones: [
            { id: 'torso', parent: null, rest: { x: 0, y: 0, rotation: 0, scale: 1 }, pivot: [0, 0] },
            { id: 'hair', parent: 'torso', rest: { x: 10, y: 0, rotation: 0, scale: 1 }, pivot: [0, 0] },
        ],
        poseKeys: [
            { frame: 0, locals: {} },
            { frame: 10, locals: { torso: { x: 0, y: 0, rotation: 40, scale: 1 } } },
        ],
    };
    stage.layers = [{
        id: 'hair-layer',
        frames: Array(24).fill('px'),
        binding: { kind: 'bone', bone: 'hair' },
        secondary: true,
    }];
    stage.elements = [{ kind: 'bitmap', id: 'px', asset: 'tex', x: 0, y: 0, width: 2, height: 2 }];
    const edited = Project.fromData(data);
    edited.setSecondaryTracks('stage', [{ id: 'sway', bone: 'hair', damping: 0.5, limits: [-100, 100] }]);
    return edited;
}

test('setSecondaryTracks edits atomically and evaluates identically in project and runtime', () => {
    const project = makeProject();
    assert.equal(project.data.components.find((c) => c.id === 'stage').secondary.length, 1);
    const angle10 = project.frameTable(10).secondary.find((entry) => entry.id === 'sway').angle;
    const angle11 = project.frameTable(11).secondary.find((entry) => entry.id === 'sway').angle;
    assert.ok(Math.abs(angle10 - 20) < 1e-3, `angle10=${angle10}`);
    assert.ok(Math.abs(angle11 - 30) < 1e-3, `angle11=${angle11}`);

    const checkpointFrame = {
        secondaryCheckpoints: { stage: { frame: 10, angles: { sway: angle10 } } },
    };
    const resumed = project.frameTable(11, checkpointFrame).secondary.find((entry) => entry.id === 'sway').angle;
    assert.ok(Math.abs(resumed - angle11) < 1e-3);

    const reopened = Project.open(project.save());
    assert.deepEqual(reopened.frameTable(11).secondary, project.frameTable(11).secondary);
    const runtime = Runtime.fromProject(reopened);
    assert.deepEqual(runtime.evaluate(11).secondary, reopened.frameTable(11).secondary);
    assert.ok(reopened.publish().requiredCapabilities.includes('secondary'));

    const before = project.revision;
    assert.throws(() => project.setSecondaryTracks('stage', [{ id: 'bad', bone: 'hair', damping: 2 }]));
    assert.equal(project.revision, before);
});
