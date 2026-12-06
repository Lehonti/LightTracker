import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { chromium, type Page } from 'playwright';
import { webManifest } from '../../web/src/lib/manifest.ts';
import { PRODUCT } from '../../web/src/lib/product.ts';
import { pngSize } from '../support/png.ts';
import { showcaseModule } from '../support/showcase-modules.ts';
import { inkOnStage, timeMoves, watchPolicy } from './page.ts';
import { serve } from './serve.ts';

const BASE = '/LightTracker/';
const PROJECT = fileURLToPath(new URL('../../', import.meta.url));
const ASTRO = fileURLToPath(new URL('../../node_modules/astro/bin/astro.mjs', import.meta.url));
const SHIPPED_WASM = fileURLToPath(new URL('../../target/wasm-shipped/lighttracker_wasm_bg.wasm', import.meta.url));
const MODULE = {
  name: 'showcase-lead.xm',
  mimeType: 'audio/x-xm',
  buffer: Buffer.from(showcaseModule('showcase-lead.xm')),
};
const PROBE = 'offline-probe.txt';

function declared(worker: string): {
  readonly version: string;
  readonly urls: readonly string[];
  readonly entries: readonly { readonly url: string; readonly integrity: string }[];
} {
  const version = /^const VERSION = "([0-9a-f]{64})";$/m.exec(worker)?.[1];
  const precache = /^const PRECACHE = (\[.*\]);$/m.exec(worker)?.[1];
  if (version === undefined || precache === undefined) throw new Error('sw.js declares no VERSION or PRECACHE line');
  const rawEntries: unknown = JSON.parse(precache);
  if (!Array.isArray(rawEntries)) throw new Error('PRECACHE is not a list');
  const entries = rawEntries.map((entry: unknown) => {
    if (
      typeof entry !== 'object' ||
      entry === null ||
      !('url' in entry) ||
      typeof entry.url !== 'string' ||
      !('integrity' in entry) ||
      typeof entry.integrity !== 'string'
    ) {
      throw new Error('a PRECACHE entry without url and integrity');
    }
    return { url: entry.url, integrity: entry.integrity };
  });
  return { version, urls: entries.map((entry) => entry.url), entries };
}

const cacheName = (version: string): string => `${PRODUCT.name} ${BASE} ${version}`;

function cacheNames(page: Page): Promise<readonly string[]> {
  return page.evaluate(async () => (await caches.keys()).toSorted());
}

