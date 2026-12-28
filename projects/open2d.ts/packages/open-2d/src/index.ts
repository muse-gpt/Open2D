/**
 * `@wae/open-2d` — two-dimensional animation stage, runtime playback, rendering
 * and paper-doll wardrobe outfits.
 */
import { native } from './native.js';
import type {
    BitmapAsset,
    ClickResult,
    ComponentDef,
    Element,
    EmittedEvent,
    EvalOverrides,
    ExplainSource,
    FixReport,
    FrameLabel,
    FrameOutfitView,
    FrameTable,
    HitRegion,
    HitResult,
    ImportAssetOptions,
    ImportReport,
    Layer,
    LayerDeformer,
    Mask,
    MeshDef,
    ObservationTicket,
    OutfitView,
    PlanReport,
    ProbeReport,
    AudioTrack,
    PatchExplain,
    PatchPlan,
    PatchScope,
    ProjectCreateOptions,
    ProjectData,
    ProjectSummary,
    PublishLoss,
    PublishOptions,
    PublishReport,
    ReadScope,
    ResidentSessionInfo,
    Rgba,
    RuntimeInfo,
    RuntimePackageData,
    RuntimeStateData,
    SecondaryTrack,
    SelectionEntry,
    SessionData,
    SessionInfo,
    TimelineEvent,
    Tween,
    WardrobeItem,
    WardrobePreview,
    WardrobeSlot,
    WardrobeSlotDef,
} from './types.js';

export type * from './types.js';
export { native } from './native.js';
export type { BuildInfo, NativeBinding } from './native.js';

function call<T>(request: Record<string, unknown>): T {
    return JSON.parse(native.command(JSON.stringify(request))) as T;
}

function clone<T>(value: T): T {
    return JSON.parse(JSON.stringify(value)) as T;
}

interface RenderAnswer {
    width: number;
    height: number;
    pngBase64: string;
}

function decodeRender(json: string): Uint8Array {
    const answer = JSON.parse(json) as RenderAnswer;
    return new Uint8Array(Buffer.from(answer.pngBase64, 'base64'));
}

function decodeBase64(text: string): Uint8Array {
    return new Uint8Array(Buffer.from(text, 'base64'));
}

/** Library version of the loaded native binding. */
export function version(): string {
    return call<{ version: string }>({ cmd: 'version' }).version;
}

/** Probes third-party asset bytes/path by content (magic bytes, JSON contract, binary header). */
export function probeAsset(options: ImportAssetOptions): ProbeReport {
    return call<{ probe: ProbeReport }>({ cmd: 'asset.probe', ...options }).probe;
}

/** An editable Open2D project. Every accepted edit bumps the revision. */
export class Project {
    private state: ProjectData;

    private constructor(data: ProjectData) {
        this.state = data;
    }

    /** Creates a fresh project with an empty root component. */
    static create(options: ProjectCreateOptions): Project {
        const result = call<{ project: ProjectData }>({ cmd: 'project.create', ...options });
        return new Project(result.project);
    }

    /** Opens a saved project JSON document. */
    static open(json: string): Project {
        const result = call<{ project: ProjectData; summary: ProjectSummary }>({ cmd: 'project.open', json });
        return new Project(result.project);
    }

    /**
     * Natively imports a third-party asset (PSD/PSB, Spine JSON/`.skel`/`.atlas`, Live2D JSON family)
     * into a fresh editable `Project` with an honest F0–F5 `ImportReport`. Formats are recognized by
     * content, never by extension alone. In `strict` mode missing required dependencies throw atomically.
     */
    static importAsset(options: ImportAssetOptions): { project: Project; report: ImportReport } {
        const result = call<{ project: ProjectData; report: ImportReport }>({ cmd: 'project.importAsset', ...options });
        return { project: new Project(result.project), report: result.report };
    }

    /** Re-validates a project data object as a fresh project instance. */
    static fromData(data: ProjectData): Project {
        return Project.open(JSON.stringify(data));
    }

    /** Current revision. */
    get revision(): number {
        return this.state.revision;
    }

