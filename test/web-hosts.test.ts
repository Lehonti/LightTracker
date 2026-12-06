import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import type { AudioError } from '../web/src/lib/app/failure.ts';
import { PROCESSOR_NAME, type ModFilter, type FromEngine, type InterpolationMode, type PlayAs, type PlaybackMode, type ToEngine } from '../web/src/lib/engine/protocol.ts';
import { renderSong } from '../web/src/lib/export/render.ts';
import { MODULE_MAX_BYTES } from '../web/src/lib/module.ts';
import { shippedHostLiveSessions, shippedHostPassesMeasured } from '../web/src/lib/wasm-host.ts';
import { openModuleFile } from '../web/src/scripts/module-file.ts';
import type { WorkletPortMessage } from '../web/src/scripts/worklet.ts';
import { specialFixtureBytes } from './support/corpus.ts';
import { DEFAULT_LISTENING } from './support/export.ts';
import { getShippedHost, loadShippedWasmModuleSync } from './support/wasm-host.ts';

const SHIPPED_WASM_MODULE = loadShippedWasmModuleSync();
const HOST = getShippedHost();
const BRIEF_XM_BYTES = specialFixtureBytes('worklet-brief.xm');

type StreamEncoder = Parameters<typeof renderSong>[3];

// Stub Vite's ?worker&url query import under Node.
registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.endsWith('?worker&url')) {
      return { url: 'data:text/javascript,export default "/_astro/worklet.js";', shortCircuit: true };
    }
    return nextResolve(specifier, context);
  },
});

interface AudioOutInstance {
  wake(): void;
  setVolume(volume: number): void;
  setStereoSeparation(percent: number): void;
  setInterpolation(mode: InterpolationMode): void;
  setModFilter(model: ModFilter): void;
  post(message: ToEngine): void;
}
type AudioOutConstructor = new (
  onMessage: (message: FromEngine) => void,
  onFailure: (error: AudioError) => void,
  onBug: (error: unknown) => void,
  onTrapped: (id: number) => void,
) => AudioOutInstance;

const audioOutModule: unknown = await import(new URL('../web/src/scripts/audio-out.ts', import.meta.url).href);
if (typeof audioOutModule !== 'object' || audioOutModule === null || typeof Reflect.get(audioOutModule, 'AudioOut') !== 'function') {
  throw new Error('src/scripts/audio-out.ts did not export AudioOut');
}
const AudioOut = Reflect.get(audioOutModule, 'AudioOut') as AudioOutConstructor; // tsconfig.node.json omits Astro's *?worker&url query types.

import { showcaseModule } from './support/showcase-modules.ts';

const STEREO_S3M_BYTES = showcaseModule('showcase-stereo.s3m');
const LEAD_XM_BYTES = showcaseModule('showcase-lead.xm');

type LoadMessage = Extract<ToEngine, { readonly kind: 'load' }>;
type ExactKeys<A, B> = [keyof A] extends [keyof B] ? ([keyof B] extends [keyof A] ? true : false) : false;

const _exactLoadShape: ExactKeys<
  LoadMessage,
  {
    readonly kind: 'load';
    readonly id: number;
    readonly bytes: Uint8Array<ArrayBuffer>;
    readonly mode: PlaybackMode;
    readonly song: number;
    readonly playAs: PlayAs;
  }
> = true;

const _rejectModuleOnLoad: ToEngine = {
  kind: 'load',
  id: 1,
  bytes: new Uint8Array(0),
  mode: 'pass',
  song: 0,
  playAs: 'tracker',
  // @ts-expect-error -- BECAUSE: negative compile-time check proving ToEngine 'load' rejects a parsed Module property.
  module: {},
};

const _rejectPassOnLoad: ToEngine = {
  kind: 'load',
  id: 1,
  bytes: new Uint8Array(0),
  mode: 'pass',
  song: 0,
  playAs: 'tracker',
  // @ts-expect-error -- BECAUSE: negative compile-time check proving ToEngine 'load' rejects a handed PassTimeline property.
  pass: {},
};

