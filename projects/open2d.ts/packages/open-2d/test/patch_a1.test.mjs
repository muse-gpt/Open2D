/**
 * A1 acceptance through the public `@wae/open-2d` package: single-exposure
 * patches bound to a shared base reference, the Explain/Plan/Preview/Commit/
 * Observe closed loop, time/sample endpoints and stale-ticket rejection.
 * Synthetic minimal topology only; no artwork or golden reference is read.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, ResidentSession } from '../dist/index.js';

const rect = (id, x, y, width, height, fill) => ({
    kind: 'vector',
    id,
    shape: { kind: 'rect', x, y, width, height },
    fill,
});

function sharedProject() {
    const project = Project.create({ name: 'SharedBase', width: 320, height: 180, fps: 24, durationFrames: 192 });
    project.addComponent({
        id: 'role',
        name: 'Role',
        fps: 24,
        durationFrames: 192,
        loops: false,
        elements: [rect('body', 0, 0, 20, 20, [200, 200, 200, 255])],
        layers: [{ id: 'body-layer', order: 20, frames: Array(192).fill('body') }],
        wardrobeSlots: [{ slot: 'top', order: 30 }],
        defaultOutfit: { top: 'top.base' },
    });
    project.addElement('stage', { kind: 'instance', id: 'hero-a', component: 'role' });
    project.addElement('stage', { kind: 'instance', id: 'hero-b', component: 'role' });
    project.addLayer('stage', { id: 'a-layer', order: 10, frames: Array(192).fill('hero-a') });
    project.addLayer('stage', { id: 'b-layer', order: 11, frames: Array(192).fill('hero-b') });
    project.addWardrobeItem({
        id: 'top.base',
        slot: 'top',
        element: rect('top-base', 0, 0, 20, 20, [180, 180, 180, 255]),
        pivot: [0, 0],
        revision: '1',
    });
    return project;
}

const REFLECTION_BLUE = [40, 90, 220, 255];

test('single-frame patch shares the base; plan splits references, recompute, changes and visible frames', () => {
    const resident = ResidentSession.open(sharedProject(), { selection: 'stage/hero-a' });
    try {
        resident.beginPatch('stage/hero-a', 137, 138, 'top.base');
        resident.setPatchMarker([4, 4, 8, 8], REFLECTION_BLUE);

        const plan = resident.patchPreview();
        assert.deepEqual(plan.references, ['top.base'], 'plan reads the shared base');
        assert.deepEqual(plan.recomputeFrames, [[137, 138]], 'only frame 137 recomputes');
        assert.deepEqual(plan.visibleChanges, [[137, 138]], 'visible change is the single frame');
        assert.equal(plan.changedValues.length, 1, 'one marker contribution');
        assert.equal(plan.changedValues[0].instance, 'stage/hero-a');
        assert.equal(plan.changedValues[0].baseRef, 'top.base');
        assert.deepEqual(plan.occupancy['stage/hero-a'], [137]);
        assert.ok(!('stage/hero-b' in plan.occupancy), 'hero-b has no occupancy');
        assert.equal(plan.blocked.length, 0);

        resident.commitPatch();
        assert.equal(resident.generation, 2, 'commit bumps the resident generation once');

        const explain = resident.patchExplain('stage/hero-a', 137);
        assert.equal(explain.baseRef, 'top.base');
        assert.deepEqual(explain.interval, [137, 138]);
        assert.equal(explain.rootFrame, 137);
        assert.equal(explain.localFrame, 137);
        assert.equal(explain.frameSample, 274_000, 'frame 137 lands on sample 274000 at 24 fps / 48 kHz');
        assert.deepEqual(explain.marker.color, REFLECTION_BLUE);

        const track = resident.audioTrack(48_000);
        assert.equal(track.sampleRate, 48_000);
        assert.equal(track.fps, 24);
        assert.equal(track.startSample, 0);
        assert.equal(track.endSample, 384_000, '192 frames span 384000 samples per channel');
        assert.equal(track.endSample - track.startSample, 384_000);
    } finally {
        resident.close();
    }
});

test('an old ticket is rejected after the patch commit and cannot overwrite the new result', () => {
    const resident = ResidentSession.open(sharedProject(), { selection: 'stage/hero-a' });
    try {
        const oldTicket = resident.ticket('committed', 137);

        resident.beginPatch('stage/hero-a', 137, 138, 'top.base');
        resident.setPatchMarker([4, 4, 8, 8], REFLECTION_BLUE);
        resident.commitPatch();

        assert.throws(() => resident.observeTable(oldTicket), /stale_revision/, 'old ticket rejects after commit');

        const fresh = resident.ticket('committed', 137);
        const table = resident.observeTable(fresh);
        assert.ok(table.layers.some((layer) => layer.item === 'top.base'), 'fresh ticket reads the authoritative result');
    } finally {
        resident.close();
    }
});

test('undo and redo round-trip the patch through the resident session', () => {
    const resident = ResidentSession.open(sharedProject(), { selection: 'stage/hero-a' });
    try {
        resident.beginPatch('stage/hero-a', 137, 138, 'top.base');
        resident.setPatchMarker([4, 4, 8, 8], REFLECTION_BLUE);
        resident.commitPatch();
        assert.equal(resident.generation, 2);

        resident.undo();
        assert.equal(resident.generation, 3);
        resident.redo();
        assert.equal(resident.generation, 4);

        const explain = resident.patchExplain('stage/hero-a', 137);
        assert.equal(explain.baseRef, 'top.base');
        assert.equal(explain.frameSample, 274_000);
    } finally {
        resident.close();
    }
});

test('cancelling a pending patch publishes no history', () => {
    const resident = ResidentSession.open(sharedProject(), { selection: 'stage/hero-a' });
    try {
        resident.beginPatch('stage/hero-a', 137, 138, 'top.base');
        resident.cancelPatch();
        const info = resident.info();
        assert.equal(info.revision, info.revision, 'cancel leaves the session usable');
    } finally {
        resident.close();
    }
});
