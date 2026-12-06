import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isDeepStrictEqual } from 'node:util';
import fc from 'fast-check';
import { specialFixtureBytes } from '../../../test/support/corpus.ts';
import { entryOf } from '../../../test/support/fixtures.ts';
import { modFilterSong } from '../../../test/support/mod-filter-song.ts';
import { multiSongS3m } from '../../../test/support/multi-song.ts';
import { playAsXm } from '../../../test/support/play-as-xm.ts';
import { getShippedHost, loadShippedWasmModuleSync } from '../../../test/support/wasm-host.ts';
import { INITIAL, positionOf, transition, type AppState, type Message } from '../lib/app/state.ts';
import {
  MOD_FILTERS,
  DEFAULT_MOD_FILTER,
  DEFAULT_INTERPOLATION,
  DEFAULT_PLAY_AS,
  INTERPOLATION_MODES,
  PLAY_AS_MODES,
  PROCESSOR_NAME,
  STEREO_SEPARATION,
  type ModFilter,
  type EngineView,
  type FromEngine,
  type InterpolationMode,
  type PlayAs,
  type ToEngine,
} from '../lib/engine/protocol.ts';
import { parseSession, restoredPlaylist, sessionRecord, type StoredSession } from '../lib/persist/session.ts';
import { entryId, REPEATS } from '../lib/playlist/playlist.ts';
import { ok, unreachable } from '../lib/result.ts';
import { shippedHostLiveSessions, type EngineSession } from '../lib/wasm-host.ts';
const SHIPPED_WASM_MODULE = loadShippedWasmModuleSync();
const HOST = getShippedHost();

const RATE = 48000;
const TICK_FRAMES = 960;
const QUANTUM = 128;

class FakePort {
  onmessage: ((event: { readonly data: ToEngine }) => void) | null = null;
  readonly posted: FromEngine[] = [];
  postMessage(message: FromEngine): void {
    this.posted.push(message);
  }
}

interface Processor {
  readonly port: FakePort;
  process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean;
}

interface ProcessorInitOptions {
  readonly processorOptions?: {
    readonly engineModule?: unknown;
    readonly reportReady?: unknown;
  };
}

let registered: (new (options?: ProcessorInitOptions) => Processor) | undefined;
Reflect.set(globalThis, 'sampleRate', RATE);
Reflect.set(
  globalThis,
  'AudioWorkletProcessor',
  class {
    readonly port = new FakePort();
  },
);
Reflect.set(globalThis, 'registerProcessor', (name: string, processor: new (options?: ProcessorInitOptions) => Processor) => {
  assert.equal(name, PROCESSOR_NAME);
  registered = processor;
});
await import('./worklet.ts');

function processor(): Processor {
  if (registered === undefined) throw new Error('the worklet registered no processor');
  return new registered({ processorOptions: { engineModule: SHIPPED_WASM_MODULE } });
}

function send(target: Processor, message: ToEngine): void {
  const receive = target.port.onmessage;
  if (receive === null) throw new Error('the processor listens to no port');
  receive({ data: message });
}

function viewOf(report: FromEngine | undefined): EngineView | undefined {
  return report === undefined || report.kind === 'refused' ? undefined : report.view;
}

function run(target: Processor, quanta: number): void {
  for (let quantum = 0; quantum < quanta; quantum++) {
    assert.equal(target.process([], [[new Float32Array(QUANTUM), new Float32Array(QUANTUM)]]), true);
  }
}

const SONG_BYTES = specialFixtureBytes('worklet-song.xm');
const STEREO_BYTES = specialFixtureBytes('worklet-stereo.xm');
const STEREO_SPEED2_BYTES = specialFixtureBytes('worklet-stereo-speed2.xm');
const TEN_MIN_BYTES = specialFixtureBytes('ten-min.xm');

