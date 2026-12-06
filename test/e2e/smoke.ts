import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, type BrowserContext, type Page, type Worker } from 'playwright';
import { ARCHIVE_NAME, EXPORT_RATE, exportedWords, exportFailureWords, sizeWords } from '../../web/src/lib/export/job.ts';
import { EXPORT_BLOCK_FRAMES, renderSong } from '../../web/src/lib/export/render.ts';
import { FILE_INPUT_ACCEPT } from '../../web/src/lib/formats.ts';
import { PRODUCT } from '../../web/src/lib/product.ts';
import { clock } from '../../web/src/lib/view/text.ts';
import { specialFixtureBytes } from '../support/corpus.ts';
import { encoderOf } from '../support/export.ts';
import { modFilterSong } from '../support/mod-filter-song.ts';
import { MULTI_SONG_TITLE, multiSongS3m } from '../support/multi-song.ts';
import { PLAY_AS_XM_TITLE, playAsXm } from '../support/play-as-xm.ts';
import { showcaseModule } from '../support/showcase-modules.ts';
import { pythonEntries } from '../support/unzip.ts';
import { getShippedHost } from '../support/wasm-host.ts';
import { animationsEnded, clockOf, inkOnStage, telemetryPosition, timeMoves, watchPolicy } from './page.ts';
import { craftedSongs, drawnTexts, recordDrawnTexts } from './crafted-songs.ts';
import { serve } from './serve.ts';

const ROOT = fileURLToPath(new URL('../../web/dist/', import.meta.url));
const SHOTS = process.argv[2];
const HOST = getShippedHost();
const SMOKE_LEAD_BYTES = specialFixtureBytes('smoke-lead.xm');

const POLICY: Readonly<Record<string, RegExp>> = {
  'default-src': /^'self'$/,
  'connect-src': /^'self'$/,
  'img-src': /^'self' data: blob:$/,
  'media-src': /^'self' blob:$/,
  'font-src': /^'self'$/,
  'worker-src': /^'self'$/,
  'object-src': /^'none'$/,
  'base-uri': /^'self'$/,
  'form-action': /^'none'$/,
  'script-src': /^'self' 'wasm-unsafe-eval'( 'sha256-[A-Za-z0-9+/=]+')+$/,
  'style-src': /^'self'( 'sha256-[A-Za-z0-9+/=]+')+$/,
};

async function assertPolicy(page: Page): Promise<void> {
  const policies = await page.locator('meta[http-equiv="content-security-policy"]').evaluateAll((metas) =>
    metas.map((meta) => meta.getAttribute('content') ?? ''),
  );
  assert.equal(policies.length, 1, 'the page carries exactly one Content-Security-Policy');
  const entries = (policies[0] ?? '').split(';').map((part) => part.trim()).filter((part) => part !== '').map((part) => {
    const [name = '', ...sources] = part.split(/\s+/);
    return [name, sources.join(' ')] as const;
  });
  const directives = new Map(entries);
  assert.equal(directives.size, entries.length, 'the policy declares each directive at most once');
  assert.deepEqual([...directives.keys()].toSorted(), Object.keys(POLICY).toSorted(), 'the policy names exactly these directives');
  for (const [name, allowed] of Object.entries(POLICY)) assert.match(directives.get(name) ?? '', allowed, name);
}

async function shoot(page: Page, name: string): Promise<void> {
  if (SHOTS !== undefined) await page.screenshot({ path: join(SHOTS, `${name}.png`) });
}

interface EnginePost {
  readonly kind: string;
  readonly percent?: number;
  readonly mode?: string;
  readonly model?: string;
  readonly song?: number;
  readonly playAs?: string;
}

function recordEnginePosts(): void {
  const post = MessagePort.prototype.postMessage;
  const posts: { kind: string; percent?: number; mode?: string; model?: string; song?: number; playAs?: string }[] = [];
  const contexts: AudioContext[] = [];
  Object.assign(globalThis, { enginePosts: posts, audioContexts: contexts });
  if (typeof globalThis.AudioContext === 'function') {
    globalThis.AudioContext = new Proxy(globalThis.AudioContext, {
      construct(target, args, newTarget): AudioContext {
        // Reflect.construct is typed as returning object.
        const instance = Reflect.construct(target, args, newTarget) as AudioContext;
        contexts.push(instance);
        return instance;
      },
    });
  }
  Object.defineProperty(MessagePort.prototype, 'postMessage', {
    configurable: true,
    writable: true,
    value(this: MessagePort, ...args: unknown[]) {
      const [message] = args;
      if (typeof message === 'object' && message !== null && 'kind' in message) {
        posts.push({
          kind: String(message.kind),
          ...('percent' in message ? { percent: Number(message.percent) } : {}),
          ...(message.kind === 'interpolation' && 'mode' in message ? { mode: String(message.mode) } : {}),
          ...(message.kind === 'modFilter' && 'model' in message ? { model: String(message.model) } : {}),
          ...(message.kind === 'load' && 'song' in message ? { song: Number(message.song) } : {}),
          ...(message.kind === 'load' && 'playAs' in message ? { playAs: String(message.playAs) } : {}),
        });
      }
      return Reflect.apply(post, this, args);
    },
  });
}

function enginePosts(page: Page): Promise<readonly EnginePost[]> {
  return page.evaluate(() => (globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []);
}

async function postsByLoad(page: Page, count: number): Promise<readonly EnginePost[]> {
  await page.waitForFunction((loads) => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'load').length >= loads, count, { timeout: 15000 });
  return enginePosts(page);
}

function toldAtLoad(posts: readonly EnginePost[], count: number): { readonly first: EnginePost | undefined; readonly percent: number | undefined; readonly toldFirst: boolean } {
  const loads = posts.flatMap((post, index) => (post.kind === 'load' ? [index] : []));
  const at = loads[count - 1] ?? posts.length;
  const told = posts.slice(0, at).filter((post) => post.kind === 'stereoSeparation');
  const firstLoad = loads[0] ?? posts.length;
  return { first: posts[0], percent: told.at(-1)?.percent, toldFirst: posts.slice(0, firstLoad).some((post) => post.kind === 'stereoSeparation') };
}

async function settled(page: Page): Promise<void> {
  await drawn(page);
  await page.evaluate(animationsEnded, null);
}

// XM header: songLength at byte 64, restartPos at byte 66 (u16 LE).
function shortened(module: Uint8Array, orders: number): Uint8Array {
  const copy = module.slice();
  const view = new DataView(copy.buffer);
  view.setUint16(64, orders, true);
  view.setUint16(66, 0, true);
  return copy;
}

function lengthOf(module: Uint8Array): { readonly seconds: number; readonly frames: number } {
  const parsed = HOST.openSong(module);
  if (!parsed.ok) throw new Error(`the module does not parse: ${parsed.error.kind}`);
  try {
    const { seconds } = parsed.value.measure(48000);
    return { seconds, frames: Math.round(seconds * 48000) };
  } finally {
    parsed.value.free();
  }
}

async function downloaded(page: Page, act: () => Promise<void>): Promise<{ readonly name: string; readonly bytes: Uint8Array }> {
  // Pair waitForEvent with act() so a throw in act() doesn't leave an unhandled download wait.
  const [download] = await Promise.all([page.waitForEvent('download', { timeout: 120000 }), act()]);
  assert.equal(await download.failure(), null, `${download.suggestedFilename()} saved`);
  return { name: download.suggestedFilename(), bytes: new Uint8Array(await readFile(await download.path())) };
}

function ascii(bytes: Uint8Array, at: number, length: number): string {
  return String.fromCharCode(...bytes.subarray(at, at + length));
}

function exportShare(page: Page): Promise<number> {
  return page.evaluate(() => {
    const bar = document.getElementById('export-bar');
    return bar instanceof HTMLProgressElement && document.getElementById('export-dialog')?.dataset['step'] === 'rendering' ? bar.value : -1;
  });
}

const focused = (page: Page): Promise<string | undefined> => page.evaluate(() => document.activeElement?.id);

function drawn(page: Page): Promise<void> {
  return page.evaluate(() => new Promise<void>((resolve) => { requestAnimationFrame(() => { requestAnimationFrame(() => { resolve(); }); }); }));
}

async function renderStarted(page: Page, start: () => Promise<void>): Promise<() => Promise<void>> {
  const spawned = page.waitForEvent('worker', { predicate: (worker: Worker) => worker.url().includes('/export.worker') });
  await start();
  const worker = await spawned;
  const closed = new Promise<void>((resolve) => { worker.once('close', () => { resolve(); }); });
  await page.waitForFunction(() => {
    const bar = document.getElementById('export-bar');
    return bar instanceof HTMLProgressElement && bar.value > 0.02;
  });
  return () => within(closed, WORKER_END_MS, 'the render ended and its worker was not terminated');
}

const WORKER_END_MS = 5000;

function within(promise: Promise<void>, ms: number, what: string): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<never>((_, reject) => { timer = setTimeout(() => { reject(new Error(what)); }, ms); });
  return Promise.race([promise, late]).finally(() => { clearTimeout(timer); });
}

async function dialogSettled(page: Page): Promise<void> {
  await page.locator('#export-dialog[open]').waitFor();
  await page.locator('#export-dialog').evaluate(animationsEnded);
}

function countShifts(): void {
  const scope = globalThis as typeof globalThis & { shifted?: number };
  scope.shifted = 0;
  new PerformanceObserver((list) => {
    for (const entry of list.getEntries()) {
      const shift = entry as PerformanceEntry & { value?: number; hadRecentInput?: boolean };
      if (shift.hadRecentInput !== true) scope.shifted = (scope.shifted ?? 0) + (shift.value ?? 0);
    }
  }).observe({ type: 'layout-shift', buffered: true });
}

function keepMediaHandlers(): void {
  const scope = globalThis as typeof globalThis & { handlers?: Record<string, unknown>; framesHeld?: boolean };
  const frame = window.requestAnimationFrame.bind(window);
  window.requestAnimationFrame = (callback) => frame((time) => {
    if (scope.framesHeld === true) window.requestAnimationFrame(callback);
    else callback(time);
  });
  scope.handlers = {};
  const register = navigator.mediaSession.setActionHandler.bind(navigator.mediaSession);
  navigator.mediaSession.setActionHandler = (action, handler) => {
    (scope.handlers as Record<string, unknown>)[action] = handler;
    register(action, handler);
  };
}

type Handlers = Record<string, ((details: { action: string; seekTime?: number }) => void) | null>;

function pressMedia(page: Page, action: string): Promise<void> {
  return page.evaluate((name) => {
    const handlers = (globalThis as typeof globalThis & { handlers?: Handlers }).handlers ?? {};
    const handler = handlers[name];
    if (typeof handler !== 'function') throw new Error(`no handler for ${name}`);
    handler({ action: name });
  }, action);
}

async function watchedPage(context: BrowserContext, problems: string[]): Promise<Page> {
  await context.addInitScript(watchPolicy);
  await context.addInitScript(keepMediaHandlers);
  const page = await context.newPage();
  page.on('console', (message) => {
    if (message.type() === 'error' || message.type() === 'warning') problems.push(`console ${message.type()}: ${message.text()}`);
  });
  page.on('pageerror', (error) => problems.push(`page error: ${error.message}`));
  return page;
}

const DEMO = fileURLToPath(new URL('../../web/public/demo.xm', import.meta.url));

interface StripView {
  readonly first: number;
  readonly last: number;
  readonly of: number;
  readonly muted: readonly number[];
  readonly solo: readonly number[];
  readonly left: boolean;
  readonly right: boolean;
}

function stripMatching(want: Partial<StripView>): StripView | false {
  const words = /^channels (\d+) to (\d+) of (\d+)$/.exec(document.getElementById('lanes-track')?.getAttribute('aria-valuetext') ?? '');
  const segments = [...document.querySelectorAll<HTMLElement>('#lanes-segments .segment')];
  const marked = (name: string): number[] => segments.flatMap((segment, index) => (segment.dataset[name] === 'true' ? [index + 1] : []));
  const can = (id: string): boolean => document.getElementById(id)?.getAttribute('aria-disabled') === 'false';
  const view: StripView = {
    first: Number(words?.[1] ?? -1),
    last: Number(words?.[2] ?? -1),
    of: Number(words?.[3] ?? -1),
    muted: marked('muted'),
    solo: marked('solo'),
    left: can('lanes-left'),
    right: can('lanes-right'),
  };
  return JSON.stringify({ ...view, ...want }) === JSON.stringify(view) ? view : false;
}

