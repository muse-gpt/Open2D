/**
 * A0 acceptance through the public `@wae/open-2d` package:
 * resident Rust session handles with generations, independent committed/draft
 * observation tickets, the Explain/Plan/Preview/Commit/Observe closed loop.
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

function redBlueProject() {
    const project = Project.create({ name: 'RedBlue', width: 32, height: 16, fps: 24, durationFrames: 2 });
    project.addComponent({
        id: 'role',
        name: 'Role',
        fps: 24,
        durationFrames: 2,
        loops: false,
        elements: [rect('body', 0, 0, 20, 20, [200, 200, 200, 255])],
        layers: [{ id: 'body-layer', name: 'Body', order: 20, frames: ['body', 'body'] }],
        wardrobeSlots: [{ slot: 'top', order: 30 }],
        defaultOutfit: { top: 'top.red' },
    });
    project.addElement('stage', { kind: 'instance', id: 'hero', component: 'role' });
    project.addLayer('stage', { id: 'hero-layer', order: 10, frames: ['hero', 'hero'] });
    project.addWardrobeItem({
        id: 'top.red',
        slot: 'top',
        element: rect('top-red', 0, 0, 32, 16, [255, 0, 0, 255]),
        pivot: [0, 0],
    });
    project.addWardrobeItem({
        id: 'top.blue',
        slot: 'top',
        element: rect('top-blue', 0, 0, 32, 16, [0, 0, 255, 255]),
        pivot: [0, 0],
    });
    return project;
}

test('resident open issues a handle and generation; info resolves through the store', () => {
    const project = redBlueProject();
    const resident = ResidentSession.open(project, { selection: 'stage/hero' });
    try {
        const info = resident.info();
        assert.equal(info.handle, resident.handle);
        assert.equal(info.generation, 1);
        assert.equal(info.revision, project.revision);
        assert.equal(info.pending, false);
        assert.equal(info.count, 1);
    }
    finally {
        resident.close();
    }
});

test('draft reads blue while committed stays red; plan splits references, changes and visible frames', () => {
    const resident = ResidentSession.open(redBlueProject(), { selection: 'stage/hero' });
    try {
        resident.beginWardrobe('stage/hero');
        resident.equip('top', 'top.blue');

        const committedTicket = resident.ticket('committed', 0);
        const draftTicket = resident.ticket('draft', 0);
        const committed = resident.observeTable(committedTicket);
        const draft = resident.observeTable(draftTicket);
        assert.ok(committed.layers.some((layer) => layer.item === 'top.red'));
        assert.ok(draft.layers.some((layer) => layer.item === 'top.blue'));

        const preview = resident.preview();
        assert.ok(preview.replacements.length >= 1, 'preview lists the pending replacement');

        const plan = resident.plan('stage/hero');
        assert.ok(plan.references.includes('stage/hero'), 'reference set lists the instance');
        assert.equal(plan.changedValues.length, 1, 'one slot value change');
        assert.equal(plan.changedValues[0].before, 'top.red');
        assert.equal(plan.changedValues[0].after, 'top.blue');
        assert.deepEqual(plan.visibleChanges, [[0, 2]], 'visible change covers both frames');
        assert.notEqual(plan.references.length, plan.changedValues.length, 'references are not counted as changed images');

        const explain = resident.explain('stage/hero', 0);
        assert.equal(explain.instance, 'stage/hero');
        assert.equal(explain.component, 'role');
        assert.equal(explain.frameEffective.top, 'top.red');
    }
    finally {
        resident.close();
    }
});

test('committing advances the generation; an old ticket is rejected and leaves state intact', () => {
    const resident = ResidentSession.open(redBlueProject(), { selection: 'stage/hero' });
    try {
        resident.beginWardrobe('stage/hero');
        resident.equip('top', 'top.blue');

        const draftTicket = resident.ticket('draft', 0);
        resident.commitWardrobe();
        assert.equal(resident.generation, 2, 'commit bumps the resident generation once');

        // The pre-commit ticket is stale: observing it must reject, not read the new state.
        assert.throws(() => resident.observeTable(draftTicket), /stale_revision/, 'old draft ticket rejects after commit');
        const fresh = resident.ticket('committed', 0);
        const committed = resident.observeTable(fresh);
        assert.ok(committed.layers.some((layer) => layer.item === 'top.blue'));

        resident.undo();
        assert.equal(resident.generation, 3, 'undo bumps the generation again');
        const afterUndo = resident.observeTable(resident.ticket('committed', 0));
        assert.ok(afterUndo.layers.some((layer) => layer.item === 'top.red'));
    }
    finally {
        resident.close();
    }
});

test('a closed session rejects further access with no side effect', () => {
    const resident = ResidentSession.open(redBlueProject(), { selection: 'stage/hero' });
    resident.close();
    assert.throws(() => resident.info(), /stale_revision|not_found/, 'closed session rejects access');
});