    /** Stage width in pixels. */
    get width(): number {
        return this.state.width;
    }

    /** Stage height in pixels. */
    get height(): number {
        return this.state.height;
    }

    /** Root frame rate. */
    get fps(): number {
        return this.state.fps;
    }

    /** Root duration in frames. */
    get durationFrames(): number {
        return this.state.durationFrames;
    }

    /** Whether root playback loops. */
    get loops(): boolean {
        return this.state.loops;
    }

    /** A defensive copy of the project state. */
    get data(): ProjectData {
        return clone(this.state);
    }

    /** Serialized project JSON text. */
    save(): string {
        return call<{ json: string }>({ cmd: 'project.save', project: this.state }).json;
    }

    /** Summary counts of the current project revision. */
    summary(): ProjectSummary {
        return call<{ summary: ProjectSummary }>({ cmd: 'project.summary', project: this.state }).summary;
    }

    /** Publishes a self-contained runtime package without editor revision state. */
    publish(): RuntimePackageData {
        return call<{ package: RuntimePackageData }>({ cmd: 'project.publish', project: this.state }).package;
    }

    /** Validates the declared action range and publishes with explicit losses. */
    validatePublish(options: PublishOptions): PublishReport {
        return call<{ report: PublishReport }>({
            cmd: 'project.validatePublish',
            project: this.state,
            startFrame: options.startFrame,
            endFrame: options.endFrame,
        }).report;
    }

    private edit<T extends Record<string, unknown>>(cmd: string, fields: T): this {
        const result = call<{ project: ProjectData }>({ cmd, project: this.state, ...fields });
        this.state = result.project;
        return this;
    }

    /** Adds a reusable component definition. */
    addComponent(component: ComponentDef): this {
        return this.edit('project.addComponent', { component });
    }

    /** Adds a bitmap asset. */
    addAsset(asset: BitmapAsset): this {
        return this.edit('project.addAsset', { asset });
    }

    /** Adds a vector, bitmap or instance element to a component. */
    addElement(component: string, element: Element): this {
        return this.edit('project.addElement', { component, element });
    }

    /** Adds a layer to a component. */
    addLayer(component: string, layer: Layer): this {
        return this.edit('project.addLayer', { component, layer });
    }

    /** Assigns an element id (or empty frame) to one layer frame. */
    setLayerFrame(component: string, layer: string, frame: number, element: string | null): this {
        return this.edit('project.setLayerFrame', { component, layer, frame, element });
    }

    /** Sets or clears a layer tween. */
    setLayerTween(component: string, layer: string, tween: Tween | null): this {
        return this.edit('project.setLayerTween', { component, layer, tween });
    }

    /** Sets or clears a layer mask. */
    setLayerMask(component: string, layer: string, mask: Mask | null): this {
        return this.edit('project.setLayerMask', { component, layer, mask });
    }

    /** Replaces the ordered deformer stack of one layer. */
    setLayerDeformers(component: string, layer: string, deformers: LayerDeformer[]): this {
        return this.edit('project.setLayerDeformers', { component, layer, deformers });
    }

    /** Sets one bitmap UV mesh on a layer, clearing any deeper deformer stack. */
    setLayerMesh(component: string, layer: string, mesh: MeshDef | null): this {
        return this.edit('project.setLayerMesh', { component, layer, mesh });
    }

    /** Replaces the deterministic secondary-motion tracks of one component. */
    setSecondaryTracks(component: string, tracks: SecondaryTrack[]): this {
        return this.edit('project.setSecondaryTracks', { component, tracks });
    }

    /** Adds a frame label. */
    addLabel(component: string, label: FrameLabel): this {
        return this.edit('project.addLabel', { component, label });
    }

    /** Adds a timeline event. */
    addEvent(component: string, event: TimelineEvent): this {
        return this.edit('project.addEvent', { component, event });
    }

    /** Adds an interactive hit region. */
    addHitRegion(component: string, region: HitRegion): this {
        return this.edit('project.addHitRegion', { component, region });
    }

