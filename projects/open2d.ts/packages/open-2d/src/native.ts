/**
 * Native binding loader for `@wae/open-2d`.
 */
import { createRequire } from 'node:module';
import os from 'node:os';

const require = createRequire(import.meta.url);

/** Build provenance of the addon that answered. */
export interface BuildInfo {
    version: string;
    sourceRev: string;
    dirty: boolean;
    profile: 'debug' | 'release';
}

/** The raw binding surface: one JSON command envelope and PNG output. */
export interface NativeBinding {
    version(): string;
    build(): BuildInfo;
    command(request: string): string;
    renderPng(request: string): string;
}

const PLATFORM_PACKAGE = '@wae/open-2d-win32-x64';

/** Specifiers to try: optional env override, then the platform package. */
export function nativeCandidates(): string[] {
    const override = process.env.OPEN2D_NATIVE;
    const packages = [PLATFORM_PACKAGE];
    return override ? [override, ...packages] : packages;
}

function load(): NativeBinding {
    const errors: string[] = [];
    for (const candidate of nativeCandidates()) {
        try {
            return require(candidate) as NativeBinding;
        }
        catch (error) {
            errors.push(`${candidate}: ${error instanceof Error ? error.message : String(error)}`);
        }
    }
    throw new Error(
        `Open2D native binding is not available for ${os.platform()}-${os.arch()}.\n` +
            `Set OPEN2D_NATIVE to a built .node file, or install ${PLATFORM_PACKAGE}.\n` +
            `Tried:\n${errors.map((line) => `  - ${line}`).join('\n')}`,
    );
}

export const native = load();
