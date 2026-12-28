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

export interface MeshVertex {
    rest: [number, number];
    uv: [number, number];
}

export interface MeshDef {
    vertices: MeshVertex[];
    triangles?: [number, number, number][];
}

/** One FFD (free-form deform) vertex offset keyframe, offsets are relative to the rest mesh. */
export interface MeshDeformKey {
    frame: number;
    offsets: [number, number][];
}

export type LayerDeformer =
    | { kind: 'mesh'; mesh: MeshDef }
    | { kind: 'deform'; keys: MeshDeformKey[] }
    | { kind: 'skin'; weights?: BoneWeight[][] }
    | { kind: 'parametric'; grid?: boolean; nodes?: string[] }
    | { kind: 'transform'; transform?: TransformInput; pivot?: [number, number] };

/** Per-frame slot opacity override (`0..=1`), holds until the next key. */
export interface OpacityKey {
    frame: number;
    opacity: number;
}

/** Per-frame layer draw order, holds until the next key. */
export interface OrderKey {
    frame: number;
    order: number;
}

/** Per-frame RGB multiply tint (`1` leaves the layer unchanged), holds until the next key. */
export interface TintKey {
    frame: number;
    tint: [number, number, number];
}

/** Per-frame two-color dark endpoint (`0` leaves the light multiply unchanged), holds until the next key. */
export interface DarkKey {
    frame: number;
    dark: [number, number, number];
}

export type WardrobeSlot =
    | 'back-hair'
    | 'front-hair'
    | 'hat'
    | 'held-item'
    | 'top'
    | 'bottom'
    | 'gloves'
    | 'shoes';

export interface OutfitKey {
    frame: number;
    end?: number | null;
    assignments: Partial<Record<WardrobeSlot, string | null>>;
}

export interface WardrobeState {
    assignments: Partial<Record<WardrobeSlot, string | null>>;
    keys?: OutfitKey[];
}

export interface WardrobeSlotDef {
    slot: WardrobeSlot;
    order: number;
    transform?: TransformInput;
}

export type AffineTuple = [number, number, number, number, number, number];

export interface BoneDef {
    id: string;
    parent?: string | null;
    rest?: TransformInput;
    pivot?: [number, number];
    /** Exact rest local affine `[a, b, c, d, tx, ty]` used when uniform `Transform` cannot represent the bone (non-uniform/reflected scale, shear, constraint offsets). */
    restAffine?: AffineTuple | null;
}

export interface AttachPointDef {
    id: string;
    bone: string;
    local?: [number, number];
}

export interface SkeletonPoseKey {
    frame: number;
    name?: string | null;
    locals?: Record<string, TransformInput>;
    /** Exact local affine overrides per bone id for bones whose local matrix is not an approximate uniform Transform. */
    localAffines?: Record<string, AffineTuple>;
}

export interface BoneWeight {
    bone: string;
    weight: number;
}

export interface WeightedVertex {
    id: string;
    rest: [number, number];
    weights?: BoneWeight[];
    locked?: boolean;
}

export interface WeightTable {
    vertices?: WeightedVertex[];
}

export interface SkeletonDef {
    bones: BoneDef[];
    attachPoints?: AttachPointDef[];
    poseKeys?: SkeletonPoseKey[];
    weights?: WeightTable | null;
}

export type SecondaryDriver = 'parent-rotation' | 'parent-x' | 'parent-y';

export interface SecondaryTrack {
    id: string;
    bone: string;
    driver?: SecondaryDriver;
    driverBone?: string | null;
    delay?: number;
    damping?: number;
    gain?: number;
    offset?: number;
    limits?: [number, number] | null;
    enabled?: boolean;
}

export interface SecondaryCheckpoint {
    frame: number;
    angles?: Record<string, number>;
}

export interface ResolvedSecondary {
    id: string;
    instance: string;
    bone: string;
    driver: SecondaryDriver;
    driverValue: number;
    target: number;
    angle: number;
    enabled: boolean;
}

export interface ParameterDef {
    id: string;
    min: number;
    max: number;
    neutral: number;
}