    /** Adds a wardrobe item to the project catalog. */
    addWardrobeItem(item: WardrobeItem): this {
        return this.edit('project.addWardrobeItem', { item });
    }

    /** Declares wardrobe slots and an optional default outfit on a component. */
    setWardrobeSlots(
        component: string,
        slots: WardrobeSlotDef[],
        defaultOutfit?: Partial<Record<WardrobeSlot, string | null>>,
    ): this {
        return this.edit('project.setWardrobeSlots', {
            component,
            slots,
            ...(defaultOutfit === undefined ? {} : { defaultOutfit }),
        });
    }

    /** Evaluates one root frame without mutating state, optionally with parameter or outfit overrides. */
    frameTable(frame: number, overrides?: EvalOverrides): FrameTable {
        return call<{ table: FrameTable }>({
            cmd: 'project.evaluate',
            project: this.state,
            frame,
            ...(overrides === undefined ? {} : { overrides }),
        }).table;
    }

    /** Hit tests one stage point at one root frame. */
    hitTest(frame: number, x: number, y: number, overrides?: EvalOverrides): HitResult | null {
        return call<{ hit: HitResult | null }>({
            cmd: 'project.hitTest',
            project: this.state,
            frame,
            x,
            y,
            ...(overrides === undefined ? {} : { overrides }),
        }).hit;
    }

    /** Renders one root frame to PNG bytes, optionally with parameter or outfit overrides. */
    renderPng(frame: number, overrides?: EvalOverrides): Uint8Array {
        return decodeRender(
            native.renderPng(JSON.stringify({ project: this.state, frame, ...(overrides === undefined ? {} : { overrides }) })),
        );
    }
}

/** A playable runtime instance over a published package. */
export class Runtime {
    private pkg: RuntimePackageData;
    private currentState: RuntimeStateData;

    private constructor(pkg: RuntimePackageData, state: RuntimeStateData) {
        this.pkg = pkg;
        this.currentState = state;
    }

    /** Loads a published runtime package; the editor project is not needed. */
    static fromPackage(pkg: RuntimePackageData | string): Runtime {
        const data = typeof pkg === 'string' ? (JSON.parse(pkg) as RuntimePackageData) : pkg;
        const state = call<{ state: RuntimeStateData }>({ cmd: 'runtime.create', package: data }).state;
        return new Runtime(data, state);
    }

    /** Publishes a project and loads the resulting package. */
    static fromProject(project: Project): Runtime {
        return Runtime.fromPackage(project.publish());
    }

    /** Defensive copy of the loaded package. */
    get package(): RuntimePackageData {
        return clone(this.pkg);
    }

    /** Defensive copy of the playback state. */
    get state(): RuntimeStateData {
        return clone(this.currentState);
    }

    /** Current runtime info: global cursor, local frame, cycle and event log. */
    info(): RuntimeInfo {
        return call<RuntimeInfo>({ cmd: 'runtime.info', package: this.pkg, state: this.currentState });
    }

    /** Global cursor position in root frames. */
    get position(): number {
        return this.info().position;
    }

    /** Root-local frame at the current cursor. */
    get frame(): number {
        return this.info().frame;
    }

    /** Loop cycle at the current cursor. */
    get cycle(): number {
        return this.info().cycle;
    }

    /** Ordered external event log since runtime creation. */
    get log(): EmittedEvent[] {
        return this.info().log;
    }

    /** Whether this runtime instance has been destroyed. */
    get destroyed(): boolean {
        return this.currentState.destroyed === true;
    }

    /** Evaluates one root frame purely with this instance's runtime outfit and parameter state. */
    evaluate(frame: number): FrameTable {
        return call<{ table: FrameTable }>({
            cmd: 'runtime.evaluate',
            package: this.pkg,
            state: this.currentState,
            frame,
        }).table;
    }

    /** Switches one outfit slot at runtime without resetting cursor, events or log. */
    equipOutfit(instance: string, slot: WardrobeSlot, item: string | null): this {
        const result = call<{ state: RuntimeStateData }>({
            cmd: 'runtime.equipOutfit',
            package: this.pkg,
            state: this.currentState,
            instance,
            slot,
            item,
        });
        this.currentState = result.state;
        return this;
    }

