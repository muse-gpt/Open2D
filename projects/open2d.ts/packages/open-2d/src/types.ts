/**
 * Wire types shared by the Open2D project and runtime surfaces.
 */

export type Rgba = [number, number, number, number];

export interface Transform {
    x: number;
    y: number;
    rotation: number;
    scale: number;
}

export type TransformInput = Partial<Transform>;

export interface TweenKey {
    frame: number;
    transform?: TransformInput;
}

export interface Tween {
    keys: TweenKey[];
}

export type VectorShape =
    | { kind: 'rect'; x?: number; y?: number; width: number; height: number }
    | { kind: 'circle'; cx: number; cy: number; radius: number }
    | { kind: 'polygon'; points: [number, number][] };

export type Mask =
    | { kind: 'rect'; x: number; y: number; width: number; height: number }
    | { kind: 'ellipse'; cx: number; cy: number; radiusX: number; radiusY: number }
    | { kind: 'polygon'; points: [number, number][] };

export interface Stroke {
    color: Rgba;
    width: number;
}

export type WardrobeSlot = 'back-hair' | 'front-hair' | 'hat' | 'held-item';

export interface WardrobeState {
    assignments: Partial<Record<WardrobeSlot, string | null>>;
}

export interface WardrobeSlotDef {
    slot: WardrobeSlot;
    order: number;
    transform?: TransformInput;
}

export interface WardrobeItem {
    id: string;
    slot: WardrobeSlot;
    element: Element;
    pivot?: [number, number];
    revision?: string;
}

export interface WardrobeCatalog {
    items: WardrobeItem[];
}

export interface InstanceOverride {
    layer: string;
    visible?: boolean;
    opacity?: number;
    fill?: Rgba;
}

export type Element =
    | { kind: 'vector'; id: string; shape: VectorShape; fill: Rgba; stroke?: Stroke | null }
    | { kind: 'bitmap'; id: string; asset: string; x?: number; y?: number; width: number; height: number }
    | {
          kind: 'instance';
          id: string;
          component: string;
          timeOffset?: number;
          transform?: TransformInput;
          overrides?: InstanceOverride[];
          wardrobe?: WardrobeState | null;
          slotTransforms?: Partial<Record<WardrobeSlot, TransformInput>>;
      };

export interface BitmapAsset {
    id: string;
    width: number;
    height: number;
    rgba: number[];
}

export interface Layer {
    id: string;
    name?: string;
    order?: number;
    frames?: Array<string | null>;
    transform?: TransformInput;
    opacity?: number;
    tween?: Tween | null;
    mask?: Mask | null;
    visible?: boolean;
}

export interface FrameLabel {
    name: string;
    frame: number;
}

export interface TimelineEvent {
    id: string;
    name: string;
    frame: number;
    payload?: unknown;
}

export interface Rect2 {
    x: number;
    y: number;
    width: number;
    height: number;
}

export type HitAction = { kind: 'jump'; frame?: number | null; label?: string | null };

export interface HitRegion {
    id: string;
    name?: string;
    rect: Rect2;
    action: HitAction;
}

export interface ComponentDef {
    id: string;
    name?: string;
    fps?: number;
    durationFrames: number;
    loops?: boolean;
    layers?: Layer[];
    elements?: Element[];
    labels?: FrameLabel[];
    events?: TimelineEvent[];
    hitRegions?: HitRegion[];
    wardrobeSlots?: WardrobeSlotDef[];
    defaultOutfit?: Partial<Record<WardrobeSlot, string | null>>;
}

export interface ProjectData {
    schema: string;
    revision: number;
    name: string;
    width: number;
    height: number;
    fps: number;
    durationFrames: number;
    loops: boolean;
    root: string;
    components: ComponentDef[];
    assets: BitmapAsset[];
    wardrobe: WardrobeCatalog;
}

export interface RuntimePackageData {
    schema: string;
    name: string;
    width: number;
    height: number;
    fps: number;
    durationFrames: number;
    loops: boolean;
    root: string;
    components: ComponentDef[];
    assets: BitmapAsset[];
    wardrobe: WardrobeCatalog;
}

export interface ProjectCreateOptions {
    name?: string;
    width: number;
    height: number;
    fps: number;
    durationFrames: number;
    loops?: boolean;
}

export interface ProjectSummary {
    name: string;
    revision: number;
    width: number;
    height: number;
    fps: number;
    durationFrames: number;
    loops: boolean;
    root: string;
    components: number;
    assets: number;
    layers: number;
    elements: number;
    labels: number;
    events: number;
    hitRegions: number;
    wardrobeItems: number;
}

export interface DrawLayer {
    path: string;
    component: string;
    layer: string;
    layerName: string;
    element: string;
    kind: 'vector' | 'bitmap';
    sourceFrame: number;
    matrix: [number, number, number, number, number, number];
    x: number;
    y: number;
    rotation: number;
    scale: number;
    opacity: number;
    mask: Mask | null;
    slot: WardrobeSlot | null;
    item: string | null;
    instancePath: string | null;
    fill: Rgba | null;
}

export interface FrameTable {
    frame: number;
    seconds: number;
    cycle: number;
    width: number;
    height: number;
    layers: DrawLayer[];
    labels: string[];
}

export interface HitResult {
    id: string;
    name: string;
    rect: Rect2;
    component: string;
    path: string;
    action: HitAction;
    targetFrame: number | null;
    label: string | null;
}

export interface EmittedEvent {
    id: string;
    name: string;
    frame: number;
    cycle: number;
    at: number;
    time: number;
    payload?: unknown;
}

export interface RuntimeStateData {
    cursor: number;
    emitted: [string, number][];
    log: EmittedEvent[];
}

export interface ClickResult {
    hit: HitResult | null;
    jumped: boolean;
    position: number;
    frame: number;
    cycle: number;
}

export interface RuntimeInfo {
    position: number;
    frame: number;
    cycle: number;
    log: EmittedEvent[];
}

export interface OutfitView {
    instance: string;
    assignments: Partial<Record<WardrobeSlot, string | null>>;
    effective: Partial<Record<WardrobeSlot, string | null>>;
}

export interface WardrobeTransaction {
    instance: string;
    baseRevision: number;
    previous: WardrobeState | null;
    draft: WardrobeState;
}

export interface SessionData {
    project: ProjectData;
    playhead: number;
    selection: string | null;
    pending: WardrobeTransaction | null;
}

export interface SessionInfo {
    playhead: number;
    selection: string | null;
    revision: number;
    pending: boolean;
}