// Astro 7.4 renames from web/.astro/.prerender/ into --outDir, requiring the same mount.
const scratchRoot = join(PROJECT, 'web/.astro');
await mkdir(scratchRoot, { recursive: true });
const folder = await mkdtemp(join(scratchRoot, 'offline-'));
const problems: string[] = [];
function offersShown(page: Page): Promise<number> {
  return page.evaluate(() => (globalThis as typeof globalThis & { offers?: number }).offers ?? 0);
}
try {
  await promisify(execFile)(process.execPath, [ASTRO, 'build', '--root', join(PROJECT, 'web'), '--base', BASE, '--outDir', folder], {
    cwd: PROJECT,
    env: { ...process.env, ASTRO_TELEMETRY_DISABLED: '1', DO_NOT_TRACK: '1' },
  });
  const { server, site } = await serve(folder, BASE, 0);
  try {
    const browser = await chromium.launch();
    try {
    const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await context.newPage();
    page.on('console', (message) => {
      const probed = message.location().url.endsWith(PROBE) || message.text().includes(PROBE);
      if (!probed && (message.type() === 'error' || message.type() === 'warning')) problems.push(`console ${message.type()}: ${message.text()}`);
    });
    page.on('pageerror', (error) => problems.push(`page error: ${error.message}`));
    await page.addInitScript(watchPolicy);
    await page.addInitScript(() => {
      const scope = globalThis as typeof globalThis & { offers?: number };
      scope.offers = 0;
      document.addEventListener('DOMContentLoaded', () => {
        const toast = document.getElementById('toast');
        const words = document.getElementById('toast-text');
        if (toast === null || words === null) throw new Error('the page has no toast');
        let showing = false;
        new MutationObserver(() => {
          const now = !toast.hidden && words.textContent.includes('new version');
          if (now && !showing) scope.offers = (scope.offers ?? 0) + 1;
          showing = now;
        }).observe(toast, { attributes: true, childList: true, subtree: true, characterData: true });
      });
    });
    await page.goto(site);

    const href = await page.locator('link[rel="manifest"]').getAttribute('href');
    assert.equal(href, `${BASE}manifest.webmanifest`);
    const manifestUrl = new URL(href, site);
    const served = await fetch(manifestUrl);
    assert.equal(served.headers.get('content-type'), 'application/manifest+json');
    const manifest = webManifest(BASE);
    assert.deepEqual(await served.json(), JSON.parse(JSON.stringify(manifest)));
    assert.deepEqual([manifest.id, manifest.start_url, manifest.scope], [BASE, BASE, BASE]);
    const cdp = await context.newCDPSession(page);
    const read = await cdp.send('Page.getAppManifest');
    assert.equal(read.url, manifestUrl.href);
    assert.deepEqual(read.errors, [], 'Chromium reads the manifest without an error');
    assert.deepEqual([read.manifest.id, read.manifest.startUrl, read.manifest.scope], [site, site, site], 'the app is named by its base path');

    for (const icon of manifest.icons) {
      const response = await fetch(new URL(icon.src, manifestUrl));
      assert.equal(response.status, 200, icon.src);
      assert.equal(response.headers.get('content-type'), icon.type, icon.src);
      const bytes = new Uint8Array(await response.arrayBuffer());
      if (icon.type === 'image/png') {
        const { width, height } = pngSize(bytes);
        assert.equal(`${width}x${height}`, icon.sizes, icon.src);
      } else {
        assert.match(new TextDecoder().decode(bytes), /^<svg /, icon.src);
      }
    }
    for (const shot of manifest.screenshots) {
      const response = await fetch(new URL(shot.src, manifestUrl));
      assert.equal(response.status, 200, shot.src);
      assert.equal(response.headers.get('content-type'), shot.type, shot.src);
      const { width, height } = pngSize(new Uint8Array(await response.arrayBuffer()));
      assert.equal(`${width}x${height}`, shot.sizes, shot.src);
    }

    await page.waitForFunction(() => navigator.serviceWorker.controller !== null);
    const first = declared(await readFile(join(folder, 'sw.js'), 'utf8'));
    assert.deepEqual(
      await page.evaluate(async () => {
        const registration = await navigator.serviceWorker.getRegistration();
        return [registration?.scope, registration?.active?.scriptURL, registration?.active?.state];
      }),
      [site, `${site}sw.js`, 'activated'],
    );
    assert.deepEqual(await cacheNames(page), [cacheName(first.version)]);
    const cached = await page.evaluate(async (name) => (await (await caches.open(name)).keys()).map((request) => new URL(request.url).pathname).toSorted(), cacheName(first.version));
    assert.deepEqual(cached, first.urls.map((url) => `${BASE}${url}`).toSorted());
    assert.ok(first.urls.includes('index.html') && first.urls.length >= 10, `the build's files are all listed: ${first.urls.join(' ')}`);
    assert.ok(first.urls.includes('demo.xm'), 'the demo song is kept with the rest');
    const expectedWasmBytes = new Uint8Array(await readFile(SHIPPED_WASM));
    const expectedWasmIntegrity = `sha256-${createHash('sha256').update(expectedWasmBytes).digest('base64')}`;
    const engineWasmEntry = first.entries.find((entry) => /^_astro\/lighttracker_wasm_bg[.-].*\.wasm$/.test(entry.url));
    assert.ok(engineWasmEntry !== undefined, `sw.js precaches the content-hashed engine WebAssembly module: ${first.urls.join(' ')}`);
    assert.equal(engineWasmEntry.integrity, expectedWasmIntegrity, 'the engine WebAssembly precache entry matches target/wasm-shipped SHA-256 integrity');
    const onlineWasmResponse = await fetch(new URL(engineWasmEntry.url, site));
    assert.equal(onlineWasmResponse.status, 200, 'the engine WebAssembly module is served');
    assert.equal(
      onlineWasmResponse.headers.get('content-type')?.split(';', 1)[0]?.trim().toLowerCase(),
      'application/wasm',
      'the engine WebAssembly module is served as application/wasm',
    );
    const servedWasmBytes = new Uint8Array(await onlineWasmResponse.arrayBuffer());
    assert.equal(Buffer.compare(servedWasmBytes, expectedWasmBytes), 0, 'the served WebAssembly module matches target/wasm-shipped byte-for-byte');
    assert.ok(first.urls.every((url) => !url.startsWith('screenshots/')), 'the stores\' screenshots are not kept: no page shows them');
    const installability = await cdp.send('Page.getInstallabilityErrors');
    assert.deepEqual(installability.installabilityErrors, [], 'Chromium finds nothing in the way of installing it');

    await context.setOffline(true);
    const probe = await page.evaluate(async (url) => fetch(url).then(() => 'answered', () => 'failed'), `${site}${PROBE}`);
    assert.equal(probe, 'failed', 'the page is offline');
    await page.reload();
    assert.equal(await page.title(), PRODUCT.name);
    assert.equal(await page.locator('#welcome').isVisible(), true, 'the page opens offline');
    await page.waitForFunction(() => document.fonts.status === 'loaded');
    const faces = await page.evaluate(() => {
      const unquote = (family: string): string => family.trim().replace(/^"(.*)"$/, '$1');
      const screen = unquote(getComputedStyle(document.documentElement).getPropertyValue('--font-screen').split(',')[0] ?? '');
      return [...document.fonts].filter((face) => unquote(face.family) === screen).map((face) => face.status);
    });
    assert.deepEqual(faces, ['loaded'], 'the screen face loads offline');
    assert.equal(await page.evaluate(async (url) => (await fetch(url)).status, `${site}demo.xm`), 200, 'offline, the demo song still arrives');
    const offlineWasm = await page.evaluate(async (url) => {
      const response = await fetch(url);
      return {
        status: response.status,
        contentType: response.headers.get('content-type')?.split(';', 1)[0]?.trim().toLowerCase() ?? '',
        bytes: (await response.arrayBuffer()).byteLength,
      };
    }, `${site}${engineWasmEntry.url}`);
    assert.deepEqual(
      offlineWasm,
      { status: 200, contentType: 'application/wasm', bytes: expectedWasmBytes.byteLength },
      'offline, the shipped engine WebAssembly arrives intact as application/wasm from cache',
    );
    await page.goto(`${site}?demo`);
    assert.equal(new URL(page.url()).search, '', 'the ?demo shortcut cleans the query from the URL');
    await page.locator('#welcome').waitFor({ state: 'hidden' });
    await page.locator('#playlist-items li .title', { hasText: `${PRODUCT.name} demo` }).waitFor();
    await page.click('#remove-current-button');
    await page.locator('#welcome').waitFor({ state: 'visible' });
    await page.setInputFiles('#files-input', MODULE);
    await page.locator('#song-title', { hasText: 'Showcase Lead' }).waitFor();
    await page.goto(`${site}?demo`);
    assert.equal(new URL(page.url()).search, '', 'the ?demo shortcut cleans the query over a restored session');
    await page.locator('#song-title', { hasText: `${PRODUCT.name} demo` }).waitFor();
    await page.click('#remove-current-button');
    await page.locator('#playlist-items li .title', { hasText: 'Showcase Lead' }).click();
    await page.locator('#song-title', { hasText: 'Showcase Lead' }).waitFor();
    await page.locator('#play-button[data-playing="true"]').waitFor();
    await timeMoves(page, 2);
    assert.ok((await inkOnStage(page)) > 0.02, 'offline playback draws active stage lanes on the Rust engine');

    await context.setOffline(false);
    const worker = await readFile(join(folder, 'sw.js'), 'utf8');
    const startPage = await readFile(join(folder, 'index.html'));
    const mixed = `mixed-${first.version}`;
    await writeFile(join(folder, 'sw.js'), worker.replace(`const VERSION = "${first.version}";`, `const VERSION = "${mixed}";`));
    await writeFile(join(folder, 'index.html'), Buffer.concat([startPage, Buffer.from('<!-- another deploy -->')]));
    const refused = await page.evaluate(async () => {
      const registration = await navigator.serviceWorker.getRegistration();
      if (registration === undefined) throw new Error('the page has no registration');
      await registration.update();
      const installing = registration.installing;
      if (installing === null) throw new Error('the mixed sw.js installed nothing');
      if (installing.state !== 'redundant' && installing.state !== 'installed') {
        await new Promise<void>((resolve) => {
          installing.addEventListener('statechange', () => { if (installing.state === 'redundant' || installing.state === 'installed') resolve(); });
        });
      }
      return [installing.state, registration.waiting];
    });
    assert.deepEqual(refused, ['redundant', null], 'an install against another build\'s page fails');
    assert.ok((await cacheNames(page)).includes(cacheName(first.version)), 'the version in use keeps its cache');
    await writeFile(join(folder, 'index.html'), startPage);

    const next = `update-${first.version}`;
    const rewritten = worker.replace(`const VERSION = "${first.version}";`, `const VERSION = "${next}";`);
    assert.notEqual(rewritten, worker, 'the rewrite changed the version');
    await writeFile(join(folder, 'sw.js'), rewritten);
    await page.evaluate(() => { Object.assign(globalThis, { beforeApply: true }); });
    assert.equal(await offersShown(page), 0, 'the first worker, and a failed install, are no update: nothing was offered');
    const waiting = await page.evaluate(async () => {
      const registration = await navigator.serviceWorker.getRegistration();
      if (registration === undefined) throw new Error('the page has no registration');
      await registration.update();
      const worker = registration.installing ?? registration.waiting;
      if (worker === null) throw new Error('the rewritten sw.js installed nothing');
      if (worker.state !== 'installed') {
        await new Promise<void>((resolve, reject) => {
          worker.addEventListener('statechange', () => {
            if (worker.state === 'installed') resolve();
            if (worker.state === 'redundant') reject(new Error('the new version failed to install'));
          });
        });
      }
      return registration.waiting?.state;
    });
    assert.equal(waiting, 'installed', 'the new version installed');
    await page.locator('#toast-text', { hasText: 'new version' }).waitFor();
    await timeMoves(page, 1);
    assert.equal(
      await page.evaluate(async () => (await navigator.serviceWorker.getRegistration())?.waiting?.state),
      'installed',
      'the new version still waits while the song plays',
    );
    assert.deepEqual(
      await cacheNames(page),
      [cacheName(first.version), cacheName(mixed), cacheName(next)].toSorted(),
      'the old cache stays until apply, beside the new one and what the failed install left',
    );
    assert.equal(await page.getAttribute('#play-button', 'data-playing'), 'true', 'the song plays on under the old version');
    assert.equal(await page.locator('#toast-action').textContent(), 'Restart', 'the offer waits for a press');
    assert.equal(await offersShown(page), 1, 'one version, offered once');
    assert.equal(await page.evaluate(() => 'beforeApply' in globalThis), true, 'nothing reloaded the page');

    const reloaded = page.waitForEvent('load');
    await page.click('#toast-action');
    await reloaded;
    assert.equal(await page.evaluate(() => 'beforeApply' in globalThis), false, 'the page reloaded');
    await page.waitForFunction(() => navigator.serviceWorker.controller !== null);
    assert.deepEqual(
      await page.evaluate(async () => {
        const registration = await navigator.serviceWorker.getRegistration();
        return [registration?.waiting ?? null, registration?.active?.state];
      }),
      [null, 'activated'],
    );
    assert.deepEqual(await cacheNames(page), [cacheName(next)], 'only the new version keeps a cache');
    } finally {
      await browser.close();
    }
  } finally {
    server.close();
  }
} finally {
  await rm(folder, { recursive: true, force: true });
}
assert.deepEqual(problems, [], 'the page logged no error, no warning and no policy violation');
console.log('offline: ok');