    /** Explicitly unequips one slot at runtime without resetting cursor, events or log. */
    unequipOutfit(instance: string, slot: WardrobeSlot): this {
        const result = call<{ state: RuntimeStateData }>({
            cmd: 'runtime.unequipOutfit',
            package: this.pkg,
            state: this.currentState,
            instance,
            slot,
        });
        this.currentState = result.state;
        return this;
    }

    /** Switches one named skin on a runtime instance without resetting cursor, events or log. */
    setSkin(instance: string, skin: string): this {
        const result = call<{ state: RuntimeStateData }>({
            cmd: 'runtime.setSkin',
            package: this.pkg,
            state: this.currentState,
            instance,
            skin,
        });
        this.currentState = result.state;
        return this;
    }

    /** Sets one parametric input at runtime without resetting cursor, events or log. */
    setParameter(instance: string, name: string, value: number): this {
        const result = call<{ state: RuntimeStateData }>({
            cmd: 'runtime.setParameter',
            package: this.pkg,
            state: this.currentState,
            instance,
            name,
            value,
        });
        this.currentState = result.state;
        return this;
    }

    /** Destroys this runtime instance. Other instances and the shared package stay usable. */
    destroy(): this {
        const result = call<{ state: RuntimeStateData }>({ cmd: 'runtime.destroy', state: this.currentState });
        this.currentState = result.state;
        return this;
    }

    /** Scrubs one frame without moving the cursor or emitting events. */
    scrub(frame: number): FrameTable {
        return call<{ table: FrameTable }>({ cmd: 'runtime.scrub', package: this.pkg, state: this.currentState, frame }).table;
    }

    /** Advances forward and returns events in `(last, now]`; backward movement is silent. */
    advance(to: number): EmittedEvent[] {
        const result = call<{ state: RuntimeStateData; events: EmittedEvent[] }>({
            cmd: 'runtime.advance',
            package: this.pkg,
            state: this.currentState,
            to,
        });
        this.currentState = result.state;
        return result.events;
    }

    /** Switches to looping one labeled clip range (`[label, next label)`), resetting cursor to the clip start. */
    playLabel(label: string): FrameTable {
        const result = call<{ state: RuntimeStateData; table: FrameTable }>({
            cmd: 'runtime.playLabel',
            package: this.pkg,
            state: this.currentState,
            label,
        });
        this.currentState = result.state;
        return result.table;
    }

    /** Stops labeled-clip looping without moving the cursor (full package timeline applies again). */
    clearClip(): FrameTable {
        const result = call<{ state: RuntimeStateData; table: FrameTable }>({
            cmd: 'runtime.clearClip',
            package: this.pkg,
            state: this.currentState,
        });
        this.currentState = result.state;
        return result.table;
    }

    /** Moves the cursor without emitting events. */
    seek(frame: number): FrameTable {
        const result = call<{ state: RuntimeStateData; table: FrameTable }>({
            cmd: 'runtime.seek',
            package: this.pkg,
            state: this.currentState,
            frame,
        });
        this.currentState = result.state;
        return result.table;
    }

    /** Hit tests one stage point at the current frame. */
    hitTest(x: number, y: number): HitResult | null {
        return call<{ hit: HitResult | null }>({ cmd: 'runtime.hitTest', package: this.pkg, state: this.currentState, x, y }).hit;
    }

    /** Clicks one stage point; jump regions move the cursor without emitting timeline events. */
    click(x: number, y: number): ClickResult {
        const result = call<{ state: RuntimeStateData; result: ClickResult }>({
            cmd: 'runtime.click',
            package: this.pkg,
            state: this.currentState,
            x,
            y,
        });
        this.currentState = result.state;
        return result.result;
    }