export interface ViewPiece {
    layer: string;
    element: string;
    parameter: string;
}

export interface ParametricViewDef {
    id: string;
    parameter?: string;
    min?: number;
    max?: number;
    frames?: [number, number] | null;
    required?: ViewPiece[];
}

export interface ParametricElementKey {
    parameter: string;
    value: number;
    element: string;
    view?: string | null;
}

export interface ParametricNodeKey {
    parameter: string;
    value: number;
    rotation: number;
    offset?: [number, number];
    view?: string | null;
}

export interface ParametricRotationNode {
    id: string;
    pivot: [number, number];
    keys?: ParametricNodeKey[];
}

export interface ParametricGridDef {
    rest: [number, number][];
}

export interface ParametricGridKey {
    parameter: string;
    value: number;
    offsets: [number, number][];
    view?: string | null;
}

export interface ParametricLayerDef {
    layer: string;
    views?: string[];
    elements?: ParametricElementKey[];
    nodes?: ParametricRotationNode[];
    grid?: ParametricGridDef | null;
    gridKeys?: ParametricGridKey[];
}

export interface ParametricNodeCorrection {
    node: string;
    rotation?: number;
    offset?: [number, number];
}

export interface ParametricCorrectionPose {
    at?: Record<string, number>;
    nodes?: ParametricNodeCorrection[];
    gridOffsets?: [number, number][];
}

export interface ParametricCorrection {
    id: string;
    at?: Record<string, number>;
    layer: string;
    element?: string | null;
    nodes?: ParametricNodeCorrection[];
    gridOffsets?: [number, number][];
    view?: string | null;
    region?: Record<string, [number, number]>;
    poses?: ParametricCorrectionPose[];
}

export interface ParameterTrackKey {
    frame: number;
    value: number;
}

export interface ParameterTrack {
    parameter: string;
    interpolation?: 'linear' | 'step';
    keys: ParameterTrackKey[];
}

export interface ParametricDef {
    parameters: ParameterDef[];
    views?: ParametricViewDef[];
    layers?: ParametricLayerDef[];
    corrections?: ParametricCorrection[];
    tracks?: ParameterTrack[];
}

export type LayerBinding = { kind: 'bone'; bone: string } | { kind: 'attach'; point: string };

export type PieceBinding =
    | { kind: 'rigid'; bone: string }
    | { kind: 'attach'; point: string }
    | { kind: 'local-bone'; bone: string }
    | { kind: 'weighted'; vertices: WeightedVertex[] };

export interface GarmentPiece {
    slot: string;
    element: Element;
    binding: PieceBinding;
    transform?: TransformInput;
    order?: number | null;
    mask?: Mask | null;
}

export interface LocalBoneDef {
    id: string;
    parent: string;
    rest?: TransformInput;
    pivot?: [number, number];
}

export interface DrawSlotDef {
    id: string;
    order: number;
    required?: boolean;
}

export interface DrawOrderConstraint {
    id: string;
    before: string;
    after: string;
    start?: number;
    end?: number | null;
}

export interface InstanceAttachment {
    bone?: string | null;
    point?: string | null;
    offset?: [number, number];
}

export type FixDisposition =
    | { kind: 'pending' }
    | { kind: 'original-only' }
    | { kind: 'redraw' }
    | { kind: 'cancel' }
    | { kind: 'rebind'; item: string; piece?: string | null };

export interface HandFix {
    id: string;
    name?: string;
    item: string;
    disposition?: FixDisposition;
    piece?: string | null;
    start: number;
    end: number;
    points?: [number, number][];
    color?: Rgba;
    width?: number;
}

export interface WardrobePreviewChange {
    slot: WardrobeSlot;
    before: string | null;
    after: string | null;
    frames: [number, number];
}

export interface WardrobePreviewIssue {
    code: string;
    message: string;
    ranges: [number, number][];
}

export interface WardrobePreview {
    instance: string;
    replacements: WardrobePreviewChange[];
    affectedFrames: [number, number][];
    fixReports: FixReport[];
    issues: WardrobePreviewIssue[];
}

