# Open2D

Build, edit and ship two-dimensional animation stages with nested components, reusable exposure tables, masks, hit regions and an embeddable runtime.

Open2D keeps one stage model for authoring and playback. Every project stores its canvas size, frame rate and duration, reusable component definitions, layered exposures, nested instances with independent local time offsets, tween tracks, masks, labels, events and hit regions. A published runtime package plays the same frames without the editor project.

![Zero dependency 2D stage](https://img.shields.io/badge/stage-2D%20native%20core-2f6fed) ![Deterministic frame table](https://img.shields.io/badge/frames-hand--checked%20table-0f9d58) ![Embeddable runtime](https://img.shields.io/badge/runtime-editor--free-8e44ad)

## 🚀 Quick start

Create a nested stage, inspect a frame table, and play it through a runtime package.

```ts
import { Project, Runtime } from '@wae/open-2d';

const project = Project.create({ name: 'Spot', width: 320, height: 180, fps: 24, durationFrames: 48 });
project.addElement('stage', {
    kind: 'vector',
    id: 'card',
    shape: { kind: 'rect', x: 16, y: 12, width: 96, height: 64 },
    fill: [240, 80, 64, 255],
});
project.addLayer('stage', { id: 'card-layer', name: 'Card', order: 10, frames: ['card'] });

const frame = project.frameTable(0);
console.log(frame.layers.map((layer) => layer.layerId));

const runtime = Runtime.fromProject(project);
runtime.advance(1);
```

Save and reopen a project, then render a frame to PNG.

```ts
import { Project } from '@wae/open-2d';

const saved = project.save();
const reopened = Project.open(saved);
const png = reopened.renderPng(0);
console.log(png.length, png[0], png[1], png[2], png[3]);
```

Drive interactive playback with events and hit regions.

```ts
const runtime = Runtime.fromProject(project);
const events = runtime.advance(2);
const hit = runtime.click(40, 30);
const frameAfterClick = runtime.frame;
console.log(events.length, hit.hit?.id, frameAfterClick);
```

## 🧭 How it fits together

```mermaid
flowchart LR
    Author[Project authoring] --> Table[Frame table evaluation]
    Author --> Save[Project JSON]
    Author --> Package[Runtime package]
    Table --> Render[CPU RGBA and PNG render]
    Package --> Runtime[Runtime playback]
    Runtime --> Events[Forward events and hit regions]
    Runtime --> Render
```

The editor project keeps revision numbers, reusable components and authoring metadata. Publishing strips editor-only state into a self-contained runtime package. Both paths share one evaluator, so a frame table sampled from a project and from its published package is identical.

## 🧩 What is inside

- **Stage and components** — canvases, frame rates, durations, nested component instances, local time offsets, overrides and exposure tables.
- **Time mapping** — rational frame mapping across different frame rates, loop seams and explicit first-frame rules.
- **Drawing** — vector shapes, bitmap assets, tweened transforms, masks, CPU rasterisation and PNG output.
- **Interaction** — labels, hit regions with click-to-jump actions, forward-only event delivery and side-effect-free scrubbing.
- **Wardrobe** — outfit slots for front hair, back hair, hats and rigid held items with pivots, slot transforms and cancelable transactions.

## ⛔ What it does NOT do

- It does not encode or decode video files, mix audio tracks, or replace a full compositing suite.
- It does not depend on a 3D modelling application or require an editor to play a runtime package.
- It does not load third-party proprietary project formats or their scripts.
- It does not emit events while scrubbing, rewinding, seeking or rendering offline frames.