    /** Renders one frame of the package with this instance's runtime outfit and parameter state. */
    renderPng(frame: number = this.frame): Uint8Array {
        if (this.currentState.destroyed === true) {
            throw new Error('destroyed: runtime instance has been destroyed');
        }
        const overrides = {
            outfits: this.currentState.outfits ?? {},
            instanceParameters: this.currentState.parameters ?? {},
            skins: this.currentState.skins ?? {},
        };
        return decodeRender(native.renderPng(JSON.stringify({ package: this.pkg, frame, overrides })));
    }
}

/** Editor session state with playhead, selection and cancelable wardrobe work. */
export class Session {
    private state: SessionData;

    private constructor(state: SessionData) {
        this.state = state;
    }

    /** Creates a session around a project. */
    static create(project: Project, options: { playhead?: number; selection?: string | null } = {}): Session {
        const result = call<{ session: SessionData }>({
            cmd: 'session.create',
            project: project.data,
            playhead: options.playhead ?? 0,
            selection: options.selection ?? null,
        });
        return new Session(result.session);
    }

    /** Defensive copy of the session state. */
    get data(): SessionData {
        return clone(this.state);
    }

    /** Current playhead in root frames. */
    get playhead(): number {
        return this.state.playhead;
    }

    /** Current selection path. */
    get selection(): string | null {
        return this.state.selection;
    }

    /** Project revision inside the session. */
    get revision(): number {
        return this.state.project.revision;
    }

    /** Whether a wardrobe transaction is pending. */
    get pending(): boolean {
        return this.state.pending !== null;
    }

    /** Returns the project carried by the session. */
    project(): Project {
        return Project.fromData(this.state.project);
    }

    /** Session info snapshot. */
    info(): SessionInfo {
        return call<SessionInfo>({ cmd: 'session.info', session: this.state });
    }

    /** Moves the playhead. */
    seek(frame: number): this {
        const result = call<{ session: SessionData }>({ cmd: 'session.seek', session: this.state, frame });
        this.state = result.session;
        return this;
    }

    /** Sets or clears the selection. */
    select(instance: string | null): this {
        const result = call<{ session: SessionData; entry: SelectionEntry }>({
            cmd: 'session.select',
            session: this.state,
            instance,
        });
        this.state = result.session;
        return this;
    }

    /** Sets or clears the selection and returns the resolved selection entry. */
    selectEntry(instance: string | null): SelectionEntry {
        const result = call<{ session: SessionData; entry: SelectionEntry }>({
            cmd: 'session.select',
            session: this.state,
            instance,
        });
        this.state = result.session;
        return result.entry;
    }

    /** Lists every selectable element with its role and current base wardrobe pieces. */
    listSelection(): SelectionEntry[] {
        return call<{ entries: SelectionEntry[] }>({ cmd: 'session.listSelection', session: this.state }).entries;
    }

    /** Replaces the session project while keeping playhead, selection and pending work. */
    setProject(project: Project): this {
        const result = call<{ session: SessionData }>({ cmd: 'session.setProject', session: this.state, project: project.data });
        this.state = result.session;
        return this;
    }

    /** Reads the outfit of one role instance. */
    outfit(instance: string): OutfitView {
        return call<{ outfit: OutfitView }>({ cmd: 'wardrobe.outfit', project: this.state.project, instance }).outfit;
    }

    /** Base versus frame-effective outfit for one role instance at one root frame. */
    frameOutfit(instance: string, frame?: number): FrameOutfitView {
        return call<{ outfit: FrameOutfitView }>({
            cmd: 'session.frameOutfit',
            session: this.state,
            instance,
            ...(frame === undefined ? {} : { frame }),
        }).outfit;
    }

    /** Evaluates the frame table at the given root frame under the committed or draft scope. */
    evaluate(frame?: number, scope: ReadScope = 'committed'): FrameTable {
        return call<{ table: FrameTable }>({
            cmd: 'session.evaluate',
            session: this.state,
            scope,
            ...(frame === undefined ? {} : { frame }),
        }).table;
    }

    /** Evaluates the frame table at the given root frame under the committed or draft scope. */
    frameTable(frame: number, scope: ReadScope = 'committed'): FrameTable {
        return this.evaluate(frame, scope);
    }

