import { copyFileSync, existsSync, mkdirSync } from 'node:fs';
import { resolve } from 'node:path';

const platform = resolve('projects/open2d.ts/platforms/open-2d-win32-x64');
const source = resolve(process.env.CARGO_TARGET_DIR || 'target', 'release/open2d_napi.dll');
const target = resolve(platform, 'open-2d.win32-x64.node');
if (!existsSync(source)) {
    console.error(`missing ${source}, build the crate first`);
    process.exit(1);
}
mkdirSync(platform, { recursive: true });
copyFileSync(source, target);
console.log(`staged ${target}`);