export const _hostTypeChecks: readonly unknown[] = [
  _exactLoadShape,
  _rejectModuleOnLoad,
  _rejectPassOnLoad,
];

class FakeWorkletPort {
  onmessage: ((event: { readonly data: ToEngine }) => void) | null = null;
  readonly posted: FromEngine[] = [];
  postMessage(message: FromEngine): void {
    this.posted.push(message);
  }
  close(): void {}
}

interface FakeProcessor {
  readonly port: FakeWorkletPort;
  process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean;
}

interface WorkletInitOptions {
  readonly processorOptions?: {
    readonly engineModule?: unknown;
    readonly reportReady?: unknown;
  };
}

let WorkletCtor: (new (options?: WorkletInitOptions) => FakeProcessor) | undefined;
Reflect.set(globalThis, 'sampleRate', 48_000);
Reflect.set(
  globalThis,
  'AudioWorkletProcessor',
  class {
    readonly port = new FakeWorkletPort();
  },
);
Reflect.set(globalThis, 'registerProcessor', (name: string, ctor: new (options?: WorkletInitOptions) => FakeProcessor) => {
  assert.equal(name, PROCESSOR_NAME);
  WorkletCtor = ctor;
});
await import('../web/src/scripts/worklet.ts');

function newProcessor(): FakeProcessor {
  if (WorkletCtor === undefined) throw new Error('worklet registered no processor');
  return new WorkletCtor({ processorOptions: { engineModule: SHIPPED_WASM_MODULE } });
}

function sendWorklet(proc: FakeProcessor, message: ToEngine): void {
  if (proc.port.onmessage === null) throw new Error('processor port has no onmessage handler');
  proc.port.onmessage({ data: message });
}

async function flushMicrotasks(): Promise<void> {
  for (let step = 0; step < 8; step++) {
    await Promise.resolve();
  }
}