    /** Hit tests one stage point at one root frame under the committed or draft scope. */
    hitTest(frame: number, x: number, y: number, scope: ReadScope = 'committed'): HitResult | null {
        return call<{ hit: HitResult | null }>({
            cmd: 'session.hitTest',
            session: this.state,
            scope,
            frame,
            x,
            y,
        }).hit;
    }

    /** Renders one root frame under the committed or draft scope to PNG bytes. */
    renderPng(frame: number, scope: ReadScope = 'committed'): Uint8Array {
        const result = call<{ pngBase64: string }>({
            cmd: 'session.renderPng',
            session: this.state,
            scope,
            frame,
        });
        return decodeBase64(result.pngBase64);
    }

    /** Starts a wardrobe transaction for one role instance. */
    beginWardrobe(instance: string): OutfitView {
        const result = call<{ session: SessionData; outfit: OutfitView }>({
            cmd: 'session.beginWardrobe',
            session: this.state,
            instance,
        });
        this.state = result.session;
        return result.outfit;
    }

    /** Equips an item on the pending transaction draft. */
    equip(slot: WardrobeSlot, item: string): OutfitView {
        const result = call<{ session: SessionData; outfit: OutfitView }>({
            cmd: 'session.equip',
            session: this.state,
            slot,
            item,
        });
        this.state = result.session;
        return result.outfit;
    }

    /** Explicitly unequips one slot on the pending transaction draft. */
    unequip(slot: WardrobeSlot): OutfitView {
        const result = call<{ session: SessionData; outfit: OutfitView }>({
            cmd: 'session.unequip',
            session: this.state,
            slot,
        });
        this.state = result.session;
        return result.outfit;
    }

    /** Sets one slot from a discrete start frame on the pending draft. */
    equipAt(frame: number, slot: WardrobeSlot, item: string, end?: number | null): OutfitView {
        const result = call<{ session: SessionData; outfit: OutfitView }>({
            cmd: 'session.equipAt',
            session: this.state,
            frame,
            slot,
            item,
            end: end ?? null,
        });
        this.state = result.session;
        return result.outfit;
    }

    /** Explicitly unequips one slot from a discrete start frame on the pending draft. */
    unequipAt(frame: number, slot: WardrobeSlot, end?: number | null): OutfitView {
        const result = call<{ session: SessionData; outfit: OutfitView }>({
            cmd: 'session.unequipAt',
            session: this.state,
            frame,
            slot,
            end: end ?? null,
        });
        this.state = result.session;
        return result.outfit;
    }

    /** Whether an undo snapshot is available. */
    get canUndo(): boolean {
        return (this.state.undo?.length ?? 0) > 0;
    }

    /** Whether a redo snapshot is available. */
    get canRedo(): boolean {
        return (this.state.redo?.length ?? 0) > 0;
    }

    /** Restores the project before the last committed transaction. */
    undo(): this {
        const result = call<{ session: SessionData }>({ cmd: 'session.undo', session: this.state });
        this.state = result.session;
        return this;
    }

    /** Re-applies the last undone transaction. */
    redo(): this {
        const result = call<{ session: SessionData }>({ cmd: 'session.redo', session: this.state });
        this.state = result.session;
        return this;
    }

    /** Previews the pending wardrobe transaction without mutating project or history. */
    previewWardrobe(): WardrobePreview {
        return call<{ preview: WardrobePreview }>({
            cmd: 'session.previewWardrobe',
            session: this.state,
        }).preview;
    }

    /** Reports valid and invalid frame ranges of one hand-fix stroke on an instance. */
    handFixReport(instance: string, fix: string, scope: ReadScope = 'committed'): FixReport {
        return call<{ report: FixReport }>({
            cmd: 'session.handFixReport',
            session: this.state,
            instance,
            fix,
            scope,
        }).report;
    }

    /** Cancels the pending transaction and restores the previous outfit. */
    cancelWardrobe(token?: number): OutfitView {
        const result = call<{ session: SessionData; outfit: OutfitView }>({
            cmd: 'session.cancelWardrobe',
            session: this.state,
            ...(token === undefined ? {} : { token }),
        });
        this.state = result.session;
        return result.outfit;
    }

