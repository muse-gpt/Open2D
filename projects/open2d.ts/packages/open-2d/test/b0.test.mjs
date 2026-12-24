/**
 * B0 acceptance through the public `@wae/open-2d` package:
 * stable instance paths, frame-aware outfit views, and the draft/committed
 * read-scope closed loop. Synthetic minimal topology only.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, Session } from '../dist/index.js';

const rect = (id, x, y, width, height, fill) => ({
    kind: 'vector',
    id,
    shape: { kind: 'rect', x, y, width, height },
    fill,
});

function sequenceProject() {
    const project = Project.create({ name: 'Sequence', width: 320, height: 180, fps: 24, durationFrames: 160 });
    project.addComponent({
        id: 'role',
        name: 'Role',
        fps: 24,
        durationFrames: 160,
        loops: false,
        elements: [rect('body', 0, 0, 20, 20, [200, 200, 200, 255])],
        layers: [{ id: 'body-layer', name: 'Body', order: 20, frames: Array(160).fill('body') }],
        wardrobeSlots: [{ slot: 'top', order: 30 }],
    });
    project.addElement('stage', { kind: 'instance', id: 'hero', component: 'role' });
    project.addElement('stage', rect('backdrop', 0, 0, 4, 4, [10, 10, 10, 255]));
    project.addLayer('stage', { id: 'hero-layer', order: 10, frames: Array(160).fill('hero') });
    project.addWardrobeItem({
        id: 'top.a',
        slot: 'top',
        element: rect('top-a', 0, 0, 20, 20, [200, 200, 200, 255]),
        pivot: [0, 0],
    });
    project.addWardrobeItem({
        id: 'top.b',
        slot: 'top',
        element: rect('top-b', 0, 0, 20, 20, [120, 120, 120, 255]),
        pivot: [0, 0],
    });
    return project;
}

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

test('lists role and stage selections; short names resolve; cel rejects wardrobe', () => {
    const session = Session.create(sequenceProject(), { selection: 'hero' });
    assert.equal(session.selection, 'stage/hero', 'unique short name normalizes to the full path');

    const entries = session.listSelection();
    const hero = entries.find((entry) => entry.path === 'stage/hero');
    assert.ok(hero, 'hero entry listed');
    assert.equal(hero.isRole, true);
    assert.deepEqual(hero.slots.map((slot) => slot.slot), ['top']);
    const backdrop = entries.find((entry) => entry.path === 'stage/backdrop');
    assert.ok(backdrop, 'stage cel listed');
    assert.equal(backdrop.isRole, false);
    assert.deepEqual(backdrop.slots, []);

    const selected = session.selectEntry('stage/backdrop');
    assert.equal(selected.isRole, false);
    assert.throws(() => session.beginWardrobe('stage/backdrop'), /no wardrobe|role/i);
    assert.throws(() => session.frameOutfit('stage/backdrop'), /no wardrobe|role/i);
});

test('six-point sequence splits base from frame-effective outfit with sources', () => {
    const session = Session.create(sequenceProject(), { selection: 'stage/hero' });
    session.beginWardrobe('stage/hero');
    session.equip('top', 'top.a');
    session.equipAt(137, 'top', 'top.b');
    session.equipAt(145, 'top', 'top.a', 159);
    session.commitWardrobe();

    const cases = [
        [136, 'top.a', 'assignment', null, null],
        [137, 'top.b', 'key', 137, null],
        [144, 'top.b', 'key', 137, null],
        [145, 'top.a', 'key', 145, 159],
        [158, 'top.a', 'key', 145, 159],
        [159, 'top.b', 'key', 137, null],
    ];
    for (const [frame, expected, kind, sourceFrame, sourceEnd] of cases) {
        const view = session.frameOutfit('stage/hero', frame);
        assert.equal(view.base.top, 'top.a', `base stays A at frame ${frame}`);
        assert.equal(view.frameEffective.top, expected, `frame ${frame} effective`);
        assert.equal(view.rootFrame, frame);
        assert.equal(view.localFrame, frame, 'same fps and zero offset');
        const source = view.sources.top;
        assert.equal(source.kind, kind, `frame ${frame} source kind`);
        assert.equal(source.frame ?? null, sourceFrame);
        assert.equal(source.end ?? null, sourceEnd);
    }
});

test('draft reads blue while committed stays red; cancel, commit, undo round trip', () => {
    const session = Session.create(redBlueProject(), { selection: 'stage/hero' });

    session.beginWardrobe('stage/hero');
    session.equip('top', 'top.blue');

    const committedTable = session.frameTable(0, 'committed');
    const draftTable = session.frameTable(0, 'draft');
    assert.ok(committedTable.layers.some((layer) => layer.item === 'top.red'));
    assert.ok(draftTable.layers.some((layer) => layer.item === 'top.blue'));

    const committedPng = session.renderPng(0, 'committed');
    const draftPng = session.renderPng(0, 'draft');
    assert.notDeepEqual(committedPng, draftPng, 'draft and committed frames differ');

    session.cancelWardrobe();
    assert.equal(session.pending, false);
    assert.deepEqual(session.renderPng(0, 'committed'), committedPng, 'cancel leaves committed red');

    session.beginWardrobe('stage/hero');
    session.equip('top', 'top.blue');
    const revisionBefore = session.revision;
    const draftBeforeCommit = session.renderPng(0, 'draft');
    session.commitWardrobe();
    assert.equal(session.revision, revisionBefore + 1);
    assert.deepEqual(session.renderPng(0, 'committed'), draftBeforeCommit, 'committed matches last draft');
    assert.deepEqual(session.renderPng(0, 'draft'), session.renderPng(0, 'committed'), 'draft falls back to committed');

    session.undo();
    const reopened = Project.open(session.project().save());
    assert.equal(reopened.frameTable(0).layers.some((layer) => layer.item === 'top.blue'), false);
});
