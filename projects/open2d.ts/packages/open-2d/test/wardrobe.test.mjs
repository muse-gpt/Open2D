/**
 * D0 acceptance through the public `@wae/open-2d` package:
 * wardrobe slots, explicit unequip, transactions and rigid held items.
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

function wardrobes(options = {}) {
    const project = Project.create({ name: 'Wardrobe', width: 80, height: 60, fps: 24, durationFrames: 4 });
    project.addComponent({
        id: 'role',
        name: 'Role',
        fps: 24,
        durationFrames: 4,
        loops: false,
        elements: [rect('body', 0, 0, 10, 20, [200, 200, 200, 255])],
        layers: [{ id: 'body-layer', name: 'Body', order: 20, frames: ['body', 'body', 'body', 'body'] }],
        wardrobeSlots: [
            { slot: 'back-hair', order: 10 },
            { slot: 'front-hair', order: 30 },
            { slot: 'hat', order: 40 },
            { slot: 'held-item', order: 50, transform: { x: 30, y: 10 } },
        ],
        defaultOutfit: { 'front-hair': 'hair.front.default' },
    });
    project.addElement('stage', {
        kind: 'instance',
        id: 'inst-a',
        component: 'role',
        transform: { x: 10, y: 10 },
        ...(options.slotTransforms ? { slotTransforms: options.slotTransforms } : {}),
    });
    project.addElement('stage', {
        kind: 'instance',
        id: 'inst-b',
        component: 'role',
        transform: { x: 50, y: 10 },
    });
    project.addLayer('stage', { id: 'layer-a', order: 10, frames: Array(4).fill('inst-a') });
    project.addLayer('stage', { id: 'layer-b', order: 20, frames: Array(4).fill('inst-b') });
    project.addWardrobeItem({
        id: 'hair.back.a',
        slot: 'back-hair',
        element: rect('hair-back', 0, 0, 4, 20, [0, 0, 255, 255]),
        pivot: [0, 0],
    });
    project.addWardrobeItem({
        id: 'hair.front.default',
        slot: 'front-hair',
        element: rect('hair-front-default', 0, 0, 10, 4, [255, 0, 0, 255]),
        pivot: [0, 0],
    });
    project.addWardrobeItem({
        id: 'hair.front.b',
        slot: 'front-hair',
        element: rect('hair-front-b', 0, 0, 10, 4, [160, 80, 40, 255]),
        pivot: [0, 0],
    });
    project.addWardrobeItem({
        id: 'hat.a',
        slot: 'hat',
        element: rect('hat-a', 0, 0, 10, 2, [0, 255, 0, 255]),
        pivot: [0, 0],
    });
    project.addWardrobeItem({
        id: 'hat.b',
        slot: 'hat',
        element: rect('hat-b', 0, 0, 10, 2, [0, 128, 255, 255]),
        pivot: [0, 0],
    });
    project.addWardrobeItem({
        id: 'item.sword',
        slot: 'held-item',
        element: rect('sword', 0, 0, 2, 8, [255, 255, 0, 255]),
        pivot: [2, 0],
    });
    return project;
}

test('swap slots, explicit unequip, layering and reopen persistence', () => {
    const project = wardrobes();
    const roleBefore = project.data.components.find((component) => component.id === 'role');
    const initial = project.data;
    assert.ok(initial.wardrobe.items.length > 0);

    const session = Session.create(project, { playhead: 7, selection: 'stage/inst-a' });
    const startRevision = session.revision;
    const beforeOutfit = session.outfit('stage/inst-a');
    assert.deepEqual(beforeOutfit.assignments, {});
    assert.equal(beforeOutfit.effective['front-hair'], 'hair.front.default');
    assert.equal(beforeOutfit.effective.hat, null);

    const begun = session.beginWardrobe('stage/inst-a');
    assert.deepEqual(begun.assignments, {});
    assert.equal(begun.effective['front-hair'], 'hair.front.default');
    session.equip('back-hair', 'hair.back.a');
    session.equip('front-hair', 'hair.front.b');
    session.equip('hat', 'hat.a');
    const committed = session.equip('held-item', 'item.sword');
    assert.deepEqual(committed.effective, {
        'back-hair': 'hair.back.a',
        'front-hair': 'hair.front.b',
        hat: 'hat.a',
        'held-item': 'item.sword',
    });
    const afterCommit = session.commitWardrobe();
    assert.equal(afterCommit.effective['back-hair'], 'hair.back.a');
    assert.equal(session.pending, false);
    assert.equal(session.playhead, 7);
    assert.equal(session.selection, 'stage/inst-a');
    assert.equal(session.revision, startRevision + 1);
    assert.deepEqual(
        session.project().data.components.find((component) => component.id === 'role'),
        roleBefore,
        'the shared role component is unchanged',
    );

    const table = session.project().frameTable(0);
    assert.deepEqual(
        table.layers.map((layer) => layer.path),
        [
            'stage/inst-a/slot/back-hair',
            'stage/inst-a/body-layer',
            'stage/inst-a/slot/front-hair',
            'stage/inst-a/slot/hat',
            'stage/inst-a/slot/held-item',
            'stage/inst-b/body-layer',
            'stage/inst-b/slot/front-hair',
        ],
        'back hair behind body, front hair and hat in front, held item last',
    );
    assert.deepEqual(
        table.layers.map((layer) => layer.item),
        ['hair.back.a', null, 'hair.front.b', 'hat.a', 'item.sword', null, 'hair.front.default'],
    );
    assert.deepEqual(
        table.layers.map((layer) => layer.slot),
        ['back-hair', null, 'front-hair', 'hat', 'held-item', null, 'front-hair'],
    );

    // Swap the hat and explicitly unequip both hair slots.
    session.beginWardrobe('stage/inst-a');
    session.equip('hat', 'hat.b');
    const unequipped = session.unequip('front-hair');
    assert.equal(unequipped.assignments['front-hair'], null);
    assert.equal(unequipped.effective['front-hair'], null);
    session.unequip('back-hair');
    const swapped = session.commitWardrobe();
    assert.equal(swapped.effective.hat, 'hat.b');
    assert.equal(swapped.effective['front-hair'], null);
    assert.equal(swapped.effective['back-hair'], null);
    assert.equal(swapped.effective['held-item'], 'item.sword');

    // Explicit unequip is a null key; unspecified is an absent key that inherits the default.
    const data = session.project().data;
    const stage = data.components.find((component) => component.id === 'stage');
    const stateA = stage.elements.find((element) => element.id === 'inst-a').wardrobe;
    assert.ok(Object.hasOwn(stateA.assignments, 'front-hair'));
    assert.equal(stateA.assignments['front-hair'], null);
    const outfitB = session.outfit('stage/inst-b');
    assert.deepEqual(outfitB.assignments, {});
    assert.equal(outfitB.effective['front-hair'], 'hair.front.default');

    const saved = session.project().save();
    const reopened = Project.open(saved);
    assert.deepEqual(reopened.data, session.project().data);
    assert.deepEqual(reopened.frameTable(0), session.project().frameTable(0));
    assert.deepEqual(session.project().renderPng(0), reopened.renderPng(0));
});

test('cancel and stale commit restore the previous outfit without moving playhead or selection', () => {
    const project = wardrobes();
    const session = Session.create(project, { playhead: 7, selection: 'stage/inst-a' });
    const baseRevision = session.revision;
    session.beginWardrobe('stage/inst-a');
    session.equip('back-hair', 'hair.back.a');
    session.commitWardrobe();
    assert.equal(session.revision, baseRevision + 1);
    const previousOutfit = session.outfit('stage/inst-a');
    const previousData = session.project().data;

    session.beginWardrobe('stage/inst-a');
    session.equip('hat', 'hat.a');
    session.unequip('back-hair');
    const cancelled = session.cancelWardrobe();
    assert.deepEqual(cancelled, previousOutfit);
    assert.equal(session.pending, false);
    assert.equal(session.revision, baseRevision + 1);
    assert.equal(session.playhead, 7);
    assert.equal(session.selection, 'stage/inst-a');
    assert.deepEqual(session.project().data, previousData);

    session.beginWardrobe('stage/inst-a');
    session.equip('hat', 'hat.a');
    const external = session.project();
    external.addLabel('stage', { name: 'external-edit', frame: 0 });
    assert.equal(external.revision, baseRevision + 2);
    session.setProject(external);
    assert.throws(() => session.commitWardrobe(), /stale_revision/, 'a stale base is refused');
    assert.equal(session.pending, false, 'stale commit rolls the pending transaction back');
    assert.equal(session.revision, baseRevision + 2);
    assert.equal(session.playhead, 7);
    assert.equal(session.selection, 'stage/inst-a');
    assert.deepEqual(session.outfit('stage/inst-a'), previousOutfit);
});

test('one instance outfit change leaves another shared instance unchanged', () => {
    const project = wardrobes();
    const roleBefore = project.data.components.find((component) => component.id === 'role');
    const bBefore = project.frameTable(0).layers.filter((layer) => layer.instancePath === 'stage/inst-b');
    const session = Session.create(project);
    session.beginWardrobe('stage/inst-a');
    session.equip('held-item', 'item.sword');
    session.equip('hat', 'hat.a');
    session.commitWardrobe();

    assert.deepEqual(
        session.project().data.components.find((component) => component.id === 'role'),
        roleBefore,
    );
    const table = session.project().frameTable(0);
    assert.deepEqual(
        table.layers.filter((layer) => layer.instancePath === 'stage/inst-b'),
        bBefore,
        'instance B keeps its inherited draw list',
    );
    assert.deepEqual(session.outfit('stage/inst-b').assignments, {});
    assert.equal(session.outfit('stage/inst-b').effective['held-item'], null);
    assert.equal(session.outfit('stage/inst-a').effective['held-item'], 'item.sword');

    const reopened = Project.open(session.project().save());
    assert.deepEqual(reopened.frameTable(0), table);
});

test('rigid held item follows its slot transform as one rigid frame', () => {
    const project = wardrobes({ slotTransforms: { 'held-item': { x: 30, y: 10, rotation: 90 } } });
    const session = Session.create(project);
    session.beginWardrobe('stage/inst-a');
    session.equip('back-hair', 'hair.back.a');
    session.equip('front-hair', 'hair.front.default');
    session.equip('hat', 'hat.a');
    session.equip('held-item', 'item.sword');
    session.commitWardrobe();

    const table = session.project().frameTable(0);
    const held = table.layers.find((layer) => layer.instancePath === 'stage/inst-a' && layer.slot === 'held-item');
    assert.ok(held, 'held item layer is present');
    assert.equal(held.item, 'item.sword');
    const expected = [0, 1, -1, 0, 40, 18];
    expected.forEach((value, index) => {
        assert.ok(Math.abs(held.matrix[index] - value) < 1e-4, `matrix component ${index}: ${held.matrix[index]} vs ${value}`);
    });
    assert.ok(Math.abs(held.rotation - 90) < 1e-4, 'rotation follows the slot');
    assert.ok(Math.abs(held.scale - 1) < 1e-4);

    const apply = (matrix, [x, y]) => [matrix[0] * x + matrix[2] * y + matrix[4], matrix[1] * x + matrix[3] * y + matrix[5]];
    assert.deepEqual(
        apply(held.matrix, [2, 0]).map((value) => Math.round(value * 1000) / 1000),
        [40, 20],
        'the pivot lands on the slot attach point plus instance translation',
    );
    assert.deepEqual(
        apply(held.matrix, [3, 0]).map((value) => Math.round(value * 1000) / 1000),
        [40, 21],
        'local +X rotates to world +Y',
    );
    assert.deepEqual(
        apply(held.matrix, [2, 1]).map((value) => Math.round(value * 1000) / 1000),
        [39, 20],
        'local +Y rotates to world -X',
    );

    const order = table.layers
        .filter((layer) => layer.instancePath === 'stage/inst-a')
        .map((layer) => layer.layer);
    assert.deepEqual(order, ['slot:back-hair', 'body-layer', 'slot:front-hair', 'slot:hat', 'slot:held-item']);
    assert.deepEqual(session.project().renderPng(0), Project.open(session.project().save()).renderPng(0));
});