    /** Commits the pending transaction; a stale revision rolls it back. */
    commitWardrobe(token?: number): OutfitView {
        try {
            const result = call<{ session: SessionData; outfit: OutfitView }>({
                cmd: 'session.commitWardrobe',
                session: this.state,
                ...(token === undefined ? {} : { token }),
            });
            this.state = result.session;
            return result.outfit;
        }
        catch (error) {
            const code = (error as { code?: string }).code;
            const stale = code === 'stale_revision' || (error instanceof Error && error.message.includes('stale_revision'));
            if (stale) {
                const rolled = call<{ session: SessionData; outfit: OutfitView }>({
                    cmd: 'session.cancelWardrobe',
                    session: this.state,
                });
                this.state = rolled.session;
            }
            throw error;
        }
    }
}

/**
 * Resident session backed by the Rust session store. The SDK holds only the
 * handle and current generation; the authoritative project, history and frames
 * live in Rust. No second writable history or cached image is kept on the TS side.
 */
export class ResidentSession {
    readonly handle: number;
    generation: number;

    private constructor(handle: number, generation: number) {
        this.handle = handle;
        this.generation = generation;
    }

    /** Opens a resident session around a project. */
    static open(project: Project, options: { playhead?: number; selection?: string | null } = {}): ResidentSession {
        const result = call<{ handle: number; generation: number }>({
            cmd: 'resident.open',
            project: project.data,
            playhead: options.playhead ?? 0,
            selection: options.selection ?? null,
        });
        return new ResidentSession(result.handle, result.generation);
    }

    private resident(): Record<string, unknown> {
        return { handle: this.handle, generation: this.generation };
    }

    private applyGeneration(result: { generation: number }): void {
        this.generation = result.generation;
    }

    /** Resident session identity snapshot. */
    info(): ResidentSessionInfo {
        return call<ResidentSessionInfo>({ cmd: 'resident.info', ...this.resident() });
    }

    /** Closes the resident session; a stale generation rejects with no side effect. */
    close(): void {
        call<{ closed: boolean }>({ cmd: 'resident.close', ...this.resident() });
    }

    /** Explains one selected instance: source, time mapping and effective outfit. */
    explain(instance: string, frame?: number): ExplainSource {
        return call<{ explain: ExplainSource }>({
            cmd: 'resident.explain',
            ...this.resident(),
            instance,
            ...(frame === undefined ? {} : { frame }),
        }).explain;
    }

    /** Plans the pending batch: references, recompute, value changes and visible changes. */
    plan(instance: string): PlanReport {
        return call<{ plan: PlanReport }>({ cmd: 'resident.plan', ...this.resident(), instance }).plan;
    }

    /** Issues an independent committed or draft observation ticket. */
    ticket(scope: ReadScope, frame: number): ObservationTicket {
        return call<{ ticket: ObservationTicket }>({
            cmd: 'resident.ticket',
            ...this.resident(),
            scope,
            frame,
        }).ticket;
    }

    /** Reads the frame table authorized by an observation ticket. */
    observeTable(ticket: ObservationTicket): FrameTable {
        return call<{ table: FrameTable }>({ cmd: 'resident.observe', ticket, kind: 'table' }).table;
    }

    /** Hit tests one stage point authorized by an observation ticket. */
    observeHit(ticket: ObservationTicket, x: number, y: number): HitResult | null {
        return call<{ hit: HitResult | null }>({ cmd: 'resident.observe', ticket, kind: 'hit', x, y }).hit;
    }

    /** Starts a wardrobe transaction on the resident session. */
    beginWardrobe(instance: string): OutfitView {
        const result = call<{ generation: number; outfit: OutfitView }>({
            cmd: 'resident.begin',
            ...this.resident(),
            instance,
        });
        this.applyGeneration(result);
        return result.outfit;
    }