test('AudioOut.post detaches load ArrayBuffers synchronously before wake, during addModule, after liveNode, on unload, on trap recovery, and on failure', async () => {
  const prevAudioContext: unknown = Reflect.get(globalThis, 'AudioContext');
  const prevAudioWorkletNode: unknown = Reflect.get(globalThis, 'AudioWorkletNode');
  const prevGainNode: unknown = Reflect.get(globalThis, 'GainNode');
  const prevWorker: unknown = Reflect.get(globalThis, 'Worker');

  let constructedContexts = 0;
  let constructedNodes = 0;
  let terminatedWorkers = 0;
  let resolveAddModule: (() => void) | undefined;
  let shouldThrowOnContext = false;
  let errorImmediatelyAfterReady = false;
  let latestNodePort: MockNodePort | undefined;
  let disconnectedNodeCount = 0;
  const received: ToEngine[] = [];

  class MockWorker {
    onmessage: ((event: { readonly data: unknown }) => void) | null = null;
    onerror: ((event: { readonly message: string }) => void) | null = null;
    onmessageerror: (() => void) | null = null;
    postMessage(): void {
      queueMicrotask(() => {
        this.onmessage?.({ data: { ok: true, module: SHIPPED_WASM_MODULE } });
      });
    }
    terminate(): void {
      terminatedWorkers += 1;
    }
  }

  class MockAudioContext {
    currentTime = 0;
    readonly destination = {};
    readonly audioWorklet = {
      addModule: () =>
        new Promise<void>((resolve) => {
          resolveAddModule = resolve;
        }),
    };
    constructor() {
      constructedContexts += 1;
      if (shouldThrowOnContext) throw new Error('simulated audio device refusal');
    }
    async resume(): Promise<void> {}
  }

  class MockNodePort {
    #onmessage: ((event: { readonly data: WorkletPortMessage }) => void) | null = null;
    readonly #emitReady: boolean;
    readonly #onAfterReady: () => void;

    constructor(emitReady: boolean, onAfterReady: () => void) {
      this.#emitReady = emitReady;
      this.#onAfterReady = onAfterReady;
    }

    get onmessage(): ((event: { readonly data: WorkletPortMessage }) => void) | null {
      return this.#onmessage;
    }

    set onmessage(handler: ((event: { readonly data: WorkletPortMessage }) => void) | null) {
      this.#onmessage = handler;
      if (handler !== null && this.#emitReady) {
        queueMicrotask(() => {
          this.#onmessage?.({ data: { kind: 'ready' } });
          this.#onAfterReady();
        });
      }
    }

    postMessage(message: ToEngine, transfer?: Transferable[]): void {
      const delivered = transfer !== undefined ? structuredClone(message, { transfer }) : structuredClone(message);
      received.push(delivered);
    }

    close(): void {}
  }

  class MockAudioWorkletNode {
    readonly port: MockNodePort;
    onprocessorerror: (() => void) | null = null;
    constructor(_context: unknown, _name: string, options?: WorkletInitOptions) {
      constructedNodes += 1;
      const procOpts = options?.processorOptions;
      assert.ok(procOpts !== undefined);
      assert.equal(procOpts.engineModule, SHIPPED_WASM_MODULE);
      assert.equal(procOpts.reportReady, true);
      const port = new MockNodePort(true, () => {
        if (errorImmediatelyAfterReady) this.onprocessorerror?.();
      });
      this.port = port;
      latestNodePort = port;
    }
    connect<T>(target: T): T {
      return target;
    }
    disconnect(): void {
      disconnectedNodeCount += 1;
    }
  }

  class MockGainNode {
    readonly gain = {
      setTargetAtTime(): void {},
    };
    connect<T>(target: T): T {
      return target;
    }
  }

  Reflect.set(globalThis, 'AudioContext', MockAudioContext);
  Reflect.set(globalThis, 'AudioWorkletNode', MockAudioWorkletNode);
  Reflect.set(globalThis, 'GainNode', MockGainNode);
  Reflect.set(globalThis, 'Worker', MockWorker);

  try {
    const byKind = (messages: readonly ToEngine[]): ToEngine[] => [...messages].sort((a, b) => a.kind.localeCompare(b.kind));

    const unloadAudio = new AudioOut(
      () => {},
      () => {},
      (bug) => {
        throw bug;
      },
      () => {},
    );
    const u1 = new Uint8Array([1, 3, 5, 7]);
    unloadAudio.post({ kind: 'load', id: 99, bytes: u1, mode: 'pass', song: 0, playAs: 'tracker' });
    assert.equal(u1.byteLength, 0, 'queued load detached synchronously');
    unloadAudio.post({ kind: 'unload' });
    unloadAudio.wake();
    resolveAddModule?.();
    await flushMicrotasks();
    assert.equal(received.length, 4, 'unload alone cleared queued load 99 before port delivery');
    assert.deepEqual(
      byKind(received.slice(0, 3)),
      byKind([{ kind: 'stereoSeparation', percent: 100 }, { kind: 'interpolation', mode: 'linear' }, { kind: 'modFilter', model: 'off' }]),
      'settings arrive before unload',
    );
    assert.deepEqual(received[3], { kind: 'unload' }, 'unload follows settings');
    assert.ok(terminatedWorkers >= 1, 'compile worker terminated after posting compiled module');
    received.length = 0;

    const failures: AudioError[] = [];
    const trappedIds: number[] = [];
    const audio = new AudioOut(
      () => {},
      (failure) => {
        failures.push(failure);
      },
      (bug) => {
        throw bug;
      },
      (id) => {
        trappedIds.push(id);
      },
    );

    const beforeContexts = constructedContexts;
    const b1 = new Uint8Array([10, 20, 30, 40]);
    audio.post({ kind: 'load', id: 1, bytes: b1, mode: 'pass', song: 0, playAs: 'tracker' });
    assert.equal(b1.byteLength, 0, 'detached synchronously before wake()');
    assert.equal(constructedContexts, beforeContexts, 'post() never constructs AudioContext before wake()');

    const b2 = new Uint8Array([50, 60, 70]);
    audio.post({ kind: 'load', id: 2, bytes: b2, mode: 'loop', song: 0, playAs: 'tracker' });
    assert.equal(b2.byteLength, 0, 'second pre-wake load detached synchronously');

    audio.setStereoSeparation(60);
    audio.setInterpolation('cubic');
    audio.setModFilter('a500');
    audio.wake();
    assert.equal(constructedContexts, beforeContexts + 1, 'wake() constructs AudioContext');

    const b3 = new Uint8Array([80, 90, 100, 110]);
    audio.post({ kind: 'load', id: 3, bytes: b3, mode: 'pass', song: 0, playAs: 'tracker' });
    assert.equal(b3.byteLength, 0, 'load during pending addModule detached synchronously');

    resolveAddModule?.();
    await flushMicrotasks();

    assert.equal(received.length, 4, 'superseded loads 1 and 2 were dropped before port delivery');
    assert.deepEqual(
      byKind(received.slice(0, 3)),
      byKind([{ kind: 'stereoSeparation', percent: 60 }, { kind: 'interpolation', mode: 'cubic' }, { kind: 'modFilter', model: 'a500' }]),
      'the settings told first',
    );
    const deliveredLoad = received[3];
    assert.ok(deliveredLoad !== undefined && deliveredLoad.kind === 'load');
    assert.equal(deliveredLoad.id, 3);
    assert.deepEqual([...deliveredLoad.bytes], [80, 90, 100, 110]);

    const b4 = new Uint8Array([1, 2, 3, 4, 5]);
    audio.post({ kind: 'load', id: 4, bytes: b4, mode: 'loop', song: 0, playAs: 'tracker' });
    assert.equal(b4.byteLength, 0, 'load on live node detached synchronously');
    assert.equal(received.at(-1)?.kind, 'load');

    const nodesBeforeStaleTrap = constructedNodes;
    const disconnectedBeforeStaleTrap = disconnectedNodeCount;
    const livePort = latestNodePort;
    assert.ok(livePort !== undefined);
    livePort.onmessage?.({ data: { kind: 'trapped', id: 3 } });
    assert.deepEqual(trappedIds, [], 'stale trap id ignored');
    assert.equal(disconnectedNodeCount, disconnectedBeforeStaleTrap, 'stale trap leaves live node connected');
    assert.equal(constructedNodes, nodesBeforeStaleTrap);

    const nodesBeforeTrap = constructedNodes;
    const disconnectedBeforeTrap = disconnectedNodeCount;
    livePort.onmessage?.({ data: { kind: 'trapped', id: 4 } });
    assert.deepEqual(trappedIds, [4]);
    assert.equal(failures.length, 0, 'mid-song trap does not poison audio failure state');
    assert.equal(disconnectedNodeCount, disconnectedBeforeTrap + 1, 'trapped node disconnected');

    const bRecover = new Uint8Array([9, 8, 7]);
    audio.post({ kind: 'load', id: 5, bytes: bRecover, mode: 'pass', song: 0, playAs: 'tracker' });
    assert.equal(bRecover.byteLength, 0, 'post-trap load detached synchronously');
    audio.wake();
    await flushMicrotasks();
    assert.equal(constructedContexts, beforeContexts + 1, 'trap recovery reuses live AudioContext');
    assert.equal(constructedNodes, nodesBeforeTrap + 1, 'trap recovery spawns fresh AudioWorkletNode');
    assert.deepEqual(
      byKind(received.slice(-4, -1)),
      byKind([{ kind: 'stereoSeparation', percent: 60 }, { kind: 'interpolation', mode: 'cubic' }, { kind: 'modFilter', model: 'a500' }]),
      'the fresh node is told the settings',
    );
    assert.equal(received.at(-1)?.kind, 'load', 'and then the load');

    errorImmediatelyAfterReady = true;
    const postReadyFailures: AudioError[] = [];
    const postReadyAudio = new AudioOut(
      () => {},
      (failure) => {
        postReadyFailures.push(failure);
      },
      (bug) => {
        throw bug;
      },
      () => {},
    );
    postReadyAudio.wake();
    resolveAddModule?.();
    await flushMicrotasks();
    errorImmediatelyAfterReady = false;
    assert.equal(postReadyFailures.length, 1, 'post-ready pre-live processor error reported');
    assert.equal(postReadyFailures[0]?.kind, 'workletFailed');

    shouldThrowOnContext = true;
    const failStartFailures: AudioError[] = [];
    const failingAudio = new AudioOut(
      () => {},
      (failure) => {
        failStartFailures.push(failure);
      },
      (bug) => {
        throw bug;
      },
      () => {},
    );
    failingAudio.wake();
    await flushMicrotasks();
    assert.ok(failStartFailures.length >= 1, 'failed start reported');

    const b5 = new Uint8Array([7, 8, 9]);
    failingAudio.post({ kind: 'load', id: 6, bytes: b5, mode: 'pass', song: 0, playAs: 'tracker' });
    assert.equal(b5.byteLength, 0, 'load after audio failure still detaches synchronously');
  } finally {
    Reflect.set(globalThis, 'AudioContext', prevAudioContext);
    Reflect.set(globalThis, 'AudioWorkletNode', prevAudioWorkletNode);
    Reflect.set(globalThis, 'GainNode', prevGainNode);
    Reflect.set(globalThis, 'Worker', prevWorker);
  }
});

