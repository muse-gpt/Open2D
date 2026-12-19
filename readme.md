# Open2D

Build, edit and ship two-dimensional animation stages with nested components, skeleton wardrobe outfits, boneless parametric faces, interval draw order and an embeddable runtime.

Open2D keeps one stage model for authoring and playback. A project stores its canvas, frame rate and duration, reusable component definitions, layered exposures, nested instances, tween tracks, masks, draw-order constraints, skeletons, garment pieces, parametric key shapes and hand-fix strokes. Publishing packs the actual action range into a self-contained runtime package that plays without the editor project.

![Deterministic frame table](https://img.shields.io/badge/frames-hand--checked%20table-0f9d58) ![Skeleton wardrobe](https://img.shields.io/badge/wardrobe-multi--piece%20outfits-2f6fed) ![Editor-free runtime](https://img.shields.io/badge/runtime-editor--free-8e44ad)

## 🚀 Quick start

Create a stage, inspect a hand-checked frame table and render a frame to PNG.

```ts
import { Project } from '@wae/open-2d';

const project = Project.create({ name: 'Spot', width: 320, height: 180, fps: 24, durationFrames: 48 });
project.addElement('stage', {
    kind: 'vector',
    id: 'card',
    shape: { kind: 'rect', x: 16, y: 12, width: 96, height: 64 },
    fill: [240, 80, 64, 255],
});
project.addLayer('stage', { id: 'card-layer', name: 'Card', order: 10, frames: ['card'] });

const frame = project.frameTable(0);
console.log(frame.layers.map((layer) => layer.key), frame.seconds);
const png = project.renderPng(0);
console.log(png.length, png[0], png[1], png[2], png[3]);
```

Validate an action range and embed the published package in a host without the editor project.

```ts
import { Runtime } from '@wae/open-2d';

const report = project.validatePublish({ startFrame: 0, endFrame: 48 });
console.log(report.framesChecked, report.requiredCapabilities, report.losses);

const runtime = Runtime.fromPackage(JSON.stringify(report.package));
runtime.advance(12);
runtime.equipOutfit('stage/inst-a', 'top', 'outfit.wide');
runtime.setParameter('stage/inst-a', 'blink', 1);
const table = runtime.evaluate(12);
console.log(table.layers.map((layer) => layer.path), table.attachPoints.length);
runtime.destroy();
```

Edit a wardrobe switch on the timeline, undo it as one transaction and inspect hand-fix invalidation.

```ts
import { Session } from '@wae/open-2d';

const session = Session.create(project, { playhead: 137, selection: 'stage/inst-a' });
session.beginWardrobe('stage/inst-a');
session.equipAt(137, 'top', 'outfit.wide');
session.commitWardrobe();
const fixReport = session.handFixReport('stage/inst-a', 'cuff-fix');
console.log(fixReport.validRanges, fixReport.invalidRanges);
session.undo();
console.log(session.canUndo, session.canRedo);
```

## 🧭 How it fits together

```mermaid
flowchart LR
    Author[Project authoring] --> Session[Session transactions and undo]
    Author --> Eval[Frame table evaluation]
    Session --> Author
    Author --> Validate[Publish validation]
    Validate --> Package[Runtime package]
    Package --> Runtime[Embedded runtime instances]
    Runtime --> Events[Events, clicks, outfits and parameters]
    Eval --> Render[RGBA frames and PNG output]
    Runtime --> Render
    Runtime --> Events
```

Evaluation is deterministic and side-effect free. Runtime playback separates forward advancement from sampling: scrubbing, seeking, rewinding and offline rendering never emit events or touch external state. Two instances can share one published package while keeping independent cursors, event logs, outfit overrides and parameters, and destroying one instance leaves the others and the shared package usable.

## 🧩 What is inside

- **Stage and components** — canvases, frame rates, durations, nested instances, local time offsets, per-instance overrides, exposure tables, tweens, labels, events and hit regions.
- **Time mapping** — rational parent-to-child frame mapping, twos or ones exposure tables, loop seams and explicit first-frame rules.
- **Skeletons** — bone hierarchies, rest and pose transforms, attach points, linear blend skinning, mirroring, weight locks, analytic two-bone IK with residual and limit reporting, and invalid-input rejection.
- **Wardrobe** — slots for hair, hats, held items, tops, bottoms, gloves and shoes; multi-piece garments bound to bones, attach points, weighted meshes or garment-owned local chains; pivots, masks and cancelable transactions.
- **Draw order and masks** — half-open interval constraints resolved per frame by topological sort with frame and cycle reporting, plus layer and piece masks.
- **Parametric faces** — boneless semantic parameters with ranges and neutral values, element key shapes, rotation nodes, local grid deformation, combined-angle corrections, per-view piece coverage, clamping diagnostics and single-transform neck attachment.
- **Hand fixes** — strokes bound to a garment item and frame range with exact valid and invalidated ranges after outfit switches.
- **Publishing and embedding** — action-range validation, required slot coverage, explicit baked-loss reports, capability and dependency checks, runtime outfit and parameter switching, and destroy-safe shared packages.

## ⛔ What it does NOT do

- It does not encode or decode video files, mix audio tracks, or replace a full compositing suite.
- It does not model three-dimensional characters or require a 3D application to play a runtime package.
- It does not load third-party proprietary project formats or execute their scripts.
- It does not emit events while scrubbing, rewinding, seeking, clicking or rendering offline frames.
- It does not invent missing art or coverage: missing view pieces, missing assets and uncovered required slots are reported instead of silently substituted.