    /** Equips an item on the pending draft. */
    equip(slot: WardrobeSlot, item: string): OutfitView {
        const result = call<{ generation: number; outfit: OutfitView }>({
            cmd: 'resident.equip',
            ...this.resident(),
            slot,
            item,
        });
        this.applyGeneration(result);
        return result.outfit;
    }

    /** Sets one slot from a discrete start frame on the pending draft. */
    equipAt(frame: number, slot: WardrobeSlot, item: string, end?: number | null): OutfitView {
        const result = call<{ generation: number; outfit: OutfitView }>({
            cmd: 'resident.equipAt',
            ...this.resident(),
            frame,
            slot,
            item,
            end: end ?? null,
        });
        this.applyGeneration(result);
        return result.outfit;
    }

    /** Previews the pending draft without writing history. */
    preview(): WardrobePreview {
        return call<{ preview: WardrobePreview }>({ cmd: 'resident.preview', ...this.resident() }).preview;
    }

    /** Cancels the pending transaction. */
    cancelWardrobe(): OutfitView {
        const result = call<{ generation: number; outfit: OutfitView }>({
            cmd: 'resident.cancel',
            ...this.resident(),
        });
        this.applyGeneration(result);
        return result.outfit;
    }

    /** Commits the pending transaction; the generation advances once on success. */
    commitWardrobe(): OutfitView {
        const result = call<{ generation: number; revision: number; outfit: OutfitView }>({
            cmd: 'resident.commit',
            ...this.resident(),
        });
        this.applyGeneration(result);
        return result.outfit;
    }

    /** Undoes the last committed transaction. */
    undo(): void {
        const result = call<{ generation: number }>({ cmd: 'resident.undo', ...this.resident() });
        this.applyGeneration(result);
    }

    /** Re-applies the last undone transaction. */
    redo(): void {
        const result = call<{ generation: number }>({ cmd: 'resident.redo', ...this.resident() });
        this.applyGeneration(result);
    }

    /** Starts a single-exposure patch transaction bound to a shared base reference. */
    beginPatch(
        instance: string,
        start: number,
        end: number,
        baseRef: string,
        scope: PatchScope = 'thisInstance',
    ): void {
        const result = call<{ generation: number }>({
            cmd: 'resident.beginPatch',
            ...this.resident(),
            instance,
            start,
            end,
            baseRef,
            scope,
        });
        this.applyGeneration(result);
    }

    /** Sets the marker on the pending patch draft. */
    setPatchMarker(rect: [number, number, number, number], color: Rgba): void {
        const result = call<{ generation: number }>({
            cmd: 'resident.setPatchMarker',
            ...this.resident(),
            rect,
            color,
        });
        this.applyGeneration(result);
    }

    /** Previews the pending patch without writing history. */
    patchPreview(): PatchPlan {
        return call<{ plan: PatchPlan }>({ cmd: 'resident.patchPreview', ...this.resident() }).plan;
    }

    /** Commits the pending patch; the generation advances once on success. */
    commitPatch(token?: number): PatchPlan {
        const result = call<{ generation: number; revision: number; plan: PatchPlan }>({
            cmd: 'resident.commitPatch',
            ...this.resident(),
            ...(token === undefined ? {} : { token }),
        });
        this.applyGeneration(result);
        return result.plan;
    }

    /** Cancels the pending patch transaction. */
    cancelPatch(token?: number): void {
        const result = call<{ generation: number }>({
            cmd: 'resident.cancelPatch',
            ...this.resident(),
            ...(token === undefined ? {} : { token }),
        });
        this.applyGeneration(result);
    }

    /** Explains the active patch on an instance at a frame: source, base, mapping and marker. */
    patchExplain(instance: string, frame: number): PatchExplain {
        return call<{ explain: PatchExplain }>({
            cmd: 'resident.patchExplain',
            ...this.resident(),
            instance,
            frame,
        }).explain;
    }

    /** Audio track with absolute sample endpoints and events; preserved when an exposure is split. */
    audioTrack(sampleRate = 48_000): AudioTrack {
        return call<{ track: AudioTrack }>({
            cmd: 'resident.audioTrack',
            ...this.resident(),
            sampleRate,
        }).track;
    }
}