function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return ((mixed ^ (mixed >>> 14)) >>> 0) / 4294967296;
  };
}

test('1,000 random seeks, mutes, mode changes, and stereo separations on a loaded worklet measure exactly 1 pass', () => {
  const rng = mulberry32(20261119);
  const left = new Float32Array(128);
  const right = new Float32Array(128);

  for (const [label, songBytes, maxSeconds, orders, channels] of [
    ['showcase-stereo.s3m', STEREO_S3M_BYTES, 55, 42, 12],
    ['showcase-lead.xm', LEAD_XM_BYTES, 45, 8, 12],
  ] as const) {
    const proc = newProcessor();
    const before = shippedHostPassesMeasured();
    try {
      sendWorklet(proc, { kind: 'load', id: 1, bytes: songBytes.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
      assert.equal(shippedHostPassesMeasured() - before, 1, `${label}: load measures one pass`);
      sendWorklet(proc, { kind: 'play' });

      for (let step = 0; step < 1_000; step++) {
        const pick = Math.floor(rng() * 6);
        if (pick === 0) {
          sendWorklet(proc, { kind: 'seekTime', seconds: rng() * maxSeconds });
        } else if (pick === 1) {
          sendWorklet(proc, {
            kind: 'seek',
            order: Math.floor(rng() * (orders + 2)) - 1,
            row: Math.floor(rng() * 68) - 2,
          });
        } else if (pick === 2) {
          sendWorklet(proc, {
            kind: 'mute',
            channel: Math.floor(rng() * (channels + 2)) - 1,
            muted: rng() < 0.5,
          });
        } else if (pick === 3) {
          sendWorklet(proc, { kind: 'mode', mode: rng() < 0.5 ? 'pass' : 'loop' });
        } else if (pick === 4) {
          sendWorklet(proc, { kind: 'stereoSeparation', percent: rng() * 240 - 20 });
        } else {
          proc.process([], [[left, right]]);
        }
      }
      assert.equal(
        shippedHostPassesMeasured() - before,
        1,
        `${label}: 1,000 random operations measured zero additional passes`,
      );
    } finally {
      sendWorklet(proc, { kind: 'unload' });
    }
    assert.equal(shippedHostLiveSessions(), 0, `${label}: unload freed engine session`);
  }
});

test('50 host open/replace/fail/throw iterations across worklet, openModuleFile, and renderSong leave 0 live sessions', async () => {
  const validBlob = new Blob([STEREO_S3M_BYTES]);
  const corruptBlob = new Blob([new Uint8Array([0, 1, 2, 3, 4])]);
  class OversizedBlob extends Blob {
    override get size(): number {
      return MODULE_MAX_BYTES + 1;
    }
    override arrayBuffer(): Promise<ArrayBuffer> {
      return Promise.reject(new Error('oversized Blob should be refused before arrayBuffer()'));
    }
  }
  class UnreadableBlob extends Blob {
    override get size(): number {
      return 128;
    }
    override arrayBuffer(): Promise<ArrayBuffer> {
      return Promise.reject(new DOMException('file disappeared', 'NotReadableError'));
    }
  }
  const oversizedBlob = new OversizedBlob();
  const unreadableBlob = new UnreadableBlob();

  const proc = newProcessor();
  const left = new Float32Array(128);
  const right = new Float32Array(128);

  for (let iter = 0; iter < 50; iter++) {
    sendWorklet(proc, { kind: 'load', id: iter * 3 + 1, bytes: STEREO_S3M_BYTES.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
    sendWorklet(proc, { kind: 'play' });
    proc.process([], [[left, right]]);
    sendWorklet(proc, { kind: 'load', id: iter * 3 + 2, bytes: new Uint8Array([9, 9, 9]), mode: 'pass', song: 0, playAs: 'tracker' });
    assert.equal(shippedHostLiveSessions(), 0, `iteration ${iter}: refused load freed previous engine`);
    sendWorklet(proc, { kind: 'load', id: iter * 3 + 3, bytes: STEREO_S3M_BYTES.slice(), mode: 'loop', song: 0, playAs: 'tracker' });
    sendWorklet(proc, { kind: 'unload' });
    assert.equal(shippedHostLiveSessions(), 0, `iteration ${iter}: unload freed engine`);

    assert.equal((await openModuleFile(corruptBlob, HOST, 'tracker')).ok, false);
    assert.equal((await openModuleFile(oversizedBlob, HOST, 'tracker')).ok, false);
    assert.deepEqual(await openModuleFile(unreadableBlob, HOST, 'tracker'), { ok: false, error: { kind: 'unreadable' } });
    assert.equal(HOST.liveSessions(), 0, `iteration ${iter}: failed openModuleFile calls leaked nothing`);

    const opened = await openModuleFile(validBlob, HOST, 'tracker');
    assert.ok(opened.ok);
    assert.throws(() => {
      try {
        opened.value.facts();
        opened.value.measure(48_000, 0);
      } finally {
        opened.value.free();
      }
    }, RangeError);
    assert.equal(HOST.liveSessions(), 0, `iteration ${iter}: throwing measure freed SongSession`);

    const openedBrief = HOST.openSong(BRIEF_XM_BYTES);
    assert.ok(openedBrief.ok, 'premise: worklet-brief.xm opens');
    const song = openedBrief.value;
    try {
      const throwingWrite: StreamEncoder = {
        write() {
          throw new Error('encoder write failure');
        },
        finish() {
          return { head: new Uint8Array(0), tail: new Uint8Array(0) };
        },
        free() {},
      };
      const throwingFinish: StreamEncoder = {
        write() {
          return new Uint8Array(0);
        },
        finish() {
          throw new Error('encoder finish failure');
        },
        free() {},
      };
      assert.throws(() => renderSong(song, 48_000, 0, throwingWrite, () => {}, DEFAULT_LISTENING), RangeError);
      assert.equal(HOST.liveSessions(), 1, `iteration ${iter}: invalid blockFrames opened no EngineSession`);

      assert.throws(() => renderSong(song, 48_000, 256, throwingWrite, () => {}, DEFAULT_LISTENING), /encoder write failure/);
      assert.equal(HOST.liveSessions(), 1, `iteration ${iter}: throwing encoder.write still freed EngineSession`);

      assert.throws(() => renderSong(song, 48_000, 256, throwingFinish, () => {}, DEFAULT_LISTENING), /encoder finish failure/);
      assert.equal(HOST.liveSessions(), 1, `iteration ${iter}: throwing encoder.finish still freed EngineSession`);
    } finally {
      song.free();
    }
    assert.equal(HOST.liveSessions(), 0, `iteration ${iter}: end of iteration has 0 live sessions`);
  }
});

function extractFinallyBodies(source: string): readonly string[] {
  const bodies: string[] = [];
  for (const match of source.matchAll(/\bfinally\s*\{/g)) {
    const openBrace = match.index + match[0].length - 1;
    let depth = 1;
    let pos = openBrace + 1;
    while (pos < source.length && depth > 0) {
      const ch = source[pos];
      if (ch === '{') depth++;
      else if (ch === '}') depth--;
      pos++;
    }
    bodies.push(source.slice(openBrace + 1, pos - 1));
  }
  return bodies;
}

test('static census: every session-opening binding in web/src/ outside wasm-host.ts pairs its own variable with finally free()', () => {
  const srcRoot = fileURLToPath(new URL('../web/src', import.meta.url));
  const files = readdirSync(srcRoot, { recursive: true, encoding: 'utf8' })
    .map((rel) => rel.replaceAll('\\', '/'))
    .filter((rel) => rel.endsWith('.ts') && !rel.endsWith('.test.ts') && rel !== 'lib/wasm-host.ts')
    .sort();

  const sessionOpeners: string[] = [];
  for (const rel of files) {
    const source = readFileSync(join(srcRoot, rel), 'utf8');
    if (!/\.(openSong|openSongWith|engine)\s*\(|\bopenModuleFile\s*\(/.test(source)) continue;
    sessionOpeners.push(rel);
    if (rel === 'scripts/module-file.ts') {
      assert.match(source, /export async function openModuleFile\(/, 'module-file.ts is the worker opener helper');
      continue;
    }

    const openResultVars = new Set<string>();
    for (const match of source.matchAll(/(?:const|let)\s+([A-Za-z0-9_]+)\s*=\s*(?:await\s+)?(?:[A-Za-z0-9_.]+\.(?:openSong|openSongWith)|openModuleFile)\s*\(/g)) {
      if (match[1] !== undefined) openResultVars.add(match[1]);
    }
    const sessionVars = new Set<string>();
    for (const resVar of openResultVars) {
      const unwrapped = new RegExp(`(?:const|let)\\s+([A-Za-z0-9_]+)\\s*=\\s*${resVar}\\.value\\b`, 'g');
      let foundUnwrapped = false;
      for (const match of source.matchAll(unwrapped)) {
        if (match[1] !== undefined) {
          sessionVars.add(match[1]);
          foundUnwrapped = true;
        }
      }
      if (!foundUnwrapped) sessionVars.add(resVar);
    }
    for (const match of source.matchAll(/(?:(?:const|let)\s+)?([A-Za-z0-9_]+)(?:\s*:[^=;]+)?\s*=\s*[A-Za-z0-9_.]+\.engine\s*\(/g)) {
      if (match[1] !== undefined) sessionVars.add(match[1]);
    }
    assert.ok(sessionVars.size > 0, `${rel}: expected at least one named session binding`);

    const finallyText = extractFinallyBodies(source).join('\n');
    for (const variable of sessionVars) {
      assert.match(
        finallyText,
        new RegExp(`\\b${variable}\\??\\.free\\s*\\(\\)`),
        `${rel}: session variable '${variable}' must call .free() inside a reachable finally block`,
      );
    }
  }

  assert.deepEqual(
    sessionOpeners,
    [
      'lib/export/render.ts',
      'scripts/export.worker.ts',
      'scripts/inspector.worker.ts',
      'scripts/module-file.ts',
      'scripts/worklet.ts',
    ],
    'only the three hosts, module-file.ts, and export/render.ts open sessions in production src/',
  );
});