async function stripShows(page: Page, want: Partial<StripView>): Promise<StripView> {
  const view = await (await page.waitForFunction(stripMatching, want)).jsonValue();
  if (view === false) throw new Error('waitForFunction resolved on a strip it did not match');
  return view;
}

async function stripOf(page: Page): Promise<StripView> {
  await drawn(page);
  const view = await page.evaluate(stripMatching, {});
  if (view === false) throw new Error('the strip failed a match that asks for no field');
  return view;
}

async function stripReady(page: Page, channels: number): Promise<void> {
  await page.waitForFunction((count) => {
    const ready = document.getElementById('channels')?.dataset['ready'] === 'true';
    return ready && (document.getElementById('lanes-track')?.getAttribute('aria-valuetext') ?? '').endsWith(` of ${count}`);
  }, channels);
}

function allBut(count: number, except: number): readonly number[] {
  return Array.from({ length: count }, (_, index) => index + 1).filter((channel) => channel !== except);
}

function boxesOf(page: Page): Promise<readonly (readonly number[])[]> {
  return page.evaluate(() => ['channels', 'lanes-track', 'screen', 'orders', 'play-button', 'seek'].map((id) => {
    const box = document.getElementById(id)?.getBoundingClientRect();
    return box === undefined ? [] : [box.x, box.y, box.width, box.height];
  }));
}

async function folderOfModules(): Promise<string> {
  const folder = await mkdtemp(join(tmpdir(), 'lighttracker-smoke-'));
  await writeFile(join(folder, 'showcase-lead.xm'), SMOKE_LEAD_BYTES);
  await writeFile(join(folder, 'showcase-wide.xm'), showcaseModule('showcase-wide.xm'));
  await writeFile(join(folder, 'showcase-stereo.s3m'), showcaseModule('showcase-stereo.s3m'));
  await writeFile(join(folder, 'showcase-mono.s3m'), showcaseModule('showcase-mono.s3m'));
  await writeFile(join(folder, 'notes.txt'), 'not a module');
  return folder;
}

async function folderOfXmSongs(): Promise<string> {
  const folder = await mkdtemp(join(tmpdir(), 'lighttracker-smoke-'));
  await writeFile(join(folder, 'showcase-lead.xm'), SMOKE_LEAD_BYTES);
  await writeFile(join(folder, 'showcase-wide.xm'), showcaseModule('showcase-wide.xm'));
  return folder;
}