export interface FixReport {
    fix: string;
    instance: string;
    item: string;
    targetItem: string;
    targetPiece?: string | null;
    disposition: string;
    pending: boolean;
    frameRange: [number, number];
    validRanges: [number, number][];
    invalidRanges: [number, number][];
    pendingRanges: [number, number][];
}

export interface WardrobeItem {
    id: string;
    slot: WardrobeSlot;
    element?: Element | null;
    pieces?: GarmentPiece[];
    localBones?: LocalBoneDef[];
    attachPoints?: AttachPointDef[];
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
          parameters?: Record<string, number>;
          attachment?: InstanceAttachment | null;
      };

export interface BitmapAsset {
    id: string;
    width: number;
    height: number;
    rgba: number[];
}

/** Layer compositing blend modes supported by the CPU renderer. */
export type LayerBlend = 'normal' | 'add' | 'multiply' | 'screen';

/** Coordinate space of a layer mask (stage keeps polygon points in final stage pixels). */
export type MaskSpace = 'layer' | 'stage';

/** Per-frame stage-space polygon mask key; holds until the next key. */
export interface MaskKey {
    frame: number;
    points: [number, number][];
}

export interface Layer {
    id: string;
    name?: string;
    order?: number;
    frames?: Array<string | null>;
    transform?: TransformInput;
    opacity?: number;
    /** Per-frame opacity track; when present the sampled value replaces `opacity`. */
    opacityKeys?: OpacityKey[];
    /** Layer blend mode; `add` accumulates light, `multiply`/`screen` use canvas blend formulas. */
    blend?: LayerBlend;
    /** Per-frame draw order track; when present the sampled value replaces `order`. */
    orderKeys?: OrderKey[];
    /** Static RGB multiply tint (`1` leaves the layer unchanged). */
    tint?: [number, number, number];
    /** Per-frame RGB tint track; when present the sampled value replaces `tint`. */
    tintKeys?: TintKey[];
    /** Static two-color dark endpoint; combined as `tex * light + (1 - tex) * dark`. */
    dark?: [number, number, number];
    /** Per-frame dark endpoint track; when present the sampled value replaces `dark`. */
    darkKeys?: DarkKey[];
    tween?: Tween | null;
    mask?: Mask | null;
    /** Mask coordinate space; defaults to layer. */
    maskSpace?: MaskSpace;
    /** Per-frame stage-space polygon mask track; when present the sampled polygon replaces mask. */
    maskKeys?: MaskKey[];
    binding?: LayerBinding | null;
    /** Optional named skin variant; tagged layers draw only while the active skin matches. */
    skin?: string | null;
    visible?: boolean;
    deformers?: LayerDeformer[];
    secondary?: boolean;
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
    skeleton?: SkeletonDef | null;
    drawSlots?: DrawSlotDef[];
    drawOrder?: DrawOrderConstraint[];
    parametric?: ParametricDef | null;
    handFixes?: HandFix[];
    secondary?: SecondaryTrack[];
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
    actionRange?: [number, number] | null;
    requiredCapabilities?: string[];
}

export interface PublishOptions {
    startFrame: number;
    endFrame: number;
}

export interface PublishLoss {
    kind: string;
    message: string;
    frames?: [number, number] | null;
    ranges: [number, number][];
    instance?: string | null;
    item?: string | null;
    fix?: string | null;
}