test('before a load the processor reports nothing; a load is reported with its id and the clock at 0; corrupt bytes report refused', () => {
  const target = processor();
  send(target, { kind: 'pause' });
  send(target, { kind: 'seekTime', seconds: 1 });
  run(target, 20);
  assert.equal(target.port.posted.length, 0);
  send(target, { kind: 'load', id: 7, bytes: SONG_BYTES.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
  const [loaded] = target.port.posted;
  assert.deepEqual([loaded?.kind, loaded?.id, viewOf(loaded)?.seconds], ['loaded', 7, 0]);

  send(target, { kind: 'load', id: 8, bytes: new Uint8Array([1, 2, 3]), mode: 'pass', song: 0, playAs: 'tracker' });
  const refused = target.port.posted.at(-1);
  assert.deepEqual(refused, { kind: 'refused', id: 8, error: { kind: 'unknownFormat' } });
  send(target, { kind: 'unload' });
});

test('reports while playing carry the load\'s id and no claim of playing; a seekTime lands on a tick boundary', () => {
  const target = processor();
  try {
    send(target, { kind: 'load', id: 3, bytes: SONG_BYTES.slice(), mode: 'loop', song: 0, playAs: 'tracker' });
    run(target, 8);
    assert.equal(target.port.posted.length, 1, 'cued: the song does not play until the page says so');
    send(target, { kind: 'play' });
    run(target, 8);
    const report = target.port.posted.at(-1);
    assert.deepEqual(report && Object.keys(report).sort(), ['id', 'kind', 'view']);
    assert.deepEqual([report?.kind, report?.id, viewOf(report)?.seconds], ['view', 3, 1024 / RATE]);
    // 2879.6 / 48 kHz rounds to frame 2880 (tick 4); floor or 44.1 kHz would land in tick 3.
    send(target, { kind: 'seekTime', seconds: 2879.6 / RATE });
    const sought = target.port.posted.at(-1);
    assert.deepEqual([sought?.kind, sought?.id, viewOf(sought)?.seconds, viewOf(sought)?.row], ['view', 3, (3 * TICK_FRAMES) / RATE, 3]);
    const beforePause = target.port.posted.length;
    send(target, { kind: 'pause' });
    assert.equal(target.port.posted.length, beforePause + 1);
    const paused = target.port.posted.at(-1);
    assert.deepEqual([paused?.kind, paused?.id], ['view', 3]);
  } finally {
    send(target, { kind: 'unload' });
  }
});

test('a song played once ends with its id, and a newer load\'s reports carry the newer id', () => {
  const target = processor();
  send(target, { kind: 'load', id: 1, bytes: SONG_BYTES.slice(), mode: 'loop', song: 0, playAs: 'tracker' });
  send(target, { kind: 'load', id: 2, bytes: SONG_BYTES.slice(), mode: 'loop', song: 0, playAs: 'tracker' });
  send(target, { kind: 'mode', mode: 'pass' });
  send(target, { kind: 'play' });
  run(target, Math.ceil((8 * TICK_FRAMES + 1) / QUANTUM) + 4);
  const ended = target.port.posted.filter((message) => message.kind === 'ended');
  assert.deepEqual(ended.map((message) => [message.id, message.view.seconds]), [[2, (8 * TICK_FRAMES) / RATE]]);
  assert.ok(target.port.posted.slice(1).every((message) => message.id === 2), 'nothing after the newer load names the older');
  const count = target.port.posted.length;
  run(target, 20);
  assert.equal(target.port.posted.length, count, 'an ended song stops: nothing more to report until the page acts');
  send(target, { kind: 'unload' });
});

test('load measures its own PassTimeline at the worklet rate so 10-minute seeks match the reference engine bit-for-bit', () => {
  const target = processor();
  send(target, { kind: 'load', id: 11, bytes: TEN_MIN_BYTES.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
  for (const warmup of [5, 300, 600]) send(target, { kind: 'seekTime', seconds: warmup });

  send(target, { kind: 'seekTime', seconds: 613.9 });

  const opened = HOST.openSong(TEN_MIN_BYTES);
  assert.ok(opened.ok);
  const refSong = opened.value;
  let reference: EngineSession | undefined;
  try {
    reference = refSong.engine({ sampleRate: RATE, mode: 'pass' });
    reference.seekFrame(Math.round(613.9 * RATE));
    const reported = target.port.posted.at(-1);
    assert.deepEqual([reported?.kind, reported?.id, viewOf(reported)], ['view', 11, reference.view()]);

    send(target, { kind: 'play' });
    const left = new Float32Array(QUANTUM);
    const right = new Float32Array(QUANTUM);
    target.process([], [[left, right]]);
    const refLeft = new Float32Array(QUANTUM);
    const refRight = new Float32Array(QUANTUM);
    reference.render(refLeft, refRight, QUANTUM, 0);
    assert.deepEqual(new Uint32Array(left.buffer), new Uint32Array(refLeft.buffer));
    assert.deepEqual(new Uint32Array(right.buffer), new Uint32Array(refRight.buffer));
  } finally {
    reference?.free();
    refSong.free();
    send(target, { kind: 'unload' });
  }
});

function heard(target: Processor): readonly number[] {
  const left = new Float32Array(QUANTUM);
  const right = new Float32Array(QUANTUM);
  target.process([], [[left, right]]);
  return [...new Uint32Array(left.buffer), ...new Uint32Array(right.buffer)];
}

function engineHeard(
  bytes: Uint8Array,
  percent: number,
  prepare: (engine: EngineSession) => void,
  playAs: PlayAs = DEFAULT_PLAY_AS,
): readonly number[] {
  const opened = HOST.openSongWith(bytes, playAs);
  if (!opened.ok) throw new Error(`openSongWith refused test song: ${JSON.stringify(opened.error)}`);
  const songSession = opened.value;
  let engine: EngineSession | undefined;
  try {
    engine = songSession.engine({ sampleRate: RATE, mode: 'pass' });
    engine.setStereoSeparation(percent);
    prepare(engine);
    const left = new Float32Array(QUANTUM);
    const right = new Float32Array(QUANTUM);
    engine.render(left, right, QUANTUM, 0);
    return [...new Uint32Array(left.buffer), ...new Uint32Array(right.buffer)];
  } finally {
    engine?.free();
    songSession.free();
  }
}

function assertHeardAt(
  target: Processor,
  bytes: Uint8Array,
  percent: number,
  prepare: (engine: EngineSession) => void,
  what: string,
): void {
  send(target, { kind: 'play' });
  const got = heard(target);
  assert.deepEqual(got, engineHeard(bytes, percent, prepare), what);
  assert.notDeepEqual(got, engineHeard(bytes, STEREO_SEPARATION.neutral, prepare), `${what}: the premise, the song sounds otherwise at 100`);
}

test('what the processor renders is an engine\'s at the stereo separation, across loads, seeks, modes and mutes', () => {
  const target = processor();
  const firstBytes = STEREO_BYTES;
  const secondBytes = STEREO_SPEED2_BYTES;
  const nothing = (): void => {};
  send(target, { kind: 'stereoSeparation', percent: 40 });
  assert.equal(target.port.posted.length, 0, 'before a load there is nothing to report');
  send(target, { kind: 'load', id: 1, bytes: firstBytes.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
  assertHeardAt(target, firstBytes, 40, nothing, 'a load after the setting was told before it');
  send(target, { kind: 'stereoSeparation', percent: 250 });
  send(target, { kind: 'load', id: 2, bytes: firstBytes.slice(), mode: 'loop', song: 0, playAs: 'tracker' });
  assertHeardAt(target, firstBytes, 200, nothing, 'a load clamping 250 to 200');
  send(target, { kind: 'load', id: 3, bytes: secondBytes.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
  assertHeardAt(target, secondBytes, 200, nothing, 'a second song');
  send(target, { kind: 'seekTime', seconds: 0.05 });
  send(target, { kind: 'mode', mode: 'loop' });
  send(target, { kind: 'mute', channel: 0, muted: true });
  const after = (engine: EngineSession): void => {
    engine.seekFrame(Math.round(0.05 * RATE));
    engine.setMode('loop');
    engine.setMuted(0, true);
  };
  assertHeardAt(target, secondBytes, 200, after, 'after a seek, a change of mode and a mute');
  send(target, { kind: 'stereoSeparation', percent: 0 });
  send(target, { kind: 'seekTime', seconds: 0.05 });
  // Match engine history: a mute before seek applies immediately; after seek it ramps over a tick.
  const again = (engine: EngineSession): void => {
    after(engine);
    engine.render(new Float32Array(QUANTUM), new Float32Array(QUANTUM), QUANTUM, 0);
    engine.seekFrame(Math.round(0.05 * RATE));
  };
  assertHeardAt(target, secondBytes, 0, again, 'a change of the setting while a song is loaded');
  send(target, { kind: 'unload' });
});

test('what the processor renders is an engine\'s at the interpolation it was told, across loads and while a song plays', () => {
  const target = processor();
  const bytes = SONG_BYTES;
  const reading = (mode: InterpolationMode) => (engine: EngineSession): void => {
    engine.setInterpolation(mode);
  };
  const [none, linear, cubic] = INTERPOLATION_MODES.map((mode) => engineHeard(bytes, STEREO_SEPARATION.neutral, reading(mode)));
  assert.ok(!isDeepStrictEqual(none, linear) && !isDeepStrictEqual(linear, cubic) && !isDeepStrictEqual(none, cubic), 'the premise: the song sounds otherwise in each mode');
  send(target, { kind: 'interpolation', mode: 'none' });
  assert.equal(target.port.posted.length, 0, 'before a load there is nothing to report');
  send(target, { kind: 'load', id: 1, bytes: bytes.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
  send(target, { kind: 'play' });
  assert.deepEqual(heard(target), none, 'a load after the mode was told before it');
  send(target, { kind: 'load', id: 2, bytes: bytes.slice(), mode: 'loop', song: 0, playAs: 'tracker' });
  send(target, { kind: 'play' });
  assert.deepEqual(heard(target), none, 'a later load reads samples as the one before it');
  send(target, { kind: 'interpolation', mode: 'cubic' });
  send(target, { kind: 'seekTime', seconds: 0 });
  const history = (engine: EngineSession): void => {
    engine.setInterpolation('none');
    engine.setMode('loop');
    engine.render(new Float32Array(QUANTUM), new Float32Array(QUANTUM), QUANTUM, 0);
    engine.setInterpolation('cubic');
    engine.seekFrame(0);
  };
  assert.deepEqual(heard(target), engineHeard(bytes, STEREO_SEPARATION.neutral, history), 'a change of the mode while a song is loaded');
  send(target, { kind: 'unload' });
});

test('what the processor renders is an engine\'s through the Amiga output it was told, across loads and while a song plays; a song of another format plays unfiltered', () => {
  const target = processor();
  const mod = modFilterSong();
  const xm = SONG_BYTES;
  const through = (model: ModFilter) => (engine: EngineSession): void => {
    engine.setModFilter(model);
  };
  const [off, a500, a1200] = MOD_FILTERS.map((model) => engineHeard(mod, STEREO_SEPARATION.neutral, through(model)));
  assert.ok(!isDeepStrictEqual(off, a500) && !isDeepStrictEqual(a500, a1200) && !isDeepStrictEqual(off, a1200), 'the premise: the MOD sounds otherwise through each output');
  send(target, { kind: 'modFilter', model: 'a500' });
  assert.equal(target.port.posted.length, 0, 'before a load there is nothing to report');
  send(target, { kind: 'load', id: 1, bytes: mod.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
  send(target, { kind: 'play' });
  assert.deepEqual(heard(target), a500, 'a load after the output was told before it');
  send(target, { kind: 'load', id: 2, bytes: mod.slice(), mode: 'loop', song: 0, playAs: 'tracker' });
  send(target, { kind: 'play' });
  assert.deepEqual(heard(target), a500, 'a later load is heard through the output of the one before it');
  send(target, { kind: 'modFilter', model: 'a1200' });
  send(target, { kind: 'seekTime', seconds: 0 });
  const history = (engine: EngineSession): void => {
    engine.setModFilter('a500');
    engine.setMode('loop');
    engine.render(new Float32Array(QUANTUM), new Float32Array(QUANTUM), QUANTUM, 0);
    engine.setModFilter('a1200');
    engine.seekFrame(0);
  };
  assert.deepEqual(heard(target), engineHeard(mod, STEREO_SEPARATION.neutral, history), 'a change of the output while a song is loaded');
  send(target, { kind: 'load', id: 3, bytes: xm.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
  send(target, { kind: 'play' });
  assert.deepEqual(heard(target), engineHeard(xm, STEREO_SEPARATION.neutral, () => {}), 'an XM through the Amiga 1200 is the XM as mixed');
  send(target, { kind: 'unload' });
});

test('what the processor renders follows the playAs mode each load names', () => {
  const target = processor();
  const xm = playAsXm();
  const [asTracker, asOpenmpt] = PLAY_AS_MODES.map((playAs) => engineHeard(xm, STEREO_SEPARATION.neutral, () => {}, playAs));
  assert.ok(!isDeepStrictEqual(asTracker, asOpenmpt), 'the premise: the XM sounds otherwise in Tracker and OpenMPT modes');
  send(target, { kind: 'load', id: 1, bytes: xm.slice(), mode: 'pass', song: 0, playAs: 'openmpt' });
  send(target, { kind: 'play' });
  assert.deepEqual(heard(target), asOpenmpt, 'loaded as OpenMPT');
  send(target, { kind: 'load', id: 2, bytes: xm.slice(), mode: 'pass', song: 0, playAs: 'tracker' });
  send(target, { kind: 'play' });
  assert.deepEqual(heard(target), asTracker, 'reloaded as Tracker');
  send(target, { kind: 'unload' });
});

test('the processor plays the song of the file a load names, and the first for a song the file lacks', () => {
  const target = processor();
  const bytes = multiSongS3m();
  const heardOf = (song: number): readonly number[] => {
    const opened = HOST.openSong(bytes);
    if (!opened.ok) throw new Error('the three songs refused');
    const engine = opened.value.engine({ sampleRate: RATE, mode: 'pass', song });
    try {
      const left = new Float32Array(QUANTUM);
      const right = new Float32Array(QUANTUM);
      engine.render(left, right, QUANTUM, 0);
      return [...new Uint32Array(left.buffer), ...new Uint32Array(right.buffer)];
    } finally {
      engine.free();
      opened.value.free();
    }
  };
  const songs = [heardOf(0), heardOf(1), heardOf(2)];
  assert.ok(!isDeepStrictEqual(songs[0], songs[1]) && !isDeepStrictEqual(songs[1], songs[2]), 'premise: each song starts otherwise');
  for (const [song, expected] of [[1, 1], [2, 2], [0, 0], [3, 0], [-1, 0], [1.5, 0]] as const) {
    send(target, { kind: 'load', id: 20 + song * 2, bytes: bytes.slice(), mode: 'pass', song, playAs: 'tracker' });
    const loaded = target.port.posted.at(-1);
    assert.equal(loaded?.kind, 'loaded', `song ${song} loads`);
    assert.equal(viewOf(loaded)?.order, [0, 2, 3][expected], `song ${song}: the view starts at its first order`);
    send(target, { kind: 'play' });
    assert.deepEqual(heard(target), songs[expected], `song ${song} plays song ${expected}`);
  }
  send(target, { kind: 'unload' });
});

type PageStep =
  | { readonly kind: 'press'; readonly message: Message }
  | { readonly kind: 'contextStarts' }
  | { readonly kind: 'readAnswered'; readonly song: number; readonly rate: number; readonly fileFirst: boolean }
  | { readonly kind: 'render'; readonly quanta: number }
  | { readonly kind: 'reload' };

class Shell {
  processor: Processor | undefined;
  starting = false;
  separation: number = STEREO_SEPARATION.neutral;
  interpolation: InterpolationMode = DEFAULT_INTERPOLATION;
  modFilter: ModFilter = DEFAULT_MOD_FILTER;
  readonly queued: ToEngine[] = [];
  readonly reads: { readonly load: number; readonly playAs: PlayAs }[] = [];
  delivered = 0;
  readonly received: ToEngine[] = [];
  loadsOff100 = 0;
  loadsNotLinear = 0;
  loadsThroughModFilter = 0;
  loadsAsOpenmpt = 0;
  laterLoads = 0;

  #tell(target: Processor, message: ToEngine): void {
    if (message.kind === 'load') {
      const told = this.received.filter((sent) => sent.kind === 'stereoSeparation').at(-1);
      if (told?.kind === 'stereoSeparation' && told.percent !== STEREO_SEPARATION.neutral) this.loadsOff100++;
      const reading = this.received.filter((sent) => sent.kind === 'interpolation').at(-1);
      if (reading?.kind === 'interpolation' && reading.mode !== DEFAULT_INTERPOLATION) this.loadsNotLinear++;
      const output = this.received.filter((sent) => sent.kind === 'modFilter').at(-1);
      if (output?.kind === 'modFilter' && output.model !== DEFAULT_MOD_FILTER) this.loadsThroughModFilter++;
      if (message.playAs !== DEFAULT_PLAY_AS) this.loadsAsOpenmpt++;
      if (this.received.some((sent) => sent.kind === 'load')) this.laterLoads++;
    }
    this.received.push(message);
    send(target, message);
  }

  lastLoad(): Extract<ToEngine, { readonly kind: 'load' }> | undefined {
    const load = this.received.filter((sent) => sent.kind === 'load').at(-1);
    return load?.kind === 'load' ? load : undefined;
  }

  post(message: ToEngine): void {
    const detached =
      message.kind === 'load' ? structuredClone(message, { transfer: [message.bytes.buffer] }) : message;
    if (message.kind === 'load') assert.equal(message.bytes.byteLength, 0, 'caller load buffer detached synchronously');
    if (this.processor !== undefined) {
      this.#tell(this.processor, detached);
      return;
    }
    if (detached.kind === 'load' || detached.kind === 'unload') this.queued.length = 0;
    this.queued.push(detached);
  }

  setSeparation(percent: number): void {
    this.separation = percent;
    if (this.processor !== undefined) this.post({ kind: 'stereoSeparation', percent });
  }

  setInterpolation(mode: InterpolationMode): void {
    this.interpolation = mode;
    if (this.processor !== undefined) this.post({ kind: 'interpolation', mode });
  }

  setModFilter(model: ModFilter): void {
    this.modFilter = model;
    if (this.processor !== undefined) this.post({ kind: 'modFilter', model });
  }

  wake(): void {
    if (this.processor === undefined) this.starting = true;
  }

  contextStarts(): void {
    if (!this.starting) return;
    this.starting = false;
    const target = processor();
    this.#tell(target, { kind: 'stereoSeparation', percent: this.separation });
    this.#tell(target, { kind: 'interpolation', mode: this.interpolation });
    this.#tell(target, { kind: 'modFilter', model: this.modFilter });
    for (const message of this.queued.splice(0)) this.#tell(target, message);
    this.processor = target;
  }
}

interface Page {
  state: AppState;
  readonly shell: Shell;
}

const USER_SEEKS: ReadonlySet<Message['kind']> = new Set(['orderChosen', 'seekRequested', 'seekedBy', 'previousRequested', 'stopRequested']);

function dispatch(page: Page, message: Message): void {
  const step = transition(page.state, message);
  page.state = step.state;
  for (const effect of step.effects) {
    switch (effect.kind) {
      case 'post':
        page.shell.post(effect.message);
        break;
      case 'wake':
        page.shell.wake();
        break;
      case 'read':
        page.shell.reads.push({ load: effect.load, playAs: effect.playAs });
        break;
      case 'stereoSeparation':
        page.shell.setSeparation(effect.percent);
        break;
      case 'interpolation':
        page.shell.setInterpolation(effect.mode);
        break;
      case 'modFilter':
        page.shell.setModFilter(effect.model);
        break;
      case 'inspect':
      case 'volume':
      case 'exportRead':
      case 'exportStart':
      case 'exportCancel':
      case 'exportSave':
        break;
      default:
        unreachable(effect);
    }
  }
  const sought = step.effects.some((effect) => effect.kind === 'post' && (effect.message.kind === 'seek' || effect.message.kind === 'seekTime'));
  if (page.state.audio === undefined && USER_SEEKS.has(message.kind) && sought) page.shell.wake();
}

function deliver(page: Page): void {
  const posted = page.shell.processor?.port.posted;
  while (posted !== undefined && page.shell.delivered < posted.length) {
    const message = posted[page.shell.delivered];
    page.shell.delivered++;
    if (message !== undefined) dispatch(page, { kind: 'audio', message });
  }
}

const WALK_SONGS: readonly Uint8Array<ArrayBuffer>[] = [
  STEREO_BYTES,
  SONG_BYTES,
  STEREO_SPEED2_BYTES,
  modFilterSong(),
  playAsXm(),
];
const WALK_FIXTURES = WALK_SONGS.map((bytes) => {
  const readFor = (playAs: PlayAs) => {
    const opened = HOST.openSongWith(bytes, playAs);
    if (!opened.ok) throw new Error(`walk song refused (${playAs})`);
    const session = opened.value;
    try {
      const parsed = session.facts();
      const words = session.words();
      const timelines = new Map(
        [48000, 44100].map((rate) => {
          const pass = session.measure(rate, 'none');
          return [rate, { seconds: pass.seconds, orderStarts: pass.orderStarts }] as const;
        }),
      );
      return { parsed, words, timelines };
    } finally {
      session.free();
    }
  };
  return { bytes, byPlayAs: { tracker: readFor('tracker'), openmpt: readFor('openmpt') } };
});

const PERCENTS = fc.oneof(fc.constantFrom(0, 100, 200, -30, 260), fc.double({ min: -50, max: 250, noNaN: true }));
const PLAIN = { noNullPrototype: true } as const;
const pageSteps: fc.Arbitrary<PageStep> = fc.oneof(
  { weight: 3, arbitrary: fc.record({ kind: fc.constant('press'), message: fc.record({ kind: fc.constant('stereoSeparationSet'), percent: PERCENTS }, PLAIN) }, PLAIN) },
  {
    weight: 2,
    arbitrary: fc.record({ kind: fc.constant('press'), message: fc.record({ kind: fc.constant('interpolationSet'), mode: fc.constantFrom(...INTERPOLATION_MODES) }, PLAIN) }, PLAIN),
  },
  {
    weight: 2,
    arbitrary: fc.record({ kind: fc.constant('press'), message: fc.record({ kind: fc.constant('modFilterSet'), model: fc.constantFrom(...MOD_FILTERS) }, PLAIN) }, PLAIN),
  },
  {
    weight: 2,
    arbitrary: fc.record({ kind: fc.constant('press'), message: fc.record({ kind: fc.constant('playAsSet'), mode: fc.constantFrom(...PLAY_AS_MODES) }, PLAIN) }, PLAIN),
  },
  {
    weight: 4,
    arbitrary: fc.record(
      {
        kind: fc.constant('press'),
        message: fc.oneof(
          fc.constantFrom<Message>({ kind: 'playToggled' }, { kind: 'pauseRequested' }, { kind: 'nextRequested' }, { kind: 'previousRequested' }, { kind: 'stopRequested' }),
          fc.record({ kind: fc.constant('seekRequested'), seconds: fc.double({ min: 0, max: 0.4, noNaN: true }) }, PLAIN),
          fc.record({ kind: fc.constant('repeatSet'), repeat: fc.constantFrom(...REPEATS) }, PLAIN),
          fc.record({ kind: fc.constant('chosen'), id: fc.constantFrom(1, 2, 3).map(entryId) }, PLAIN),
        ),
      },
      PLAIN,
    ),
  },
  { weight: 2, arbitrary: fc.constant({ kind: 'contextStarts' }) },
  {
    weight: 3,
    arbitrary: fc.record(
      {
        kind: fc.constant('readAnswered'),
        song: fc.nat({ max: WALK_FIXTURES.length - 1 }),
        rate: fc.constantFrom(48000, 44100),
        fileFirst: fc.boolean(),
      },
      PLAIN,
    ),
  },
  { weight: 3, arbitrary: fc.record({ kind: fc.constant('render'), quanta: fc.integer({ min: 1, max: 60 }) }, PLAIN) },
  { weight: 1, arbitrary: fc.constant({ kind: 'reload' }) },
);

function opened(session: StoredSession | undefined): Page {
  const page: Page = { state: INITIAL, shell: new Shell() };
  if (session === undefined) dispatch(page, { kind: 'added', entries: [1, 2, 3].map((id) => entryOf(id, { kind: 'pending' })), seed: 1 });
  else {
    dispatch(page, {
      kind: 'restored',
      playlist: restoredPlaylist(session),
      at: session.position,
      volume: session.volume,
      stereoSeparation: session.stereoSeparation,
      interpolation: session.interpolation,
      modFilter: session.modFilter,
      playAs: session.playAs,
      subsong: session.subsong,
    });
  }
  return page;
}

const PAGE_SEED = 20261118;
const PAGE_RUNS = 1000;
const PAGE_STEPS = 40;

test(`the processor is told the state's stereo separation, interpolation, Amiga output and play-as mode, ahead of any load, after every step of ${PAGE_RUNS} seeded walks of the page, and plays at them (seed ${PAGE_SEED})`, () => {
  const reached = new Map<string, number>();
  const count = (label: string): void => { reached.set(label, (reached.get(label) ?? 0) + 1); };
  fc.assert(
    fc.property(fc.array(pageSteps, { minLength: PAGE_STEPS / 2, maxLength: PAGE_STEPS }), (steps) => {
      let page = opened(undefined);
      try {
        for (const [index, step] of steps.entries()) {
          const where = `step ${index} (${step.kind}${step.kind === 'press' ? ` ${step.message.kind}` : ''})`;
          switch (step.kind) {
            case 'press':
              if (step.message.kind === 'stereoSeparationSet' && page.shell.processor === undefined) count('the setting moved before the context ran');
              if (step.message.kind === 'interpolationSet' && page.shell.processor === undefined) count('the interpolation moved before the context ran');
              if (step.message.kind === 'modFilterSet' && page.shell.processor === undefined) count('the Amiga output moved before the context ran');
              if (step.message.kind === 'playAsSet' && page.shell.processor === undefined) count('play as moved before the context ran');
              dispatch(page, step.message);
              break;
            case 'contextStarts':
              page.shell.contextStarts();
              break;
            case 'readAnswered': {
              const read = page.shell.reads.shift();
              const fixture = WALK_FIXTURES[step.song];
              if (read === undefined || fixture === undefined) break;
              const reading = fixture.byPlayAs[read.playAs];
              const timeline = reading.timelines.get(step.rate);
              if (timeline === undefined) break;
              if (step.rate !== RATE) count('a pass the worklet measures itself');
              const fileMsg: Message = { kind: 'fileRead', load: read.load, bytes: fixture.bytes.slice() };
              const readMsg: Message = {
                kind: 'read',
                load: read.load,
                outcome: ok({ parsed: reading.parsed, timeline, words: reading.words, subsong: 0, subsongs: 1, firstSeconds: timeline.seconds }),
              };
              if (step.fileFirst) {
                dispatch(page, fileMsg);
                dispatch(page, readMsg);
              } else {
                dispatch(page, readMsg);
                dispatch(page, fileMsg);
              }
              break;
            }
            case 'render':
              if (page.shell.processor !== undefined) run(page.shell.processor, step.quanta);
              break;
            case 'reload': {
              const kept = parseSession(JSON.parse(JSON.stringify(sessionRecord({
                ...page.state.playlist,
                position: positionOf(page.state.player),
                volume: page.state.volume,
                stereoSeparation: page.state.stereoSeparation,
                interpolation: page.state.interpolation,
                modFilter: page.state.modFilter,
                playAs: page.state.playAs,
                subsong: 0,
              }))));
              assert.ok(kept.ok, `${where}: the kept session reads back`);
              if (kept.value.stereoSeparation !== STEREO_SEPARATION.neutral) count('a reload at a setting other than 100');
              if (kept.value.interpolation !== DEFAULT_INTERPOLATION) count('a reload at an interpolation other than linear');
              if (kept.value.modFilter !== DEFAULT_MOD_FILTER) count('a reload at an Amiga output other than none');
              if (kept.value.playAs !== DEFAULT_PLAY_AS) count('a reload in OpenMPT mode');
              if (page.shell.processor !== undefined) send(page.shell.processor, { kind: 'unload' });
              page = opened(kept.value);
              break;
            }
            default:
              unreachable(step);
          }
          deliver(page);
          const shell = page.shell;
          if (shell.processor === undefined) {
            assert.equal(shell.separation, page.state.stereoSeparation, `${where}: the shell holds ${shell.separation}, the state ${page.state.stereoSeparation}`);
            assert.equal(shell.interpolation, page.state.interpolation, `${where}: the shell holds ${shell.interpolation}, the state ${page.state.interpolation}`);
            assert.equal(shell.modFilter, page.state.modFilter, `${where}: the shell holds ${shell.modFilter}, the state ${page.state.modFilter}`);
            continue;
          }
          const told = shell.received.filter((sent) => sent.kind === 'stereoSeparation').at(-1);
          assert.ok(told?.kind === 'stereoSeparation', `${where}: the processor was told no setting`);
          assert.equal(told.percent, page.state.stereoSeparation, `${where}: the processor was last told ${told.percent}, the state holds ${page.state.stereoSeparation}`);
          const reading = shell.received.filter((sent) => sent.kind === 'interpolation').at(-1);
          assert.ok(reading?.kind === 'interpolation', `${where}: the processor was told no interpolation`);
          assert.equal(reading.mode, page.state.interpolation, `${where}: the processor was last told ${reading.mode}, the state holds ${page.state.interpolation}`);
          const output = shell.received.filter((sent) => sent.kind === 'modFilter').at(-1);
          assert.ok(output?.kind === 'modFilter', `${where}: the processor was told no Amiga output`);
          assert.equal(output.model, page.state.modFilter, `${where}: the processor was last told ${output.model}, the state holds ${page.state.modFilter}`);
          const firstLoad = shell.received.findIndex((sent) => sent.kind === 'load');
          const [first, second, third] = shell.received;
          assert.ok(
            firstLoad === -1 || (first?.kind === 'stereoSeparation' && second?.kind === 'interpolation' && third?.kind === 'modFilter'),
            `${where}: a load reached the processor before the settings`,
          );
          if (page.state.player.kind === 'ready') {
            const loaded = shell.lastLoad();
            assert.equal(loaded?.playAs, page.state.playAs, `${where}: ready song was loaded with ${loaded?.playAs}, the state holds ${page.state.playAs}`);
          }
        }
        reached.set('a load at a setting other than 100', (reached.get('a load at a setting other than 100') ?? 0) + page.shell.loadsOff100);
        reached.set('a load at an interpolation other than linear', (reached.get('a load at an interpolation other than linear') ?? 0) + page.shell.loadsNotLinear);
        reached.set('a load through an Amiga output', (reached.get('a load through an Amiga output') ?? 0) + page.shell.loadsThroughModFilter);
        reached.set('a load as OpenMPT', (reached.get('a load as OpenMPT') ?? 0) + page.shell.loadsAsOpenmpt);
        reached.set('a later song loaded', (reached.get('a later song loaded') ?? 0) + page.shell.laterLoads);
        const target = page.shell.processor;
        const load = page.shell.lastLoad();
        if (target === undefined || load === undefined) return;
        send(target, { kind: 'seekTime', seconds: 0 });
        send(target, { kind: 'play' });
        const { stereoSeparation: percent, interpolation: mode, modFilter: model } = page.state;
        const reading = (engine: EngineSession): void => {
          engine.setInterpolation(mode);
          engine.setModFilter(model);
        };
        const got = heard(target);
        assert.deepEqual(got, engineHeard(load.bytes, percent, reading, load.playAs), `the end of the walk: what plays at ${percent}%, read ${mode}, through ${model}, as ${load.playAs}`);
        count('a walk ending with a song loaded');
        if (percent !== STEREO_SEPARATION.neutral && !isDeepStrictEqual(got, engineHeard(load.bytes, STEREO_SEPARATION.neutral, reading, load.playAs))) {
          count('a walk ending on a song whose sides differ, heard at a setting other than 100');
        }
        if (mode !== DEFAULT_INTERPOLATION && !isDeepStrictEqual(got, engineHeard(load.bytes, percent, () => {}, load.playAs))) {
          count('a walk ending on a song heard otherwise than linear');
        }
        const unfiltered = (engine: EngineSession): void => {
          engine.setInterpolation(mode);
        };
        if (model !== DEFAULT_MOD_FILTER && !isDeepStrictEqual(got, engineHeard(load.bytes, percent, unfiltered, load.playAs))) {
          count('a walk ending on a MOD heard through an Amiga output');
        }
        if (load.playAs !== DEFAULT_PLAY_AS && !isDeepStrictEqual(got, engineHeard(load.bytes, percent, reading, DEFAULT_PLAY_AS))) {
          count('a walk ending on a song heard as OpenMPT');
        }
      } finally {
        if (page.shell.processor !== undefined) send(page.shell.processor, { kind: 'unload' });
      }
    }),
    { seed: PAGE_SEED, numRuns: PAGE_RUNS },
  );
  const premises = [
    'the setting moved before the context ran', 'a pass the worklet measures itself', 'a reload at a setting other than 100',
    'a load at a setting other than 100', 'a later song loaded', 'a walk ending with a song loaded',
    'a walk ending on a song whose sides differ, heard at a setting other than 100',
    'the interpolation moved before the context ran', 'a reload at an interpolation other than linear',
    'a load at an interpolation other than linear', 'a walk ending on a song heard otherwise than linear',
    'the Amiga output moved before the context ran', 'a reload at an Amiga output other than none',
    'a load through an Amiga output', 'a walk ending on a MOD heard through an Amiga output',
    'play as moved before the context ran', 'a reload in OpenMPT mode',
    'a load as OpenMPT', 'a walk ending on a song heard as OpenMPT',
  ];
  console.log(`page walk: ${premises.map((label) => `${label} ${reached.get(label) ?? 0}`).join('; ')}`);
  assert.deepEqual(premises.filter((label) => (reached.get(label) ?? 0) === 0), [], 'the walks never reached these');
  assert.equal(HOST.liveSessions(), 0, 'every walk unloaded its host session');
  assert.equal(shippedHostLiveSessions(), 0, 'every walk unloaded its shipped WebAssembly processor session');
});