const { server, site } = await serve(ROOT, '/', 800);
const browser = await chromium.launch();
const problems: string[] = [];
const folder = await folderOfModules();
const xmSongs = await folderOfXmSongs();
const MODULE = join(xmSongs, 'showcase-lead.xm');
const SCREAM_TRACKER_MODULE = join(folder, 'showcase-stereo.s3m');
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await context.addInitScript(countShifts);
  const page = await watchedPage(context, problems);

  await page.goto(site);
  await page.waitForFunction(() => document.fonts.status === 'loaded');
  await drawn(page);
  await assertPolicy(page);
  assert.equal(await page.title(), PRODUCT.name);
  assert.equal(await page.locator('#welcome').isVisible(), true, 'the welcome shows before anything is added');
  const source = page.locator(`#welcome .about a[href="${PRODUCT.repository}"]`);
  assert.equal(await source.isVisible(), true, 'the welcome links to the repository');
  assert.equal(await source.getAttribute('target'), '_blank');
  assert.ok((await page.locator('#welcome .about').innerText()).startsWith(`${PRODUCT.name} ${PRODUCT.version} · `));
  await shoot(page, 'desktop-welcome');

  await page.setInputFiles('#files-input', MODULE);
  await page.locator('#song-title', { hasText: 'Showcase Lead' }).waitFor();
  assert.equal(await page.locator('#playlist-items li').count(), 1);
  await page.locator('#playlist-items li .length', { hasText: /\d\d:\d\d/ }).waitFor();

  await page.click('#play-button');
  await page.locator('#play-button[aria-label="Pause"]').waitFor();
  await timeMoves(page, 2);
  const ink = await inkOnStage(page);
  assert.ok(ink > 0.02, `the stage shows the song: ${(ink * 100).toFixed(1)}% of its pixels drawn`);
  assert.equal(await page.evaluate(() => navigator.mediaSession.metadata?.title), 'Showcase Lead', 'the system shows the song');
  await shoot(page, 'desktop-playing');

  const press = (action: string): Promise<void> => pressMedia(page, action);
  await page.evaluate(() => { Object.assign(globalThis, { framesHeld: true }); });
  await press('pause');
  await page.waitForFunction(() => navigator.mediaSession.playbackState === 'paused', undefined, { timeout: 5000 });
  await page.evaluate(() => { Object.assign(globalThis, { framesHeld: false }); });
  await page.locator('#play-button[aria-label="Play"]').waitFor();
  await press('play');
  await page.locator('#play-button[aria-label="Pause"]').waitFor();

  await page.setInputFiles('#folder-input', folder);
  await page.locator('#playlist-items li').nth(4).waitFor();
  assert.equal(await page.locator('#playlist-items li').count(), 5, 'the folder adds its four modules');
  await page.locator('#toast-text', { hasText: 'left out 1 file' }).waitFor();

  await press('nexttrack');
  await page.waitForFunction(() => document.querySelector('#playlist-items li[data-state="current"] .index')?.textContent === '02');
  await page.locator('#play-button[aria-label="Pause"]').waitFor();
  await press('stop');
  await page.locator('#play-button[aria-label="Play"]').waitFor();
  assert.equal(clockOf(await page.locator('#elapsed').textContent()), 0, 'stop returns to the start');

  await page.click('#remove-current-button');
  await page.locator('#toast-text', { hasText: 'Removed 1 song' }).waitFor();
  await page.waitForFunction(() => document.querySelectorAll('#playlist-items li').length === 4);
  assert.equal(await page.locator('#playlist-items li').count(), 4, 'only the current song was removed');
  await page.click('#toast-action');
  await page.waitForFunction(() => document.querySelectorAll('#playlist-items li').length === 5);
  await page.locator('#playlist-items li[data-state="current"] .index', { hasText: '02' }).waitFor();

  await page.waitForTimeout(600);
  await page.reload();
  const restored = await page
    .waitForFunction(() => document.querySelectorAll('#playlist-items li').length === 5, undefined, { timeout: 20000 })
    .then(() => true, () => false);
  assert.ok(restored, `the playlist comes back: ${await page.locator('#playlist-items li').count()} rows, logged ${JSON.stringify(problems)}`);
  await page.locator('#playlist-items li[data-state="current"] .index', { hasText: '02' }).waitFor();

  await page.setViewportSize({ width: 390, height: 844 });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  assert.equal(overflow, 0, 'the page does not scroll sideways on a phone');
  for (const id of ['play-button', 'previous-button', 'next-button', 'stop-button']) {
    const box = await page.locator(`#${id}`).boundingBox();
    assert.ok(box !== null && box.width >= 44 && box.height >= 44, `#${id} is at least 44 px on a phone`);
  }
  await shoot(page, 'phone');
  const shifted = await page.evaluate(() => (globalThis as typeof globalThis & { shifted?: number }).shifted ?? 0);
  assert.ok(shifted < 0.01, `nothing moved on its own: layout shift ${shifted.toFixed(4)}`);

  const phone = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true });
  const noted = await watchedPage(phone, problems);
  await noted.goto(site);
  const notedBytes = await readFile(MODULE);
  // Inject out-of-range tempo (300) at byte 78 and missing pattern (99) at byte 80.
  const twoNotesBytes = Buffer.from(notedBytes);
  twoNotesBytes.writeUInt16LE(300, 78);
  twoNotesBytes[80] = 99;
  await noted.setInputFiles('#files-input', [
    { name: 'showcase-lead, repaired.xm', mimeType: 'audio/x-xm', buffer: twoNotesBytes },
    { name: 'showcase-lead.xm', mimeType: 'audio/x-xm', buffer: notedBytes },
  ]);
  await noted.locator('#song-text-button.noted:not([disabled])').waitFor();
  const target = await noted.locator('#song-text-button').boundingBox();
  assert.ok(
    target !== null && target.width >= 44 && target.height >= 44 && target.x >= 0 && target.x + target.width <= 390 && target.y + target.height <= 844,
    `the song text's button is a 44 px target in view on a phone: ${JSON.stringify(target)}`,
  );
  assert.equal(await noted.locator('#song-text-button').getAttribute('aria-label'), 'Song text, 2 notes');
  const dot = (page: Page): Promise<string> => page.locator('#song-text-button').evaluate((element) => getComputedStyle(element, '::after').content);
  assert.notEqual(await dot(noted), 'none', 'a dot marks the notes');
  await shoot(noted, 'phone-notes');
  await noted.click('#next-button');
  await noted.locator('#song-text-button[aria-label="Song text"]:not(.noted):not([disabled])').waitFor();
  assert.equal(await dot(noted), 'none', 'a song without notes has no dot');
  await phone.close();

  const firstVisit = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const visitor = await watchedPage(firstVisit, problems);
  await visitor.goto(site);
  await visitor.click('#welcome-demo');
  await visitor.waitForFunction((title) => document.querySelector('#playlist-items li .title')?.textContent === title, `${PRODUCT.name} demo`);
  assert.equal(await visitor.locator('#playlist-items li').count(), 1, 'the press adds one entry');
  await visitor.locator('#play-button[aria-label="Pause"]').waitFor();
  await timeMoves(visitor, 2);
  await firstVisit.close();

  const screamTracker = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const listener = await watchedPage(screamTracker, problems);
  await listener.goto(site);
  assert.equal(await listener.locator('#files-input').getAttribute('accept'), FILE_INPUT_ACCEPT);
  await listener.setInputFiles('#files-input', SCREAM_TRACKER_MODULE);
  await listener.locator('#song-title', { hasText: 'Showcase Stereo' }).waitFor();
  await listener.click('#play-button');
  await listener.locator('#play-button[aria-label="Pause"]').waitFor();
  await timeMoves(listener, 2);
  const s3mInk = await inkOnStage(listener);
  assert.ok(s3mInk > 0.02, `the stage shows the S3M: ${(s3mInk * 100).toFixed(1)}% of its pixels drawn`);
  const s3mFrames = lengthOf(new Uint8Array(await readFile(SCREAM_TRACKER_MODULE))).frames;
  const s3mWav = await downloaded(listener, async () => {
    await listener.keyboard.press('e');
    await listener.locator('#export-dialog[open][data-step="choosing"]').waitFor();
    await listener.click('#export-choice-wav');
  });
  assert.equal(s3mWav.name, 'Showcase Stereo.wav');
  assert.deepEqual([ascii(s3mWav.bytes, 0, 4), ascii(s3mWav.bytes, 8, 4), s3mWav.bytes.length], ['RIFF', 'WAVE', 44 + 4 * s3mFrames], 'the S3M exported whole');
  await screamTracker.close();

  const crafted = await craftedSongs();
  try {
    for (const song of crafted.songs) {
      assert.ok(song.letters.every((letters) => song.text.includes(letters)), `premise: ${JSON.stringify(song.text)} holds ${song.letters.join(', ')}`);
      const tracking = await browser.newContext({ viewport: { width: 1280, height: 800 } });
      await tracking.addInitScript(recordDrawnTexts);
      const tracked = await watchedPage(tracking, problems);
      await tracked.goto(site);
      await tracked.setInputFiles('#files-input', song.path);
      await tracked.locator('#song-title', { hasText: song.title }).waitFor();
      await tracked.locator('#channels[data-ready="true"]').waitFor();
      for (let step = 0; step < 3 && (await tracked.locator('#zoom-in').getAttribute('aria-disabled')) !== 'true'; step++) {
        await tracked.click('#zoom-in');
        await drawn(tracked);
      }
      await tracked.click('#play-button');
      await tracked.locator('#play-button[aria-label="Pause"]').waitFor();
      await timeMoves(tracked, 2);
      const texts = await drawnTexts(tracked);
      assert.ok(
        song.letters.every((letters) => texts.some((drawnText) => drawnText.includes(letters))),
        `${basename(song.path)} draws literal format letters ${JSON.stringify(song.letters)}; drawn: ${JSON.stringify(texts.slice(0, 60))}`,
      );
      assert.ok(texts.includes(song.text), `${basename(song.path)} shows ${JSON.stringify(song.text)} on the stage; drawn: ${JSON.stringify(texts.slice(0, 60))}`);
      await tracking.close();
    }
  } finally {
    await rm(crafted.folder, { recursive: true, force: true });
  }

  const exporting = await watchedPage(await browser.newContext({ viewport: { width: 1280, height: 800 } }), problems);
  let downloads = 0;
  exporting.on('download', () => { downloads++; });
  const whole = new Uint8Array(await readFile(MODULE));
  const song = lengthOf(whole);
  await exporting.goto(site);
  await exporting.setInputFiles('#files-input', MODULE);
  await exporting.locator('#export-button:not([disabled])').waitFor();
  await exporting.click('#play-button');
  await exporting.locator('#play-button[aria-label="Pause"]').waitFor();

  await exporting.keyboard.press('e');
  await exporting.locator('#export-dialog[open][data-step="choosing"]').waitFor();
  await dialogSettled(exporting);
  assert.equal(await exporting.locator('#export-title').textContent(), 'Export ‘Showcase Lead’');
  assert.equal(await exporting.locator('#export-channels').isVisible(), true, 'screen export shows the channel choice');
  assert.equal(await exporting.locator('#export-channels-all').getAttribute('aria-pressed'), 'true');
  assert.equal(await exporting.locator('#export-channels-unmuted').isDisabled(), true, 'Without muted is disabled with no muted channels');
  assert.equal(await exporting.locator('#export-channels-unmuted').textContent(), 'Without muted');
  assert.equal(await focused(exporting), 'export-choice-wav', 'the focus moves into the dialog');
  assert.equal(await exporting.locator('#export-size-wav').textContent(), sizeWords(44 + 4 * song.frames), "WAV's size, exact");
  await shoot(exporting, 'export-choices');

  const playedFrom = clockOf(await exporting.locator('#elapsed').textContent());
  const telemetryFrom = await telemetryPosition(exporting);
  let rendered: (() => Promise<void>) | undefined;
  const wav = await downloaded(exporting, async () => {
    rendered = await renderStarted(exporting, () => exporting.click('#export-choice-wav'));
    await exporting.waitForFunction(() => {
      const bar = document.getElementById('export-bar');
      return bar instanceof HTMLProgressElement && bar.value > 0.3;
    });
    await shoot(exporting, 'export-rendering');
  });
  const playedTo = clockOf(await exporting.locator('#elapsed').textContent());
  const telemetryTo = await telemetryPosition(exporting);
  assert.ok(playedTo - playedFrom >= 3, `the song played on while it rendered: ${playedFrom} s, then ${playedTo} s`);
  assert.ok(
    telemetryFrom !== null && telemetryTo !== null && telemetryTo !== telemetryFrom,
    `the worklet advanced the song while it rendered: ${telemetryFrom ?? 'none'}, then ${telemetryTo ?? 'none'}`,
  );
  assert.equal(wav.name, 'Showcase Lead.wav');
  assert.deepEqual([ascii(wav.bytes, 0, 4), ascii(wav.bytes, 8, 4), ascii(wav.bytes, 12, 4), ascii(wav.bytes, 36, 4)], ['RIFF', 'WAVE', 'fmt ', 'data']);
  const header = new DataView(wav.bytes.buffer);
  assert.deepEqual([header.getUint16(22, true), header.getUint32(24, true), header.getUint16(34, true)], [2, 48000, 16], 'stereo, 48 kHz, 16-bit');
  assert.equal(header.getUint32(40, true), 4 * song.frames, "the data chunk holds the song's frames");
  assert.equal(wav.bytes.length, 44 + 4 * song.frames, `the file is the song's ${song.frames} frames at 48 kHz`);
  await exporting.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  assert.equal(await focused(exporting), 'export-button', 'the focus returns to the Export button');
  assert.ok(rendered !== undefined, 'premise: the WAV render ran in a worker');
  await rendered();

  await exporting.click('#export-button');
  await exporting.locator('#export-dialog[open][data-step="choosing"]').waitFor();
  await exporting.keyboard.press('s');
  await exporting.keyboard.press('e');
  await drawn(exporting);
  assert.equal(await exporting.locator('#play-button').getAttribute('aria-label'), 'Pause', 'S did not stop the song');

  const canceled = await renderStarted(exporting, () => exporting.click('#export-choice-flac'));
  await exporting.click('#export-dismiss');
  await canceled();
  await exporting.locator('#export-dialog[open][data-step="choosing"]').waitFor();
  assert.equal(await exportShare(exporting), -1, 'the render is gone');
  assert.equal(await focused(exporting), 'export-choice-flac', 'the canceled choice has the focus');

  const escaped = await renderStarted(exporting, () => exporting.click('#export-choice-ogg'));
  await exporting.keyboard.press('Escape');
  await escaped();
  await exporting.locator('#export-dialog[open][data-step="choosing"]').waitFor();
  assert.equal(downloads, 1, 'the canceled renders saved nothing');
  await exporting.keyboard.press('Escape');
  await exporting.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  assert.equal(await focused(exporting), 'export-button', 'Escape closes the dialog, the focus back on its button');

  // Focus #separation in the open-mutation microtask (after the page's observer, before async close) to verify close doesn't clobber it.
  await exporting.click('#export-button');
  await exporting.locator('#export-dialog[open][data-step="choosing"]').waitFor();
  await exporting.locator('#export-dialog').evaluate((dialog) => {
    const observer = new MutationObserver(() => {
      if (dialog.hasAttribute('open')) return;
      observer.disconnect();
      document.getElementById('separation')?.focus();
    });
    observer.observe(dialog, { attributes: true, attributeFilter: ['open'] });
    Object.assign(globalThis, { exportClosed: new Promise<void>((resolve) => { dialog.addEventListener('close', () => { resolve(); }, { once: true }); }) });
  });
  await exporting.keyboard.press('Escape');
  await exporting.evaluate(() => (globalThis as typeof globalThis & { exportClosed?: Promise<void> }).exportClosed);
  assert.equal(await focused(exporting), 'separation', 'the control focused as the dialog closed keeps the focus');
  await exporting.keyboard.press('ArrowRight');
  await exporting.locator('#separation[aria-valuetext="120%"]').waitFor({ state: 'attached' });
  assert.equal(await exporting.locator('#separation-value').textContent(), '120%', 'the key pressed there moves that control');
  assert.equal(await focused(exporting), 'separation', 'and the focus stays on it');
  await exporting.keyboard.press('ArrowLeft');
  await exporting.locator('#separation[aria-valuetext="100%"]').waitFor({ state: 'attached' });

  const short = shortened(whole, 2);
  await exporting.setInputFiles('#files-input', { name: 'showcase-lead, two orders.xm', mimeType: 'audio/x-xm', buffer: Buffer.from(short) });
  await exporting.locator('#playlist-items li').nth(1).waitFor();
  await exporting.click('#export-button');
  const stopped = await renderStarted(exporting, () => exporting.click('#export-choice-flac'));
  await pressMedia(exporting, 'nexttrack');
  await stopped();
  await exporting.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  await exporting.locator('#toast-text', { hasText: 'Stopped exporting ‘Showcase Lead’.' }).waitFor();
  await exporting.locator('#length', { hasText: clock(lengthOf(short).seconds) }).waitFor();
  assert.equal(downloads, 1, 'the stopped render saved nothing');

  await exporting.locator('#export-button:not([disabled])').waitFor();
  const formats = [
    ['flac', (bytes: Uint8Array) => ascii(bytes, 0, 4) === 'fLaC'],
    ['mp3', (bytes: Uint8Array) => (bytes[0] === 0xff && ((bytes[1] ?? 0) & 0xe0) === 0xe0) || ascii(bytes, 0, 3) === 'ID3'],
    ['ogg', (bytes: Uint8Array) => ascii(bytes, 0, 4) === 'OggS'],
  ] as const;
  for (const [format, begins] of formats) {
    await exporting.click('#export-button');
    const file = await downloaded(exporting, () => exporting.click(`#export-choice-${format}`));
    assert.equal(file.name, `Showcase Lead.${format}`);
    assert.ok(begins(file.bytes), `${file.name} begins as ${format}: ${Array.from(file.bytes.subarray(0, 4), (byte) => byte.toString(16)).join(' ')}`);
  }
  assert.equal(downloads, 4, 'one file for each export that ran to its end');

  await exporting.setViewportSize({ width: 390, height: 844 });
  await exporting.click('#export-button');
  await dialogSettled(exporting);
  const sheet = await exporting.locator('#export-dialog').boundingBox();
  assert.ok(sheet !== null && Math.abs(sheet.y + sheet.height - 844) <= 1 && sheet.width >= 389, `the dialog is a sheet on the bottom edge: ${JSON.stringify(sheet)}`);
  await shoot(exporting, 'export-phone');
  await exporting.keyboard.press('Escape');
  await exporting.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });

  const unreachable = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await unreachable.route('**/ogg*.wasm', (route) => route.abort());
  const logged: string[] = [];
  const refused = await watchedPage(unreachable, logged);
  await refused.goto(site);
  await refused.setInputFiles('#files-input', { name: 'showcase-lead, two orders.xm', mimeType: 'audio/x-xm', buffer: Buffer.from(short) });
  await refused.locator('#export-button:not([disabled])').waitFor();
  await refused.click('#export-button');
  await refused.click('#export-choice-ogg');
  await refused.locator('#export-dialog[open][data-step="failed"]').waitFor();
  assert.equal(await refused.locator('#export-reason').textContent(), exportFailureWords({ kind: 'vorbisUnavailable' }, 1));
  assert.equal(await refused.locator('#export-dismiss').textContent(), 'Close');
  assert.equal(await focused(refused), 'export-dismiss', 'the focus is on Close');
  await shoot(refused, 'export-failed');
  await refused.click('#export-dismiss');
  await refused.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  assert.equal(await focused(refused), 'export-button', 'Close gives the focus back to the Export button');
  const flac = await downloaded(refused, async () => {
    await refused.click('#export-button');
    await refused.click('#export-choice-flac');
  });
  assert.equal(ascii(flac.bytes, 0, 4), 'fLaC', 'the other formats still work');
  assert.equal(logged.length, 1, `one line logged: ${JSON.stringify(logged)}`);
  assert.match(logged[0] ?? '', /^console error: lighttracker: the Ogg Vorbis encoder could not be fetched/);

  const lanes = await watchedPage(await browser.newContext({ viewport: { width: 1280, height: 800 } }), problems);
  await lanes.goto(site);
  await lanes.setInputFiles('#files-input', MODULE);
  await lanes.locator('#song-title', { hasText: 'Showcase Lead' }).waitFor();
  await lanes.click('#play-button');
  await stripReady(lanes, 30);
  let strip = await stripShows(lanes, { first: 1, of: 30 });
  const shown = strip.last - strip.first + 1;
  assert.deepEqual([strip.first, strip.of, strip.left, strip.right], [1, 30, false, true], `the strip shows the 30 channels from the first: ${JSON.stringify(strip)}`);
  assert.ok(shown > 1 && shown < 30, `premise: some channels are off the screen (${shown} on it)`);
  await lanes.waitForFunction(() => [...document.querySelectorAll<HTMLElement>('#lanes-segments .segment')].some((segment) => Number(segment.style.getPropertyValue('--light')) > 0));
  for (const id of ['lanes-left', 'lanes-right', 'zoom-out', 'zoom-in']) {
    const box = await lanes.locator(`#${id}`).boundingBox();
    assert.ok(box !== null && box.width >= 32 && box.height >= 32, `#${id} is at least 32 px on a desktop`);
  }

  await lanes.click('#lanes-right');
  strip = await stripShows(lanes, { first: 2 });
  assert.deepEqual([strip.first, strip.last, strip.left], [2, shown + 1, true], 'the right arrow moves the window one lane');
  await lanes.click('#lanes-left');
  assert.equal((await stripShows(lanes, { first: 1 })).first, 1, 'the left arrow moves it back');
  const arrow = await lanes.locator('#lanes-right').boundingBox();
  assert.ok(arrow !== null, 'premise: the right arrow is on the page');
  const hold = async (ms: number): Promise<void> => {
    await lanes.mouse.move(arrow.x + arrow.width / 2, arrow.y + arrow.height / 2);
    await lanes.mouse.down();
    await lanes.waitForTimeout(ms);
    await lanes.mouse.up();
  };
  await hold(200);
  assert.equal((await stripShows(lanes, { first: 2 })).first, 2, 'a press shorter than 400 ms steps one lane');
  await lanes.click('#lanes-left');
  await hold(1000);
  const held = (await stripOf(lanes)).first;
  assert.ok(held >= 6, `held for a second, the arrow steps again and again (1 + about (1000 - 400) / 80): from 1 to ${held}`);
  await lanes.waitForTimeout(300);
  assert.equal((await stripOf(lanes)).first, held, 'and stops when let go');

  await lanes.locator('#lanes-segments .segment').last().click();
  strip = await stripShows(lanes, { last: 30 });
  assert.deepEqual([strip.first, strip.last, strip.right], [31 - shown, 30, false], 'channel 30 is on the screen, last');
  await lanes.keyboard.press('[');
  assert.equal((await stripShows(lanes, { first: 30 - shown })).first, 30 - shown, '[ steps one lane left');
  await lanes.keyboard.press(']');
  assert.equal((await stripShows(lanes, { first: 31 - shown })).first, 31 - shown, '] steps one lane right');

  await lanes.focus('#lanes-track');
  await lanes.keyboard.press('Home');
  assert.equal((await stripShows(lanes, { first: 1 })).first, 1, 'Home: the first lanes');
  const playedBefore = clockOf(await lanes.locator('#elapsed').textContent());
  await lanes.keyboard.press('ArrowRight');
  assert.equal((await stripShows(lanes, { first: 2 })).first, 2, 'the right arrow key steps one lane');
  assert.ok(Math.abs(clockOf(await lanes.locator('#elapsed').textContent()) - playedBefore) <= 2, 'and does not move the song to its next order');
  await lanes.keyboard.press('PageDown');
  assert.equal((await stripShows(lanes, { first: Math.min(2 + shown, 31 - shown) })).first, Math.min(2 + shown, 31 - shown), 'PageDown: a screen of lanes on');
  await lanes.keyboard.press('End');
  assert.equal((await stripShows(lanes, { last: 30 })).last, 30, 'End: the last lanes');
  await lanes.keyboard.press('Home');
  assert.equal((await stripShows(lanes, { first: 1 })).first, 1, 'Home again: a digit names a lane as the screen shows it');

  await lanes.keyboard.press('2');
  assert.deepEqual((await stripShows(lanes, { muted: [2] })).muted, [2], 'premise: 2 mutes the second lane');
  await lanes.keyboard.press('Shift+Digit1');
  strip = await stripShows(lanes, { solo: [1] });
  assert.deepEqual([strip.solo, strip.muted], [[1], allBut(30, 1)], 'Shift 1 solos the first lane');
  assert.equal(await lanes.locator('#lanes-segments .segment').first().getAttribute('title'), 'Channel 1, solo');
  const litInSolo = await lanes.evaluate(() => [...document.querySelectorAll<HTMLElement>('#lanes-segments .segment')].flatMap((segment, index) => (Number(segment.style.getPropertyValue('--light') || '0') > 0 ? [index + 1] : [])));
  assert.ok(litInSolo.every((channel) => channel === 1), `a muted channel's segment is dark: lit ${JSON.stringify(litInSolo)}`);
  await lanes.keyboard.press('Shift+Digit1');
  strip = await stripShows(lanes, { solo: [] });
  assert.deepEqual([strip.solo, strip.muted], [[], [2]], 'Shift 1 again brings back the mutes from before');

  const canvas = await lanes.locator('#screen').boundingBox();
  assert.ok(canvas !== null, 'premise: the canvas is on the page');
  const cap = { x: canvas.x + canvas.width - 12, y: canvas.y + 24 };
  const lastOnScreen = (await stripShows(lanes, {})).last;
  await lanes.mouse.dblclick(cap.x, cap.y);
  strip = await stripShows(lanes, { solo: [lastOnScreen] });
  assert.deepEqual([strip.solo, strip.muted], [[lastOnScreen], allBut(30, lastOnScreen)], 'a double-click on a cap solos its lane');
  await lanes.mouse.dblclick(cap.x, cap.y);
  strip = await stripShows(lanes, { solo: [] });
  assert.deepEqual([strip.solo, strip.muted], [[], [2]], 'a double-click on the soloed cap brings back the mutes');
  await lanes.keyboard.press('2');

  await lanes.click('#zoom-out');
  strip = await stripOf(lanes);
  const zoomedOut = strip.last - strip.first + 1;
  assert.ok(zoomedOut > shown, `[-] shows more lanes: ${shown}, then ${zoomedOut}`);
  await lanes.waitForTimeout(600);
  await lanes.reload();
  await stripReady(lanes, 30);
  strip = await stripShows(lanes, { of: 30 });
  assert.equal(strip.last - strip.first + 1, zoomedOut, 'the zoom holds after a reload');
  await lanes.click('#zoom-in');
  strip = await stripOf(lanes);
  assert.equal(strip.last - strip.first + 1, shown, '[+] steps back to what fits the song');

  await lanes.keyboard.press('?');
  await lanes.locator('#keys-sheet[open]').waitFor();
  await lanes.locator('#keys-sheet').evaluate(animationsEnded);
  assert.ok((await lanes.locator('#keys-sheet').textContent())?.includes('Space'), 'the sheet lists Space');
  const keyRows = await lanes.locator('#keys-sheet .row').evaluateAll((rows) =>
    rows.map((row) => [...row.querySelectorAll('kbd')].map((key) => {
      const box = key.getBoundingClientRect();
      return { top: box.top, height: box.height };
    })));
  assert.ok(keyRows.flat().length > 10, `premise: the sheet shows its keys (${keyRows.flat().length})`);
  for (const keys of keyRows) {
    assert.deepEqual(keys.map(({ height }) => height), keys.map(() => 24), `every key is 24 px tall: ${JSON.stringify(keys)}`);
    assert.equal(new Set(keys.map(({ top }) => top)).size <= 1, true, `the keys of a row stand level: ${JSON.stringify(keys)}`);
  }
  const fractionalLines = await lanes.evaluate(() =>
    [...document.querySelectorAll('body *')]
      .map((element) => ({ element, lineHeight: getComputedStyle(element).lineHeight }))
      .filter(({ lineHeight }) => lineHeight !== 'normal' && !Number.isInteger(Number.parseFloat(lineHeight)))
      .map(({ element, lineHeight }) => `${element.tagName.toLowerCase()}.${[...element.classList].join('.')} ${lineHeight}`));
  assert.deepEqual(fractionalLines, [], 'every line box is a whole number of pixels');
  const offGrid = await lanes.evaluate(() =>
    [...document.querySelectorAll('.header .mark svg, .header .icon-button, .header .icon-button svg, #order-row .order, #order-row .icon-button')]
      .map((element) => ({ name: `${element.tagName.toLowerCase()}#${element.id}`, top: element.getBoundingClientRect().top }))
      .filter(({ top }) => !Number.isInteger(top)));
  assert.deepEqual(offGrid, [], 'the header and the order row stand on whole pixels');
  await lanes.keyboard.press('Escape');
  await lanes.locator('#keys-sheet:not([open])').waitFor({ state: 'attached' });
  await lanes.click('#keys-button');
  await lanes.locator('#keys-sheet[open]').waitFor();
  await lanes.click('#keys-close');
  await lanes.locator('#keys-sheet:not([open])').waitFor({ state: 'attached' });
  assert.equal(await focused(lanes), 'keys-button', 'the focus returns to the keys button');

  await lanes.locator('#orders[data-ready="true"]').waitFor();
  const envelope = await lanes.evaluate(() => {
    const glass = document.querySelector('.glass')?.getBoundingClientRect();
    const ch = document.getElementById('channels')?.getBoundingClientRect();
    const sc = document.getElementById('screen')?.getBoundingClientRect();
    const ord = document.getElementById('orders')?.getBoundingClientRect();
    const dock = document.querySelector('.dock')?.getBoundingClientRect();
    if (!glass || !ch || !sc || !ord || !dock) return null;
    return {
      insideGlass: ch.top >= glass.top - 1 && ch.bottom <= sc.top + 1 && sc.bottom <= ord.top + 1 && ord.bottom <= glass.bottom + 1,
      aboveDock: ord.bottom <= dock.top + 1,
    };
  });
  assert.deepEqual(envelope, { insideGlass: true, aboveDock: true }, 'coupled stage & dock envelope');
  await lanes.click('#orders button.order[data-order="2"]');
  await lanes.waitForFunction(() => (document.getElementById('telemetry-order')?.textContent ?? '').startsWith('02/'));
  assert.equal(await lanes.locator('#play-button').getAttribute('data-playing'), 'false', 'order jump keeps a cued song cued');
  assert.equal(await lanes.locator('#orders button.order[data-order="2"]').getAttribute('aria-current'), 'true');
  assert.equal(await lanes.locator('#orders button.order[data-order="2"]').getAttribute('tabindex'), '0', 'clicked order holds roving tab stop');
  assert.equal(await lanes.locator('#orders button.order[data-order="0"]').getAttribute('tabindex'), '-1', 'prior order releases roving tab stop');
  assert.equal(await lanes.locator('#seek').isDisabled(), false, 'Dock seek slider stays free');
  await lanes.focus('#orders button.order[data-order="2"]');
  await lanes.keyboard.press('ArrowRight');
  assert.equal(await lanes.evaluate(() => (document.activeElement instanceof HTMLElement ? document.activeElement.dataset['order'] : undefined)), '3', 'ArrowRight focuses order 03');
  await drawn(lanes);
  assert.ok((await lanes.locator('#telemetry-order').textContent())?.startsWith('02/'), 'ArrowRight in #orders does not seek');
  await lanes.keyboard.press('Enter');
  await lanes.waitForFunction(() => (document.getElementById('telemetry-order')?.textContent ?? '').startsWith('03/'));

  const orderStrip = (): Promise<{ readonly scroll: number; readonly max: number }> => lanes.evaluate(() => {
    const strip = document.getElementById('orders');
    return { scroll: strip?.scrollLeft ?? -1, max: strip === null ? -1 : strip.scrollWidth - strip.clientWidth };
  });
  const wholly = (order: number): Promise<boolean> => lanes.evaluate((wanted) => {
    const strip = document.getElementById('orders')?.getBoundingClientRect();
    const button = document.querySelector(`#orders button.order[data-order="${String(wanted)}"]`)?.getBoundingClientRect();
    return strip !== undefined && button !== undefined && button.left >= strip.left - 0.5 && button.right <= strip.right + 0.5;
  }, order);
  const disabled = async (id: string): Promise<boolean> => (await lanes.locator(`#${id}`).getAttribute('aria-disabled')) === 'true';
  const stepOrdersTo = async (target: number, key: 'ArrowLeft' | 'ArrowRight'): Promise<void> => {
    const telemetryOrder = async (): Promise<number> => Number.parseInt((await lanes.locator('#telemetry-order').textContent())?.slice(0, 2) ?? '', 16);
    for (let at = await telemetryOrder(), presses = 0; at !== target && presses < 64; at = await telemetryOrder(), presses++) {
      await lanes.keyboard.press(key);
      await lanes.waitForFunction((was) => Number.parseInt((document.getElementById('telemetry-order')?.textContent ?? '').slice(0, 2), 16) !== was, at);
    }
  };
  for (const id of ['orders-earlier', 'orders-later']) {
    const box = await lanes.locator(`#${id}`).boundingBox();
    assert.ok(box !== null && box.width >= 32 && box.height >= 32, `#${id} is at least 32 px on a desktop`);
  }
  assert.equal(await wholly(42), false, 'premise: the last order, 2A, starts out past the strip\'s edge');
  assert.deepEqual([await disabled('orders-earlier'), await disabled('orders-later')], [true, false], 'at the start only the later arrow acts');
  await lanes.mouse.move(0, 0);
  await lanes.locator('#play-button').focus();
  await stepOrdersTo(33, 'ArrowRight');
  await lanes.waitForFunction(() => (document.getElementById('telemetry-order')?.textContent ?? '').startsWith('21/'));
  await lanes.waitForFunction(() => document.querySelector('#orders button.order[aria-current="true"]')?.getAttribute('data-order') === '33');
  assert.equal(await wholly(33), true, 'the playing order, 21, is brought into view');
  const followed = await orderStrip();
  assert.ok(followed.scroll > 0, `premise: following order 21 scrolled the strip (${JSON.stringify(followed)})`);
  await lanes.hover('#orders');
  await stepOrdersTo(13, 'ArrowLeft');
  await lanes.waitForFunction(() => (document.getElementById('telemetry-order')?.textContent ?? '').startsWith('0D/'));
  await drawn(lanes);
  assert.equal((await orderStrip()).scroll, followed.scroll, 'the strip does not slide under a resting pointer');
  for (let press = 0; press < 10 && !(await disabled('orders-earlier')); press++) {
    const before = (await orderStrip()).scroll;
    await lanes.click('#orders-earlier');
    await lanes.waitForFunction((was) => (document.getElementById('orders')?.scrollLeft ?? was) < was, before);
  }
  assert.equal((await orderStrip()).scroll, 0, 'the earlier arrow reaches the first orders');
  assert.equal(await wholly(15), true, 'order 0F is in view');
  await lanes.click('#orders button.order[data-order="15"]');
  await lanes.waitForFunction(() => (document.getElementById('telemetry-order')?.textContent ?? '').startsWith('0F/'));
  await lanes.mouse.move(0, 0);
  assert.equal(await lanes.evaluate(() => document.getElementById('orders')?.contains(document.activeElement)), false, 'the click left the focus out of the strip');
  const clicked = await orderStrip();
  for (let press = 0; press < 6; press++) {
    const was = await lanes.locator('#telemetry-order').textContent();
    await lanes.keyboard.press('Shift+ArrowRight');
    await lanes.waitForFunction((before) => document.getElementById('telemetry-order')?.textContent !== before, was);
  }
  await lanes.waitForFunction(() => {
    const strip = document.getElementById('orders')?.getBoundingClientRect();
    const playing = document.querySelector('#orders button.order[aria-current="true"]')?.getBoundingClientRect();
    return strip !== undefined && playing !== undefined && playing.left >= strip.left - 0.5 && playing.right <= strip.right + 0.5;
  });
  assert.ok((await orderStrip()).scroll > clicked.scroll, `the strip followed play after a click (${JSON.stringify(clicked)})`);
  for (let press = 0; press < 10 && !(await disabled('orders-earlier')); press++) {
    const before = (await orderStrip()).scroll;
    await lanes.click('#orders-earlier');
    await lanes.waitForFunction((was) => (document.getElementById('orders')?.scrollLeft ?? was) < was, before);
  }
  let presses = 0;
  for (; presses < 10 && !(await disabled('orders-later')); presses++) {
    const before = (await orderStrip()).scroll;
    await lanes.click('#orders-later');
    await lanes.waitForFunction((was) => (document.getElementById('orders')?.scrollLeft ?? was) > was, before);
  }
  const end = await orderStrip();
  assert.ok(presses >= 1 && Math.abs(end.scroll - end.max) <= 1, `the later arrow reaches the end in ${String(presses)} presses (${JSON.stringify(end)})`);
  assert.deepEqual([await disabled('orders-earlier'), await disabled('orders-later')], [false, true], 'at the end only the earlier arrow acts');
  assert.equal(await wholly(42), true, 'the last order is in view');
  await lanes.click('#orders button.order[data-order="42"]');
  await lanes.waitForFunction(() => (document.getElementById('telemetry-order')?.textContent ?? '').startsWith('2A/'));
  await lanes.hover('#orders');
  await lanes.mouse.wheel(0, -100);
  await lanes.waitForFunction((was) => (document.getElementById('orders')?.scrollLeft ?? was) < was - 50, end.scroll);
  const wheeled = (await orderStrip()).scroll;
  await lanes.mouse.wheel(0, 100);
  await lanes.waitForFunction((was) => (document.getElementById('orders')?.scrollLeft ?? was) > was + 50, wheeled);
  await lanes.focus('#orders button.order[data-order="42"]');
  await lanes.keyboard.press('PageUp');
  const paged = Number(await lanes.evaluate(() => (document.activeElement instanceof HTMLElement ? document.activeElement.dataset['order'] : undefined)));
  assert.ok(paged < 42 - 1, `PgUp moves the focus more than one order back (to ${String(paged)})`);
  assert.equal(await wholly(paged), true, 'the order PgUp focuses is wholly in view');
  assert.ok((await lanes.locator('#telemetry-order').textContent())?.startsWith('2A/'), 'PgUp in #orders does not seek');
  await lanes.mouse.move(0, 0);
  await lanes.evaluate(() => {
    const el = document.getElementById('orders');
    if (el) el.scrollLeft = 200;
  });

  await lanes.setInputFiles('#files-input', DEMO);
  await lanes.locator('#playlist-items li').nth(1).waitFor();
  const boxesBefore = await boxesOf(lanes);
  await lanes.keyboard.press('n');
  await stripReady(lanes, 8);
  assert.equal(await lanes.evaluate(() => document.getElementById('orders')?.scrollLeft ?? -1), 0, 'new song resets #orders scrollLeft to 0');
  strip = await stripShows(lanes, { of: 8 });
  assert.deepEqual([strip.first, strip.last, strip.of, strip.left, strip.right], [1, 8, 8, false, false], 'every channel fits: the strip is quiet');
  assert.deepEqual(await boxesOf(lanes), boxesBefore, 'nothing moves when the song changes');

  const demoFrames = lengthOf(new Uint8Array(await readFile(DEMO))).frames;
  const demoAllWav = await downloaded(lanes, async () => {
    await lanes.keyboard.press('e');
    await lanes.locator('#export-dialog[open][data-step="choosing"]').waitFor();
    await lanes.click('#export-choice-wav');
  });
  await lanes.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  await lanes.keyboard.press('1');
  assert.deepEqual((await stripShows(lanes, { muted: [1] })).muted, [1], 'channel 1 muted before export');
  const demoUnmutedWav = await downloaded(lanes, async () => {
    await lanes.keyboard.press('e');
    await lanes.locator('#export-dialog[open][data-step="choosing"]').waitFor();
    assert.equal(await lanes.locator('#export-channels-all').getAttribute('aria-pressed'), 'true');
    assert.equal(await lanes.locator('#export-channels-unmuted').isDisabled(), false);
    assert.equal(await lanes.locator('#export-channels-unmuted').textContent(), 'Without 1 muted');
    await lanes.click('#export-channels-unmuted');
    await lanes.locator('#export-channels-unmuted[aria-pressed="true"]').waitFor();
    assert.equal(await lanes.locator('#export-channels-unmuted').getAttribute('aria-pressed'), 'true');
    await lanes.click('#export-choice-wav');
  });
  await lanes.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  assert.equal(demoUnmutedWav.bytes.length, 44 + 4 * demoFrames);
  assert.equal(demoAllWav.bytes.length, 44 + 4 * demoFrames);
  const pcmEnergy = (wavBytes: Uint8Array): number => {
    const view = new DataView(wavBytes.buffer, wavBytes.byteOffset + 44, wavBytes.byteLength - 44);
    let sum = 0;
    for (let i = 0; i < view.byteLength; i += 2) {
      const sample = view.getInt16(i, true);
      sum += sample * sample;
    }
    return sum;
  };
  assert.ok(pcmEnergy(demoUnmutedWav.bytes) < pcmEnergy(demoAllWav.bytes), 'Without 1 muted omits channel 1 energy');
  await lanes.keyboard.press('1');

  // Stop resets to 0:00 so Previous steps to the prior song rather than restarting past RESTART_SECONDS.
  await lanes.keyboard.press('s');
  await lanes.locator('#elapsed', { hasText: /^0?0:00$/ }).waitFor();
  await lanes.keyboard.press('p');
  await stripReady(lanes, 30);
  await lanes.setViewportSize({ width: 390, height: 844 });
  strip = await stripOf(lanes);
  assert.equal(strip.of, 30, 'premise: Showcase Lead is back');
  assert.equal(await lanes.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth), 0, 'no sideways scroll on a phone');
  const stripBox = await lanes.locator('#channels').boundingBox();
  assert.ok(stripBox !== null && stripBox.x >= 0 && stripBox.x + stripBox.width <= 390, `the strip fits the phone: ${JSON.stringify(stripBox)}`);
  const narrowest = await lanes.evaluate(() => Math.min(...[...document.querySelectorAll('#lanes-segments .segment')].map((segment) => segment.getBoundingClientRect().width)));
  assert.ok(narrowest >= 2, `every segment is there: the narrowest is ${narrowest.toFixed(1)} px`);
  for (const id of ['lanes-left', 'lanes-right', 'zoom-out', 'zoom-in']) {
    const box = await lanes.locator(`#${id}`).boundingBox();
    assert.ok(box !== null && box.width >= 44 && box.height >= 44, `#${id} is at least 44 px on a phone`);
  }
  const trackBox = await lanes.locator('#lanes-track').boundingBox();
  assert.ok(trackBox !== null && trackBox.height >= 44, `the track a finger drags is 44 px tall on a phone: ${JSON.stringify(trackBox)}`);
  await shoot(lanes, 'channels-phone');
  const bulk = await watchedPage(await browser.newContext({ viewport: { width: 1280, height: 800 } }), problems);
  let archives = 0;
  bulk.on('download', () => { archives++; });
  await bulk.goto(site);
  await bulk.setInputFiles('#files-input', MODULE);
  await bulk.locator('#playlist-items li').first().waitFor();
  await bulk.setInputFiles('#folder-input', xmSongs);
  await bulk.locator('#playlist-items li').nth(2).waitFor();
  await bulk.waitForFunction(() => [...document.querySelectorAll('#playlist-items li .length')].every((length) => /\d\d:\d\d/.test(length.textContent)));
  const rowPaths = await bulk.locator('#playlist-items li .file').allTextContents();
  assert.equal(rowPaths.length, 3, `premise: three songs: ${JSON.stringify(rowPaths)}`);
  const songBytes = await Promise.all(rowPaths.map(async (path) => new Uint8Array(await readFile(join(xmSongs, basename(path))))));
  const rowSelected = (index: number): Promise<boolean> => bulk.locator('#playlist-items li').nth(index).evaluate((row) => row.hasAttribute('data-selected'));

  await bulk.click('#select-button');
  await bulk.locator('#selection-bar').waitFor({ state: 'visible' });
  assert.equal(await bulk.locator('#selection-count').textContent(), '0 selected');
  assert.equal(await focused(bulk), 'select-all-button', 'the focus moves into the bar');
  assert.equal(await bulk.locator('#playlist-items li .row-main').first().getAttribute('role'), 'checkbox');
  await bulk.click('#select-all-button');
  await bulk.locator('#selection-count', { hasText: '3 selected' }).waitFor();
  assert.equal(await bulk.locator('#select-all-button').textContent(), 'Select none');
  assert.deepEqual(await Promise.all([0, 1, 2].map(rowSelected)), [true, true, true]);
  await shoot(bulk, 'selection');

  await bulk.keyboard.press('e');
  await bulk.locator('#export-dialog[open][data-step="choosing"]').waitFor();
  assert.equal(await bulk.locator('#export-title').textContent(), 'Export 3 songs');
  assert.equal(await bulk.locator('#export-channels').isHidden(), true, 'selection export hides the channel choice');
  await bulk.keyboard.press('Escape');
  await bulk.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  assert.equal(await bulk.locator('#selection-count').textContent(), '3 selected', "the dialog's Escape is the dialog's");
  assert.equal(await focused(bulk), 'export-button', 'opened by E, with no button pressed, it gives the focus to the Export button');

  const frames = songBytes.map((bytes) => lengthOf(bytes).frames);
  await bulk.click('#selection-export');
  await bulk.locator('#export-dialog[open][data-step="choosing"]').waitFor();
  await dialogSettled(bulk);
  assert.equal(await bulk.locator('#export-size-wav').textContent(), sizeWords(frames.reduce((sum, frame) => sum + 44 + 4 * frame, 0)), "WAV's size, the sum");
  await shoot(bulk, 'export-songs');

  const zip = await downloaded(bulk, async () => {
    await bulk.click('#export-choice-wav');
    await bulk.locator('#export-name', { hasText: /^Song [23] of 3: / }).waitFor({ timeout: 120000 });
    await shoot(bulk, 'export-songs-rendering');
  });
  assert.equal(zip.name, ARCHIVE_NAME);
  assert.equal(archives, 1, 'one download for the three songs');
  const entries = pythonEntries(zip.bytes, 'read');
  assert.deepEqual(entries.map((entry) => entry.name), ['Showcase Lead.wav', 'Showcase Lead (2).wav', 'Showcase Wide.wav']);
  for (const [index, entry] of entries.entries()) {
    const head = Buffer.from(entry.head, 'hex');
    const songFrames = frames[index] ?? NaN;
    assert.deepEqual([ascii(head, 0, 4), ascii(head, 8, 4), head.readUInt32LE(40)], ['RIFF', 'WAVE', 4 * songFrames], entry.name);
    assert.equal(entry.size, 44 + 4 * songFrames, `${entry.name}: the song's ${songFrames} frames`);
  }
  assert.equal(entries[0]?.sha256, createHash('sha256').update(wav.bytes).digest('hex'), "the first song's file is the single export's");
  await bulk.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  assert.equal(await bulk.locator('#selection-count').textContent(), '3 selected', 'the selection stays for another export');
  assert.equal(await focused(bulk), 'selection-export', 'the focus is back on the bar\'s Export, which opened it');
  await bulk.keyboard.press('e');
  await bulk.locator('#export-dialog[open][data-step="choosing"]').waitFor();
  await bulk.keyboard.press('Escape');
  await bulk.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  assert.equal(await focused(bulk), 'export-button', 'after a closing, the opener is the Export button again');

  await bulk.click('#selection-done');
  await bulk.locator('#selection-bar').waitFor({ state: 'hidden' });
  assert.equal(await focused(bulk), 'select-button', 'the focus returns to Select');
  const rowMain = (index: number) => bulk.locator('#playlist-items li').nth(index).locator('.row-main');
  await rowMain(0).click({ modifiers: ['ControlOrMeta'] });
  await bulk.locator('#selection-count', { hasText: '1 selected' }).waitFor();
  await rowMain(2).click({ modifiers: ['Shift'] });
  await bulk.locator('#selection-count', { hasText: '3 selected' }).waitFor();
  const current = await bulk.locator('#playlist-items li[data-state="current"] .index').textContent();
  await rowMain(1).click();
  await bulk.locator('#selection-count', { hasText: '2 selected' }).waitFor();
  assert.deepEqual(await Promise.all([0, 1, 2].map(rowSelected)), [true, false, true]);
  assert.equal(await bulk.locator('#playlist-items li[data-state="current"] .index').textContent(), current, 'the press played nothing');
  await bulk.keyboard.press('Escape');
  await bulk.locator('#selection-bar').waitFor({ state: 'hidden' });
  assert.deepEqual(await Promise.all([0, 1, 2].map(rowSelected)), [false, false, false]);
  await rowMain(1).click();
  await bulk.waitForFunction(() => document.querySelector('#playlist-items li[data-state="current"] .index')?.textContent === '02');
  await bulk.locator('#play-button[aria-label="Pause"]').waitFor();

  const single = await downloaded(bulk, async () => {
    await bulk.click('#export-button');
    await bulk.locator('#export-title', { hasText: 'Export ‘Showcase Lead’' }).waitFor();
    await bulk.click('#export-choice-wav');
  });
  assert.equal(single.name, 'Showcase Lead.wav');
  assert.equal(createHash('sha256').update(single.bytes).digest('hex'), createHash('sha256').update(wav.bytes).digest('hex'), 'the same file as before');

  await bulk.setInputFiles('#files-input', [
    { name: 'broken.xm', mimeType: 'audio/x-xm', buffer: Buffer.from('not a module at all') },
    { name: 'showcase-lead, two orders.xm', mimeType: 'audio/x-xm', buffer: Buffer.from(shortened(whole, 2)) },
  ]);
  await bulk.locator('#playlist-items li[data-state="failed"]').waitFor();
  await rowMain(3).click({ modifiers: ['ControlOrMeta'] });
  await rowMain(4).click({ modifiers: ['ControlOrMeta'] });
  await bulk.locator('#selection-count', { hasText: '2 selected' }).waitFor();
  const partial = await downloaded(bulk, async () => {
    await bulk.click('#selection-export');
    await bulk.click('#export-choice-flac');
  });
  assert.deepEqual(pythonEntries(partial.bytes, 'read').map((entry) => [entry.name, ascii(Buffer.from(entry.head, 'hex'), 0, 4)]), [['Showcase Lead.flac', 'fLaC']]);
  await bulk.locator('#toast-text', { hasText: exportedWords(2, ['broken.xm']) }).waitFor();
  await bulk.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  await bulk.click('#selection-export');
  await bulk.locator('#export-dialog[open][data-step="choosing"]').waitFor();
  await bulk.setViewportSize({ width: 390, height: 844 });
  await bulk.locator('#selection-bar').waitFor({ state: 'hidden' });
  await bulk.keyboard.press('Escape');
  await bulk.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  assert.equal(await focused(bulk), 'export-button', 'the bar gone, the focus goes to the Export button');

  const wide = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await wide.addInitScript(recordEnginePosts);
  const listening = await watchedPage(wide, problems);
  await listening.goto(site);
  const separation = listening.getByRole('slider', { name: 'Stereo separation' });
  const reset = listening.getByRole('button', { name: 'Reset stereo separation to 100%' });
  const saysSeparation = async (): Promise<readonly (string | null)[]> => [await separation.getAttribute('aria-valuetext'), await listening.locator('#separation-value').textContent()];
  const separationShows = async (percent: number): Promise<void> => {
    await listening.locator(`#separation[aria-valuetext="${percent}%"]`).waitFor({ state: 'attached' });
    await listening.locator('#separation-value', { hasText: new RegExp(`^${percent}%$`) }).waitFor({ state: 'attached' });
  };
  const exportNote = async (id = 'export-separation'): Promise<string | undefined> => {
    await listening.click('#export-button');
    await listening.locator('#export-dialog[open][data-step="choosing"]').waitFor();
    const note = (await listening.locator(`#${id}`).isVisible()) ? ((await listening.locator(`#${id}`).textContent()) ?? '') : undefined;
    // Wait for async close event so Escape's post-close handlers finish before subsequent keys.
    await listening.locator('#export-dialog').evaluate((dialog) => {
      Object.assign(globalThis, { exportClosed: new Promise<void>((resolve) => { dialog.addEventListener('close', () => { resolve(); }, { once: true }); }) });
    });
    await listening.keyboard.press('Escape');
    await listening.evaluate(() => (globalThis as typeof globalThis & { exportClosed?: Promise<void> }).exportClosed);
    await listening.locator('#export-dialog[open]').waitFor({ state: 'detached' });
    await listening.waitForFunction(() => document.activeElement?.id === 'export-button');
    return note;
  };
  const namesCut = (): Promise<readonly string[]> => listening.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>('#mod-filter .mode, #play-as .mode')].flatMap((segment) => {
      const words = segment.querySelector('span')?.getBoundingClientRect();
      const box = segment.getBoundingClientRect();
      return words === undefined || (words.left >= box.left && words.right <= box.right) ? [] : [segment.textContent.trim()];
    }));
  assert.deepEqual(await saysSeparation(), ['100%', '100%'], 'the control starts at the song as mixed, and says so');
  assert.equal(await reset.getAttribute('aria-disabled'), 'true', 'nothing to reset at 100');
  await listening.setInputFiles('#files-input', MODULE);
  await listening.locator('#song-title', { hasText: 'Showcase Lead' }).waitFor();
  assert.equal(await exportNote(), undefined, 'at 100, before the control is first moved, the export says nothing of it');
  await separation.focus();
  await listening.keyboard.press('End');
  await separationShows(200);
  assert.deepEqual(await saysSeparation(), ['200%', '200%'], 'End reaches the widest');
  await listening.keyboard.press('Home');
  await separationShows(0);
  assert.deepEqual(await saysSeparation(), ['0%', '0%'], 'Home folds both sides into one');
  await reset.click();
  await separationShows(100);
  assert.deepEqual(await saysSeparation(), ['100%', '100%'], 'Reset is the way back to 100');
  assert.equal(await listening.evaluate(() => document.activeElement?.id), 'separation-reset', 'Reset keeps the focus it was pressed with');
  await separation.focus();
  await listening.keyboard.press('ArrowLeft');
  await listening.keyboard.press('ArrowLeft');
  await separationShows(60);
  assert.deepEqual(await saysSeparation(), ['60%', '60%'], 'two presses of an arrow: two steps of 20');
  assert.deepEqual(await enginePosts(listening), [], 'premise: no sound yet, so no audio context and nothing posted');

  await listening.click('#play-button');
  await listening.locator('#play-button[aria-label="Pause"]').waitFor();
  const firstHeard = toldAtLoad(await postsByLoad(listening, 1), 1);
  assert.deepEqual(firstHeard.first, { kind: 'stereoSeparation', percent: 60 }, 'the page\'s first post is the setting');
  assert.ok(firstHeard.toldFirst && firstHeard.percent === 60, `the setting reaches the worklet ahead of the first load: ${JSON.stringify(firstHeard)}`);

  await timeMoves(listening, 2);
  const readFallbackEvents = (): Promise<number | null> =>
    listening.evaluate(() => {
      const ctx = (globalThis as typeof globalThis & { audioContexts?: AudioContext[] }).audioContexts?.[0];
      const stats: unknown = ctx !== undefined && 'playoutStats' in ctx ? Reflect.get(ctx, 'playoutStats') : undefined;
      if (typeof stats !== 'object' || stats === null) return null;
      const events: unknown = Reflect.get(stats, 'fallbackFramesEvents');
      return typeof events === 'number' ? events : null;
    });
  const fallbackBeforeSeek = await readFallbackEvents();
  await listening.locator('#orders button').nth(3).click();
  await listening.waitForFunction(() => document.getElementById('telemetry-order')?.textContent?.startsWith('03/'));
  await timeMoves(listening, 2);
  await listening.locator('#orders button').nth(0).click();
  await listening.waitForFunction(() => document.getElementById('telemetry-order')?.textContent?.startsWith('00/'));
  await timeMoves(listening, 2);
  const fallbackAfterSeek = await readFallbackEvents();
  if (fallbackBeforeSeek !== null && fallbackAfterSeek !== null) {
    assert.equal(fallbackAfterSeek, fallbackBeforeSeek, 'seeking while playing adds no fallback frames underrun');
  }

  await separation.focus();
  for (let press = 0; press < 4; press++) await listening.keyboard.press('ArrowRight');
  await listening.waitForFunction(() => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'stereoSeparation').at(-1)?.percent === 140);
  await listening.setInputFiles('#files-input', SCREAM_TRACKER_MODULE);
  await listening.locator('#playlist-items li').nth(1).waitFor();
  await listening.click('#next-button');
  await listening.locator('#song-title', { hasText: /Showcase Stereo/i }).waitFor();
  assert.equal(toldAtLoad(await postsByLoad(listening, 2), 2).percent, 140, 'a change made while playing is posted, ahead of the next song');
  await listening.click('#play-button');
  await listening.locator('#play-button[aria-label="Play"]').waitFor();
  await listening.click('#previous-button');
  await listening.locator('#song-title', { hasText: 'Showcase Lead' }).waitFor();
  assert.equal(toldAtLoad(await postsByLoad(listening, 3), 3).percent, 140, 'and stands for a song chosen while paused');

  assert.match((await exportNote()) ?? '', /\(100%\).*140%/, 'the export says the file keeps the song\'s own width');
  const wideWav = await downloaded(listening, async () => {
    await listening.click('#export-button');
    await listening.locator('#export-dialog[open][data-step="choosing"]').waitFor();
    await listening.click('#export-choice-wav');
  });
  assert.equal(wideWav.name, 'Showcase Lead.wav');
  assert.equal(createHash('sha256').update(wideWav.bytes).digest('hex'), createHash('sha256').update(wav.bytes).digest('hex'), 'exported at 140, the file of the song at 100');
  await listening.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });

  await listening.waitForFunction(() => Object.keys(localStorage).some((key) => (localStorage.getItem(key) ?? '').includes('"stereoSeparation":140')));
  await listening.reload();
  await listening.locator('#playlist-items li').nth(1).waitFor({ timeout: 20000 });
  await separationShows(140);
  assert.deepEqual(await saysSeparation(), ['140%', '140%'], 'the setting comes back with the session');
  await listening.locator('#play-button:not([disabled])').waitFor();
  await listening.click('#play-button');
  await listening.locator('#play-button[aria-label="Pause"]').waitFor();
  const afterReload = toldAtLoad(await postsByLoad(listening, 1), 1);
  assert.deepEqual(afterReload.first, { kind: 'stereoSeparation', percent: 140 }, 'after a reload, the page\'s first post is the setting kept');
  assert.ok(afterReload.toldFirst && afterReload.percent === 140, `ahead of the first load: ${JSON.stringify(afterReload)}`);
  const label = await listening.locator('label[for="separation"]').evaluate((element) => element.scrollWidth <= element.clientWidth);
  assert.ok(label, 'the label is read whole');
  const around = (): Promise<readonly string[]> => listening.evaluate(() =>
    ['separation', 'separation-reset', 'play-button', 'seek', 'volume', 'mute-button', 'length'].map((id) => JSON.stringify(document.getElementById(id)?.getBoundingClientRect())));
  const at140 = await around();
  await separation.focus();
  await listening.keyboard.press('Home');
  await separationShows(0);
  assert.deepEqual(await around(), at140, 'at 0% nothing has moved');
  await listening.keyboard.press('End');
  await separationShows(200);
  assert.deepEqual(await around(), at140, 'at 200% nothing has moved');
  for (let press = 0; press < 3; press++) await listening.keyboard.press('ArrowLeft');
  await separationShows(140);
  assert.deepEqual(await saysSeparation(), ['140%', '140%'], 'back at 140');
  await listening.mouse.move(0, 0);
  for (const scheme of ['dark', 'light'] as const) {
    await listening.emulateMedia({ colorScheme: scheme });
    await settled(listening);
    await shoot(listening, `separation-wide-${scheme}`);
  }

  await listening.setViewportSize({ width: 390, height: 844 });
  await listening.click('#dock-panel-button');
  await drawn(listening);
  await listening.locator('#playlist').evaluate(animationsEnded);
  const phoneBox = await separation.boundingBox();
  assert.ok(phoneBox !== null && phoneBox.height >= 44 && phoneBox.y + phoneBox.height <= 844 && phoneBox.x >= 0 && phoneBox.x + phoneBox.width <= 390, `the slider on a phone: ${JSON.stringify(phoneBox)}`);
  await listening.mouse.move(0, 0);
  for (const scheme of ['light', 'dark'] as const) {
    await listening.emulateMedia({ colorScheme: scheme });
    await settled(listening);
    await shoot(listening, `separation-narrow-${scheme}`);
  }
  await reset.click();
  await separationShows(100);
  assert.deepEqual(await saysSeparation(), ['100%', '100%'], 'Reset, on a phone');
  assert.equal(await exportNote(), undefined, 'after Reset the export says nothing of it');

  const modes = ['Nearest', 'Linear', 'Cubic'] as const;
  for (const name of modes) {
    const box = await listening.getByRole('radio', { name }).boundingBox();
    assert.ok(box !== null && box.height >= 44 && box.y + box.height <= 844 && box.x >= 0 && box.x + box.width <= 390, `${name} on a phone: ${JSON.stringify(box)}`);
  }
  const outputs = ['Off', 'A500', 'A1200'] as const;
  for (const name of outputs) {
    const box = await listening.getByRole('radio', { name }).boundingBox();
    assert.ok(box !== null && box.height >= 44 && box.y + box.height <= 844 && box.x >= 0 && box.x + box.width <= 390, `${name} on a phone: ${JSON.stringify(box)}`);
  }
  assert.deepEqual(await namesCut(), [], 'on a phone every output\'s name is read whole');
  const hintBox = await listening.locator('#mod-filter-hint').boundingBox();
  assert.ok(hintBox !== null && hintBox.y + hintBox.height <= 844 && hintBox.x + hintBox.width <= 390, `the hint on a phone: ${JSON.stringify(hintBox)}`);
  for (const name of ['Tracker', 'OpenMPT'] as const) {
    const box = await listening.getByRole('radio', { name }).boundingBox();
    assert.ok(box !== null && box.height >= 44 && box.y + box.height <= 844 && box.x >= 0 && box.x + box.width <= 390, `${name} on a phone: ${JSON.stringify(box)}`);
  }
  const playAsHintBox = await listening.locator('#play-as-hint').boundingBox();
  assert.ok(playAsHintBox !== null && playAsHintBox.y + playAsHintBox.height <= 844 && playAsHintBox.x + playAsHintBox.width <= 390, `the play-as hint on a phone: ${JSON.stringify(playAsHintBox)}`);
  await listening.click('#panel-close');
  await listening.setViewportSize({ width: 1280, height: 800 });
  const checkedMode = (): Promise<string | undefined> =>
    listening.evaluate(() => document.querySelector<HTMLInputElement>('input[name="interpolation"]:checked')?.value);
  const lastToldMode = (): Promise<string | undefined> =>
    listening.evaluate(() => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'interpolation').at(-1)?.mode);
  assert.equal(await checkedMode(), 'linear', 'the page reads samples linear until the listener chooses otherwise');
  assert.equal(await exportNote('export-interpolation'), undefined, 'at Linear the export says nothing of it');
  await listening.locator('#play-button').focus();
  await listening.keyboard.press('i');
  await listening.locator('#interpolation-cubic:checked').waitFor({ state: 'attached' });
  await listening.waitForFunction(() => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'interpolation').at(-1)?.mode === 'cubic');
  await listening.keyboard.press('i');
  await listening.locator('#interpolation-none:checked').waitFor({ state: 'attached' });
  await listening.waitForFunction(() => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'interpolation').at(-1)?.mode === 'none');
  await listening.getByRole('radio', { name: 'Cubic' }).click();
  await listening.locator('#interpolation-cubic:checked').waitFor({ state: 'attached' });
  await listening.waitForFunction(() => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'interpolation').at(-1)?.mode === 'cubic');
  assert.equal(await listening.evaluate(() => document.activeElement?.id), 'interpolation-cubic', 'the radio pressed keeps the focus');
  await listening.keyboard.press('ArrowLeft');
  await listening.locator('#interpolation-linear:checked').waitFor({ state: 'attached' });
  await listening.keyboard.press('ArrowLeft');
  await listening.locator('#interpolation-none:checked').waitFor({ state: 'attached' });
  assert.equal(await lastToldMode(), 'none', 'the arrow keys choose among the radios, and each choice is posted');
  assert.equal(await exportNote('export-interpolation'), 'Files are read with Nearest interpolation, as you listen.');
  const nearestWav = await downloaded(listening, async () => {
    await listening.click('#export-button');
    await listening.locator('#export-dialog[open][data-step="choosing"]').waitFor();
    await listening.click('#export-choice-wav');
  });
  assert.equal(nearestWav.name, 'Showcase Lead.wav');
  assert.equal(nearestWav.bytes.length, wav.bytes.length, 'the same song, as long');
  assert.notEqual(createHash('sha256').update(nearestWav.bytes).digest('hex'), createHash('sha256').update(wav.bytes).digest('hex'), 'read nearest, the file is not the one read linear');
  const leadOpened = HOST.openSong(new Uint8Array(await readFile(MODULE)));
  if (!leadOpened.ok) throw new Error('Showcase Lead refused');
  try {
    const encoder = encoderOf('wav', EXPORT_RATE);
    try {
      const expected = renderSong(leadOpened.value, EXPORT_RATE, EXPORT_BLOCK_FRAMES, encoder, () => undefined, { muted: [], interpolation: 'none', modFilter: 'off' });
      const expectedBytes = new Uint8Array(await expected.file.arrayBuffer());
      assert.equal(createHash('sha256').update(nearestWav.bytes).digest('hex'), createHash('sha256').update(expectedBytes).digest('hex'), 'the file is the song read nearest');
    } finally {
      encoder.free();
    }
  } finally {
    leadOpened.value.free();
  }
  await listening.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  await listening.waitForFunction(() => Object.keys(localStorage).some((key) => (localStorage.getItem(key) ?? '').includes('"interpolation":"none"')));
  await listening.reload();
  await listening.locator('#playlist-items li').nth(1).waitFor({ timeout: 20000 });
  await listening.locator('#interpolation-none:checked').waitFor({ state: 'attached' });
  await listening.locator('#play-button:not([disabled])').waitFor();
  await listening.click('#play-button');
  await listening.locator('#play-button[aria-label="Pause"]').waitFor();
  const reloaded = await postsByLoad(listening, 1);
  const firstLoad = reloaded.findIndex((post) => post.kind === 'load');
  assert.deepEqual(reloaded.slice(0, firstLoad).filter((post) => post.kind === 'interpolation'), [{ kind: 'interpolation', mode: 'none' }], 'after a reload, the mode kept reaches the worklet ahead of the first load');
  await listening.locator('#play-button').focus();
  await listening.keyboard.press('i');
  await listening.locator('#interpolation-linear:checked').waitFor({ state: 'attached' });
  assert.equal(await exportNote('export-interpolation'), undefined, 'back at Linear the export says nothing of it');

  const checkedModel = (): Promise<string | undefined> =>
    listening.evaluate(() => document.querySelector<HTMLInputElement>('input[name="mod-filter"]:checked')?.value);
  const lastToldModel = (): Promise<string | undefined> =>
    listening.evaluate(() => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'modFilter').at(-1)?.model);
  const toldModel = (model: string): Promise<unknown> =>
    listening.waitForFunction((wanted) => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'modFilter').at(-1)?.model === wanted, model);
  assert.equal(await checkedModel(), 'off', 'the page plays every song through no Amiga output until the listener chooses one');
  assert.deepEqual(await namesCut(), [], 'in the playlist\'s width every output\'s name is read whole');
  assert.equal(await listening.locator('#mod-filter-hint').textContent(), "Hardware low-pass and LED filter stage, on MOD files only.");
  assert.equal(await exportNote('export-mod-filter'), undefined, 'with none the export says nothing of it');
  const modFilterMod = modFilterSong();
  const modFilterModPath = join(folder, 'MOD filter.mod');
  await writeFile(modFilterModPath, modFilterMod);
  await listening.setInputFiles('#files-input', modFilterModPath);
  await listening.locator('#playlist-items li', { hasText: 'MOD filter' }).locator('.row-main').click();
  await listening.locator('#song-title', { hasText: 'MOD filter' }).waitFor();
  await listening.locator('#play-button[aria-label="Pause"]').waitFor();
  await listening.locator('#play-button').focus();
  for (const model of ['a500', 'a1200', 'off'] as const) {
    await listening.keyboard.press('f');
    await listening.locator(`#mod-filter-${model}:checked`).waitFor({ state: 'attached' });
    await toldModel(model);
  }
  await listening.getByRole('radio', { name: 'A1200' }).click();
  await listening.locator('#mod-filter-a1200:checked').waitFor({ state: 'attached' });
  await toldModel('a1200');
  assert.equal(await listening.evaluate(() => document.activeElement?.id), 'mod-filter-a1200', 'the radio pressed keeps the focus');
  await listening.keyboard.press('ArrowLeft');
  await listening.locator('#mod-filter-a500:checked').waitFor({ state: 'attached' });
  assert.equal(await lastToldModel(), 'a500', 'the arrow keys choose among the radios, and each choice is posted');
  assert.equal(await exportNote('export-mod-filter'), "MOD files are heard through the A500 filter, as you listen.");
  const a500Wav = await downloaded(listening, async () => {
    await listening.click('#export-button');
    await listening.locator('#export-dialog[open][data-step="choosing"]').waitFor();
    await listening.click('#export-choice-wav');
  });
  assert.equal(a500Wav.name, 'MOD filter.wav');
  const filtered = HOST.openSong(modFilterMod);
  if (!filtered.ok) throw new Error('the Amiga filter MOD refused');
  try {
    const fileOf = async (modFilter: 'off' | 'a500'): Promise<string> => {
      const encoder = encoderOf('wav', EXPORT_RATE);
      try {
        const rendered = renderSong(filtered.value, EXPORT_RATE, EXPORT_BLOCK_FRAMES, encoder, () => undefined, { muted: [], interpolation: 'linear', modFilter });
        return createHash('sha256').update(new Uint8Array(await rendered.file.arrayBuffer())).digest('hex');
      } finally {
        encoder.free();
      }
    };
    const [throughA500, throughNone] = [await fileOf('a500'), await fileOf('off')];
    assert.notEqual(throughA500, throughNone, 'the premise: the song through an Amiga 500 is not the song as mixed');
    assert.equal(createHash('sha256').update(a500Wav.bytes).digest('hex'), throughA500, 'the file is the song heard through an Amiga 500');
  } finally {
    filtered.value.free();
  }
  await listening.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  await listening.waitForFunction(() => Object.keys(localStorage).some((key) => (localStorage.getItem(key) ?? '').includes('"modFilter":"a500"')));
  await listening.reload();
  await listening.locator('#playlist-items li').nth(2).waitFor({ timeout: 20000 });
  await listening.locator('#mod-filter-a500:checked').waitFor({ state: 'attached' });
  await listening.locator('#song-title', { hasText: 'MOD filter' }).waitFor();
  await listening.locator('#play-button:not([disabled])').waitFor();
  await listening.click('#play-button');
  await listening.locator('#play-button[aria-label="Pause"]').waitFor();
  const reloadedPosts = await postsByLoad(listening, 1);
  const firstReloadedLoad = reloadedPosts.findIndex((post) => post.kind === 'load');
  assert.deepEqual(
    reloadedPosts.slice(0, firstReloadedLoad).filter((post) => post.kind === 'modFilter'),
    [{ kind: 'modFilter', model: 'a500' }],
    'after a reload, the output kept reaches the worklet ahead of the first load',
  );
  await listening.locator('#play-button').focus();
  await listening.keyboard.press('f');
  await listening.locator('#mod-filter-a1200:checked').waitFor({ state: 'attached' });
  await listening.keyboard.press('f');
  await listening.locator('#mod-filter-off:checked').waitFor({ state: 'attached' });
  assert.equal(await exportNote('export-mod-filter'), undefined, 'back at none the export says nothing of it');

  const checkedPlayAs = (): Promise<string | undefined> =>
    listening.evaluate(() => document.querySelector<HTMLInputElement>('input[name="play-as"]:checked')?.value);
  const lastLoadPlayAs = (): Promise<string | undefined> =>
    listening.evaluate(() => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'load').at(-1)?.playAs);
  const loadedAs = (mode: string): Promise<unknown> =>
    listening.waitForFunction((wanted) => ((globalThis as typeof globalThis & { enginePosts?: EnginePost[] }).enginePosts ?? []).filter((post) => post.kind === 'load').at(-1)?.playAs === wanted, mode);
  assert.equal(await checkedPlayAs(), 'tracker', 'the page reads every file as its tracker until the listener chooses otherwise');
  assert.deepEqual(await namesCut(), [], 'in the playlist\'s width every play-as choice\'s name is read whole');
  assert.equal(await listening.locator('#play-as-hint').textContent(), "How files are read: each format's tracker, or OpenMPT.");
  assert.equal(await exportNote('export-play-as'), undefined, 'in Tracker mode the export says nothing of it');
  const playAsFile = playAsXm();
  const playAsPath = join(folder, `${PLAY_AS_XM_TITLE}.xm`);
  await writeFile(playAsPath, playAsFile);
  await listening.setInputFiles('#files-input', playAsPath);
  await listening.locator('#playlist-items li', { hasText: PLAY_AS_XM_TITLE }).locator('.row-main').click();
  await listening.locator('#song-title', { hasText: PLAY_AS_XM_TITLE }).waitFor();
  await listening.locator('#play-button[aria-label="Pause"]').waitFor();
  assert.equal(await lastLoadPlayAs(), 'tracker', 'opened in Tracker mode');
  await listening.locator('#play-button').focus();
  await listening.keyboard.press('c');
  await listening.locator('#play-as-openmpt:checked').waitFor({ state: 'attached' });
  await loadedAs('openmpt');
  await listening.keyboard.press('c');
  await listening.locator('#play-as-tracker:checked').waitFor({ state: 'attached' });
  await loadedAs('tracker');
  await listening.getByRole('radio', { name: 'OpenMPT' }).click();
  await listening.locator('#play-as-openmpt:checked').waitFor({ state: 'attached' });
  await loadedAs('openmpt');
  assert.equal(await listening.evaluate(() => document.activeElement?.id), 'play-as-openmpt', 'the radio pressed keeps the focus');
  assert.equal(await exportNote('export-play-as'), 'Files are read as OpenMPT plays them, as you listen.');
  const openmptWav = await downloaded(listening, async () => {
    await listening.click('#export-button');
    await listening.locator('#export-dialog[open][data-step="choosing"]').waitFor();
    await listening.click('#export-choice-wav');
  });
  assert.equal(openmptWav.name, `${PLAY_AS_XM_TITLE}.wav`);
  const renderAs = async (playAs: 'tracker' | 'openmpt'): Promise<string> => {
    const opened = HOST.openSongWith(playAsFile, playAs);
    if (!opened.ok) throw new Error(`Play as XM refused (${playAs})`);
    try {
      const encoder = encoderOf('wav', EXPORT_RATE);
      try {
        const rendered = renderSong(opened.value, EXPORT_RATE, EXPORT_BLOCK_FRAMES, encoder, () => undefined, { muted: [], interpolation: 'linear', modFilter: 'off' });
        return createHash('sha256').update(new Uint8Array(await rendered.file.arrayBuffer())).digest('hex');
      } finally {
        encoder.free();
      }
    } finally {
      opened.value.free();
    }
  };
  const [asOpenmptHash, asTrackerHash] = [await renderAs('openmpt'), await renderAs('tracker')];
  assert.notEqual(asOpenmptHash, asTrackerHash, 'the premise: the XM differs between Tracker and OpenMPT modes');
  assert.equal(createHash('sha256').update(openmptWav.bytes).digest('hex'), asOpenmptHash, 'the file is the song read as OpenMPT');
  await listening.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  await listening.waitForFunction(() => Object.keys(localStorage).some((key) => (localStorage.getItem(key) ?? '').includes('"playAs":"openmpt"')));
  await listening.reload();
  await listening.locator('#playlist-items li').nth(3).waitFor({ timeout: 20000 });
  await listening.locator('#play-as-openmpt:checked').waitFor({ state: 'attached' });
  await listening.locator('#song-title', { hasText: PLAY_AS_XM_TITLE }).waitFor();
  await listening.locator('#play-button:not([disabled])').waitFor();
  await listening.click('#play-button');
  await listening.locator('#play-button[aria-label="Pause"]').waitFor();
  assert.equal((await postsByLoad(listening, 1)).find((post) => post.kind === 'load')?.playAs, 'openmpt', 'after a reload, the first load uses the saved play-as mode');
  await listening.locator('#play-button').focus();
  await listening.keyboard.press('c');
  await listening.locator('#play-as-tracker:checked').waitFor({ state: 'attached' });
  await loadedAs('tracker');
  assert.equal(await exportNote('export-play-as'), undefined, 'back in Tracker mode the export says nothing of it');

  const threeSongs = join(folder, `${MULTI_SONG_TITLE}.s3m`);
  await writeFile(threeSongs, multiSongS3m());
  const songs = HOST.openSong(multiSongS3m());
  if (!songs.ok) throw new Error('the three songs refused');
  const lengths = [0, 1, 2].map((song) => (songs.ok ? songs.value.measureSong(song, 48_000).seconds : 0));
  const secondFrames = songs.value.measureSong(1, EXPORT_RATE, 'none').frames;
  songs.value.free();
  const orderButtons = (): Promise<readonly string[]> => listening.locator('#orders button').allTextContents();
  const songShows = async (label: string, length: number, orders: readonly string[]): Promise<void> => {
    await listening.locator('.subsong-label', { hasText: label }).waitFor();
    await listening.locator('#length', { hasText: clock(length) }).waitFor();
    await listening.waitForFunction((count) => document.querySelectorAll('#orders button').length === count, orders.length);
    assert.deepEqual(await orderButtons(), orders, `${label}: its orders`);
  };
  assert.equal(await listening.locator('#subsongs').isHidden(), true, 'a file of one song shows no switcher');
  await listening.setInputFiles('#files-input', threeSongs);
  await listening.locator('#playlist-items li', { hasText: MULTI_SONG_TITLE }).locator('.row-main').click();
  await listening.locator('#song-title', { hasText: MULTI_SONG_TITLE }).waitFor();
  await songShows('Song 1 of 3', lengths[0] ?? 0, ['00', '01']);
  assert.equal(await listening.locator('#subsong-previous').getAttribute('aria-disabled'), 'true', 'nothing before the first song');
  await listening.locator('#play-button').focus();
  await listening.keyboard.press('.');
  await songShows('Song 2 of 3', lengths[1] ?? 0, ['02']);
  await listening.locator('#telemetry-order', { hasText: '02/02' }).waitFor();
  await listening.click('#subsong-next');
  await songShows('Song 3 of 3', lengths[2] ?? 0, ['03', '04', '05']);
  assert.equal(await listening.locator('#subsong-next').getAttribute('aria-disabled'), 'true', 'nothing after the last song');
  const thirdLoad = (await enginePosts(listening)).filter((post) => post.kind === 'load').at(-1);
  assert.equal(thirdLoad?.song, 2, 'the engine is told to load the third song');
  await listening.locator('#play-button[aria-label="Pause"]').waitFor();
  await listening.locator('#orders button').nth(1).click();
  await listening.locator('#telemetry-order', { hasText: '04/05' }).waitFor();
  await listening.mouse.move(0, 0);
  for (const scheme of ['dark', 'light'] as const) {
    await listening.emulateMedia({ colorScheme: scheme });
    await settled(listening);
    await shoot(listening, `songs-wide-${scheme}`);
  }
  await listening.waitForFunction(() => Object.keys(localStorage).some((key) => (localStorage.getItem(key) ?? '').includes('"subsong":2')));
  await listening.reload();
  await listening.locator('#song-title', { hasText: MULTI_SONG_TITLE }).waitFor({ timeout: 20000 });
  await songShows('Song 3 of 3', lengths[2] ?? 0, ['03', '04', '05']);
  await listening.locator('#play-button:not([disabled])').waitFor();
  await listening.click('#play-button');
  await listening.locator('#play-button[aria-label="Pause"]').waitFor();
  assert.equal((await postsByLoad(listening, 1)).find((post) => post.kind === 'load')?.song, 2, 'after a reload, the song kept is the one loaded');
  await listening.locator('#play-button').focus();
  await listening.keyboard.press(',');
  await songShows('Song 2 of 3', lengths[1] ?? 0, ['02']);
  const secondWav = await downloaded(listening, async () => {
    await listening.click('#export-button');
    await listening.locator('#export-dialog[open][data-step="choosing"]').waitFor();
    assert.equal(await listening.locator('#export-title').textContent(), `Export ‘${MULTI_SONG_TITLE} (song 2)’`);
    await listening.click('#export-choice-wav');
  });
  assert.equal(secondWav.name, `${MULTI_SONG_TITLE} (song 2).wav`);
  assert.equal(secondWav.bytes.length, 44 + 4 * secondFrames, 'the second song, frame for frame as long as its pass');
  await listening.locator('#export-dialog:not([open])').waitFor({ state: 'attached' });
  await listening.locator('#playlist-items li', { hasText: 'Showcase Lead' }).locator('.row-main').click();
  await listening.locator('#song-title', { hasText: 'Showcase Lead' }).waitFor();
  await listening.locator('#subsongs').waitFor({ state: 'hidden' });

  await listening.locator('#song-text-button:not([disabled])').waitFor();
  await listening.locator('#play-button').focus();
  await listening.keyboard.press('t');
  await listening.locator('#song-text-sheet[open]').waitFor();
  assert.equal(await listening.locator('#song-text-origin').textContent(), 'FastTracker 2 module, saved by FastTracker v2.00');
  const names = await listening.locator('#song-text-instruments li').allTextContents();
  assert.equal(names[0], '01Lead Synth', 'the first instrument, its number and its name as written');
  assert.deepEqual(names.slice(0, 3), ['01Lead Synth', 'Saw Lead', 'Detune Saw'], "an instrument's samples' names under it");
  assert.equal(await listening.locator('#song-text-message-part').isHidden(), true, 'an XM holds no message');
  const titleBefore = await listening.locator('#song-title').textContent();
  await listening.keyboard.press('n');
  assert.equal(await listening.locator('#song-title').textContent(), titleBefore, 'the next-song key does nothing behind the sheet');
  for (const [action, title] of [['nexttrack', 'Showcase Stereo'], ['previoustrack', titleBefore]] as const) {
    await pressMedia(listening, action);
    await listening.waitForFunction(
      (expected) => document.getElementById('song-title')?.textContent === expected && document.getElementById('song-text-title')?.textContent === expected,
      title,
    );
    assert.equal(await listening.locator('#song-text-sheet[open]').count(), 1, `the sheet stays open on ${title}`);
  }
  await listening.mouse.move(0, 0);
  for (const scheme of ['dark', 'light'] as const) {
    await listening.emulateMedia({ colorScheme: scheme });
    await settled(listening);
    await shoot(listening, `song-text-${scheme}`);
  }
  await listening.keyboard.press('Escape');
  await listening.locator('#song-text-sheet:not([open])').waitFor({ state: 'attached' });
  await wide.close();
} finally {
  try {
    await browser.close();
  } finally {
    try {
      server.close();
    } finally {
      try {
        await rm(folder, { recursive: true, force: true });
      } finally {
        await rm(xmSongs, { recursive: true, force: true });
      }
    }
  }
}
assert.deepEqual(problems, [], 'the page logged no error, no warning and no policy violation');
console.log('smoke: ok');
