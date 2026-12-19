/**
 * Hand-fix disposition strategies and stroke state through the public SDK.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, Runtime, Session } from '../dist/index.js';

const YELLOW = [255, 255, 0, 255];
const rect = (id, width, height, fill) => ({
    kind: 'vector',
    id,
    shape: { kind: 'rect', x: 0, y: 0, width, height },
    fill,
});
const frames = (element) => Array(8).fill(element);

function buildProject(disposition) {
    const project = Project.create({ name: 'Fixes', width: 64, height: 64, fps: 24, durationFrames: 8 });
    const data = project.data;
    data.components.push({
        id: 'role',
        name: 'Role',
        fps: 24,
        durationFrames: 8,
        layers: [{ id: 'body-layer', order: 20, frames: frames('body') }],
        elements: [rect('body', 10, 20, [200, 200, 200, 255])],
        wardrobeSlots: [{ slot: 'top', order: 10, transform: { x: 4, y: 6 } }],
        defaultOutfit: { top: 'coat.short' },
        handFixes: [
            {
                id: 'cuff-fix',
                name: 'Cuff retouch',
                item: 'coat.short',
                disposition,
                start: 1,
                end: 6,
                points: [[8, 2], [18, 2]],
                color: YELLOW,
                width: 2,
            },
        ],
    });
    data.wardrobe.items = [
        { id: 'coat.short', slot: 'top', element: rect('short', 20, 20, [180, 90, 90, 255]), pivot: [0, 0], revision: '1' },
        { id: 'coat.wide', slot: 'top', element: rect('wide', 24, 24, [90, 90, 180, 255]), pivot: [0, 0], revision: '1' },
    ];
    const stage = data.components.find((component) => component.id === 'stage');
    stage.elements.push({ kind: 'instance', id: 'inst-a', component: 'role', transform: { x: 10, y: 10 } });
    stage.layers = [{ id: 'layer-a', order: 10, frames: frames('inst-a') }];
    return Project.fromData(data);
}

const wideOverride = { outfits: { 'stage/inst-a': { top: 'coat.wide' } } };

test('pending hand-fix reports valid/pending ranges and never sticks to a swapped coat', () => {
    const project = buildProject({ kind: 'pending' });
    const table = project.frameTable(2);
    const fix = table.fixes.find((entry) => entry.id === 'cuff-fix');
    assert.equal(fix.valid, true);
    assert.equal(fix.pending, false);
    assert.equal(fix.disposition, 'pending');
    assert.equal(fix.targetItem, 'coat.short');
    assert.deepEqual(fix.points, [[8, 2], [18, 2]]);
    assert.deepEqual(fix.matrix, [1, 0, 0, 1, 14, 16]);
    assert.equal(table.fixes.length, 1);
    assert.equal(project.frameTable(0).fixes.length, 0, 'before start frame');
    assert.equal(project.frameTable(6).fixes.length, 0, 'half-open end frame');

    const wide = project.frameTable(2, wideOverride).fixes.find((entry) => entry.id === 'cuff-fix');
    assert.equal(wide.valid, false);
    assert.equal(wide.pending, true);
    assert.equal(wide.targetItem, 'coat.short');
    assert.equal(wide.matrix, null);

    const runtime = project.publish();
    assert.equal(runtime.schema, 'open-2d.runtime/v0');

    const plainPng = project.renderPng(2);
    const widePng = project.renderPng(2, wideOverride);
    assert.notDeepEqual(plainPng, widePng, 'override changes PNG bytes');
    const player = Runtime.fromProject(project);
    player.equipOutfit('stage/inst-a', 'top', 'coat.wide');
    assert.deepEqual(player.renderPng(2), widePng, 'runtime render carries its own outfit state');
    player.destroy();
    assert.throws(() => player.renderPng(2), /destroyed/);
});

test('wardrobe preview returns replacements, affected frames and fix reports without committing', () => {
    const project = buildProject({ kind: 'pending' });
    const session = Session.create(project, { playhead: 0, selection: 'stage/inst-a' });
    session.beginWardrobe('stage/inst-a');
    session.equipAt(3, 'top', 'coat.wide');
    const preview = session.previewWardrobe();
    assert.deepEqual(preview.replacements, [
        { slot: 'top', before: 'coat.short', after: 'coat.wide', frames: [3, 8] },
    ]);
    assert.deepEqual(preview.affectedFrames, [[3, 8]]);
    assert.equal(preview.fixReports.length, 1);
    const fix = preview.fixReports[0];
    assert.equal(fix.fix, 'cuff-fix');
    assert.deepEqual(fix.validRanges, [[1, 3]]);
    assert.deepEqual(fix.invalidRanges, [[3, 6]]);
    assert.deepEqual(fix.pendingRanges, [[3, 6]]);
    assert.equal(fix.pending, true);
    assert.deepEqual(preview.issues, []);
    assert.equal(session.info().revision, 0, 'preview does not bump revision');
    assert.equal(session.info().pending, true, 'transaction stays pending');
    session.cancelWardrobe();
    assert.equal(session.info().pending, false);
});

test('original-only, rebind, redraw and cancel resolve their own draw and pending state', () => {
    const expectations = [
        [{ kind: 'original-only' }, true, false, false, 'original-only'],
        [{ kind: 'rebind', item: 'coat.wide' }, false, true, false, 'rebind'],
        [{ kind: 'redraw' }, false, false, true, 'redraw'],
        [{ kind: 'cancel' }, false, false, false, 'cancel'],
    ];
    for (const [disposition, shortDraws, wideDraws, widePending, label] of expectations) {
        const project = buildProject(disposition);
        const short = project.frameTable(2).fixes.find((entry) => entry.id === 'cuff-fix');
        const wide = project.frameTable(2, wideOverride).fixes.find((entry) => entry.id === 'cuff-fix');
        assert.equal(short.valid, shortDraws, `${label} short`);
        assert.equal(wide.valid, wideDraws, `${label} wide`);
        assert.equal(wide.disposition, label);
        assert.equal(wide.pending, widePending, `${label} pending`);
        if (label === 'rebind') {
            assert.equal(wide.targetItem, 'coat.wide');
            assert.deepEqual(wide.matrix, [1, 0, 0, 1, 14, 16]);
        }
    }
});