export interface PublishReport {
    package: RuntimePackageData;
    actionRange: [number, number];
    framesChecked: number;
    losses: PublishLoss[];
    requiredCapabilities: string[];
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

export interface ResolvedNode {
    id: string;
    pivot: [number, number];
    rotation: number;
    offset: [number, number];
    localMatrix: [number, number, number, number, number, number];
    matrix: [number, number, number, number, number, number];
}

export interface ResolvedUvMesh {
    vertices: [number, number][];
    uvs: [number, number][];
    triangles: [number, number, number][];
}

export interface DrawLayer {
    path: string;
    key: string;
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
    blend: LayerBlend;
    tint: [number, number, number];
    mask: Mask | null;
    maskSpace: MaskSpace;
    slot: WardrobeSlot | null;
    item: string | null;
    instancePath: string | null;
    fill: Rgba | null;
    nodes: ResolvedNode[];
    mesh: [number, number][] | null;
    uvMesh?: ResolvedUvMesh | null;
}

export interface TransformData {
    x: number;
    y: number;
    rotation: number;
    scale: number;
}

export interface EvaluatedBone {
    id: string;
    parent: string | null;
    local: TransformData;
    world: [number, number, number, number, number, number];
    art: [number, number, number, number, number, number];
    pivot: [number, number];
}

export interface ResolvedPose {
    instance: string;
    component: string;
    frame: number;
    pose: string | null;
    poseFrame: number | null;
    bones: EvaluatedBone[];
}

export interface ResolvedAttachPoint {
    id: string;
    instance: string;
    item: string | null;
    bone: string;
    position: [number, number];
    matrix: [number, number, number, number, number, number];
}

export interface ResolvedLocalBone {
    instance: string;
    item: string;
    id: string;
    parent: string;
    world: [number, number, number, number, number, number];
    art: [number, number, number, number, number, number];
}

export interface FrameDiagnostic {
    kind: string;
    instance: string;
    parameter: string | null;
    requested: number | null;
    clamped: number | null;
    message: string;
}

export interface ResolvedFix {
    id: string;
    instance: string;
    item: string;
    targetItem: string;
    targetPiece?: string | null;
    disposition: string;
    valid: boolean;
    pending: boolean;
    frame: number;
    reason: string | null;
    points?: [number, number][];
    color?: Rgba;
    width?: number;
    matrix?: [number, number, number, number, number, number] | null;
    drawPath?: string | null;
}

export interface FrameEvent {
    id: string;
    name: string;
    component: string;
    instance: string | null;
    frame: number;
    payload?: unknown;
}

export interface EvalOverrides {
    parameters?: Record<string, number>;
    instanceParameters?: Record<string, Record<string, number>>;
    outfits?: Record<string, Partial<Record<WardrobeSlot, string | null>>>;
    secondaryCheckpoints?: Record<string, SecondaryCheckpoint>;
    skins?: Record<string, string>;
}

export interface FrameTable {
    frame: number;
    seconds: number;
    cycle: number;
    width: number;
    height: number;
    layers: DrawLayer[];
    labels: string[];
    poses: ResolvedPose[];
    attachPoints: ResolvedAttachPoint[];
    localBones: ResolvedLocalBone[];
    diagnostics: FrameDiagnostic[];
    parameters: Record<string, Record<string, number>>;
    fixes: ResolvedFix[];
    events: FrameEvent[];
    views: Record<string, string>;
    secondary?: ResolvedSecondary[];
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
    instance?: string | null;
    cycle: number;
    at: number;
    time: number;
    payload?: unknown;
}

export interface RuntimeClipData {
    label: string;
    start: number;
    end: number;
}

export interface RuntimeStateData {
    cursor: number;
    emitted: [string, number][];
    log: EmittedEvent[];
    outfits?: Record<string, Partial<Record<WardrobeSlot, string | null>>>;
    parameters?: Record<string, Record<string, number>>;
    skins?: Record<string, string>;
    clip?: RuntimeClipData | null;
    destroyed?: boolean;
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
    outfits?: Record<string, Partial<Record<WardrobeSlot, string | null>>>;
    parameters?: Record<string, Record<string, number>>;
    skins?: Record<string, string>;
    clip?: RuntimeClipData | null;
    destroyed?: boolean;
}

export interface OutfitView {
    instance: string;
    assignments: Partial<Record<WardrobeSlot, string | null>>;
    effective: Partial<Record<WardrobeSlot, string | null>>;
    keys?: OutfitKey[];
}

/** Read scope separating the stored committed project from the pending draft. */
export type ReadScope = 'committed' | 'draft';

/** Where one per-slot frame-effective outfit value came from. */
export interface OutfitSlotSource {
    kind: 'default' | 'assignment' | 'key';
    frame?: number | null;
    end?: number | null;
    range?: [number, number] | null;
}

/** Base outfit versus the outfit parsed at one local frame, with sources and intervals. */
export interface FrameOutfitView {
    instance: string;
    rootFrame: number;
    localFrame: number;
    offset: number;
    base: Partial<Record<WardrobeSlot, string | null>>;
    frameEffective: Partial<Record<WardrobeSlot, string | null>>;
    sources: Partial<Record<WardrobeSlot, OutfitSlotSource>>;
    keys?: OutfitKey[];
}

/** One selectable element's wardrobe summary entry. */
export interface SelectionSlotEntry {
    slot: WardrobeSlot;
    order: number;
    item?: string | null;
}

/** One selectable element path with its role and wardrobe summary. */
export interface SelectionEntry {
    path: string;
    parentComponent: string;
    elementId: string;
    component?: string | null;
    isRole: boolean;
    slots: SelectionSlotEntry[];
}

export interface WardrobeTransaction {
    /** Monotonic token issued when the transaction began; stale tokens are rejected. */
    token?: number;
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
    undo?: ProjectData[];
    redo?: ProjectData[];
}

export interface SessionInfo {
    playhead: number;
    selection: string | null;
    revision: number;
    pending: boolean;
    canUndo?: boolean;
    canRedo?: boolean;
}

/**
 * Authoritative read ticket issued against one resident session generation.
 * Committed and draft reads carry independent tickets; a stale handle, old
 * generation, mismatched scope or revision is rejected with no side effect.
 */
export interface ObservationTicket {
    handle: number;
    generation: number;
    scope: ReadScope;
    revision: number;
    frame: number;
    playhead: number;
}

/** Per-slot source of a frame-effective value. */
export interface ExplainSlotSource {
    kind: string;
    frame?: number | null;
    end?: number | null;
    range?: [number, number] | null;
}

/** Explanation of one selected instance: source, time mapping, effective outfit and fixes. */
export interface ExplainSource {
    instance: string;
    component: string;
    rootFrame: number;
    localFrame: number;
    offset: number;
    base: Record<string, string | null>;
    frameEffective: Record<string, string | null>;
    sources: Record<string, ExplainSlotSource>;
    fixes: FixReport[];
}

/** One slot whose effective value changes over a half-open frame span. */
export interface PlanSlotChange {
    slot: WardrobeSlot;
    before: string | null;
    after: string | null;
    frames: [number, number];
}

/**
 * Structured impact report for a pending batch. References, recompute frames,
 * actual value changes and visible changes are reported as separate readings;
 * a reference count is never presented as a changed-image count.
 */
export interface PlanReport {
    instance: string;
    references: string[];
    recomputeFrames: [number, number][];
    changedValues: PlanSlotChange[];
    visibleChanges: [number, number][];
    blocked: WardrobePreviewIssue[];
}

/** Scope a single-exposure patch applies at. */
export type PatchScope = 'thisInstance' | 'thisExposure' | 'sharedBase' | 'allReferences';

/** One solid rectangle marker contributed by a patch. */
export interface PatchMarker {
    rect: [number, number, number, number];
    color: Rgba;
}

/** One slot value contributed by a patch over a half-open frame span. */
export interface PatchChange {
    instance: string;
    baseRef: string;
    marker: PatchMarker;
    frames: [number, number];
}

/**
 * Structured impact report for a pending patch batch. References, recompute
 * frames, actual value changes and visible changes are separate readings; a
 * reference count is never presented as a changed-image count.
 */
export interface PatchPlan {
    instance: string;
    baseRef: string;
    references: string[];
    recomputeFrames: [number, number][];
    changedValues: PatchChange[];
    visibleChanges: [number, number][];
    occupancy: Record<string, number[]>;
    blocked: WardrobePreviewIssue[];
}

/** Read-back explanation of a patch: source, shared base, time mapping and marker. */
export interface PatchExplain {
    instance: string;
    baseRef: string;
    rootFrame: number;
    localFrame: number;
    interval: [number, number];
    scope: PatchScope;
    marker: PatchMarker;
    frameSample: number;
}

/** One timeline event anchored at an absolute sample position. */
export interface TrackEvent {
    sample: number;
    label: string;
}

/** Audio track carrying absolute sample endpoints and events; splitting an exposure into a patch must not move these. */
export interface AudioTrack {
    sampleRate: number;
    fps: number;
    startSample: number;
    endSample: number;
    events: TrackEvent[];
}

/** Lightweight resident session identity returned by the resident store. */
export interface ResidentSessionInfo {
    handle: number;
    generation: number;
    revision: number;
    playhead: number;
    selection: string | null;
    pending: boolean;
    count: number;
    nextHandle: number;
}

/** Options for content-based third-party asset probing and native import. */
export interface ImportAssetOptions {
    /** Main file path on disk (companion resources resolved inside its directory, no traversal outside root). */
    path?: string;
    /** Logical name when passing in-memory bytes (also used for relative resource keys). */
    name?: string;
    /** Main file bytes in standard or URL-safe base64. */
    bytesBase64?: string;
    /** Optional in-memory companion resources (`relative/path` -> base64), consulted before the filesystem. */
    resourcesBase64?: Record<string, string>;
    /** Strict mode: missing required dependencies or unsupported target fails atomically (throws). */
    strict?: boolean;
    /** Explicit `.atlas` path for Spine imports. */
    atlasPath?: string;
    /** Spine animation name to bake onto the main component timeline (default: first animation). */
    animation?: string;
    /**
     * Spine: when `animation` is omitted, bake every animation clip into one component timeline,
     * concatenated in parsed skeleton order with `FrameLabel`s marking each clip; ignored when `animation` is set.
     */
    allAnimations?: boolean;
    /**
     * Spine: import only the skeleton's static setup pose as a single-frame component
     * (official setup-pose state); cannot be combined with `animation`, `allAnimations` or `durationFrames`.
     */
    setupPose?: boolean;
    /** Spine named skin to activate (default: the most complete skin by setup attachment coverage). */
    skin?: string;
    /** Spine named skins to bake as switchable layer variants (initial skin is `skin` or the first entry). */
    skins?: string[];
    /** Target frame rate override. */
    fps?: number;
    /** Target duration in frames override. */
    durationFrames?: number;
    /** Target canvas width override. */
    width?: number;
    /** Target canvas height override. */
    height?: number;
    /** Member path inside a `.zip` (or `.ora`) bundle to import as the main asset; auto-selected when omitted. */
    entry?: string;
}

/** Content-based probe result (never trusts filename extension). */
export interface ProbeReport {
    format: string;
    formatVersion: string;
    family: string;
    confident: boolean;
    detail: string;
}

/** One explicit loss, approximation or normalization applied during import. */
export interface ImportLoss {
    code: string;
    feature: string;
    source: string;
    detail: string;
}

/** Status of one F0–F5 acceptance level for this import. */
export interface LevelReport {
    level: 'F0' | 'F1' | 'F2' | 'F3' | 'F4' | 'F5' | string;
    status: 'achieved' | 'not-achieved' | string;
    note: string;
}

/** Dependency presence status for external files referenced by the source asset. */
export interface DependencyStatus {
    kind: string;
    path: string;
    status: string;
    detail: string;
}

/** Animation manifest entry discovered in the source asset. */
export interface AnimationInfo {
    name: string;
    durationSeconds: number;
    imported: boolean;
}

/** Structured report accompanying every native import. */
export interface ImportReport {
    format: string;
    formatVersion: string;
    achievedLevel: string;
    levels: LevelReport[];
    losses: ImportLoss[];
    sourceMap: Record<string, string>;
    dependencies: DependencyStatus[];
    animations: AnimationInfo[];
    layersCreated: number;
    parametersCreated: number;
    assetsCreated: number;
    verifiedRoundtrip: boolean;
    notes: string[];
}

