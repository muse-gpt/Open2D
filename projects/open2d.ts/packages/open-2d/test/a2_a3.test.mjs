/**
 * A2 / A3 acceptance through `@wae/open-2d`: correspondence inverse probes,
 * interval-aware draw-order analysis and the boneless path-driven registration
 * point. Mirrors the Rust fixtures in `correspondence_a2.rs` and `draworder_a3.rs`.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { analyzeDrawOrder, evaluatePathMotion, probeCorrespondence } from '../dist/index.js';

const close = (a, b) => Math.abs(a[0] - b[0]) < 1e-3 && Math.abs(a[1] - b[1]) < 1e-3;

// Final stage mesh matching the D1 fixture: rest quad 0..8, layer y=2, deformer x=12.
const deformedMesh = {
    vertices: [[12, 2], [20, 2], [12, 10], [20, 10]],
    uvs: [[0, 0], [1, 0], [0, 1], [1, 1]],
    triangles: [[0, 1, 2], [2, 1, 3]],
};

test('stage-fixed probe hits inside the authored box and misses outside', () => {
    const hit = probeCorrespondence({
        mode: 'stage-fixed',
        point: [1.5, 5.5],
        frame: 0,
        elementBox: [0, 0, 8, 8],
        clipBox: [0, 0, 8, 8],
    });
    assert.equal(hit.status, 'hit');
    assert.ok(close(hit.source, [1.5, 5.5]));

    const miss = probeCorrespondence({
        mode: 'stage-fixed',
        point: [20, 5.5],
        frame: 0,
        elementBox: [0, 0, 8, 8],
        clipBox: [0, 0, 8, 8],
    });
    assert.equal(miss.status, 'miss');
    assert.equal(miss.source, null);
});

test('clip-following probe inverts to the source point and misses old and right points', () => {
    const hit = probeCorrespondence({
        mode: 'clip-following',
        point: [13.5, 5.5],
        frame: 0,
        elementBox: [0, 0, 8, 8],
        clipBox: [0, 0, 4, 8],
        mesh: deformedMesh,
    });
    assert.equal(hit.status, 'hit');
    assert.ok(close(hit.source, [1.5, 3.5]));
    assert.ok(hit.triangle !== null && hit.triangle !== undefined);

    const right = probeCorrespondence({
        mode: 'clip-following',
        point: [18.5, 5.5],
        frame: 0,
        elementBox: [0, 0, 8, 8],
        clipBox: [0, 0, 4, 8],
        mesh: deformedMesh,
    });
    assert.equal(right.status, 'miss');
    assert.equal(right.source, null);

    const old = probeCorrespondence({
        mode: 'clip-following',
        point: [1.5, 5.5],
        frame: 0,
        elementBox: [0, 0, 8, 8],
        clipBox: [0, 0, 4, 8],
        mesh: deformedMesh,
    });
    assert.equal(old.status, 'miss');
    assert.equal(old.source, null);
});

test('missing mapping is reported without a screen-coordinate fallback', () => {
    const result = probeCorrespondence({
        mode: 'clip-following',
        point: [13.5, 5.5],
        frame: 0,
        elementBox: [0, 0, 8, 8],
    });
    assert.equal(result.status, 'missing-mapping');
    assert.equal(result.source, null);
});

test('degenerate triangle is located separately and not misattributed', () => {
    const mesh = {
        vertices: [[0, 0], [4, 0], [0, 4], [6, 0]],
        uvs: [[0, 0], [1, 0], [0, 1], [0.75, 0]],
        triangles: [[0, 1, 2], [1, 3, 0]],
    };
    const inside = probeCorrespondence({
        mode: 'clip-following',
        point: [1, 1],
        frame: 0,
        elementBox: [0, 0, 8, 4],
        mesh,
    });
    assert.equal(inside.status, 'hit');

    const degenerate = probeCorrespondence({
        mode: 'clip-following',
        point: [5, 0],
        frame: 0,
        elementBox: [0, 0, 8, 4],
        mesh,
    });
    assert.equal(degenerate.status, 'degenerate');
    assert.equal(degenerate.source, null);
});

test('pending old sleeve is reported over [150, 154) without consulting the mapping', () => {
    for (const frame of [150, 151, 152, 153]) {
        const pending = probeCorrespondence({
            mode: 'clip-following',
            point: [13.5, 5.5],
            frame,
            elementBox: [0, 0, 8, 8],
            clipBox: [0, 0, 4, 8],
            pendingRange: [150, 154],
            mesh: deformedMesh,
        });
        assert.equal(pending.status, 'pending', `frame ${frame} pending`);
        assert.equal(pending.source, null);
    }
    const before = probeCorrespondence({
        mode: 'clip-following',
        point: [13.5, 5.5],
        frame: 149,
        elementBox: [0, 0, 8, 8],
        clipBox: [0, 0, 4, 8],
        mesh: deformedMesh,
    });
    assert.equal(before.status, 'hit');
    const after = probeCorrespondence({
        mode: 'clip-following',
        point: [13.5, 5.5],
        frame: 154,
        elementBox: [0, 0, 8, 8],
        clipBox: [0, 0, 4, 8],
        mesh: deformedMesh,
    });
    assert.equal(after.status, 'hit');
});

const nodes = [
    { key: 'A', baseOrder: 1, seq: 0 },
    { key: 'B', baseOrder: 2, seq: 1 },
    { key: 'C', baseOrder: 3, seq: 2 },
];
const constraints = [
    { id: 'a-after-b', before: 'B', after: 'A', start: 4, end: 9 },
    { id: 'b-after-c', before: 'C', after: 'B', start: 6, end: 12 },
    { id: 'c-after-a', before: 'A', after: 'C', start: 8, end: 10 },
];

test('draw-order analysis reports declared edges and the sole [8, 9) cycle', () => {
    const analysis = analyzeDrawOrder({ nodes, constraints, duration: 12 });
    assert.equal(analysis.edges.length, 3);
    assert.deepEqual(analysis.edges[0], { id: 'a-after-b', before: 'B', after: 'A', start: 4, end: 9 });
    assert.deepEqual(analysis.edges[1], { id: 'b-after-c', before: 'C', after: 'B', start: 6, end: 12 });
    assert.deepEqual(analysis.edges[2], { id: 'c-after-a', before: 'A', after: 'C', start: 8, end: 10 });
    assert.deepEqual(analysis.cyclicRanges, [[8, 9]]);
    assert.ok(analysis.resolvedRanges.some(([s, e]) => s === 0 && e === 8));
    assert.ok(analysis.resolvedRanges.some(([s, e]) => s === 9 && e === 12));
});

test('cancelling the third edge resolves every frame', () => {
    const withoutThird = constraints.filter((edge) => edge.id !== 'c-after-a');
    const analysis = analyzeDrawOrder({ nodes, constraints: withoutThird, duration: 12 });
    assert.deepEqual(analysis.cyclicRanges, []);
    assert.equal(analysis.edges.length, 2);
});

test('path-driven point travels the polyline by arc length and reports degenerate paths', () => {
    const start = evaluatePathMotion({ points: [[0, 0], [10, 0]] }, 0);
    assert.deepEqual(start, { at: { position: [0, 0] } });
    const mid = evaluatePathMotion({ points: [[0, 0], [10, 0]] }, 0.5);
    assert.deepEqual(mid, { at: { position: [5, 0] } });
    const end = evaluatePathMotion({ points: [[0, 0], [10, 0]] }, 1);
    assert.deepEqual(end, { at: { position: [10, 0] } });

    assert.equal(evaluatePathMotion({ points: [[3, 3], [3, 3]] }, 0.5), 'degenerate');
    assert.equal(evaluatePathMotion({ points: [[3, 3]] }, 0.5), 'degenerate');
});
