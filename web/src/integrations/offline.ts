import { readdir, readFile, writeFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import { join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { AstroIntegration } from 'astro';
import { PRODUCT } from '../lib/product.ts';
import { precache, WORKER_FILE, type BuiltFile } from './precache.ts';

const WORKER_SOURCE = new URL('../sw/service-worker.ts', import.meta.url);

async function builtFiles(folder: string): Promise<BuiltFile[]> {
  const found = await readdir(folder, { recursive: true, withFileTypes: true });
  return Promise.all(
    found
      .filter((entry) => entry.isFile())
      .map(async (entry) => {
        const absolute = join(entry.parentPath, entry.name);
        return { path: relative(folder, absolute).split(sep).join('/'), bytes: await readFile(absolute) };
      }),
  );
}

export function offline(): AstroIntegration {
  return {
    name: 'offline',
    hooks: {
      'astro:build:done': async ({ dir, logger }) => {
        const folder = fileURLToPath(dir);
        const { entries, version } = precache(await builtFiles(folder));
        const worker = [
          `const PRODUCT_NAME = ${JSON.stringify(PRODUCT.name)};`,
          `const PRECACHE = ${JSON.stringify(entries)};`,
          `const VERSION = ${JSON.stringify(version)};`,
          stripTypeScriptTypes(await readFile(WORKER_SOURCE, 'utf8')),
        ].join('\n');
        await writeFile(join(folder, WORKER_FILE), worker);
        logger.info(`${WORKER_FILE}: ${entries.length} files precached, version ${version}`);
      },
    },
  };
}
