import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { entryOf, evenly, EVERY_AUDIO_ERROR } from '../../../../test/support/fixtures.ts';
import {
  MOD_FILTERS,
  DEFAULT_MOD_FILTER,
  DEFAULT_INTERPOLATION,
  DEFAULT_PLAY_AS,
  INTERPOLATION_MODES,
  PLAY_AS_MODES,
  STEREO_SEPARATION,
  type ModFilter,
  type EngineView,
  type FromEngine,
  type InterpolationMode,
  type PlayAs,
  type PlaybackMode,
  type ToEngine,
} from '../engine/protocol.ts';
import type { SongOutcome } from '../inspect.ts';
import { separationNote } from './words.ts';
import { CELL_BYTES, songOrders, type CellWords, type Module, type PlaybackRules, type SongTimeline } from '../module.ts';
import {
  append,
  EMPTY_PLAYLIST,
  entryId,
  following,
  move,
  remove,
  REPEATS,
  select,
  withInfo,
  withRepeat,
  withShuffle,
  type Entry,
  type EntryId,
  type EntryInfo,
  type Playlist,
  type Repeat,
} from '../playlist/playlist.ts';
import { ARCHIVE_NAME, fileName, FORMATS, type ExportFailure, type ExportReply, type Format } from '../export/job.ts';
import { err, ok, unreachable } from '../result.ts';
import type { AudioError, FileFailure } from './failure.ts';
import {
  INITIAL,
  positionOf,
  STEREO_SEPARATION_STEP,
  transition,
  type AppState,
  type Effect,
  exportShare,
  exportSubjectOf,
  subjectNames,
  type Export,
  type Message,
  type Song,
} from './state.ts';

type Transport = Song['transport'];
type Player = AppState['player'];
type ExportChannels = Extract<Export, { readonly kind: 'choosing' }>['channels'];
type ExportSubject = Extract<Export, { readonly kind: 'choosing' }>['subject'];
type Step = ReturnType<typeof transition>;
const RESTART_SECONDS = 3;

const SEED = 20261113;
const RUNS = 300;
// High run counts and FOCUS weights ensure multi-step export and end-skip premise chains trigger.
const WALK_RUNS = 4000;
const WALK_STEPS = 40;
const FOCUS_RUNS = 3000;
const SCREEN_EXPORT_RUNS = 2000;
const FOCUS = 4;
const PROPERTY_RUNS = { seed: SEED, numRuns: RUNS, includeErrorInReport: true };

const DUMMY_RULES: PlaybackRules = {
  commands: 'fastTracker',
  periods: 'linear',
  periodLimits: 'fastTracker',
  effectMemory: 'perEffect',
  volumeSlides: 'laterTicks',
  firstTickWaves: 'hold',
  tremoloDepth: 'full',
  panLaw: 'ft2',
  tickFrames: 'carried',
  tempoFrom: 'firstTick',
  retrigger: 'laterTicks',
  delayedSample: 'withNote',
  sampleVolume: 'withInstrument',
  offsetPastLoop: 'stops',
  gainRamp: 'byChange',
  tremorCount: 'modulo',
  glissando: 'fastTracker',
  noteOffset: 'own',
  middleCNotes: 'model',
  relativeNotes: 'fastTrackerSixteenths',
  tonePortaOnStopped: 'slidesSilent',
  sampleFinetune: 'fastTracker',
  sampleLoops: 'plain',
  arpeggio: 'fastTracker',
  extendedPan: 'byCommands',
  randomWave: 'byCommands',
  patternDelayRepeats: 'byFirstTickWaves',
  channelFinetune: 'bySampleVolume',
  setFinetune: 'nextNote',
  missingPattern: 'blank',
  sampleEndDecay: 'stop',
  modFilterRule: 'byFormat',
  impulseFilter: 'impulseTracker',
  impulseExtensions: 'impulseTracker',
};

const EMPTY_WORDS: CellWords = {
  notes: [],
  instruments: [],
  volumes: [],
  effectKeys: new Uint16Array(0),
  effectWords: [],
};

function moduleOf(title: string, channels: number, orders: readonly number[], patternRows: readonly number[], speed: number, tempo: number): Module {
  return {
    format: 'xm',
    rules: DUMMY_RULES,
    title,
    tracker: 'FastTracker v2.00',
    channels,
    channelPans: undefined,
    orders,
    sequenceEnds: [],
    jumpTargets: undefined,
    restartOrder: 0,
    patterns: patternRows.map((rows) => ({ rows, cells: new Uint8Array(rows * channels * CELL_BYTES) })),
    instruments: [],
    defaultSpeed: speed,
    defaultTempo: tempo,
    globalVolume: 64,
    amplification: 1,
  };
}

// Distinct start fields and non-zero initial patterns catch field mix-ups.
const ALPHA = moduleOf('Alpha', 4, [2, 0, 1], [64, 32, 48], 5, 140);
const ALPHA_TIMELINE: SongTimeline = { seconds: 125.5, orderStarts: [0, 41.5, undefined] };
const BETA = moduleOf('Beta', 6, [1, 3, 0, 1], [16, 80, 64, 24], 3, 99);
const BETA_TIMELINE: SongTimeline = { seconds: 61, orderStarts: [0, 12.25, 30, undefined] };
const GAMMA = moduleOf('Gamma', 2, [1, 0], [16, 32], 6, 125);
const GAMMA_TIMELINE: SongTimeline = { seconds: 9.5, orderStarts: [0, 4.75] };

const PENDING: EntryInfo = { kind: 'pending' };
const UNREADABLE: FileFailure = { kind: 'unreadable' };

const A = entryOf(1, PENDING);
const B = entryOf(2, PENDING);
const C = entryOf(3, PENDING);
const D = entryOf(4, PENDING);
const E = entryOf(5, PENDING);
const STRANGER = entryId(999);
const ADD_SEED = 7;

const BYTES = new Uint8Array([0x45, 0x78, 0x74, 0x65]);

function wordsOf(_module: Module): CellWords {
  return EMPTY_WORDS;
}

function readable(module: Module, timeline: SongTimeline, subsongs = 1, subsong = 0): SongOutcome {
  return ok({ parsed: { module, warnings: [] }, timeline, words: wordsOf(module), subsong, subsongs, firstSeconds: timeline.seconds });
}
const UNREADABLE_OUTCOME: SongOutcome = err(UNREADABLE);

function viewAt(seconds: number): EngineView {
  const frames = Math.round(seconds * 48_000);
  return { order: 1, pattern: 0, row: 7, rows: 64, tick: 2, speed: 6, tempo: 125, globalVolume: 64, frames, ended: false, loopCount: 0, channels: [], seconds };
}

const WAKE: Effect = { kind: 'wake' };
function post(message: ToEngine): Effect {
  return { kind: 'post', message };
}
const PLAY = post({ kind: 'play' });
const PAUSE = post({ kind: 'pause' });
function seekTime(seconds: number): Effect {
  return post({ kind: 'seekTime', seconds });
}
function readOf(entry: EntryId, load: number, subsong = 0, playAs: PlayAs = DEFAULT_PLAY_AS): Effect {
  return { kind: 'read', entry, load, subsong, playAs };
}
function isPostPlay(effect: Effect): boolean {
  return effect.kind === 'post' && effect.message.kind === 'play';
}
function byKind(effects: readonly Effect[]): readonly Effect[] {
  return effects.toSorted((first, second) => first.kind.localeCompare(second.kind));
}

function clamp(value: number, low: number, high: number): number {
  return Math.min(Math.max(value, low), high);
}

const MODES = { off: 'pass', all: 'pass', one: 'loop' } as const satisfies Record<Repeat, PlaybackMode>;
const TRANSPORTS = Object.values({ cued: 'cued', playing: 'playing', paused: 'paused', ended: 'ended' } satisfies { readonly [T in Transport]: T });
const REPORTS = Object.values({
  loaded: 'loaded',
  view: 'view',
  ended: 'ended',
  refused: 'refused',
} satisfies { readonly [K in FromEngine['kind']]: K });

// Exclude -0 because deepStrictEqual distinguishes -0 from 0.
function doubles(min: number, max: number): fc.Arbitrary<number> {
  return fc.double({ min, max, noNaN: true }).filter((value) => !Object.is(value, -0));
}

function drive(state: AppState, ...messages: readonly Message[]): Step {
  return messages.reduce<Step>((step, message) => transition(step.state, message), { state, effects: [] });
}

function readAskedBy(step: Step): Extract<Effect, { readonly kind: 'read' }> {
  const reads = step.effects.filter((effect) => effect.kind === 'read');
  const [read] = reads;
  if (read === undefined || reads.length > 1) return assert.fail(`premise: the step asks for one read, not ${reads.length}`);
  return read;
}

function answerLoad(state: AppState, load: number, outcome: SongOutcome): Step {
  if (!outcome.ok) return transition(state, { kind: 'read', load, outcome });
  const sent = transition(state, { kind: 'fileRead', load, bytes: BYTES });
  const finished = transition(sent.state, { kind: 'read', load, outcome });
  return { state: finished.state, effects: [...sent.effects, ...finished.effects] };
}

function answer(step: Step, outcome: SongOutcome): Step {
  return answerLoad(step.state, readAskedBy(step).load, outcome);
}

function songOf(state: AppState): Song {
  if (state.player.kind !== 'ready') return assert.fail(`premise: a ready song, but the player is ${state.player.kind}`);
  return state.player.song;
}

type Loading = Extract<Player, { readonly kind: 'loading' }>;
function loadingOf(state: AppState): Loading {
  if (state.player.kind !== 'loading') return assert.fail(`premise: a load, but the player is ${state.player.kind}`);
  return state.player;
}

function engineReport(kind: FromEngine['kind'], id: number, view: EngineView): FromEngine {
  switch (kind) {
    case 'loaded':
    case 'view':
    case 'ended':
      return { kind, id, view };
    case 'refused':
      return { kind: 'refused', id, error: { kind: 'unknownFormat' } };
    default:
      return unreachable(kind);
  }
}

function report(state: AppState, kind: FromEngine['kind'], view: EngineView): Message {
  return { kind: 'audio', message: engineReport(kind, songOf(state).load, view) };
}

function withSong(state: AppState, changes: Partial<Song>): AppState {
  return { ...state, player: { kind: 'ready', song: { ...songOf(state), ...changes } } };
}

function listed(entries: readonly Entry[]): Step {
  return transition(INITIAL, { kind: 'added', entries, seed: ADD_SEED });
}

function play(state: AppState, entry: Entry, module: Module, timeline: SongTimeline): AppState {
  const ready = answer(transition(state, { kind: 'chosen', id: entry.id }), readable(module, timeline)).state;
  assert.equal(songOf(ready).transport, 'playing', 'premise: the chosen song plays');
  return ready;
}

function playingOn(entry: Entry): AppState {
  return play(listed([A, B, C]).state, entry, ALPHA, ALPHA_TIMELINE);
}

function pausedOnA(): AppState {
  const paused = transition(playingOn(A), { kind: 'playToggled' }).state;
  assert.equal(songOf(paused).transport, 'paused', 'premise: the toggle pauses');
  return paused;
}

function cuedOnA(): AppState {
  const cued = answer(listed([A, B, C]), readable(ALPHA, ALPHA_TIMELINE)).state;
  assert.equal(songOf(cued).transport, 'cued', 'premise: the cue reads as cued');
  return cued;
}

function endedOnC(): AppState {
  const playing = playingOn(C);
  const ended = transition(playing, report(playing, 'ended', viewAt(ALPHA_TIMELINE.seconds))).state;
  assert.equal(songOf(ended).transport, 'ended', 'premise: the end report ends the song');
  return ended;
}

const READY: { readonly [T in Transport]: () => AppState } = { cued: cuedOnA, playing: () => playingOn(A), paused: pausedOnA, ended: endedOnC };

function loadingCue(): AppState {
  return listed([A, B, C]).state;
}

function loadingPlay(): AppState {
  return transition(listed([A, B, C]).state, { kind: 'chosen', id: B.id }).state;
}

function failedOnB(): AppState {
  const failed = answer(transition(listed([A, B, C]).state, { kind: 'chosen', id: B.id }), UNREADABLE_OUTCOME).state;
  assert.equal(failed.player.kind, 'failed', 'premise: the unreadable choice fails');
  return failed;
}

function idleWithList(): AppState {
  const idle = transition(listed([A, B, C, D]).state, { kind: 'removed', ids: [A.id] }).state;
  assert.equal(idle.player.kind, 'idle', 'premise: removing the cued entry idles the player');
  assert.equal(idle.playlist.current, undefined, 'premise: nothing is current');
  return idle;
}

function assertPressLoads(before: AppState, step: Step, entry: EntryId | undefined, wasPlaying: boolean): void {
  assert.ok(entry !== undefined, 'premise: an entry to load');
  const load = before.loads + 1;
  const { entry: loaded, load: id, then, cause } = loadingOf(step.state);
  assert.deepEqual({ entry: loaded, load: id, then, cause }, { entry, load, then: 'play', cause: 'user' });
  assert.deepEqual(step.state.playlist, select(before.playlist, entry));
  assert.equal(step.state.loads, load);
  assert.deepEqual(step.effects, [WAKE, ...(wasPlaying ? [PAUSE] : []), readOf(entry, load)]);
}

function firstSeed(holds: (seed: number) => boolean): number {
  for (let seed = 1; seed <= 100; seed += 1) if (holds(seed)) return seed;
  return assert.fail('premise: no seed up to 100 gives the case');
}

test('R1 each read carries a load id above all before it, as state.loads counts; a read or report for another load changes nothing', async (t) => {
  await t.test('each load is counted, and its read carries the count', () => {
    let step = transition(INITIAL, { kind: 'added', entries: [A, B, C], seed: ADD_SEED });
    let highest = readAskedBy(step).load;
    assert.equal(step.state.loads, INITIAL.loads + 1, 'the cue is counted');
    assert.equal(highest, step.state.loads, "the cue's read carries the count");
    const presses: readonly Message[] = [{ kind: 'chosen', id: B.id }, { kind: 'nextRequested' }, { kind: 'chosen', id: A.id }];
    for (const press of presses) {
      const before = step.state;
      step = transition(before, press);
      const { load } = readAskedBy(step);
      assert.ok(load > highest, `${press.kind}: load ${load} after ${highest}`);
      assert.equal(step.state.loads, before.loads + 1, `${press.kind}: state.loads counts it`);
      assert.equal(load, step.state.loads, `${press.kind}: the read carries the count`);
      highest = load;
    }
    assert.equal(answer(step, readable(ALPHA, ALPHA_TIMELINE)).state.loads, step.state.loads, 'an answer loads nothing');
  });

  await t.test('a read for any load but the current one', () => {
    const cue = listed([A, B, C]);
    const choice = transition(cue.state, { kind: 'chosen', id: B.id });
    const superseded = readAskedBy(cue).load;
    const current = readAskedBy(choice).load;
    for (const load of [superseded, current + 1, 0]) {
      for (const outcome of [readable(ALPHA, ALPHA_TIMELINE), UNREADABLE_OUTCOME]) {
        const step = transition(choice.state, { kind: 'read', load, outcome });
        assert.deepEqual(step, { state: choice.state, effects: [] }, `load ${load}, ${outcome.ok ? 'readable' : 'unreadable'}`);
      }
    }
    assert.equal(answer(choice, readable(BETA, BETA_TIMELINE)).state.player.kind, 'ready', 'the current load is taken');
    const idle = transition(choice.state, { kind: 'removed', ids: [B.id] }).state;
    assert.equal(idle.player.kind, 'idle', 'premise: removing the loading entry idles the player');
    const late = transition(idle, { kind: 'read', load: current, outcome: readable(BETA, BETA_TIMELINE) });
    assert.deepEqual(late, { state: idle, effects: [] }, 'the read of a removed entry');
  });

  await t.test('an engine report for any load but the current one', () => {
    const assertIgnored = (state: AppState, id: number, what: string): void => {
      for (const kind of REPORTS) assert.deepEqual(transition(state, { kind: 'audio', message: engineReport(kind, id, viewAt(9)) }), { state, effects: [] }, `${kind} ${what}`);
    };
    const first = playingOn(A);
    const old = songOf(first).load;
    const choice = transition(first, { kind: 'chosen', id: B.id });
    assertIgnored(choice.state, old, 'from the song before, while the next loads');
    const second = answer(choice, readable(BETA, BETA_TIMELINE)).state;
    const current = songOf(second).load;
    for (const id of [old, current + 1]) assertIgnored(second, id, `for load ${id} while load ${current} is ready`);
    assert.deepEqual(songOf(transition(second, report(second, 'view', viewAt(9))).state).view, viewAt(9), "the current load's report is taken");
    const idle = transition(second, { kind: 'removed', ids: [B.id] }).state;
    assert.equal(idle.player.kind, 'idle', 'premise: removing the ready entry idles the player');
    assertIgnored(idle, current, 'from a removed song');
  });
});

test('R2 chosen: a listed entry becomes current and loads to play after a wake and a pause of a playing song; others change nothing', async (t) => {
  const cases: readonly { readonly name: string; readonly make: () => AppState; readonly playing: boolean; readonly choose: readonly Entry[] }[] = [
    { name: 'idle', make: idleWithList, playing: false, choose: [B, D] },
    { name: 'loading a cue', make: loadingCue, playing: false, choose: [B, A] },
    { name: 'loading to play', make: loadingPlay, playing: false, choose: [C, B] },
    { name: 'failed', make: failedOnB, playing: false, choose: [C, B] },
    { name: 'playing', make: () => playingOn(A), playing: true, choose: [B, A] },
    { name: 'paused', make: pausedOnA, playing: false, choose: [C, A] },
    { name: 'cued', make: cuedOnA, playing: false, choose: [B, A] },
    { name: 'ended', make: endedOnC, playing: false, choose: [A, C] },
  ];
  for (const { name, make, playing, choose } of cases) {
    await t.test(name, () => {
      const before = make();
      for (const entry of choose) {
        const step = transition(before, { kind: 'chosen', id: entry.id });
        const load = before.loads + 1;
        const player: Player = { kind: 'loading', entry: entry.id, load, subsong: 0, then: 'play', at: 0, cause: 'user', skipped: 0 };
        assert.deepEqual(step.state, { ...before, playlist: select(before.playlist, entry.id), player, loads: load }, `chosen ${entry.name}`);
        assert.deepEqual(step.effects, [WAKE, ...(playing ? [PAUSE] : []), readOf(entry.id, load)], `chosen ${entry.name}: effects`);
        const cuedStep = transition(before, { kind: 'cued', id: entry.id });
        const cuedPlayer: Player = { kind: 'loading', entry: entry.id, load, subsong: 0, then: 'cue', at: 0, cause: 'user', skipped: 0 };
        assert.deepEqual(cuedStep.state, { ...before, playlist: select(before.playlist, entry.id), player: cuedPlayer, loads: load }, `cued ${entry.name}`);
        assert.deepEqual(cuedStep.effects, [...(playing ? [PAUSE] : []), readOf(entry.id, load)], `cued ${entry.name}: effects without wake`);
      }
      assert.deepEqual(transition(before, { kind: 'chosen', id: STRANGER }), { state: before, effects: [] }, 'an id not in the playlist');
      assert.deepEqual(transition(before, { kind: 'cued', id: STRANGER }), { state: before, effects: [] }, 'cued id not in the playlist');
    });
  }
  await t.test('a song of the file named with the choice loads that song (the song on screen, reloaded after its engine failed)', () => {
    const before = withSong(playingOn(A), { subsong: 2, subsongs: 3 });
    const load = before.loads + 1;
    for (const kind of ['chosen', 'cued'] as const) {
      const step = transition(before, { kind, id: A.id, subsong: 2 });
      assert.equal(loadingOf(step.state).subsong, 2, kind);
      assert.deepEqual(step.effects.at(-1), readOf(A.id, load, 2), `${kind}: the read asks for song 3`);
    }
  });
});

test("R3 read ok: ready at the module's start, playing or cued as the load said; post load, seekTime when at > 0, play to play", async (t) => {
  function assertReady(before: Step, step: Step, module: Module, timeline: SongTimeline, transport: Transport): Song {
    const loading = loadingOf(before.state);
    const song = songOf(step.state);
    assert.deepEqual(
      { entry: song.entry, load: song.load, module: song.module, timeline: song.timeline, words: song.words, muted: song.muted, transport: song.transport },
      { entry: loading.entry, load: loading.load, module, timeline, words: wordsOf(module), muted: [], transport },
    );
    const pattern = module.orders[0];
    assert.ok(pattern !== undefined, 'premise: the module has an order');
    const { view } = song;
    assert.deepEqual(
      { order: view.order, pattern: view.pattern, row: view.row, rows: view.rows, speed: view.speed, tempo: view.tempo, seconds: view.seconds },
      { order: 0, pattern, row: 0, rows: module.patterns[pattern]?.rows, speed: module.defaultSpeed, tempo: module.defaultTempo, seconds: 0 },
      "the view is the module's start",
    );
    const info: EntryInfo = { kind: 'ready', title: module.title, channels: module.channels, seconds: timeline.seconds };
    assert.deepEqual(step.state, { ...before.state, playlist: withInfo(before.state.playlist, loading.entry, info), player: step.state.player });
    return song;
  }

  await t.test('a load to play: post load, then post play', () => {
    const choice = transition(listed([A, B, C]).state, { kind: 'chosen', id: B.id });
    const step = answer(choice, readable(BETA, BETA_TIMELINE));
    const song = assertReady(choice, step, BETA, BETA_TIMELINE, 'playing');
    assert.deepEqual(step.effects, [post({ kind: 'load', id: song.load, bytes: BYTES, mode: 'pass', song: 0, playAs: 'tracker' }), PLAY]);
  });

  await t.test('a load to cue: post load only', () => {
    const cue = listed([A, B, C]);
    const step = answer(cue, readable(ALPHA, ALPHA_TIMELINE));
    const song = assertReady(cue, step, ALPHA, ALPHA_TIMELINE, 'cued');
    assert.deepEqual(step.effects, [post({ kind: 'load', id: song.load, bytes: BYTES, mode: 'pass', song: 0, playAs: 'tracker' })]);
  });

  await t.test("the load's mode is modeFor(repeat): one -> loop, off and all -> pass", () => {
    for (const repeat of REPEATS) {
      const choice = drive(listed([A, B, C]).state, { kind: 'repeatSet', repeat }, { kind: 'chosen', id: C.id });
      const step = answer(choice, readable(ALPHA, ALPHA_TIMELINE));
      const { load } = songOf(step.state);
      assert.deepEqual(step.effects, [post({ kind: 'load', id: load, bytes: BYTES, mode: MODES[repeat], song: 0, playAs: 'tracker' }), PLAY], `repeat ${repeat}`);
    }
  });

  await t.test('a load from at > 0 posts seekTime min(at, length) between load and play', () => {
    const saved = select(append(EMPTY_PLAYLIST, [A, B, C], ADD_SEED), B.id);
    const cases = [[30, false], [30, true], [500, false], [500, true], [0, true]] as const;
    for (const [at, toPlay] of cases) {
      const cue = transition(INITIAL, { kind: 'restored', playlist: saved, at, volume: 1, stereoSeparation: 100, interpolation: DEFAULT_INTERPOLATION, modFilter: DEFAULT_MOD_FILTER, playAs: DEFAULT_PLAY_AS, subsong: 0 });
      const loading = toPlay ? transition(cue.state, { kind: 'playToggled' }) : cue;
      const { load, then } = loadingOf(loading.state);
      assert.equal(then, toPlay ? 'play' : 'cue', 'premise: the restore cues, and a press while loading flips it to play');
      const step = answerLoad(loading.state, load, readable(BETA, BETA_TIMELINE));
      const expected = [
        post({ kind: 'load', id: load, bytes: BYTES, mode: 'pass', song: 0, playAs: 'tracker' }),
        ...(at > 0 ? [seekTime(Math.min(at, BETA_TIMELINE.seconds))] : []),
        ...(toPlay ? [PLAY] : []),
      ];
      assert.deepEqual(step.effects, expected, `at ${at}, ${toPlay ? 'to play' : 'to cue'}`);
      assert.equal(songOf(step.state).transport, toPlay ? 'playing' : 'cued');
    }
  });

  await t.test('symmetric (fileRead, read) join: both arrival orders reach the same ready state and effects', () => {
    const choice = transition(listed([A, B, C]).state, { kind: 'chosen', id: B.id });
    const { load } = readAskedBy(choice);
    const outcome = readable(BETA, BETA_TIMELINE);

    const readFirst = transition(choice.state, { kind: 'read', load, outcome });
    assert.equal(readFirst.state.player.kind, 'loading', 'read alone waits for fileRead before entering ready');
    assert.deepEqual(readFirst.effects, []);

    const joined = transition(readFirst.state, { kind: 'fileRead', load, bytes: BYTES });
    const viaFileFirst = answer(choice, outcome);
    assert.deepEqual(joined, viaFileFirst, 'read -> fileRead matches fileRead -> read');

    const sent = transition(choice.state, { kind: 'fileRead', load, bytes: BYTES });
    const earlyView = viewAt(0);
    const withEarlyView = transition(sent.state, { kind: 'audio', message: { kind: 'loaded', id: load, view: earlyView } });
    const withModeChanged = transition(withEarlyView.state, { kind: 'repeatSet', repeat: 'one' });
    assert.deepEqual(withModeChanged.effects, [post({ kind: 'mode', mode: 'loop' })]);
    const finished = transition(withModeChanged.state, { kind: 'read', load, outcome });
    assert.deepEqual(songOf(finished.state).view, earlyView, 'early loaded view preserved across read');
    assert.deepEqual(finished.effects, [PLAY]);
  });
});

test("R4 read failed: the entry fails; after a song's end the next is tried, (entries - 1) skips in a row at most; a choice stops", async (t) => {
  const failure: EntryInfo = { kind: 'failed', failure: UNREADABLE };

  await t.test('a load a person chose stops at the failure', () => {
    const choice = transition(listed([A, B, C]).state, { kind: 'chosen', id: B.id });
    const step = answer(choice, UNREADABLE_OUTCOME);
    const player: Player = { kind: 'failed', entry: B.id, failure: UNREADABLE };
    assert.deepEqual(step, { state: { ...choice.state, playlist: withInfo(choice.state.playlist, B.id, failure), player }, effects: [] });
  });

  await t.test('after a song ends, an unreadable next entry is skipped to the one after it, without a wake', () => {
    const playing = playingOn(A);
    const ended = transition(playing, report(playing, 'ended', viewAt(ALPHA_TIMELINE.seconds)));
    assert.equal(loadingOf(ended.state).entry, B.id, 'premise: the end loads B');
    const next = following(ended.state.playlist, 1, 'end');
    assert.equal(next, C.id, 'premise: C follows B');
    const skipped = answer(ended, UNREADABLE_OUTCOME);
    const load = ended.state.loads + 1;
    const { entry, load: id, then, cause } = loadingOf(skipped.state);
    assert.deepEqual({ entry, load: id, then, cause }, { entry: C.id, load, then: 'play', cause: 'end' });
    assert.deepEqual(skipped.state.playlist, select(withInfo(ended.state.playlist, B.id, failure), C.id));
    assert.deepEqual(skipped.effects, [readOf(C.id, load)]);
    const last = answer(skipped, UNREADABLE_OUTCOME);
    assert.deepEqual(last.state.player, { kind: 'failed', entry: C.id, failure: UNREADABLE }, 'nothing follows C under repeat off');
    assert.deepEqual(last.effects, []);
  });

  await t.test('after a song ends, an engineUnavailable failure stops without skipping across the playlist', () => {
    const playing = playingOn(A);
    const ended = transition(playing, report(playing, 'ended', viewAt(ALPHA_TIMELINE.seconds)));
    assert.equal(loadingOf(ended.state).entry, B.id, 'premise: the end loads B');
    const unavailable: FileFailure = { kind: 'engineUnavailable' };
    const stopped = answer(ended, err(unavailable));
    assert.deepEqual(stopped.state.player, { kind: 'failed', entry: B.id, failure: unavailable });
    assert.deepEqual(stopped.effects, []);
  });

  function failuresAfterEnd(state: AppState): { readonly tried: readonly EntryId[]; readonly last: Step } {
    let step = transition(state, report(state, 'ended', viewAt(9)));
    const tried: EntryId[] = [];
    // Bound iterations so a non-terminating skip loop fails instead of hanging.
    for (let reads = 0; reads < 10 && step.state.player.kind === 'loading'; reads += 1) {
      tried.push(step.state.player.entry);
      step = answer(step, UNREADABLE_OUTCOME);
    }
    return { tried, last: step };
  }

  await t.test('failures in a row are skipped (entries - 1) times, then the player stops at the failure', () => {
    const repeating = drive(listed([A, B, C, D]).state, { kind: 'repeatSet', repeat: 'all' }).state;
    const { tried, last } = failuresAfterEnd(play(repeating, A, ALPHA, ALPHA_TIMELINE));
    assert.deepEqual(tried, [B.id, C.id, D.id, A.id]);
    assert.deepEqual(last.state.player, { kind: 'failed', entry: A.id, failure: UNREADABLE });
    assert.deepEqual(last.effects, []);
  });

  await t.test('a readable song ends the row: the next row gets its own (entries - 1) skips', () => {
    const repeating = drive(listed([A, B, C, D]).state, { kind: 'repeatSet', repeat: 'all' }).state;
    const playingA = play(repeating, A, ALPHA, ALPHA_TIMELINE);
    const toC = answer(transition(playingA, report(playingA, 'ended', viewAt(9))), UNREADABLE_OUTCOME);
    assert.equal(loadingOf(toC.state).entry, C.id, 'premise: B fails and C loads');
    const playingC = answer(toC, readable(GAMMA, GAMMA_TIMELINE)).state;
    assert.equal(songOf(playingC).transport, 'playing', 'premise: C plays');
    const { tried, last } = failuresAfterEnd(playingC);
    assert.deepEqual(tried, [D.id, A.id, B.id, C.id]);
    assert.deepEqual(last.state.player, { kind: 'failed', entry: C.id, failure: UNREADABLE });
  });
});

test('R5 playToggled: playing pauses, ready plays, a load flips; with nothing loaded the current or first entry loads and plays', async (t) => {
  await t.test('a playing song pauses', () => {
    const before = playingOn(A);
    assert.deepEqual(transition(before, { kind: 'playToggled' }), { state: withSong(before, { transport: 'paused' }), effects: [PAUSE] });
  });

  await t.test('a paused or cued song plays after a wake', () => {
    for (const before of [pausedOnA(), cuedOnA()]) {
      const step = transition(before, { kind: 'playToggled' });
      assert.deepEqual(step, { state: withSong(before, { transport: 'playing' }), effects: [WAKE, PLAY] }, songOf(before).transport);
    }
  });

  await t.test('an ended song plays from its start: wake, seekTime 0, play', () => {
    const before = endedOnC();
    const step = transition(before, { kind: 'playToggled' });
    assert.deepEqual(step.state, withSong(before, { transport: 'playing' }));
    assert.deepEqual(step.effects, [WAKE, seekTime(0), PLAY]);
  });

  await t.test('while loading, it flips whether the load ends playing or cued', () => {
    const cue = listed([A, B, C]);
    const loading = loadingOf(cue.state);
    const flipped = transition(cue.state, { kind: 'playToggled' });
    assert.deepEqual(flipped.state, { ...cue.state, player: { ...loading, then: 'play' } });
    const read = answerLoad(flipped.state, loading.load, readable(ALPHA, ALPHA_TIMELINE));
    assert.equal(songOf(read.state).transport, 'playing', 'the flipped cue ends playing');
    assert.ok(read.effects.some(isPostPlay), 'and posts play');
    const back = transition(flipped.state, { kind: 'playToggled' });
    assert.deepEqual(back.state, cue.state, 'a second press flips it back');
    const cued = answerLoad(back.state, loading.load, readable(ALPHA, ALPHA_TIMELINE));
    assert.equal(songOf(cued.state).transport, 'cued');
    assert.ok(!cued.effects.some(isPostPlay));
  });

  await t.test('with nothing loaded, the current entry loads and plays', () => {
    const before = failedOnB();
    assert.equal(before.playlist.current, B.id, 'premise: the failed entry is current');
    assertPressLoads(before, transition(before, { kind: 'playToggled' }), B.id, false);
  });

  await t.test('with nothing loaded or current, the first by following(1, user) loads and plays', () => {
    const idle = idleWithList();
    assertPressLoads(idle, transition(idle, { kind: 'playToggled' }), B.id, false);
    const seed = firstSeed((candidate) => following(withShuffle(idle.playlist, true, candidate), 1, 'user') !== B.id);
    const shuffled = transition(idle, { kind: 'shuffleSet', on: true, seed }).state;
    const first = following(shuffled.playlist, 1, 'user');
    assertPressLoads(shuffled, transition(shuffled, { kind: 'playToggled' }), first, false);
  });

  await t.test('an empty list changes nothing', () => {
    assert.deepEqual(transition(INITIAL, { kind: 'playToggled' }), { state: INITIAL, effects: [] });
    const emptied = transition(playingOn(A), { kind: 'removed', ids: [A.id, B.id, C.id] }).state;
    assert.deepEqual(transition(emptied, { kind: 'playToggled' }), { state: emptied, effects: [] });
  });
});

test('R6 playRequested and pauseRequested are the two halves of playToggled and change nothing when already so', async (t) => {
  const states: Readonly<Record<string, () => AppState>> = {
    playing: () => playingOn(A),
    paused: pausedOnA,
    cued: cuedOnA,
    ended: endedOnC,
    'loading to play': loadingPlay,
    'loading to cue': loadingCue,
    failed: failedOnB,
    'idle with a list': idleWithList,
    'idle and empty': () => INITIAL,
  };
  for (const [name, make] of Object.entries(states)) {
    await t.test(name, () => {
      const before = make();
      const { player } = before;
      const playing = (player.kind === 'ready' && player.song.transport === 'playing') || (player.kind === 'loading' && player.then === 'play');
      const toggled = transition(before, { kind: 'playToggled' });
      const unchanged: Step = { state: before, effects: [] };
      assert.deepEqual(transition(before, { kind: 'playRequested' }), playing ? unchanged : toggled, 'playRequested');
      assert.deepEqual(transition(before, { kind: 'pauseRequested' }), playing ? toggled : unchanged, 'pauseRequested');
    });
  }
});

test('R7 stopRequested on a ready song: cued, after a pause of a playing one, with a seek to 0; a load cues at 0', async (t) => {
  for (const transport of TRANSPORTS) {
    await t.test(transport, () => {
      const before = READY[transport]();
      const step = transition(before, { kind: 'stopRequested' });
      assert.deepEqual(step.state, withSong(before, { transport: 'cued' }));
      assert.deepEqual(step.effects, [...(transport === 'playing' ? [PAUSE] : []), seekTime(0)]);
    });
  }
  for (const [name, make] of [['loading to play', loadingPlay], ['loading a cue', loadingCue]] as const) {
    await t.test(name, () => {
      const before = make();
      const step = transition(before, { kind: 'stopRequested' });
      assert.deepEqual(step.state, { ...before, player: { ...loadingOf(before), then: 'cue', at: 0 } });
      assert.deepEqual(step.effects, []);
      const { load } = loadingOf(step.state);
      const read = answerLoad(step.state, load, readable(BETA, BETA_TIMELINE));
      assert.equal(songOf(read.state).transport, 'cued', 'the song arrives cued, not playing');
    });
  }
});

test('R8 nextRequested: the entry by following(list, 1, user) loads and plays; none changes nothing', async (t) => {
  const next: Message = { kind: 'nextRequested' };

  await t.test('the next in display order, after a pause of the playing song', () => {
    const before = playingOn(A);
    assertPressLoads(before, transition(before, next), B.id, true);
  });

  await t.test('from a paused song, no pause', () => {
    const before = pausedOnA();
    assertPressLoads(before, transition(before, next), B.id, false);
  });

  await t.test('past the last under repeat off: nothing', () => {
    const before = playingOn(C);
    assert.deepEqual(transition(before, next), { state: before, effects: [] });
  });

  await t.test('past the last under repeat all: the first', () => {
    const before = transition(playingOn(C), { kind: 'repeatSet', repeat: 'all' }).state;
    assertPressLoads(before, transition(before, next), A.id, true);
  });

  await t.test('under repeat one, a press still moves on', () => {
    const before = transition(playingOn(A), { kind: 'repeatSet', repeat: 'one' }).state;
    assertPressLoads(before, transition(before, next), B.id, true);
  });

  await t.test('under shuffle, the shuffle order', () => {
    const playing = playingOn(A);
    const seed = firstSeed((candidate) => following(withShuffle(playing.playlist, true, candidate), 1, 'user') === C.id);
    const before = transition(playing, { kind: 'shuffleSet', on: true, seed }).state;
    assertPressLoads(before, transition(before, next), C.id, true);
  });

  await t.test('with nothing current, the first', () => {
    const before = idleWithList();
    assertPressLoads(before, transition(before, next), B.id, false);
  });
});

test('R9 previousRequested: past RESTART_SECONDS a seek to 0; else following(list, -1, user) loads and plays, or none seeks to 0', async (t) => {
  const previous: Message = { kind: 'previousRequested' };
  const toStart: Message = { kind: 'seekRequested', seconds: 0 };

  function playingAt(entry: Entry, seconds: number, repeat: Repeat): AppState {
    const playing = transition(playingOn(entry), { kind: 'repeatSet', repeat }).state;
    const reported = drive(playing, report(playing, 'view', viewAt(seconds)), { kind: 'playRequested' }).state;
    assert.equal(positionOf(reported.player), seconds, 'premise: the position is the reported one');
    assert.equal(songOf(reported).transport, 'playing', 'premise: the song plays');
    return reported;
  }

  await t.test('more than RESTART_SECONDS in: a seek to 0', () => {
    for (const seconds of [RESTART_SECONDS + 0.25, 100]) {
      const before = playingAt(B, seconds, 'off');
      const step = transition(before, previous);
      assert.deepEqual(step, transition(before, toStart), `${seconds} s in`);
      assert.deepEqual(step.effects, [seekTime(0)]);
    }
  });

  await t.test('RESTART_SECONDS in or less: the previous entry loads and plays', () => {
    for (const seconds of [RESTART_SECONDS, 1, 0]) {
      const before = playingAt(B, seconds, 'off');
      assertPressLoads(before, transition(before, previous), A.id, true);
    }
  });

  await t.test('none before the first under repeat off: a seek to 0', () => {
    const before = playingAt(A, 1, 'off');
    const step = transition(before, previous);
    assert.deepEqual(step, transition(before, toStart));
    assert.deepEqual(step.effects, [seekTime(0)]);
  });

  await t.test('before the first under repeat all: the last', () => {
    const before = playingAt(A, 1, 'all');
    assertPressLoads(before, transition(before, previous), C.id, true);
  });

  await t.test('an ended song: the seek to 0 leaves it paused', () => {
    const viewed = playingAt(C, 100, 'off');
    const ended = transition(viewed, report(viewed, 'ended', viewAt(ALPHA_TIMELINE.seconds))).state;
    assert.equal(songOf(ended).transport, 'ended', 'premise: the song ended');
    assert.ok(positionOf(ended.player) > RESTART_SECONDS, 'premise: it is more than RESTART_SECONDS in');
    const step = transition(ended, previous);
    assert.deepEqual(step, transition(ended, toStart));
    assert.equal(songOf(step.state).transport, 'paused');
  });
});

test(`R10 seekRequested posts seekTime clamped to the length, ended -> paused; seekedBy(d) = seekRequested(view + d) (seed ${SEED})`, async (t) => {
  const fixtures = TRANSPORTS.map((transport) => READY[transport]());

  await t.test('anchors', () => {
    const before = playingOn(A);
    const anchors = [[-0.5, 0], [0, 0], [41.5, 41.5], [125.5, 125.5], [126, 125.5]] as const;
    for (const [seconds, expected] of anchors) {
      assert.deepEqual(transition(before, { kind: 'seekRequested', seconds }).effects, [seekTime(expected)], `seek to ${seconds}`);
    }
  });

  await t.test('any time, any transport', () => {
    fc.assert(
      fc.property(fc.constantFrom(...fixtures), doubles(-1000, 1000), (before, seconds) => {
        const song = songOf(before);
        const step = transition(before, { kind: 'seekRequested', seconds });
        const transport = song.transport === 'ended' ? 'paused' : song.transport;
        assert.deepEqual(step.state, withSong(before, { transport }));
        assert.deepEqual(step.effects, [seekTime(clamp(seconds, 0, song.timeline.seconds))]);
      }),
      PROPERTY_RUNS,
    );
  });

  await t.test('seekedBy(d) is seekRequested(view.seconds + d), the position positionOf gives', () => {
    fc.assert(
      fc.property(fc.constantFrom(...fixtures), doubles(0, ALPHA_TIMELINE.seconds), doubles(-200, 200), (ready, position, seconds) => {
        const before = transition(ready, report(ready, 'view', viewAt(position))).state;
        assert.equal(positionOf(before.player), position, 'positionOf is view.seconds');
        const sought = transition(before, { kind: 'seekRequested', seconds: position + seconds });
        assert.deepEqual(transition(before, { kind: 'seekedBy', seconds }), sought);
      }),
      PROPERTY_RUNS,
    );
  });
});

test(`R11 orderChosen: the order clamped; a known start is seekRequested of it, else post seek { order, row: 0 } (seed ${SEED})`, async (t) => {
  await t.test("anchors on ALPHA, whose orderStarts are [0, 41.5, undefined]", () => {
    const before = playingOn(A);
    const chosen = (order: number): Step => transition(before, { kind: 'orderChosen', order });
    assert.deepEqual(chosen(1), transition(before, { kind: 'seekRequested', seconds: 41.5 }));
    assert.deepEqual(chosen(1).effects, [seekTime(41.5)]);
    assert.deepEqual(chosen(2).effects, [post({ kind: 'seek', order: 2, row: 0 })]);
    assert.deepEqual(chosen(9).effects, [post({ kind: 'seek', order: 2, row: 0 })], 'past the last order: the last');
    assert.deepEqual(chosen(-4), transition(before, { kind: 'seekRequested', seconds: 0 }), 'before the first order: the first');
    const ended = endedOnC();
    assert.deepEqual(transition(ended, { kind: 'orderChosen', order: 1 }), transition(ended, { kind: 'seekRequested', seconds: 41.5 }));
  });

  await t.test('an order the pass never reaches, on an ended song: the song waits there, and Play plays on from it', () => {
    const ended = endedOnC();
    assert.equal(ALPHA_TIMELINE.orderStarts[2], undefined, 'premise: the pass never reaches order 2');
    const chosen = transition(ended, { kind: 'orderChosen', order: 2 });
    assert.deepEqual(chosen.effects, [post({ kind: 'seek', order: 2, row: 0 })]);
    assert.equal(songOf(chosen.state).transport, 'paused', 'no longer ended: Play does not rewind');
    assert.deepEqual(transition(chosen.state, { kind: 'playRequested' }).effects, [{ kind: 'wake' }, post({ kind: 'play' })]);
  });

  await t.test("a later song of the file: its own orders, the nearest at or before the one asked for", () => {
    const later = readable(BETA, { seconds: 30, orderStarts: [undefined, 0, undefined, 12] }, 3, 1);
    const before = answer(transition(listed([A, B, C]).state, { kind: 'chosen', id: A.id }), later).state;
    assert.deepEqual(songOrders(songOf(before).module, songOf(before).timeline, 1), [1, 3], 'premise: it plays orders 1 and 3');
    const chosen = (order: number): Step => transition(before, { kind: 'orderChosen', order });
    for (const [order, seconds] of [[3, 12], [2, 0], [9, 12], [0, 0], [-1, 0]] as const) {
      assert.deepEqual(chosen(order), transition(before, { kind: 'seekRequested', seconds }), `order ${order}`);
    }
  });

  await t.test('any order, any ready song', () => {
    const fixtures = [...TRANSPORTS.map((transport) => READY[transport]()), play(listed([A, B, C]).state, B, BETA, BETA_TIMELINE)];
    fc.assert(
      fc.property(fc.constantFrom(...fixtures), fc.integer({ min: -6, max: 9 }), (before, order) => {
        const { module, timeline } = songOf(before);
        const clamped = clamp(order, 0, module.orders.length - 1);
        const start = timeline.orderStarts[clamped];
        const step = transition(before, { kind: 'orderChosen', order });
        if (typeof start === 'number') assert.deepEqual(step, transition(before, { kind: 'seekRequested', seconds: start }));
        else {
          assert.deepEqual(step.effects, [post({ kind: 'seek', order: clamped, row: 0 })]);
          assert.equal(songOf(step.state).transport, songOf(transition(before, { kind: 'seekRequested', seconds: 0 }).state).transport);
        }
      }),
      PROPERTY_RUNS,
    );
  });
});

test(`R12 channelToggled: a song's channel toggles in muted, ascending, unique, posting mute; others change nothing (seed ${SEED})`, async (t) => {
  await t.test('a sequence of toggles on a song of 4 channels', () => {
    let state = playingOn(A);
    const sequence = [[2, [2]], [0, [0, 2]], [3, [0, 2, 3]], [2, [0, 3]], [1, [0, 1, 3]], [0, [1, 3]]] as const;
    for (const [channel, muted] of sequence) {
      const step = transition(state, { kind: 'channelToggled', channel });
      assert.deepEqual(step.state, withSong(state, { muted }), `toggle ${channel}`);
      const isMuted = muted.some((mutedChannel) => mutedChannel === channel);
      assert.deepEqual(step.effects, [post({ kind: 'mute', channel, muted: isMuted })], `toggle ${channel}: effects`);
      state = step.state;
    }
  });

  await t.test('any other number changes nothing', () => {
    const before = transition(playingOn(A), { kind: 'channelToggled', channel: 1 }).state;
    for (const channel of [4, 5, -1, 1.5, 99]) {
      assert.deepEqual(transition(before, { kind: 'channelToggled', channel }), { state: before, effects: [] }, `channel ${channel}`);
    }
    for (const without of [INITIAL, loadingCue(), failedOnB(), idleWithList()]) {
      const step = transition(without, { kind: 'channelToggled', channel: 0 });
      assert.deepEqual(step, { state: without, effects: [] }, `no song (${without.player.kind})`);
    }
  });

  await t.test('random toggles keep muted the ascending set of channels toggled an odd number of times', () => {
    const start = playingOn(A);
    fc.assert(
      fc.property(fc.array(fc.oneof(fc.integer({ min: -2, max: 7 }), fc.constantFrom(0.5, 3.75)), { maxLength: 30 }), (channels) => {
        let state = start;
        const model = new Set<number>();
        for (const channel of channels) {
          const step = transition(state, { kind: 'channelToggled', channel });
          if (Number.isInteger(channel) && channel >= 0 && channel < ALPHA.channels) {
            const muted = !model.has(channel);
            if (muted) model.add(channel);
            else model.delete(channel);
            const expected = withSong(state, { muted: [...model].toSorted((first, second) => first - second) });
            assert.deepEqual(step, { state: expected, effects: [post({ kind: 'mute', channel, muted })] });
          } else {
            assert.deepEqual(step, { state, effects: [] });
          }
          state = step.state;
        }
      }),
      PROPERTY_RUNS,
    );
  });
});

test(`R13 volumeSet: volume = clamp(v, 0, 1), with a volume effect (seed ${SEED})`, () => {
  const before = playingOn(A);
  const set = (volume: number): Step => ({ state: { ...before, volume }, effects: [{ kind: 'volume', volume }] });
  for (const [volume, expected] of [[-0.5, 0], [0, 0], [0.25, 0.25], [1, 1], [1.5, 1]] as const) {
    assert.deepEqual(transition(before, { kind: 'volumeSet', volume }), set(expected), `volume ${volume}`);
  }
  fc.assert(
    fc.property(doubles(-4, 4), (volume) => {
      assert.deepEqual(transition(before, { kind: 'volumeSet', volume }), set(clamp(volume, 0, 1)));
    }),
    PROPERTY_RUNS,
  );
});

const SEPARATION_GRID: readonly number[] = Array.from(
  { length: (STEREO_SEPARATION.most - STEREO_SEPARATION.least) / STEREO_SEPARATION_STEP + 1 },
  (_, index) => STEREO_SEPARATION.least + index * STEREO_SEPARATION_STEP,
);

function onGrid(percent: number): number {
  return SEPARATION_GRID.reduce((best, point) => (Math.abs(point - percent) <= Math.abs(best - percent) ? point : best));
}

const GRID_CASES: readonly (readonly [number, number])[] = [
  [-20, 0], [-3, 0], [0, 0], [10, 20], [35, 40], [99.6, 100], [100, 100], [110, 120], [150, 160], [200, 200], [250, 200],
  [260, 200], [Infinity, 200], [-Infinity, 0],
];

test(`R44 stereoSeparationSet: the percentage brought to the page's grid within the engine's range, with a stereoSeparation effect, in every player state (seed ${SEED})`, () => {
  assert.equal(STEREO_SEPARATION_STEP, 20);
  for (const point of [STEREO_SEPARATION.least, STEREO_SEPARATION.neutral, STEREO_SEPARATION.most]) assert.ok(SEPARATION_GRID.includes(point), `${point} is on the grid`);
  const befores = [INITIAL, idleWithList(), loadingCue(), loadingPlay(), failedOnB(), ...Object.values(READY).map((ready) => ready())];
  for (const before of befores) {
    const set = (percent: number): Step => ({ state: { ...before, stereoSeparation: percent }, effects: [{ kind: 'stereoSeparation', percent }] });
    for (const [percent, expected] of GRID_CASES) {
      assert.deepEqual(transition(before, { kind: 'stereoSeparationSet', percent }), set(expected), `${before.player.kind}: ${percent}`);
    }
  }
  const before = playingOn(A);
  fc.assert(
    fc.property(doubles(-100, 300), (percent) => {
      assert.deepEqual(transition(before, { kind: 'stereoSeparationSet', percent }), {
        state: { ...before, stereoSeparation: onGrid(percent) },
        effects: [{ kind: 'stereoSeparation', percent: onGrid(percent) }],
      });
    }),
    PROPERTY_RUNS,
  );
  assert.equal(INITIAL.stereoSeparation, STEREO_SEPARATION.neutral, 'a page with nothing kept starts at 100');
});

test('R46 subsongChosen: another of a ready file\'s songs loads from its start, playing as the song played; the same song, one the file lacks, or no ready song is no choice', () => {
  const playing = answer(transition(listed([A, B, C]).state, { kind: 'chosen', id: A.id }), readable(ALPHA, ALPHA_TIMELINE, 3)).state;
  const cued = answer(listed([A, B, C]), readable(ALPHA, ALPHA_TIMELINE, 3)).state;
  assert.deepEqual([songOf(playing).subsong, songOf(playing).subsongs, songOf(playing).transport, songOf(cued).transport], [0, 3, 'playing', 'cued'], 'premise');
  for (const [before, then] of [[playing, 'play'], [cued, 'cue']] as const) {
    const step = transition(before, { kind: 'subsongChosen', subsong: 2 });
    const load = before.loads + 1;
    assert.deepEqual(step.state.player, { kind: 'loading', entry: A.id, load, subsong: 2, then, at: 0, cause: 'user', skipped: 0 }, then);
    assert.deepEqual(step.effects, [...(then === 'play' ? [WAKE, PAUSE] : []), readOf(A.id, load, 2)], `${then}: effects`);
    const sent = transition(step.state, { kind: 'fileRead', load, bytes: BYTES });
    assert.deepEqual(sent.effects, [post({ kind: 'load', id: load, bytes: BYTES, mode: 'pass', song: 2, playAs: 'tracker' })]);
    const third = readable(GAMMA, GAMMA_TIMELINE, 3, 2);
    assert.ok(third.ok);
    const ready = transition(sent.state, { kind: 'read', load, outcome: ok({ ...third.value, firstSeconds: ALPHA_TIMELINE.seconds }) }).state;
    const song = songOf(ready);
    assert.deepEqual([song.subsong, song.subsongs, song.timeline, song.transport], [2, 3, GAMMA_TIMELINE, then === 'play' ? 'playing' : 'cued']);
    assert.deepEqual(ready.playlist.entries.find((entry) => entry.id === A.id)?.info, { kind: 'ready', title: GAMMA.title, channels: GAMMA.channels, seconds: ALPHA_TIMELINE.seconds });
  }
  for (const subsong of [0, 3, -1, 1.5]) assert.deepEqual(transition(playing, { kind: 'subsongChosen', subsong }), { state: playing, effects: [] }, `song ${subsong}`);
  for (const before of [INITIAL, idleWithList(), loadingCue(), loadingPlay(), failedOnB()]) {
    assert.deepEqual(transition(before, { kind: 'subsongChosen', subsong: 1 }), { state: before, effects: [] }, before.player.kind);
  }
});

test('R45 interpolationSet: the mode is kept, with an interpolation effect, in every player state; a page with nothing kept reads samples linear', () => {
  assert.equal(INITIAL.interpolation, 'linear');
  const befores = [INITIAL, idleWithList(), loadingCue(), loadingPlay(), failedOnB(), ...Object.values(READY).map((ready) => ready())];
  for (const before of befores) {
    for (const mode of INTERPOLATION_MODES) {
      assert.deepEqual(
        transition(before, { kind: 'interpolationSet', mode }),
        { state: { ...before, interpolation: mode }, effects: [{ kind: 'interpolation', mode }] },
        `${before.player.kind}: ${mode}`,
      );
    }
  }
});

test('R48 modFilterSet: the output is kept, with an modFilter effect, in every player state; a page with nothing kept hears songs through none', () => {
  assert.equal(INITIAL.modFilter, 'off');
  const befores = [INITIAL, idleWithList(), loadingCue(), loadingPlay(), failedOnB(), ...Object.values(READY).map((ready) => ready())];
  for (const before of befores) {
    for (const model of MOD_FILTERS) {
      assert.deepEqual(
        transition(before, { kind: 'modFilterSet', model }),
        { state: { ...before, modFilter: model }, effects: [{ kind: 'modFilter', model }] },
        `${before.player.kind}: ${model}`,
      );
    }
  }
});

test('R49 playAsSet: default is tracker; same mode is a no-op; changing while idle/failed keeps it; changing while ready/loading reopens at the same place and subsong', () => {
  assert.equal(INITIAL.playAs, 'tracker');
  for (const before of [INITIAL, idleWithList(), loadingCue(), loadingPlay(), failedOnB(), ...Object.values(READY).map((ready) => ready())]) {
    assert.deepEqual(transition(before, { kind: 'playAsSet', mode: before.playAs }), { state: before, effects: [] }, `same mode in ${before.player.kind}`);
  }
  for (const before of [INITIAL, idleWithList(), failedOnB()]) {
    assert.deepEqual(transition(before, { kind: 'playAsSet', mode: 'openmpt' }), { state: { ...before, playAs: 'openmpt' }, effects: [] }, before.player.kind);
  }
  const playing = drive(
    answer(transition(listed([A, B, C]).state, { kind: 'chosen', id: A.id }), readable(ALPHA, ALPHA_TIMELINE, 3, 2)).state,
    { kind: 'audio', message: { kind: 'view', id: 2, view: viewAt(18.5) } },
  ).state;
  const paused = transition(playing, { kind: 'pauseRequested' }).state;
  for (const [before, then] of [[playing, 'play'], [paused, 'cue']] as const) {
    const step = transition(before, { kind: 'playAsSet', mode: 'openmpt' });
    const load = before.loads + 1;
    assert.equal(step.state.playAs, 'openmpt');
    assert.deepEqual(step.state.player, { kind: 'loading', entry: A.id, load, subsong: 2, then, at: 18.5, cause: 'user', skipped: 0 }, then);
    assert.deepEqual(step.effects, [...(then === 'play' ? [WAKE, PAUSE] : []), readOf(A.id, load, 2, 'openmpt')], `${then}: effects`);
    const ready = answer(step, readable(ALPHA, ALPHA_TIMELINE, 3, 2));
    assert.deepEqual(
      ready.effects,
      [post({ kind: 'load', id: load, bytes: BYTES, mode: 'pass', song: 2, playAs: 'openmpt' }), seekTime(18.5), ...(then === 'play' ? [PLAY] : [])],
      `${then}: load + seekTime`,
    );
  }
  const whileLoading = loadingPlay();
  const prevLoading = loadingOf(whileLoading);
  const reloaded = transition(whileLoading, { kind: 'playAsSet', mode: 'openmpt' });
  const nextLoad = whileLoading.loads + 1;
  assert.equal(reloaded.state.playAs, 'openmpt');
  assert.deepEqual(reloaded.state.player, { ...prevLoading, load: nextLoad });
  assert.deepEqual(reloaded.effects, [WAKE, readOf(prevLoading.entry, nextLoad, prevLoading.subsong, 'openmpt')]);
  const openmptList = transition(listed([A, B]).state, { kind: 'playAsSet', mode: 'openmpt' }).state;
  const betaInfo: EntryInfo = { kind: 'ready', title: 'Beta', channels: 6, seconds: BETA_TIMELINE.seconds };
  assert.deepEqual(
    transition(openmptList, { kind: 'inspected', id: B.id, playAs: 'tracker', info: betaInfo }),
    { state: openmptList, effects: [] },
    'stale playAs inspected completion is ignored',
  );
  const applied = transition(openmptList, { kind: 'inspected', id: B.id, playAs: 'openmpt', info: betaInfo });
  assert.deepEqual(applied.state.playlist, withInfo(openmptList.playlist, B.id, betaInfo), 'matching playAs inspected completion applies');
});

test('the export says files keep the song\'s width exactly while the setting is not 100, naming the setting as it is', () => {
  for (const point of SEPARATION_GRID) {
    const note = separationNote(point);
    if (point === STEREO_SEPARATION.neutral) assert.equal(note, undefined);
    else assert.equal(note, `Files keep the song's own stereo width (100%), not the ${point}% you listen at.`);
  }
});

test('R14 audio from the current load: loaded and view replace the view, not the transport; ended loads the next to play, no wake', async (t) => {
  await t.test('loaded and view replace song.view in every transport', () => {
    for (const transport of TRANSPORTS) {
      for (const kind of ['loaded', 'view'] as const) {
        const before = READY[transport]();
        const view = viewAt(42.25);
        const step = transition(before, report(before, kind, view));
        assert.deepEqual(step, { state: withSong(before, { view }), effects: [] }, `${kind} while ${transport}`);
      }
    }
  });

  function assertEndLoadsNext(before: AppState, expected: Entry): void {
    const next = following(before.playlist, 1, 'end');
    assert.equal(next, expected.id, `premise: ${expected.name} follows`);
    const step = transition(before, report(before, 'ended', viewAt(ALPHA_TIMELINE.seconds)));
    const load = before.loads + 1;
    const { entry, load: id, then, cause } = loadingOf(step.state);
    assert.deepEqual({ entry, load: id, then, cause }, { entry: expected.id, load, then: 'play', cause: 'end' });
    assert.deepEqual(step.state.playlist, select(before.playlist, expected.id));
    assert.deepEqual(step.effects, [readOf(expected.id, load)], 'a read, and no wake: an end is no press');
  }

  await t.test('ended: the next entry loads and plays', () => {
    assertEndLoadsNext(playingOn(A), B);
  });

  await t.test('ended follows the play order: repeat all wraps, repeat one plays the song again, shuffle steps in its order', () => {
    assertEndLoadsNext(transition(playingOn(C), { kind: 'repeatSet', repeat: 'all' }).state, A);
    assertEndLoadsNext(transition(playingOn(A), { kind: 'repeatSet', repeat: 'one' }).state, A);
    const playing = playingOn(A);
    const seed = firstSeed((candidate) => following(withShuffle(playing.playlist, true, candidate), 1, 'end') === C.id);
    assertEndLoadsNext(transition(playing, { kind: 'shuffleSet', on: true, seed }).state, C);
  });

  await t.test('an end report that crosses a change to repeat one plays the song that ended again, not the file\'s first', () => {
    // Repeat-one loops in-engine, but an in-flight 'ended' message can race with repeatSet.
    const later = withSong(playingOn(A), { subsong: 2, subsongs: 3 });
    const one = transition(later, { kind: 'repeatSet', repeat: 'one' }).state;
    const step = transition(one, report(one, 'ended', viewAt(ALPHA_TIMELINE.seconds)));
    const load = one.loads + 1;
    assert.deepEqual({ entry: loadingOf(step.state).entry, subsong: loadingOf(step.state).subsong }, { entry: A.id, subsong: 2 });
    assert.deepEqual(step.effects, [readOf(A.id, load, 2)]);
    const all = transition(withSong(playingOn(C), { subsong: 2, subsongs: 3 }), { kind: 'repeatSet', repeat: 'all' }).state;
    assert.equal(loadingOf(transition(all, report(all, 'ended', viewAt(ALPHA_TIMELINE.seconds))).state).subsong, 0);
  });

  await t.test('ended with nothing to follow: the song stays, ended', () => {
    const before = playingOn(C);
    const step = transition(before, report(before, 'ended', viewAt(ALPHA_TIMELINE.seconds)));
    assert.deepEqual(step.state, withSong(before, { transport: 'ended', view: viewAt(ALPHA_TIMELINE.seconds) }));
    assert.deepEqual(step.effects, []);
  });

  await t.test('refused marks the current load failed, skipping after an end as read failure does', () => {
    const formatFailure: FileFailure = { kind: 'format', error: { kind: 'unknownFormat' } };
    const choice = transition(listed([A, B, C]).state, { kind: 'chosen', id: B.id });
    const { load } = readAskedBy(choice);
    const failedChoice = transition(choice.state, { kind: 'audio', message: { kind: 'refused', id: load, error: { kind: 'unknownFormat' } } });
    assert.deepEqual(failedChoice.state.player, { kind: 'failed', entry: B.id, failure: formatFailure });
    assert.deepEqual(failedChoice.effects, []);

    const playing = playingOn(A);
    const ended = transition(playing, report(playing, 'ended', viewAt(ALPHA_TIMELINE.seconds)));
    const nextLoad = loadingOf(ended.state).load;
    const skipped = transition(ended.state, { kind: 'audio', message: { kind: 'refused', id: nextLoad, error: { kind: 'unknownFormat' } } });
    assert.equal(loadingOf(skipped.state).entry, C.id);
    assert.deepEqual(skipped.effects, [readOf(C.id, ended.state.loads + 1)]);

    const ready = playingOn(A);
    const refusedReady = transition(ready, { kind: 'audio', message: { kind: 'refused', id: songOf(ready).load, error: { kind: 'unknownFormat' } } });
    assert.deepEqual(refusedReady.state.player, { kind: 'failed', entry: A.id, failure: formatFailure });
    assert.deepEqual(refusedReady.effects, []);
  });
});

test('R15 audioFailed: the error is kept, a ready song becomes cued, and from then on nothing plays', async (t) => {
  const error: AudioError = { kind: 'workletFailed', reason: 'no output device' };
  const failed: Message = { kind: 'audioFailed', error };

  await t.test('a ready song becomes cued', () => {
    for (const transport of TRANSPORTS) {
      const before = READY[transport]();
      const step = transition(before, failed);
      assert.deepEqual(step.state, { ...withSong(before, { transport: 'cued' }), audio: error }, transport);
      assert.ok(!step.effects.some(isPostPlay), `${transport}: no play`);
    }
  });

  await t.test('play requests change nothing', () => {
    const before = transition(playingOn(A), failed).state;
    for (const press of [{ kind: 'playToggled' }, { kind: 'playRequested' }] as const) {
      assert.deepEqual(transition(before, press), { state: before, effects: [] }, press.kind);
    }
  });

  await t.test('loads end cued, posting no play', () => {
    const before = transition(playingOn(A), failed).state;
    for (const press of [{ kind: 'chosen', id: C.id }, { kind: 'nextRequested' }] as const) {
      const step = answer(transition(before, press), readable(BETA, BETA_TIMELINE));
      assert.equal(songOf(step.state).transport, 'cued', press.kind);
      assert.ok(!step.effects.some(isPostPlay), `${press.kind}: no play`);
    }
    const midLoad = transition(loadingPlay(), failed).state;
    const step = answerLoad(midLoad, loadingOf(midLoad).load, readable(BETA, BETA_TIMELINE));
    assert.equal(songOf(step.state).transport, 'cued', 'a load to play that was under way');
    assert.ok(!step.effects.some(isPostPlay));
  });
});

test('R16 added: the playlist appends, the entries are inspected, and an idle player cues the first added entry without a wake', async (t) => {
  await t.test('to the empty, idle player', () => {
    const step = transition(INITIAL, { kind: 'added', entries: [A, B, C], seed: ADD_SEED });
    const load = INITIAL.loads + 1;
    const loading = loadingOf(step.state);
    assert.deepEqual({ entry: loading.entry, load: loading.load, then: loading.then }, { entry: A.id, load, then: 'cue' });
    assert.deepEqual(step.state.playlist, select(append(INITIAL.playlist, [A, B, C], ADD_SEED), A.id));
    assert.deepEqual(byKind(step.effects), byKind([{ kind: 'inspect', ids: [A.id, B.id, C.id], playAs: 'tracker' }, readOf(A.id, load)]));
  });

  await t.test("to an idle player holding a list: the first added entry is cued, not the list's first", () => {
    const before = idleWithList();
    const step = transition(before, { kind: 'added', entries: [E, entryOf(6, PENDING)], seed: 11 });
    const load = before.loads + 1;
    const loading = loadingOf(step.state);
    assert.deepEqual({ entry: loading.entry, load: loading.load, then: loading.then }, { entry: E.id, load, then: 'cue' });
    assert.deepEqual(step.state.playlist, select(append(before.playlist, [E, entryOf(6, PENDING)], 11), E.id));
    assert.deepEqual(byKind(step.effects), byKind([{ kind: 'inspect', ids: [E.id, entryId(6)], playAs: 'tracker' }, readOf(E.id, load)]));
  });

  await t.test('while a song plays, shuffled: appended at its seeded places and inspected; the player untouched', () => {
    const before = transition(playingOn(A), { kind: 'shuffleSet', on: true, seed: 5 }).state;
    const step = transition(before, { kind: 'added', entries: [D, E], seed: 99 });
    const playlist = append(before.playlist, [D, E], 99);
    assert.deepEqual(step, { state: { ...before, playlist }, effects: [{ kind: 'inspect', ids: [D.id, E.id], playAs: 'tracker' }] });
  });

  await t.test('while loading or failed: no cue', () => {
    for (const before of [loadingPlay(), failedOnB()]) {
      const step = transition(before, { kind: 'added', entries: [D], seed: 3 });
      const playlist = append(before.playlist, [D], 3);
      assert.deepEqual(step, { state: { ...before, playlist }, effects: [{ kind: 'inspect', ids: [D.id], playAs: 'tracker' }] }, before.player.kind);
    }
  });

  await t.test('nothing added changes nothing', () => {
    for (const before of [INITIAL, playingOn(A), idleWithList()]) {
      assert.deepEqual(transition(before, { kind: 'added', entries: [], seed: 1 }), { state: before, effects: [] }, before.player.kind);
    }
  });
});

test('R17 removed and currentRemoved: the list shrinks, a player whose entry is gone idles (pausing a playing song), and undo remembers it', async (t) => {
  const holders: readonly { readonly name: string; readonly make: () => AppState; readonly entry: Entry; readonly playing: boolean }[] = [
    { name: 'playing', make: () => playingOn(A), entry: A, playing: true },
    { name: 'paused', make: pausedOnA, entry: A, playing: false },
    { name: 'cued', make: cuedOnA, entry: A, playing: false },
    { name: 'ended', make: endedOnC, entry: C, playing: false },
    { name: 'loading', make: loadingPlay, entry: B, playing: false },
    { name: 'failed', make: failedOnB, entry: B, playing: false },
  ];

  await t.test('entries the player does not hold: the player is untouched', () => {
    const before = play(listed([A, B, C, D]).state, A, ALPHA, ALPHA_TIMELINE);
    const ids = [B.id, D.id];
    const undo = { count: 2, before: before.playlist } as const;
    const playlist = remove(before.playlist, ids);
    assert.deepEqual(transition(before, { kind: 'removed', ids }), { state: { ...before, playlist, undo }, effects: [] });
  });

  await t.test("the player's entry: the player idles, after a pause only when it played", () => {
    for (const { name, make, entry, playing } of holders) {
      const before = make();
      const ids = [entry.id];
      const undo = { count: 1, before: before.playlist } as const;
      const state: AppState = { ...before, playlist: remove(before.playlist, ids), player: { kind: 'idle' }, undo };
      assert.deepEqual(transition(before, { kind: 'removed', ids }), { state, effects: playing ? [PAUSE] : [] }, name);
    }
  });

  await t.test('an id given twice or not held counts once or not at all; a count of 0 leaves undo as it was', () => {
    const before = playingOn(A);
    const ids = [B.id, B.id, STRANGER];
    const undo = { count: 1, before: before.playlist } as const;
    const step = transition(before, { kind: 'removed', ids });
    assert.deepEqual(step, { state: { ...before, playlist: remove(before.playlist, ids), undo }, effects: [] });
    const again = transition(step.state, { kind: 'removed', ids: [B.id, STRANGER] });
    assert.deepEqual(again, { state: step.state, effects: [] }, 'nothing left to remove');
  });

  await t.test('currentRemoved: removes only the current entry, leaving other entries in place', () => {
    for (const { name, make, entry, playing } of holders) {
      const before = make();
      const undo = { count: 1, before: before.playlist } as const;
      const state: AppState = { ...before, playlist: remove(before.playlist, [entry.id]), player: { kind: 'idle' }, undo };
      assert.deepEqual(transition(before, { kind: 'currentRemoved' }), { state, effects: playing ? [PAUSE] : [] }, name);
      assert.equal(state.playlist.entries.length, before.playlist.entries.length - 1, `${name}: only one entry removed`);
    }
  });

  await t.test('currentRemoved with nothing current (empty or idle list) changes nothing and preserves undo', () => {
    assert.deepEqual(transition(INITIAL, { kind: 'currentRemoved' }), { state: INITIAL, effects: [] });
    const idle = idleWithList();
    assert.ok(idle.undo !== undefined && idle.playlist.entries.length === 3, 'premise: non-empty list with no current song and existing undo');
    assert.deepEqual(transition(idle, { kind: 'currentRemoved' }), { state: idle, effects: [] }, 'idle list and its undo stay untouched');
  });
});

test('R18 undone: the list before the last removal returns, undo empties, an idle player cues its current entry; no undo, no change', async (t) => {
  await t.test("after removing the playing entry: the list returns and its current entry is cued, without a wake", () => {
    const playing = playingOn(A);
    const removed = transition(playing, { kind: 'currentRemoved' }).state;
    assert.equal(removed.player.kind, 'idle', 'premise: the player idles');
    const step = transition(removed, { kind: 'undone' });
    const load = removed.loads + 1;
    const loading = loadingOf(step.state);
    assert.deepEqual({ entry: loading.entry, load: loading.load, then: loading.then }, { entry: A.id, load, then: 'cue' });
    assert.deepEqual(step.state, { ...removed, playlist: playing.playlist, undo: undefined, player: step.state.player, loads: load });
    assert.deepEqual(step.effects, [readOf(A.id, load)]);
  });

  await t.test('while the player holds an entry: the list returns, the player untouched', () => {
    const playing = playingOn(A);
    const removed = transition(playing, { kind: 'removed', ids: [C.id] }).state;
    assert.deepEqual(transition(removed, { kind: 'undone' }), { state: { ...removed, playlist: playing.playlist, undo: undefined }, effects: [] });
  });

  await t.test('after removing all entries from a list with nothing current: the list returns and the player stays idle', () => {
    const idle = idleWithList();
    const emptied = transition(idle, { kind: 'removed', ids: [B.id, C.id, D.id] }).state;
    assert.deepEqual(transition(emptied, { kind: 'undone' }), { state: { ...emptied, playlist: idle.playlist, undo: undefined }, effects: [] });
  });

  await t.test('with nothing to undo, nothing changes', () => {
    const undoneOnce = drive(playingOn(A), { kind: 'removed', ids: [C.id] }, { kind: 'undone' }).state;
    for (const before of [INITIAL, playingOn(A), undoneOnce]) {
      assert.deepEqual(transition(before, { kind: 'undone' }), { state: before, effects: [] });
    }
  });
});

test('R19 moved, repeatSet and shuffleSet follow the playlist operations; repeatSet on a ready song also posts the mode', async (t) => {
  await t.test('moved', () => {
    const before = playingOn(A);
    const moves = [[C.id, 0], [A.id, 9], [B.id, -3], [STRANGER, 1]] as const;
    for (const [id, to] of moves) {
      const playlist = move(before.playlist, id, to);
      assert.deepEqual(transition(before, { kind: 'moved', id, to }), { state: { ...before, playlist }, effects: [] }, `to ${to}`);
    }
  });

  await t.test('repeatSet on a ready song posts modeFor(repeat)', () => {
    for (const transport of TRANSPORTS) {
      for (const repeat of REPEATS) {
        const before = READY[transport]();
        const step = transition(before, { kind: 'repeatSet', repeat });
        const playlist = withRepeat(before.playlist, repeat);
        const mode = post({ kind: 'mode', mode: MODES[repeat] });
        assert.deepEqual(step, { state: { ...before, playlist }, effects: [mode] }, `${repeat} while ${transport}`);
      }
    }
  });

  await t.test('repeatSet with no song ready posts nothing', () => {
    for (const before of [INITIAL, loadingCue(), failedOnB(), idleWithList()]) {
      const step = transition(before, { kind: 'repeatSet', repeat: 'one' });
      assert.deepEqual(step, { state: { ...before, playlist: withRepeat(before.playlist, 'one') }, effects: [] }, before.player.kind);
    }
  });

  await t.test('shuffleSet', () => {
    const shuffledA = transition(playingOn(A), { kind: 'shuffleSet', on: true, seed: 3 }).state;
    for (const before of [playingOn(A), shuffledA, idleWithList()]) {
      for (const [on, seed] of [[true, 5], [false, 5], [true, 6]] as const) {
        const step = transition(before, { kind: 'shuffleSet', on, seed });
        assert.deepEqual(step, { state: { ...before, playlist: withShuffle(before.playlist, on, seed) }, effects: [] }, `on ${on}, seed ${seed}`);
      }
    }
  });
});

test('R20 restored: playlist, clamped volume, interpolation, Amiga output and play-as set; volume, interpolation and Amiga output posted, pending entries inspected, and the current entry cued at `at`', async (t) => {
  const known: EntryInfo = { kind: 'ready', title: 'Known', channels: 8, seconds: 200 };
  const failure: EntryInfo = { kind: 'failed', failure: UNREADABLE };
  const entries = [entryOf(1, known), entryOf(2, PENDING), entryOf(3, failure), entryOf(4, PENDING)];
  const unchosen = withRepeat(append(EMPTY_PLAYLIST, entries, 13), 'all');
  const saved = select(unchosen, entryId(2));
  const pending = [entryId(2), entryId(4)];

  await t.test('with a current entry: cued at `at`; its read seeks there and does not play', () => {
    const step = transition(INITIAL, { kind: 'restored', playlist: saved, at: 30, volume: 0.4, stereoSeparation: 40, interpolation: 'cubic', modFilter: 'a500', playAs: 'openmpt', subsong: 2 });
    const load = INITIAL.loads + 1;
    const { entry, load: id, then, at, subsong } = loadingOf(step.state);
    assert.deepEqual({ entry, load: id, then, at, subsong }, { entry: entryId(2), load, then: 'cue', at: 30, subsong: 2 });
    assert.deepEqual(step.state, { ...INITIAL, playlist: saved, volume: 0.4, stereoSeparation: 40, interpolation: 'cubic', modFilter: 'a500', playAs: 'openmpt', player: step.state.player, loads: load });
    assert.deepEqual(
      byKind(step.effects),
      byKind([
        { kind: 'volume', volume: 0.4 },
        { kind: 'stereoSeparation', percent: 40 },
        { kind: 'interpolation', mode: 'cubic' },
        { kind: 'modFilter', model: 'a500' },
        { kind: 'inspect', ids: pending, playAs: 'openmpt' },
        readOf(entryId(2), load, 2, 'openmpt'),
      ]),
    );
    const read = answer(step, readable(BETA, BETA_TIMELINE, 3, 2));
    assert.deepEqual(read.effects, [post({ kind: 'load', id: load, bytes: BYTES, mode: 'pass', song: 2, playAs: 'openmpt' }), seekTime(30)]);
    assert.deepEqual([songOf(read.state).transport, songOf(read.state).subsong], ['cued', 2], 'the song kept, cued where it was');
  });

  await t.test('the volume is clamped, and the stereo separation brought to the grid', () => {
    for (const [volume, expected] of [[3, 1], [-2, 0]] as const) {
      const step = transition(INITIAL, { kind: 'restored', playlist: saved, at: 0, volume, stereoSeparation: 100, interpolation: DEFAULT_INTERPOLATION, modFilter: DEFAULT_MOD_FILTER, playAs: DEFAULT_PLAY_AS, subsong: 0 });
      assert.equal(step.state.volume, expected, `volume ${volume}`);
      assert.deepEqual(step.effects.filter((effect) => effect.kind === 'volume'), [{ kind: 'volume', volume: expected }], `volume ${volume}: effect`);
    }
    for (const [percent, expected] of [[300, 200], [-5, 0], [100, 100], ...GRID_CASES]) {
      const step = transition(INITIAL, { kind: 'restored', playlist: saved, at: 0, volume: 1, stereoSeparation: percent, interpolation: DEFAULT_INTERPOLATION, modFilter: DEFAULT_MOD_FILTER, playAs: DEFAULT_PLAY_AS, subsong: 0 });
      assert.equal(step.state.stereoSeparation, expected, `stereo separation ${percent}`);
      assert.deepEqual(step.effects.filter((effect) => effect.kind === 'stereoSeparation'), [{ kind: 'stereoSeparation', percent: expected }], `${percent}: effect`);
    }
  });

  await t.test('without a current entry nothing is cued', () => {
    const step = transition(INITIAL, { kind: 'restored', playlist: unchosen, at: 30, volume: 0.4, stereoSeparation: 180, interpolation: 'none', modFilter: 'a1200', playAs: 'openmpt', subsong: 0 });
    assert.deepEqual(step.state, { ...INITIAL, playlist: unchosen, volume: 0.4, stereoSeparation: 180, interpolation: 'none', modFilter: 'a1200', playAs: 'openmpt' });
    assert.deepEqual(
      byKind(step.effects),
      byKind([
        { kind: 'volume', volume: 0.4 },
        { kind: 'stereoSeparation', percent: 180 },
        { kind: 'interpolation', mode: 'none' },
        { kind: 'modFilter', model: 'a1200' },
        { kind: 'inspect', ids: pending, playAs: 'openmpt' },
      ]),
    );
  });
});

const FILE = new Blob(['a rendered file']);
const MODULE_FILE = new Blob(['a module file']);
const EXPORT_FAILURES = Object.values({
  engineUnavailable: { kind: 'engineUnavailable' },
  vorbisUnavailable: { kind: 'vorbisUnavailable' },
  unreadable: { kind: 'unreadable' },
  stopped: { kind: 'stopped' },
} satisfies { readonly [K in ExportFailure['kind']]: Extract<ExportFailure, { readonly kind: K }> });
const CANCEL: Effect = { kind: 'exportCancel' };
const CLOSED: Export = { kind: 'idle' };
const ALPHA_SCREEN: ExportSubject = { from: 'screen', entries: [A.id], muted: [], subsong: 0 };

function cancels(effects: readonly Effect[]): boolean {
  return effects.some((effect) => effect.kind === 'exportCancel');
}

function choosing(state: AppState): AppState {
  const opened = transition(state, { kind: 'exportOpened' }).state;
  assert.equal(opened.export.kind, 'choosing', 'premise: the dialog opens');
  return opened;
}

function jobOf(state: AppState): number {
  const exporting = state.export;
  if (exporting.kind !== 'reading' && exporting.kind !== 'rendering') return assert.fail(`premise: a job, but the export is ${exporting.kind}`);
  return exporting.job;
}

type Rendering = Extract<Export, { readonly kind: 'rendering' }>;
function renderOf(state: AppState): Rendering {
  if (state.export.kind !== 'rendering') return assert.fail(`premise: a render, but the export is ${state.export.kind}`);
  return state.export;
}

function reading(state: AppState, format: Format): AppState {
  const read = transition(choosing(state), { kind: 'exportChosen', format }).state;
  assert.equal(read.export.kind, 'reading', 'premise: the files are read');
  return read;
}

function filesFor(state: AppState, missing: readonly EntryId[]): Message {
  const exporting = state.export;
  if (exporting.kind !== 'reading') return assert.fail(`premise: a read, but the export is ${exporting.kind}`);
  return { kind: 'exportFilesRead', job: exporting.job, files: exporting.subject.entries.map((entry) => (missing.includes(entry) ? undefined : MODULE_FILE)) };
}

function rendering(state: AppState, format: Format): AppState {
  const read = reading(state, format);
  const started = transition(read, filesFor(read, [])).state;
  assert.equal(started.export.kind, 'rendering', 'premise: the render starts');
  return started;
}

function failedExport(state: AppState, reason: ExportFailure): AppState {
  const failed = transition(state, { kind: 'exportFailed', job: jobOf(state), reason }).state;
  assert.equal(failed.export.kind, 'failed', 'premise: the render fails');
  return failed;
}

function exportMessages(job: number): readonly Message[] {
  return [
    { kind: 'exportOpened' },
    { kind: 'exportChannelsSet', channels: 'all' },
    { kind: 'exportChannelsSet', channels: 'unmuted' },
    ...FORMATS.map((format) => ({ kind: 'exportChosen', format }) as const),
    { kind: 'exportFilesRead', job, files: [MODULE_FILE] },
    { kind: 'exportFilesRead', job, files: [undefined] },
    { kind: 'exportProgress', job, song: 0, done: 0.5 },
    { kind: 'exportDone', job, file: FILE, unread: [] },
    ...EXPORT_FAILURES.map((reason) => ({ kind: 'exportFailed', job, reason }) as const),
    { kind: 'exportCanceled' },
  ];
}

test('R21 exportOpened with no song selected: a ready song, in any transport, opens the dialog on itself; nothing else opens it', async (t) => {
  await t.test('a ready song in every transport', () => {
    for (const transport of TRANSPORTS) {
      const before = READY[transport]();
      const entry = transport === 'ended' ? C : A;
      const subject: ExportSubject = { from: 'screen', entries: [entry.id], muted: [], subsong: 0 };
      assert.deepEqual(transition(before, { kind: 'exportOpened' }), { state: { ...before, export: { kind: 'choosing', subject, channels: 'all' } }, effects: [] }, transport);
    }
  });

  await t.test('selecting, with no song selected: still the song on screen', () => {
    const before = transition(playingOn(A), { kind: 'selectionStarted' }).state;
    assert.deepEqual(before.selection, { ids: [], anchor: A.id }, 'premise: selecting, none selected');
    assert.deepEqual(transition(before, { kind: 'exportOpened' }), { state: { ...before, export: { kind: 'choosing', subject: ALPHA_SCREEN, channels: 'all' } }, effects: [] });
  });

  await t.test('no ready song and none selected: the dialog stays closed', () => {
    const states: readonly (readonly [string, () => AppState])[] = [['empty', () => INITIAL], ['idle', idleWithList], ['loading', loadingPlay], ['failed', failedOnB]];
    for (const [name, make] of states) {
      const before = make();
      assert.deepEqual(transition(before, { kind: 'exportOpened' }), { state: before, effects: [] }, name);
    }
  });

  await t.test('an open dialog stays as it is', () => {
    const rendered = rendering(playingOn(A), 'wav');
    for (const before of [choosing(playingOn(A)), reading(playingOn(A), 'mp3'), rendered, failedExport(rendered, { kind: 'stopped' })]) {
      assert.deepEqual(transition(before, { kind: 'exportOpened' }), { state: before, effects: [] }, before.export.kind);
    }
  });
});

test("R22 exportChosen reads the subject's files for the next job; the files read start its worker on them, in order; none read fails it", async (t) => {
  await t.test('each format, from the choices: the next job, and one exportRead of its songs', () => {
    for (const format of FORMATS) {
      const before = choosing(playingOn(A));
      const job = before.exports + 1;
      assert.deepEqual(
        transition(before, { kind: 'exportChosen', format }),
        { state: { ...before, exports: job, export: { kind: 'reading', subject: ALPHA_SCREEN, channels: 'all', job, format } }, effects: [{ kind: 'exportRead', job, entries: [A.id] }] },
        format,
      );
    }
  });

  await t.test("the files read start the job's worker on the songs read, under their files' names, each weighed by its length", () => {
    const before = reading(playingOn(A), 'flac');
    const job = jobOf(before);
    assert.deepEqual(transition(before, { kind: 'exportFilesRead', job, files: [MODULE_FILE] }), {
      state: { ...before, export: { kind: 'rendering', subject: ALPHA_SCREEN, channels: 'all', job, format: 'flac', songs: [{ entry: A.id, weight: ALPHA_TIMELINE.seconds }], missing: [], song: 0, done: 0 } },
      effects: [{ kind: 'exportStart', job, songs: [{ name: A.name, file: MODULE_FILE, muted: [], song: 0 }], format: 'flac', interpolation: 'linear', modFilter: 'off', playAs: 'tracker' }],
    });
  });

  await t.test('no file read: the export fails as unreadable, and no worker starts', () => {
    const before = reading(playingOn(A), 'wav');
    assert.deepEqual(transition(before, filesFor(before, [A.id])), { state: { ...before, export: { kind: 'failed', subject: ALPHA_SCREEN, reason: { kind: 'unreadable' } } }, effects: [] });
  });

  await t.test('each export is a new job', () => {
    const first = rendering(playingOn(A), 'wav');
    const again = transition(transition(first, { kind: 'exportCanceled' }).state, { kind: 'exportChosen', format: 'flac' });
    assert.equal(jobOf(again.state), jobOf(first) + 1);
    assert.equal(again.state.exports, jobOf(again.state));
  });

  await t.test("files for another job, or with no read under way, change nothing; a count unlike the songs' is a bug of the shell", () => {
    const before = reading(playingOn(A), 'mp3');
    const job = jobOf(before);
    for (const other of [job - 1, job + 1]) assert.deepEqual(transition(before, { kind: 'exportFilesRead', job: other, files: [MODULE_FILE] }), { state: before, effects: [] }, `job ${other}`);
    const rendered = rendering(playingOn(A), 'mp3');
    for (const state of [playingOn(A), choosing(playingOn(A)), rendered, failedExport(rendered, { kind: 'stopped' })]) {
      const files: Message = { kind: 'exportFilesRead', job: rendered.exports, files: [MODULE_FILE] };
      assert.deepEqual(transition(state, files), { state, effects: [] }, state.export.kind);
    }
    assert.throws(() => transition(before, { kind: 'exportFilesRead', job, files: [] }), /0 files read for an export of 1 songs/);
  });

  await t.test('no choices on screen: nothing starts', () => {
    const rendered = rendering(playingOn(A), 'mp3');
    for (const before of [playingOn(A), reading(playingOn(A), 'wav'), rendered, failedExport(rendered, { kind: 'stopped' })]) {
      assert.deepEqual(transition(before, { kind: 'exportChosen', format: 'ogg' }), { state: before, effects: [] }, before.export.kind);
    }
  });
});

test("R23 the worker's replies count only for the job rendering: its place moves forward to at most the end, done saves, failed says why", async (t) => {
  await t.test("progress moves the worker's place forward only, from 0 to at most 1", () => {
    let state = rendering(playingOn(A), 'wav');
    const job = jobOf(state);
    for (const [done, shown] of [[0.25, 0.25], [0.1, 0.25], [-0.5, 0.25], [0.75, 0.75], [1.5, 1]] as const) {
      const step = transition(state, { kind: 'exportProgress', job, song: 0, done });
      assert.deepEqual(step, { state: { ...state, export: { ...renderOf(state), done: shown } }, effects: [] }, `${done}`);
      state = step.state;
    }
  });

  await t.test("done closes the dialog and saves the song's file under its title, or its file's name, and the format's extension", () => {
    const names = { wav: 'Alpha.wav', flac: 'Alpha.flac', mp3: 'Alpha.mp3', ogg: 'Alpha.ogg' } satisfies Record<Format, string>;
    for (const format of FORMATS) {
      const before = rendering(playingOn(A), format);
      assert.deepEqual(
        transition(before, { kind: 'exportDone', job: jobOf(before), file: FILE, unread: [] }),
        { state: { ...before, export: CLOSED }, effects: [{ kind: 'exportSave', file: FILE, name: names[format], songs: 1, unread: [] }] },
        format,
      );
    }
    const untitled = rendering(play(listed([A, B, C]).state, B, moduleOf('', 4, [0], [64], 6, 125), GAMMA_TIMELINE), 'flac');
    const saved = transition(untitled, { kind: 'exportDone', job: jobOf(untitled), file: FILE, unread: [] });
    assert.deepEqual(saved.effects, [{ kind: 'exportSave', file: FILE, name: 'song 2.flac', songs: 1, unread: [] }], 'a blank title: the file name');
  });

  await t.test('failed shows the reason, for every reason', () => {
    for (const reason of EXPORT_FAILURES) {
      const before = rendering(playingOn(A), 'ogg');
      assert.deepEqual(
        transition(before, { kind: 'exportFailed', job: jobOf(before), reason }),
        { state: { ...before, export: { kind: 'failed', subject: ALPHA_SCREEN, reason } }, effects: [] },
        reason.kind,
      );
    }
  });

  await t.test('a reply for another job, or with no render, changes nothing', () => {
    const rendered = rendering(playingOn(A), 'wav');
    const job = jobOf(rendered);
    const replies = (to: number): readonly Message[] => [
      { kind: 'exportProgress', job: to, song: 0, done: 0.5 },
      { kind: 'exportDone', job: to, file: FILE, unread: [] },
      { kind: 'exportFailed', job: to, reason: { kind: 'stopped' } },
    ];
    for (const message of [...replies(job - 1), ...replies(job + 1)]) {
      assert.deepEqual(transition(rendered, message), { state: rendered, effects: [] }, `${message.kind} for another job`);
    }
    const canceled = transition(rendered, { kind: 'exportCanceled' }).state;
    const read = reading(playingOn(A), 'flac');
    for (const before of [playingOn(A), canceled, failedExport(rendered, { kind: 'stopped' })]) {
      for (const message of replies(job)) assert.deepEqual(transition(before, message), { state: before, effects: [] }, `${message.kind} at ${before.export.kind}`);
    }
    for (const message of replies(jobOf(read))) assert.deepEqual(transition(read, message), { state: read, effects: [] }, `${message.kind} while its files are read`);
  });

  await t.test('a song the worker was not given, one left out twice, or all of them left out, is a bug of the worker', () => {
    const before = rendering(playingOn(A), 'wav');
    const job = jobOf(before);
    assert.throws(() => transition(before, { kind: 'exportProgress', job, song: 1, done: 0.5 }), /named song 1 of 1/);
    assert.throws(() => transition(before, { kind: 'exportProgress', job, song: 0.5, done: 0.5 }), /named song 0.5 of 1/);
    assert.throws(() => transition(before, { kind: 'exportDone', job, file: FILE, unread: [0] }), /left out songs \[0\] of 1/);
  });
});

test('R24 exportCanceled: a read or a render goes back to the choices, the render\'s worker stopping; the choices and a failure close', () => {
  const read = reading(playingOn(A), 'ogg');
  assert.deepEqual(transition(read, { kind: 'exportCanceled' }), { state: { ...read, export: { kind: 'choosing', subject: ALPHA_SCREEN, channels: 'all' } }, effects: [] });
  const rendered = rendering(playingOn(A), 'flac');
  assert.deepEqual(transition(rendered, { kind: 'exportCanceled' }), { state: { ...rendered, export: { kind: 'choosing', subject: ALPHA_SCREEN, channels: 'all' } }, effects: [CANCEL] });
  const opened = choosing(playingOn(A));
  assert.deepEqual(transition(opened, { kind: 'exportCanceled' }), { state: { ...opened, export: CLOSED }, effects: [] });
  const failed = failedExport(rendered, { kind: 'vorbisUnavailable' });
  assert.deepEqual(transition(failed, { kind: 'exportCanceled' }), { state: { ...failed, export: CLOSED }, effects: [] });
  const closed = playingOn(A);
  assert.deepEqual(transition(closed, { kind: 'exportCanceled' }), { state: closed, effects: [] });
});

test("R25 the person choosing another song closes an export of the song on screen, stopping a render; a selection's export, and the song's own end, keep it", async (t) => {
  function assertCloses(before: AppState, message: Message, what: string): void {
    const plain = transition({ ...before, export: CLOSED }, message);
    assert.notEqual(plain.state.loads, before.loads, `premise: ${what} loads another song`);
    const cancel = before.export.kind === 'rendering' ? [CANCEL] : [];
    assert.deepEqual(transition(before, message), { state: plain.state, effects: [...plain.effects, ...cancel] }, what);
  }

  await t.test('chosen, next and previous, from every state of the dialog', () => {
    const playing = playingOn(A);
    const rendered = rendering(playing, 'wav');
    for (const before of [choosing(playing), reading(playing, 'ogg'), rendered, failedExport(rendered, { kind: 'stopped' })]) {
      assertCloses(before, { kind: 'chosen', id: B.id }, `chosen at ${before.export.kind}`);
      assertCloses(before, { kind: 'nextRequested' }, `next at ${before.export.kind}`);
    }
    assertCloses(rendering(playingOn(B), 'mp3'), { kind: 'previousRequested' }, 'previous');
  });

  await t.test('the exported song chosen again, or previous starting it again, keeps the export', () => {
    const rendered = rendering(playingOn(A), 'ogg');
    const again = transition(rendered, { kind: 'chosen', id: A.id });
    assert.equal(again.state.export, rendered.export);
    assert.ok(!cancels(again.effects), 'the render goes on');
    const late = rendering(withSong(playingOn(B), { view: viewAt(RESTART_SECONDS + 1) }), 'wav');
    const restarted = transition(late, { kind: 'previousRequested' });
    assert.deepEqual(restarted.effects, [seekTime(0)], 'premise: previous starts the song again');
    assert.equal(restarted.state.export, late.export);
  });

  await t.test("the song's end moves on to the next and the render goes on; so do play, stop and an add", () => {
    const rendered = rendering(playingOn(A), 'flac');
    const ended = transition(rendered, report(rendered, 'ended', viewAt(ALPHA_TIMELINE.seconds)));
    assert.equal(loadingOf(ended.state).entry, B.id, 'premise: B loads after A ends');
    assert.equal(ended.state.export, rendered.export, 'the render goes on');
    assert.ok(!cancels(ended.effects), 'no cancel');
    for (const message of [{ kind: 'stopRequested' }, { kind: 'playToggled' }, { kind: 'added', entries: [D], seed: ADD_SEED }] as const) {
      assert.equal(transition(rendered, message).state.export, rendered.export, message.kind);
    }
  });

  await t.test('an export of selected songs, even of one that is not the song on screen, stays when another song is chosen', () => {
    const selectedA = drive(playingOn(B), { kind: 'selectionToggled', id: A.id }).state;
    const rendered = rendering(selectedA, 'wav');
    assert.deepEqual(renderOf(rendered).subject, { from: 'selection', entries: [A.id] }, 'premise: the export is of the selected song');
    for (const message of [{ kind: 'chosen', id: C.id }, { kind: 'nextRequested' }, { kind: 'previousRequested' }] as const) {
      const step = transition(rendered, message);
      assert.notEqual(step.state.loads, rendered.loads, `premise: ${message.kind} loads another song`);
      assert.equal(step.state.export, rendered.export, message.kind);
      assert.ok(!cancels(step.effects), `${message.kind}: no cancel`);
    }
  });
});

test("R26 a song of the export leaving the list closes the export and stops a render; other removals keep it", async (t) => {
  await t.test('removed and currentRemoved', () => {
    const rendered = rendering(playingOn(A), 'wav');
    const removed = transition(rendered, { kind: 'removed', ids: [A.id] });
    assert.deepEqual(removed.effects, [PAUSE, CANCEL], 'the playing song pauses, the render stops');
    assert.deepEqual(removed.state.export, CLOSED);
    assert.deepEqual(transition(rendered, { kind: 'currentRemoved' }).effects, [PAUSE, CANCEL]);
    assert.equal(transition(rendered, { kind: 'removed', ids: [B.id] }).state.export, rendered.export, 'another entry');
    const opened = choosing(playingOn(A));
    assert.deepEqual(transition(opened, { kind: 'currentRemoved' }), { state: { ...transition(playingOn(A), { kind: 'currentRemoved' }).state, export: CLOSED }, effects: [PAUSE] }, 'the choices close');
    const read = reading(playingOn(A), 'ogg');
    assert.deepEqual(transition(read, { kind: 'removed', ids: [A.id] }).effects, [PAUSE], 'a read closes, with no worker to stop');
  });

  await t.test('after the player moved on, the export still follows its own song', () => {
    const rendered = rendering(playingOn(A), 'mp3');
    const movedOn = transition(rendered, report(rendered, 'ended', viewAt(ALPHA_TIMELINE.seconds))).state;
    const step = transition(movedOn, { kind: 'removed', ids: [A.id] });
    assert.deepEqual(step, { state: { ...movedOn, playlist: remove(movedOn.playlist, [A.id]), export: CLOSED, undo: { count: 1, before: movedOn.playlist } }, effects: [CANCEL] });
  });

  await t.test('an undo that brings back a list without the song', () => {
    const removedB = transition(listed([B, C]).state, { kind: 'removed', ids: [B.id] }).state;
    const withA = transition(removedB, { kind: 'added', entries: [A], seed: ADD_SEED }).state;
    const rendered = rendering(play(withA, A, ALPHA, ALPHA_TIMELINE), 'ogg');
    const undone = transition(rendered, { kind: 'undone' });
    assert.ok(!undone.state.playlist.entries.some((entry) => entry.id === A.id), 'premise: the undo drops A');
    assert.deepEqual(undone.state.export, CLOSED);
    assert.ok(cancels(undone.effects), 'the render stops');
  });

  await t.test("any one song of a selection's export leaving closes it", () => {
    const selectedBC = drive(playingOn(A), { kind: 'selectionToggled', id: B.id }, { kind: 'selectionToggled', id: C.id }).state;
    const rendered = rendering(selectedBC, 'flac');
    assert.deepEqual(renderOf(rendered).subject.entries, [B.id, C.id], 'premise: an export of B and C');
    assert.equal(transition(rendered, { kind: 'removed', ids: [A.id] }).state.export, rendered.export, 'a song not in it');
    const step = transition(rendered, { kind: 'removed', ids: [C.id] });
    assert.deepEqual(step.state.export, CLOSED);
    assert.deepEqual(step.effects, [CANCEL]);
  });
});

test('R27 nothing an export does reaches the engine, the player or the list', () => {
  const rendered = rendering(playingOn(A), 'wav');
  const states = [playingOn(A), pausedOnA(), choosing(playingOn(A)), reading(playingOn(A), 'mp3'), rendered, failedExport(rendered, { kind: 'stopped' })];
  for (const before of states) {
    for (const job of [jobOf(rendered), before.exports]) {
      for (const message of exportMessages(job)) {
        const { state, effects } = transition(before, message);
        const where = `${message.kind} at ${before.export.kind}`;
        assert.deepEqual(
          [state.player, state.playlist, state.volume, state.audio, state.loads, state.undo, state.selection],
          [before.player, before.playlist, before.volume, before.audio, before.loads, before.undo, before.selection],
          where,
        );
        assert.ok(effects.every((effect) => ['exportRead', 'exportStart', 'exportCancel', 'exportSave'].includes(effect.kind)), where);
      }
    }
  }
});

function five(): AppState {
  return listed([A, B, C, D, E]).state;
}

function selected(state: AppState, ...presses: readonly Message[]): AppState {
  return drive(state, { kind: 'selectionStarted' }, ...presses).state;
}

test('R28 selectionStarted: a list with entries starts selecting, none selected, the current entry the anchor; else nothing', () => {
  const before = five();
  assert.deepEqual(transition(before, { kind: 'selectionStarted' }), { state: { ...before, selection: { ids: [], anchor: A.id } }, effects: [] });
  const idle = idleWithList();
  assert.deepEqual(transition(idle, { kind: 'selectionStarted' }).state.selection, { ids: [], anchor: undefined }, 'nothing current: no anchor');
  const already = selected(before, { kind: 'selectionToggled', id: C.id });
  assert.deepEqual(transition(already, { kind: 'selectionStarted' }), { state: already, effects: [] }, 'already selecting');
  assert.deepEqual(transition(INITIAL, { kind: 'selectionStarted' }), { state: INITIAL, effects: [] }, 'an empty list');
});

test('R29 selectionToggled: a listed entry joins or leaves the selection, which keeps the list\'s order, and is the anchor; it starts selecting', () => {
  const before = selected(five());
  const cases: readonly (readonly [readonly EntryId[], EntryId, readonly EntryId[]])[] = [
    [[], C.id, [C.id]],
    [[C.id], A.id, [A.id, C.id]],
    [[A.id, C.id], E.id, [A.id, C.id, E.id]],
    [[A.id, C.id, E.id], C.id, [A.id, E.id]],
    [[A.id], A.id, []],
  ];
  for (const [ids, pressed, after] of cases) {
    const from: AppState = { ...before, selection: { ids, anchor: B.id } };
    assert.deepEqual(transition(from, { kind: 'selectionToggled', id: pressed }), { state: { ...from, selection: { ids: after, anchor: pressed } }, effects: [] }, `${ids.join()} + ${pressed}`);
  }
  const outside = five();
  assert.deepEqual(transition(outside, { kind: 'selectionToggled', id: D.id }), { state: { ...outside, selection: { ids: [D.id], anchor: D.id } }, effects: [] }, 'outside the selecting: it starts');
  for (const state of [before, outside]) assert.deepEqual(transition(state, { kind: 'selectionToggled', id: STRANGER }), { state, effects: [] }, 'a stranger');
});

test('R30 selectionRanged: every entry from the anchor to the pressed one joins, both ends, either way; the pressed is the anchor', () => {
  const before = selected(five());
  const cases: readonly (readonly [readonly EntryId[], EntryId | undefined, EntryId, readonly EntryId[]])[] = [
    [[], B.id, D.id, [B.id, C.id, D.id]],
    [[], D.id, B.id, [B.id, C.id, D.id]],
    [[A.id], C.id, E.id, [A.id, C.id, D.id, E.id]],
    [[B.id, D.id], B.id, D.id, [B.id, C.id, D.id]],
    [[], C.id, C.id, [C.id]],
    [[E.id], undefined, B.id, [B.id, E.id]],
  ];
  for (const [ids, anchor, pressed, after] of cases) {
    const from: AppState = { ...before, selection: { ids, anchor } };
    assert.deepEqual(transition(from, { kind: 'selectionRanged', id: pressed }), { state: { ...from, selection: { ids: after, anchor: pressed } }, effects: [] }, `${String(anchor)} to ${pressed}`);
  }
  const outside = five();
  assert.deepEqual(transition(outside, { kind: 'selectionRanged', id: C.id }).state.selection, { ids: [A.id, B.id, C.id], anchor: C.id }, 'outside: from the current entry');
  const idle = idleWithList();
  assert.deepEqual(transition(idle, { kind: 'selectionRanged', id: C.id }).state.selection, { ids: [C.id], anchor: C.id }, 'outside, nothing current: itself');
  assert.deepEqual(transition(before, { kind: 'selectionRanged', id: STRANGER }), { state: before, effects: [] }, 'a stranger');
});

test('R31 allSelected and noneSelected: while selecting, every entry in the list\'s order, or none, the anchor kept; else nothing', () => {
  const before = selected(five(), { kind: 'selectionToggled', id: D.id });
  assert.deepEqual(transition(before, { kind: 'allSelected' }), { state: { ...before, selection: { ids: [A.id, B.id, C.id, D.id, E.id], anchor: D.id } }, effects: [] });
  assert.deepEqual(transition(before, { kind: 'noneSelected' }), { state: { ...before, selection: { ids: [], anchor: D.id } }, effects: [] });
  const outside = five();
  for (const kind of ['allSelected', 'noneSelected'] as const) assert.deepEqual(transition(outside, { kind }), { state: outside, effects: [] }, kind);
});

test('R32 selectionEnded: the selecting ends and the selection goes, whatever it held; outside it nothing', () => {
  for (const presses of [[], [{ kind: 'allSelected' }]] as const) {
    const before = selected(five(), ...presses);
    assert.deepEqual(transition(before, { kind: 'selectionEnded' }), { state: { ...before, selection: undefined }, effects: [] });
  }
  const outside = five();
  assert.deepEqual(transition(outside, { kind: 'selectionEnded' }), { state: outside, effects: [] });
});

test('R33 selectedRemoved: the selected entries leave as `removed` takes them, with its undo, and the selecting ends; none selected, nothing', () => {
  const playing = playingOn(A);
  const before = selected(playing, { kind: 'selectionToggled', id: A.id }, { kind: 'selectionToggled', id: C.id });
  const removal = transition({ ...before, selection: undefined }, { kind: 'removed', ids: [A.id, C.id] });
  assert.deepEqual(transition(before, { kind: 'selectedRemoved' }), removal, 'as removed, the selection ended');
  assert.deepEqual(removal.state.undo, { count: 2, before: before.playlist }, 'premise: the undo brings both back');
  assert.deepEqual(removal.effects, [PAUSE], 'premise: the playing song, removed, pauses');
  const none = selected(playing);
  assert.deepEqual(transition(none, { kind: 'selectedRemoved' }), { state: none, effects: [] }, 'none selected');
  assert.deepEqual(transition(playing, { kind: 'selectedRemoved' }), { state: playing, effects: [] }, 'not selecting');
});

test('R34 the selection keeps to the list: what leaves it leaves the selection, a move keeps its order, an emptied list ends it; nothing else changes it', async (t) => {
  await t.test('removed, undone and restored drop what the list lost, and an anchor that left', () => {
    const before = selected(five(), { kind: 'selectionToggled', id: B.id }, { kind: 'selectionToggled', id: D.id });
    assert.deepEqual(transition(before, { kind: 'removed', ids: [D.id] }).state.selection, { ids: [B.id], anchor: undefined }, 'removed: the anchor D with it');
    assert.deepEqual(transition(before, { kind: 'removed', ids: [C.id] }).state.selection, before.selection, 'another entry');
    const removedB = transition(listed([B, C]).state, { kind: 'removed', ids: [B.id] }).state;
    const added = selected(transition(removedB, { kind: 'added', entries: [A], seed: ADD_SEED }).state, { kind: 'allSelected' });
    assert.deepEqual(added.selection?.ids, [C.id, A.id], 'premise: C and A selected');
    assert.deepEqual(transition(added, { kind: 'undone' }).state.selection, { ids: [C.id], anchor: undefined }, 'the undo brings [B, C] back: A, the anchor, leaves');
    const saved = append(EMPTY_PLAYLIST, [D, E], ADD_SEED);
    assert.deepEqual(
      transition(before, { kind: 'restored', playlist: saved, at: 0, volume: 1, stereoSeparation: 100, interpolation: DEFAULT_INTERPOLATION, modFilter: DEFAULT_MOD_FILTER, playAs: DEFAULT_PLAY_AS, subsong: 0 }).state.selection,
      { ids: [D.id], anchor: D.id },
      'restored',
    );
  });

  await t.test("a move keeps the list's order, currentRemoved keeps remaining selections, and an emptied list ends the selecting", () => {
    const before = selected(five(), { kind: 'selectionToggled', id: B.id }, { kind: 'selectionToggled', id: D.id });
    assert.deepEqual(transition(before, { kind: 'moved', id: D.id, to: 0 }).state.selection, { ids: [D.id, B.id], anchor: D.id });
    assert.deepEqual(transition(before, { kind: 'currentRemoved' }).state.selection, { ids: [B.id, D.id], anchor: D.id }, 'currentRemoved keeps remaining selection');
    const single = selected(listed([A]).state, { kind: 'selectionToggled', id: A.id });
    assert.equal(transition(single, { kind: 'currentRemoved' }).state.selection, undefined, 'currentRemoved on last entry ends selection');
    const all = selected(five(), { kind: 'allSelected' });
    assert.equal(transition(all, { kind: 'removed', ids: [A.id, B.id, C.id, D.id, E.id] }).state.selection, undefined, 'every entry removed');
  });

  await t.test('an add, a play, an export and the engine leave it as it is', () => {
    const before = selected(playingOn(A), { kind: 'selectionToggled', id: B.id });
    const messages: readonly Message[] = [
      { kind: 'added', entries: [D], seed: ADD_SEED },
      { kind: 'inspected', id: B.id, playAs: DEFAULT_PLAY_AS, info: { kind: 'ready', title: 'Beta', channels: 6, seconds: 61 } },
      { kind: 'playToggled' },
      { kind: 'nextRequested' },
      { kind: 'chosen', id: C.id },
      { kind: 'exportOpened' },
      report(before, 'view', viewAt(12)),
    ];
    for (const message of messages) assert.equal(transition(before, message).state.selection, before.selection, message.kind);
  });
});

test('R35 exportOpened with songs selected: the dialog opens on them, in the list\'s order, whatever the player holds', () => {
  for (const make of [() => playingOn(A), idleWithList, loadingPlay, failedOnB]) {
    const base = make();
    const [first, , third] = base.playlist.entries;
    if (first === undefined || third === undefined) return assert.fail('premise: three entries or more');
    const before = selected(base, { kind: 'selectionToggled', id: third.id }, { kind: 'selectionToggled', id: first.id });
    assert.deepEqual(
      transition(before, { kind: 'exportOpened' }),
      { state: { ...before, export: { kind: 'choosing', subject: { from: 'selection', entries: [first.id, third.id] }, channels: 'all' } }, effects: [] },
      base.player.kind,
    );
  }
});

function threeSelected(): AppState {
  return selected(
    drive(
      playingOn(A),
      { kind: 'inspected', id: B.id, playAs: DEFAULT_PLAY_AS, info: { kind: 'ready', title: 'Beta', channels: 6, seconds: BETA_TIMELINE.seconds } },
      { kind: 'inspected', id: C.id, playAs: DEFAULT_PLAY_AS, info: { kind: 'ready', title: 'Gamma', channels: 2, seconds: GAMMA_TIMELINE.seconds } },
    ).state,
    { kind: 'allSelected' },
  );
}

test("R36 an export of several songs: the files read go to the worker in order, the missing left out; its place weighs each song by its length", () => {
  const read = reading(threeSelected(), 'wav');
  const job = jobOf(read);
  assert.deepEqual(read.export, { kind: 'reading', subject: { from: 'selection', entries: [A.id, B.id, C.id] }, channels: 'all', job, format: 'wav' }, 'premise: a read of A, B and C');
  const started = transition(read, filesFor(read, [B.id]));
  assert.deepEqual(started.effects, [
    { kind: 'exportStart', job, songs: [{ name: A.name, file: MODULE_FILE, muted: [], song: 0 }, { name: C.name, file: MODULE_FILE, muted: [], song: 0 }], format: 'wav', interpolation: 'linear', modFilter: 'off', playAs: 'tracker' },
  ]);
  const render = renderOf(started.state);
  assert.deepEqual([render.songs, render.missing, render.song, render.done], [[{ entry: A.id, weight: 125.5 }, { entry: C.id, weight: 9.5 }], [B.id], 0, 0]);
  const shares: readonly (readonly [number, number, number])[] = [[0, 0.5, 62.75 / 135], [1, 0, 125.5 / 135], [1, 0.5, 130.25 / 135], [1, 1, 1]];
  let state = started.state;
  for (const [song, done, share] of shares) {
    state = transition(state, { kind: 'exportProgress', job, song, done }).state;
    assert.ok(Math.abs(exportShare(renderOf(state)) - share) < 1e-12, `song ${song} at ${done}: ${exportShare(renderOf(state))}, not ${share}`);
  }
  const back = transition(state, { kind: 'exportProgress', job, song: 0, done: 1 });
  assert.deepEqual(back, { state, effects: [] }, 'an earlier song does not move the place back');
  const unmeasured = reading(selected(playingOn(A), { kind: 'allSelected' }), 'mp3');
  assert.deepEqual(renderOf(transition(unmeasured, filesFor(unmeasured, [])).state).songs.map((song) => song.weight), [125.5, 125.5, 125.5]);
  const none = reading(selected(idleWithList(), { kind: 'allSelected' }), 'ogg');
  assert.deepEqual(renderOf(transition(none, filesFor(none, [])).state).songs.map((song) => song.weight), [1, 1, 1]);
});

test('R37 an export of several songs saves one archive; those missing or unread are named by their files, in the list\'s order', () => {
  const read = reading(threeSelected(), 'flac');
  const job = jobOf(read);
  const rendered = transition(read, filesFor(read, [A.id])).state;
  assert.deepEqual(renderOf(rendered).songs.map((song) => song.entry), [B.id, C.id], 'premise: A missing, B and C rendered');
  assert.deepEqual(transition(rendered, { kind: 'exportDone', job, file: FILE, unread: [] }), {
    state: { ...rendered, export: CLOSED },
    effects: [{ kind: 'exportSave', file: FILE, name: ARCHIVE_NAME, songs: 3, unread: [A.name] }],
  });
  assert.deepEqual(transition(rendered, { kind: 'exportDone', job, file: FILE, unread: [1] }).effects, [{ kind: 'exportSave', file: FILE, name: ARCHIVE_NAME, songs: 3, unread: [A.name, C.name] }], 'C unread too');
  const whole = transition(read, filesFor(read, [])).state;
  assert.deepEqual(transition(whole, { kind: 'exportDone', job, file: FILE, unread: [0] }).effects, [{ kind: 'exportSave', file: FILE, name: ARCHIVE_NAME, songs: 3, unread: [A.name] }], 'A unread');
  const one = rendering(selected(threeSelected(), { kind: 'noneSelected' }, { kind: 'selectionToggled', id: B.id }), 'ogg');
  assert.deepEqual(transition(one, { kind: 'exportDone', job: jobOf(one), file: FILE, unread: [] }).effects, [{ kind: 'exportSave', file: FILE, name: 'Beta.ogg', songs: 1, unread: [] }]);
});

test('R47 an export of the song on screen renders the song of its file that plays, and names a later one so; a selection renders first songs', () => {
  const third = answer(transition(listed([A, B, C]).state, { kind: 'chosen', id: A.id }), readable(ALPHA, ALPHA_TIMELINE, 3, 0)).state;
  const later = answerLoad(transition(third, { kind: 'subsongChosen', subsong: 2 }).state, third.loads + 1, readable(GAMMA, GAMMA_TIMELINE, 3, 2)).state;
  assert.deepEqual([songOf(later).subsong, songOf(later).module.title], [2, GAMMA.title], 'premise: the file\'s third song is on screen');
  const opened = choosing(later);
  assert.deepEqual(opened.export.kind === 'choosing' ? opened.export.subject : undefined, { from: 'screen', entries: [A.id], muted: [], subsong: 2 });
  assert.deepEqual(subjectNames(opened.playlist, { from: 'screen', entries: [A.id], muted: [], subsong: 2 }), [{ title: GAMMA.title, file: A.name, subsong: 2 }]);
  const read = reading(later, 'wav');
  const started = transition(read, filesFor(read, []));
  assert.deepEqual(started.effects, [{ kind: 'exportStart', job: jobOf(read), songs: [{ name: A.name, file: MODULE_FILE, muted: [], song: 2 }], format: 'wav', interpolation: 'linear', modFilter: 'off', playAs: 'tracker' }]);
  assert.deepEqual(
    transition(started.state, { kind: 'exportDone', job: jobOf(read), file: FILE, unread: [] }).effects,
    [{ kind: 'exportSave', file: FILE, name: `${GAMMA.title} (song 3).wav`, songs: 1, unread: [] }],
  );
  const chosen = rendering(selected(later, { kind: 'selectionToggled', id: A.id }), 'ogg');
  const job = jobOf(chosen);
  assert.deepEqual(renderOf(chosen).subject, { from: 'selection', entries: [A.id] });
  assert.deepEqual(transition(chosen, { kind: 'exportDone', job, file: FILE, unread: [] }).effects, [{ kind: 'exportSave', file: FILE, name: `${GAMMA.title}.ogg`, songs: 1, unread: [] }]);
});

function mutes(...changes: readonly (readonly [number, boolean])[]): readonly Effect[] {
  return changes.map(([channel, muted]) => post({ kind: 'mute', channel, muted }));
}

function toggled(state: AppState, ...channels: readonly number[]): AppState {
  return drive(state, ...channels.map((channel): Message => ({ kind: 'channelToggled', channel }))).state;
}

function soloOf(state: AppState, channel: number): Step {
  return transition(state, { kind: 'channelSoloed', channel });
}

function engineAfter(muted: readonly number[], effects: readonly Effect[]): readonly number[] {
  const held = new Set(muted);
  for (const effect of effects) {
    if (effect.kind !== 'post' || effect.message.kind !== 'mute') continue;
    if (effect.message.muted) held.add(effect.message.channel);
    else held.delete(effect.message.channel);
  }
  return [...held].toSorted((first, second) => first - second);
}

test('R38 channelSoloed with no solo: the channel is heard alone, every other muted, the mutes before kept; a post per change', async (t) => {
  await t.test('a muted channel soloed on a song of 4 channels with 1 and 3 muted', () => {
    const before = toggled(playingOn(A), 1, 3);
    assert.deepEqual(songOf(before).muted, [1, 3], 'premise: 1 and 3 are muted');
    const step = soloOf(before, 1);
    assert.deepEqual(step.state, withSong(before, { muted: [0, 2, 3], solo: { channel: 1, mutedBefore: [1, 3] } }));
    assert.deepEqual(step.effects, mutes([0, true], [1, false], [2, true]));
  });

  await t.test('in every transport, from no mutes: nothing but the mutes and the solo changes', () => {
    for (const transport of TRANSPORTS) {
      const before = READY[transport]();
      const step = soloOf(before, 2);
      assert.deepEqual(step.state, withSong(before, { muted: [0, 1, 3], solo: { channel: 2, mutedBefore: [] } }), transport);
      assert.deepEqual(step.effects, mutes([0, true], [1, true], [3, true]), transport);
    }
  });
});

test('R39 channelSoloed on the soloed channel ends the solo: the mutes from before come back, posted back to the engine', async (t) => {
  await t.test('soloing 1 and then 1 again on a song with 1 and 3 muted', () => {
    const before = toggled(playingOn(A), 1, 3);
    const soloing = soloOf(before, 1);
    const ending = soloOf(soloing.state, 1);
    assert.deepEqual(ending.state, before, 'the state before the solo, exactly');
    assert.deepEqual(ending.effects, mutes([0, false], [1, true], [2, false]));
  });

  await t.test(`a solo and its end leave the state and the engine as they were, from any mutes (seed ${SEED})`, () => {
    const start = playingOn(B);
    fc.assert(
      fc.property(fc.array(fc.nat({ max: ALPHA.channels - 1 }), { maxLength: 8 }), fc.nat({ max: ALPHA.channels - 1 }), (toggles, channel) => {
        const before = toggled(start, ...toggles);
        const soloing = soloOf(before, channel);
        assert.ok(songOf(soloing.state).solo !== undefined, 'premise: the channel is soloed');
        const ending = soloOf(soloing.state, channel);
        assert.deepEqual(ending.state, before);
        assert.deepEqual(engineAfter(engineAfter(songOf(before).muted, soloing.effects), ending.effects), songOf(before).muted);
      }),
      PROPERTY_RUNS,
    );
  });
});

test('R40 channelSoloed on another channel while one is soloed moves the solo; its end restores the mutes from before the first', () => {
  const before = toggled(playingOn(A), 3);
  const first = soloOf(before, 0);
  const moved = soloOf(first.state, 2);
  assert.deepEqual(moved.state, withSong(before, { muted: [0, 1, 3], solo: { channel: 2, mutedBefore: [3] } }));
  assert.deepEqual(moved.effects, mutes([0, true], [2, false]));
  const ended = soloOf(moved.state, 2);
  assert.deepEqual(ended.state, before);
  assert.deepEqual(ended.effects, mutes([0, false], [1, false]));
});

test('R41 toggles during a solo keep it, and its end lets them go; a double-click (toggle, toggle, solo) lands as the solo alone', async (t) => {
  await t.test('unmuting another channel and muting the soloed one, then ending the solo', () => {
    const before = toggled(playingOn(A), 3);
    const soloing = soloOf(before, 1).state;
    const during = toggled(soloing, 2, 1);
    assert.deepEqual(during, withSong(before, { muted: [0, 1, 3], solo: { channel: 1, mutedBefore: [3] } }), 'the toggles changed the mutes, not the solo');
    const ended = soloOf(during, 1);
    assert.deepEqual(ended.state, before);
    assert.deepEqual(ended.effects, mutes([0, false], [1, false]));
  });

  await t.test("the page's double-click toggles the lane twice before its solo: the same as the solo alone, both ways", () => {
    const before = toggled(playingOn(A), 3);
    const doubleClick = (state: AppState, channel: number): AppState => drive(state, { kind: 'channelToggled', channel }, { kind: 'channelToggled', channel }, { kind: 'channelSoloed', channel }).state;
    const soloing = soloOf(before, 1).state;
    assert.deepEqual(doubleClick(before, 1), soloing, 'a double-click solos');
    assert.deepEqual(doubleClick(soloing, 1), before, 'a double-click on the soloed lane ends the solo');
    assert.deepEqual(doubleClick(soloing, 2), soloOf(soloing, 2).state, 'a double-click on another lane moves the solo');
  });
});

test(`R42 a channel the song lacks, or no ready song, changes nothing; a solo ends with its song (seed ${SEED})`, async (t) => {
  await t.test('channels outside the song, and players without a song', () => {
    const soloing = soloOf(toggled(playingOn(A), 3), 1).state;
    for (const channel of [4, 5, -1, 1.5, 99, Number.NaN]) {
      assert.deepEqual(soloOf(soloing, channel), { state: soloing, effects: [] }, `channel ${channel}`);
    }
    for (const without of [INITIAL, loadingCue(), loadingPlay(), failedOnB(), idleWithList()]) {
      assert.deepEqual(soloOf(without, 0), { state: without, effects: [] }, `no song (${without.player.kind})`);
    }
  });

  await t.test('the next song starts with nothing muted and no solo', () => {
    const soloing = soloOf(toggled(playingOn(A), 3), 1).state;
    const next = answer(transition(soloing, { kind: 'chosen', id: B.id }), readable(BETA, BETA_TIMELINE)).state;
    assert.deepEqual([songOf(next).entry, songOf(next).muted, songOf(next).solo], [B.id, [], undefined]);
  });

  await t.test('random toggles and solos agree with a model of the rules, and the engine is told every change', () => {
    const start = playingOn(A);
    const presses = fc.array(fc.record({ solo: fc.boolean(), channel: fc.oneof(fc.integer({ min: -2, max: 6 }), fc.constant(2.5)) }, { noNullPrototype: true }), { maxLength: 40 });
    fc.assert(
      fc.property(presses, (sequence) => {
        let state = start;
        let model: { muted: readonly number[]; solo: { readonly channel: number; readonly mutedBefore: readonly number[] } | undefined } = { muted: [], solo: undefined };
        for (const { solo, channel } of sequence) {
          const step = transition(state, { kind: solo ? 'channelSoloed' : 'channelToggled', channel });
          if (Number.isInteger(channel) && channel >= 0 && channel < ALPHA.channels) {
            const everyOther = [0, 1, 2, 3].filter((other) => other !== channel);
            if (!solo) {
              const muted = model.muted.includes(channel) ? model.muted.filter((other) => other !== channel) : [...model.muted, channel].toSorted((a, b) => a - b);
              model = { muted, solo: model.solo };
            } else if (model.solo?.channel === channel) model = { muted: model.solo.mutedBefore, solo: undefined };
            else model = { muted: everyOther, solo: { channel, mutedBefore: model.solo?.mutedBefore ?? model.muted } };
          }
          assert.deepEqual({ muted: songOf(step.state).muted, solo: songOf(step.state).solo }, model);
          assert.deepEqual(engineAfter(songOf(state).muted, step.effects), model.muted, 'the engine ends where the state does');
          state = step.state;
        }
      }),
      PROPERTY_RUNS,
    );
  });
});

test('R43 exportChannelsSet & muted-channel snapshot: screen export snapshots mutes, preserves choice across cancel, refuses selection or 0 mutes, and crosses removal/undo seams', async (t) => {
  await t.test('snapshot on exportOpened, cancel round-trip, and worker forwarding', () => {
    const withMute = toggled(playingOn(A), 0);
    const opened = choosing(withMute);
    const subject: ExportSubject = { from: 'screen', entries: [A.id], muted: [0], subsong: 0 };
    assert.deepEqual(opened.export, { kind: 'choosing', subject, channels: 'all' });

    const unmutedChoice = transition(opened, { kind: 'exportChannelsSet', channels: 'unmuted' });
    assert.deepEqual(unmutedChoice, { state: { ...opened, export: { kind: 'choosing', subject, channels: 'unmuted' } }, effects: [] });
    assert.deepEqual(transition(unmutedChoice.state, { kind: 'exportChannelsSet', channels: 'unmuted' }), { state: unmutedChoice.state, effects: [] });

    const readWav = transition(unmutedChoice.state, { kind: 'exportChosen', format: 'wav' }).state;
    assert.deepEqual(readWav.export, { kind: 'reading', subject, channels: 'unmuted', job: 1, format: 'wav' });
    const canceledRead = transition(readWav, { kind: 'exportCanceled' }).state;
    assert.deepEqual(canceledRead.export, { kind: 'choosing', subject, channels: 'unmuted' });

    const readFlac = transition(canceledRead, { kind: 'exportChosen', format: 'flac' }).state;
    const startedFlac = transition(readFlac, filesFor(readFlac, []));
    assert.deepEqual(startedFlac.effects, [{ kind: 'exportStart', job: 2, songs: [{ name: A.name, file: MODULE_FILE, muted: [0], song: 0 }], format: 'flac', interpolation: 'linear', modFilter: 'off', playAs: 'tracker' }]);

    const canceledRender = transition(startedFlac.state, { kind: 'exportCanceled' });
    assert.deepEqual(canceledRender, { state: { ...startedFlac.state, export: { kind: 'choosing', subject, channels: 'unmuted' } }, effects: [CANCEL] });
    const allChoice = transition(canceledRender.state, { kind: 'exportChannelsSet', channels: 'all' }).state;
    const readOgg = transition(allChoice, { kind: 'exportChosen', format: 'ogg' }).state;
    const startedOgg = transition(readOgg, filesFor(readOgg, []));
    assert.deepEqual(startedOgg.effects, [{ kind: 'exportStart', job: 3, songs: [{ name: A.name, file: MODULE_FILE, muted: [], song: 0 }], format: 'ogg', interpolation: 'linear', modFilter: 'off', playAs: 'tracker' }]);
  });

  await t.test('refused when no channels are muted, on a selection export, or outside choosing', () => {
    const noMutes = choosing(playingOn(A));
    assert.deepEqual(transition(noMutes, { kind: 'exportChannelsSet', channels: 'unmuted' }), { state: noMutes, effects: [] });

    const mutedSelection = choosing(selected(toggled(playingOn(A), 0), { kind: 'selectionToggled', id: A.id }, { kind: 'selectionToggled', id: B.id }));
    assert.deepEqual(transition(mutedSelection, { kind: 'exportChannelsSet', channels: 'unmuted' }), { state: mutedSelection, effects: [] });

    const mutedBase = toggled(playingOn(A), 1);
    const read = transition(transition(choosing(mutedBase), { kind: 'exportChannelsSet', channels: 'unmuted' }).state, { kind: 'exportChosen', format: 'wav' }).state;
    const rendered = transition(read, filesFor(read, [])).state;
    const failed = failedExport(rendered, { kind: 'stopped' });
    for (const outside of [mutedBase, read, rendered, failed]) {
      for (const channels of ['all', 'unmuted'] as const satisfies readonly ExportChannels[]) {
        assert.deepEqual(transition(outside, { kind: 'exportChannelsSet', channels }), { state: outside, effects: [] }, `${outside.export.kind}: ${channels}`);
      }
    }
  });

  await t.test('live channelToggled after exportOpened updates the player without mutating the open export snapshot', () => {
    const opened = transition(choosing(toggled(playingOn(A), 0)), { kind: 'exportChannelsSet', channels: 'unmuted' }).state;
    const toggledLive = transition(opened, { kind: 'channelToggled', channel: 2 });
    assert.deepEqual(songOf(toggledLive.state).muted, [0, 2]);
    assert.equal(toggledLive.state.export, opened.export, 'snapshot stays [0]');
  });

  await t.test('two-way seam crossing: selection removal + undo <-> current removal + undo in both orders', () => {
    const base = playingOn(A);
    const afterSelectThenCurrent = drive(
      base,
      { kind: 'selectionStarted' },
      { kind: 'selectionToggled', id: B.id },
      { kind: 'selectedRemoved' },
      { kind: 'undone' },
      { kind: 'currentRemoved' },
      { kind: 'undone' },
    ).state;
    assert.deepEqual(afterSelectThenCurrent.playlist, base.playlist);
    assert.equal(loadingOf(afterSelectThenCurrent).entry, A.id);

    const afterCurrentThenSelect = drive(
      base,
      { kind: 'currentRemoved' },
      { kind: 'undone' },
      { kind: 'selectionStarted' },
      { kind: 'selectionToggled', id: C.id },
      { kind: 'selectedRemoved' },
      { kind: 'undone' },
    ).state;
    assert.deepEqual(afterCurrentThenSelect.playlist, base.playlist);
    assert.equal(loadingOf(afterCurrentThenSelect).entry, A.id);
  });
});

type LoadPick = { readonly kind: 'current' } | { readonly kind: 'stale'; readonly back: number };

type Resolved =
  | { readonly kind: 'added'; readonly count: number; readonly seed: number }
  | { readonly kind: 'inspected'; readonly pick: number; readonly playAs: PlayAs; readonly info: number }
  | { readonly kind: 'removed'; readonly picks: readonly number[]; readonly stranger: boolean }
  | { readonly kind: 'moved'; readonly pick: number; readonly to: number }
  | { readonly kind: 'chosen'; readonly pick: number; readonly stranger: boolean }
  | { readonly kind: 'cued'; readonly pick: number; readonly stranger: boolean }
  | { readonly kind: 'fileRead'; readonly load: LoadPick }
  | { readonly kind: 'read'; readonly load: LoadPick; readonly outcome: number }
  | { readonly kind: 'audio'; readonly report: FromEngine['kind']; readonly load: LoadPick; readonly seconds: number }
  | { readonly kind: 'audioFailed'; readonly error: number }
  | {
      readonly kind: 'restored';
      readonly count: number;
      readonly current: number | undefined;
      readonly repeat: Repeat;
      readonly shuffle: boolean;
      readonly seed: number;
      readonly at: number;
      readonly volume: number;
      readonly stereoSeparation: number;
      readonly interpolation: InterpolationMode;
      readonly modFilter: ModFilter;
      readonly playAs: PlayAs;
      readonly subsong: number;
    }
  | { readonly kind: 'exportFilesRead'; readonly job: JobPick; readonly found: number }
  | { readonly kind: 'exportProgress'; readonly job: JobPick; readonly song: number; readonly done: number }
  | { readonly kind: 'exportDone'; readonly job: JobPick; readonly unread: readonly number[] }
  | { readonly kind: 'exportFailed'; readonly job: JobPick; readonly reason: number }
  | { readonly kind: 'selectionToggled'; readonly pick: number; readonly stranger: boolean }
  | { readonly kind: 'selectionRanged'; readonly pick: number; readonly stranger: boolean }
  | { readonly kind: 'channelSoloed'; readonly channel: number; readonly again: boolean };

type Command = Resolved | Exclude<Message, { readonly kind: Resolved['kind'] }>;

type JobPick = LoadPick;

const OUTCOMES: readonly SongOutcome[] = [
  readable(ALPHA, ALPHA_TIMELINE),
  readable(BETA, BETA_TIMELINE, 3),
  readable(GAMMA, GAMMA_TIMELINE),
  UNREADABLE_OUTCOME,
];
const INFOS: readonly EntryInfo[] = [PENDING, { kind: 'ready', title: 'Known', channels: 8, seconds: 90 }, { kind: 'failed', failure: UNREADABLE }];

// fast-check 4 can emit null-prototype records, which deepStrictEqual rejects against literals.
const PLAIN = { noNullPrototype: true } as const;
const seeds = fc.integer();
const rarely = fc.oneof({ weight: 5, arbitrary: fc.constant(false) }, { weight: 1, arbitrary: fc.constant(true) });
const loadPicks: fc.Arbitrary<LoadPick> = fc.oneof(
  { weight: 3, arbitrary: fc.constant({ kind: 'current' }) },
  { weight: 1, arbitrary: fc.record({ kind: fc.constant('stale'), back: fc.nat({ max: 3 }) }, PLAIN) },
);

const jobPicks: fc.Arbitrary<JobPick> = fc.oneof(
  { weight: 7, arbitrary: fc.constant({ kind: 'current' }) },
  { weight: 1, arbitrary: fc.record({ kind: fc.constant('stale'), back: fc.nat({ max: 3 }) }, PLAIN) },
);

interface Weighted<T> {
  readonly weight: number;
  readonly arbitrary: fc.Arbitrary<T>;
}

const COMMANDS: { readonly [K in Message['kind']]: Weighted<Extract<Command, { readonly kind: K }>> } = {
  added: { weight: 4, arbitrary: fc.record({ kind: fc.constant('added'), count: fc.nat({ max: 3 }), seed: seeds }, PLAIN) },
  inspected: {
    weight: 1,
    arbitrary: fc.record({ kind: fc.constant('inspected'), pick: fc.nat(), playAs: fc.constantFrom(...PLAY_AS_MODES), info: fc.nat() }, PLAIN),
  },
  removed: {
    weight: 2,
    arbitrary: fc.record({ kind: fc.constant('removed'), picks: fc.array(fc.nat(), { maxLength: 3 }), stranger: rarely }, PLAIN),
  },
  currentRemoved: { weight: 1, arbitrary: fc.constant({ kind: 'currentRemoved' }) },
  moved: { weight: 1, arbitrary: fc.record({ kind: fc.constant('moved'), pick: fc.nat(), to: fc.integer({ min: -2, max: 8 }) }, PLAIN) },
  undone: { weight: 2, arbitrary: fc.constant({ kind: 'undone' }) },
  repeatSet: { weight: 1, arbitrary: fc.record({ kind: fc.constant('repeatSet'), repeat: fc.constantFrom(...REPEATS) }, PLAIN) },
  shuffleSet: { weight: 1, arbitrary: fc.record({ kind: fc.constant('shuffleSet'), on: fc.boolean(), seed: seeds }, PLAIN) },
  chosen: { weight: 4, arbitrary: fc.record({ kind: fc.constant('chosen'), pick: fc.nat(), stranger: rarely }, PLAIN) },
  cued: { weight: 2, arbitrary: fc.record({ kind: fc.constant('cued'), pick: fc.nat(), stranger: rarely }, PLAIN) },
  fileRead: { weight: 7, arbitrary: fc.record({ kind: fc.constant('fileRead'), load: loadPicks }, PLAIN) },
  read: { weight: 7, arbitrary: fc.record({ kind: fc.constant('read'), load: loadPicks, outcome: fc.nat({ max: OUTCOMES.length - 1 }) }, PLAIN) },
  playToggled: { weight: 3, arbitrary: fc.constant({ kind: 'playToggled' }) },
  playRequested: { weight: 2, arbitrary: fc.constant({ kind: 'playRequested' }) },
  pauseRequested: { weight: 2, arbitrary: fc.constant({ kind: 'pauseRequested' }) },
  stopRequested: { weight: 1, arbitrary: fc.constant({ kind: 'stopRequested' }) },
  nextRequested: { weight: 2, arbitrary: fc.constant({ kind: 'nextRequested' }) },
  previousRequested: { weight: 2, arbitrary: fc.constant({ kind: 'previousRequested' }) },
  seekRequested: { weight: 2, arbitrary: fc.record({ kind: fc.constant('seekRequested'), seconds: doubles(-20, 160) }, PLAIN) },
  seekedBy: { weight: 2, arbitrary: fc.record({ kind: fc.constant('seekedBy'), seconds: doubles(-60, 60) }, PLAIN) },
  orderChosen: { weight: 2, arbitrary: fc.record({ kind: fc.constant('orderChosen'), order: fc.integer({ min: -2, max: 6 }) }, PLAIN) },
  subsongChosen: {
    weight: 2,
    arbitrary: fc.record({ kind: fc.constant('subsongChosen'), subsong: fc.oneof({ weight: 6, arbitrary: fc.integer({ min: -1, max: 3 }) }, { weight: 1, arbitrary: fc.constant(1.5) }) }, PLAIN),
  },
  channelToggled: {
    weight: 2,
    arbitrary: fc.record(
      { kind: fc.constant('channelToggled'), channel: fc.oneof({ weight: 5, arbitrary: fc.integer({ min: -1, max: 6 }) }, { weight: 1, arbitrary: fc.constant(1.5) }) },
      PLAIN,
    ),
  },
  channelSoloed: {
    weight: 2,
    arbitrary: fc.record(
      {
        kind: fc.constant('channelSoloed'),
        channel: fc.oneof({ weight: 5, arbitrary: fc.integer({ min: -1, max: 6 }) }, { weight: 1, arbitrary: fc.constant(1.5) }),
        again: fc.boolean(),
      },
      PLAIN,
    ),
  },
  volumeSet: { weight: 1, arbitrary: fc.record({ kind: fc.constant('volumeSet'), volume: doubles(-0.5, 1.5) }, PLAIN) },
  audio: {
    weight: 7,
    arbitrary: fc.record(
      {
        kind: fc.constant('audio'),
        report: fc.oneof(
          { weight: 15, arbitrary: fc.constantFrom<'loaded' | 'view' | 'ended'>('loaded', 'view', 'ended') },
          { weight: 1, arbitrary: fc.constant<'refused'>('refused') },
        ),
        load: loadPicks,
        seconds: doubles(0, 130),
      },
      PLAIN,
    ),
  },
  audioFailed: { weight: 1, arbitrary: fc.record({ kind: fc.constant('audioFailed'), error: fc.nat({ max: EVERY_AUDIO_ERROR.length - 1 }) }, PLAIN) },
  restored: {
    weight: 1,
    arbitrary: fc.record(
      {
        kind: fc.constant('restored'),
        count: fc.nat({ max: 4 }),
        current: fc.option(fc.nat(), { nil: undefined }),
        repeat: fc.constantFrom(...REPEATS),
        shuffle: fc.boolean(),
        seed: seeds,
        at: doubles(0, 200),
        volume: doubles(-0.5, 1.5),
        stereoSeparation: doubles(-50, 250),
        interpolation: fc.constantFrom(...INTERPOLATION_MODES),
        modFilter: fc.constantFrom(...MOD_FILTERS),
        playAs: fc.constantFrom(...PLAY_AS_MODES),
        subsong: fc.nat({ max: 3 }),
      },
      PLAIN,
    ),
  },
  stereoSeparationSet: { weight: 2, arbitrary: fc.record({ kind: fc.constant('stereoSeparationSet'), percent: doubles(-50, 250) }, PLAIN) },
  interpolationSet: { weight: 1, arbitrary: fc.record({ kind: fc.constant('interpolationSet'), mode: fc.constantFrom(...INTERPOLATION_MODES) }, PLAIN) },
  modFilterSet: { weight: 1, arbitrary: fc.record({ kind: fc.constant('modFilterSet'), model: fc.constantFrom(...MOD_FILTERS) }, PLAIN) },
  playAsSet: { weight: 1, arbitrary: fc.record({ kind: fc.constant('playAsSet'), mode: fc.constantFrom(...PLAY_AS_MODES) }, PLAIN) },
  exportOpened: { weight: 4, arbitrary: fc.constant({ kind: 'exportOpened' }) },
  exportChannelsSet: {
    weight: 4,
    arbitrary: fc.record({ kind: fc.constant('exportChannelsSet'), channels: fc.constantFrom('all', 'unmuted') }, PLAIN),
  },
  exportChosen: { weight: 4, arbitrary: fc.record({ kind: fc.constant('exportChosen'), format: fc.constantFrom(...FORMATS) }, PLAIN) },
  exportFilesRead: {
    weight: 8,
    arbitrary: fc.record({ kind: fc.constant('exportFilesRead'), job: jobPicks, found: fc.oneof({ weight: 3, arbitrary: fc.constant(-1) }, { weight: 1, arbitrary: fc.nat() }) }, PLAIN),
  },
  exportProgress: {
    weight: 4,
    arbitrary: fc.record({ kind: fc.constant('exportProgress'), job: jobPicks, song: fc.nat(), done: evenly(-0.2, 1.2) }, PLAIN),
  },
  exportDone: {
    weight: 5,
    arbitrary: fc.record({ kind: fc.constant('exportDone'), job: jobPicks, unread: fc.array(fc.nat(), { maxLength: 2 }) }, PLAIN),
  },
  exportFailed: {
    weight: 1,
    arbitrary: fc.record({ kind: fc.constant('exportFailed'), job: jobPicks, reason: fc.nat({ max: EXPORT_FAILURES.length - 1 }) }, PLAIN),
  },
  exportCanceled: { weight: 2, arbitrary: fc.constant({ kind: 'exportCanceled' }) },
  selectionStarted: { weight: 2, arbitrary: fc.constant({ kind: 'selectionStarted' }) },
  selectionToggled: { weight: 4, arbitrary: fc.record({ kind: fc.constant('selectionToggled'), pick: fc.nat(), stranger: rarely }, PLAIN) },
  selectionRanged: { weight: 2, arbitrary: fc.record({ kind: fc.constant('selectionRanged'), pick: fc.nat(), stranger: rarely }, PLAIN) },
  allSelected: { weight: 2, arbitrary: fc.constant({ kind: 'allSelected' }) },
  noneSelected: { weight: 1, arbitrary: fc.constant({ kind: 'noneSelected' }) },
  selectionEnded: { weight: 1, arbitrary: fc.constant({ kind: 'selectionEnded' }) },
  selectedRemoved: { weight: 1, arbitrary: fc.constant({ kind: 'selectedRemoved' }) },
};
const commands: fc.Arbitrary<Command> = fc.oneof(...Object.values(COMMANDS));

interface Walk {
  readonly state: AppState;
  readonly minted: number;
  readonly loads: readonly number[];
  readonly jobs: readonly number[];
}

function pickFrom<T>(items: readonly T[], pick: number): T {
  const item = items[pick % items.length];
  if (item === undefined) return assert.fail('the walk picked from an empty list');
  return item;
}

function entryNamed(walk: Walk, pick: number, stranger: boolean): EntryId {
  const { entries } = walk.state.playlist;
  if (stranger || entries.length === 0) return entryId(1_000_000 + pick);
  return pickFrom(entries, pick).id;
}

function mint(walk: Walk, count: number, info: (offset: number) => EntryInfo): readonly Entry[] {
  return Array.from({ length: count }, (_, offset) => entryOf(walk.minted + 1 + offset, info(offset)));
}

function currentLoad(player: Player): number | undefined {
  switch (player.kind) {
    case 'idle':
    case 'failed':
      return undefined;
    case 'loading':
      return player.load;
    case 'ready':
      return player.song.load;
    default:
      return unreachable(player);
  }
}

function loadNamed(walk: Walk, pick: LoadPick, receiver: 'read' | 'audio'): number {
  const { player } = walk.state;
  const current = currentLoad(player);
  const answers =
    receiver === 'read'
      ? player.kind === 'loading'
      : player.kind === 'ready' || (player.kind === 'loading' && player.sentMode !== undefined);
  if (pick.kind === 'current' && answers && current !== undefined) return current;
  const back = pick.kind === 'stale' ? pick.back : 0;
  const past = walk.loads.filter((load) => load !== current);
  return past[past.length - 1 - back] ?? Math.max(walk.state.loads, ...walk.loads) + 1 + back;
}

function savedList(walk: Walk, command: Extract<Command, { readonly kind: 'restored' }>): Playlist {
  const entries = mint(walk, command.count, (offset) => pickFrom(INFOS, offset));
  const appended = append(EMPTY_PLAYLIST, entries, command.seed);
  const chosen = command.current === undefined || entries.length === 0 ? appended : select(appended, pickFrom(entries, command.current).id);
  return withShuffle(withRepeat(chosen, command.repeat), command.shuffle, command.seed);
}

function filesNamed(walk: Walk, job: number, found: number): readonly (Blob | undefined)[] {
  const exporting = walk.state.export;
  const songs = exporting.kind === 'reading' && exporting.job === job ? exporting.subject.entries.length : 1;
  return Array.from({ length: songs }, (_, song) => ((found >>> song) & 1) === 1 ? MODULE_FILE : undefined);
}

function unreadNamed(walk: Walk, job: number, picks: readonly number[]): readonly number[] {
  const exporting = walk.state.export;
  if (exporting.kind !== 'rendering' || exporting.job !== job) return picks;
  const songs = exporting.songs.length;
  const unread = [...new Set(picks.map((pick) => pick % songs))].toSorted((a, b) => a - b);
  return unread.length === songs ? unread.slice(1) : unread;
}

function messageOf(walk: Walk, command: Command): Message {
  switch (command.kind) {
    case 'added':
      return { kind: 'added', entries: mint(walk, command.count, () => PENDING), seed: command.seed };
    case 'inspected':
      return { kind: 'inspected', id: entryNamed(walk, command.pick, false), playAs: command.playAs, info: pickFrom(INFOS, command.info) };
    case 'removed': {
      const stranger = command.stranger ? [entryNamed(walk, 0, true)] : [];
      return { kind: 'removed', ids: [...command.picks.map((pick) => entryNamed(walk, pick, false)), ...stranger] };
    }
    case 'moved':
      return { kind: 'moved', id: entryNamed(walk, command.pick, false), to: command.to };
    case 'chosen':
      return { kind: 'chosen', id: entryNamed(walk, command.pick, command.stranger) };
    case 'cued':
      return { kind: 'cued', id: entryNamed(walk, command.pick, command.stranger) };
    case 'fileRead':
      return { kind: 'fileRead', load: loadNamed(walk, command.load, 'read'), bytes: BYTES };
    case 'read': {
      const outcome = pickFrom(OUTCOMES, command.outcome);
      const player = walk.state.player;
      const asked = player.kind === 'loading' ? player.subsong : 0;
      const measured = outcome.ok ? ok({ ...outcome.value, subsong: asked < outcome.value.subsongs ? asked : 0 }) : outcome;
      return { kind: 'read', load: loadNamed(walk, command.load, 'read'), outcome: measured };
    }
    case 'audio':
      return { kind: 'audio', message: engineReport(command.report, loadNamed(walk, command.load, 'audio'), viewAt(command.seconds)) };
    case 'audioFailed':
      return { kind: 'audioFailed', error: pickFrom(EVERY_AUDIO_ERROR, command.error) };
    case 'restored':
      return {
        kind: 'restored',
        playlist: savedList(walk, command),
        at: command.at,
        volume: command.volume,
        stereoSeparation: command.stereoSeparation,
        interpolation: command.interpolation,
        modFilter: command.modFilter,
        playAs: command.playAs,
        subsong: command.subsong,
      };
    case 'exportFilesRead': {
      const job = jobNamed(walk, command.job, 'reading');
      return { kind: 'exportFilesRead', job, files: filesNamed(walk, job, command.found) };
    }
    case 'exportProgress': {
      const job = jobNamed(walk, command.job, 'rendering');
      const exporting = walk.state.export;
      const songs = exporting.kind === 'rendering' && exporting.job === job ? exporting.songs.length : 1;
      return { kind: 'exportProgress', job, song: command.song % songs, done: command.done };
    }
    case 'exportDone': {
      const job = jobNamed(walk, command.job, 'rendering');
      return { kind: 'exportDone', job, file: FILE, unread: unreadNamed(walk, job, command.unread) };
    }
    case 'exportFailed':
      return { kind: 'exportFailed', job: jobNamed(walk, command.job, 'rendering'), reason: pickFrom(EXPORT_FAILURES, command.reason) };
    case 'selectionToggled':
      return { kind: 'selectionToggled', id: entryNamed(walk, command.pick, command.stranger) };
    case 'selectionRanged':
      return { kind: 'selectionRanged', id: entryNamed(walk, command.pick, command.stranger) };
    case 'channelSoloed': {
      const { player } = walk.state;
      const soloed = player.kind === 'ready' ? player.song.solo?.channel : undefined;
      return { kind: 'channelSoloed', channel: command.again ? (soloed ?? command.channel) : command.channel };
    }
    case 'exportOpened':
    case 'exportChannelsSet':
    case 'exportChosen':
    case 'exportCanceled':
    case 'selectionStarted':
    case 'allSelected':
    case 'noneSelected':
    case 'selectionEnded':
    case 'selectedRemoved':
    case 'currentRemoved':
    case 'undone':
    case 'repeatSet':
    case 'shuffleSet':
    case 'playToggled':
    case 'playRequested':
    case 'pauseRequested':
    case 'stopRequested':
    case 'nextRequested':
    case 'previousRequested':
    case 'seekRequested':
    case 'seekedBy':
    case 'orderChosen':
    case 'subsongChosen':
    case 'channelToggled':
    case 'volumeSet':
    case 'stereoSeparationSet':
    case 'interpolationSet':
    case 'modFilterSet':
    case 'playAsSet':
      return command;
    default:
      return unreachable(command);
  }
}

function mintedBy(command: Command): number {
  return command.kind === 'added' || command.kind === 'restored' ? command.count : 0;
}

function heldEntry(player: Player): EntryId | undefined {
  return player.kind === 'idle' ? undefined : player.kind === 'ready' ? player.song.entry : player.entry;
}

function jobIn(exporting: Export, kind: 'reading' | 'rendering'): number | undefined {
  return exporting.kind === kind ? exporting.job : undefined;
}

function jobNamed(walk: Walk, pick: JobPick, receiver: 'reading' | 'rendering'): number {
  const current = jobIn(walk.state.export, receiver);
  if (pick.kind === 'current' && current !== undefined) return current;
  const back = pick.kind === 'stale' ? pick.back : 0;
  const past = walk.jobs.filter((job) => job !== current);
  return past[past.length - 1 - back] ?? Math.max(walk.state.exports, ...walk.jobs) + 1 + back;
}

function isExportReply(message: Message): message is ExportReply {
  return message.kind === 'exportProgress' || message.kind === 'exportDone' || message.kind === 'exportFailed';
}

function isStale(state: AppState, message: Message): boolean {
  const current = currentLoad(state.player);
  if (message.kind === 'fileRead' || message.kind === 'read') return message.load !== current;
  if (message.kind === 'audio') return message.message.id !== current;
  if (message.kind === 'exportFilesRead') return message.job !== jobIn(state.export, 'reading');
  if (isExportReply(message)) return message.job !== jobIn(state.export, 'rendering');
  return false;
}

const EXPORT_MESSAGES: ReadonlySet<Message['kind']> = new Set(['exportOpened', 'exportChannelsSet', 'exportChosen', 'exportFilesRead', 'exportProgress', 'exportDone', 'exportFailed', 'exportCanceled']);
const CHOOSING: ReadonlySet<Message['kind']> = new Set(['chosen', 'cued', 'nextRequested', 'previousRequested']);
const LIST_WRITES: ReadonlySet<Message['kind']> = new Set(['removed', 'currentRemoved', 'undone', 'restored', 'selectedRemoved']);
const SELECTION_MESSAGES: ReadonlySet<Message['kind']> = new Set(['selectionStarted', 'selectionToggled', 'selectionRanged', 'allSelected', 'noneSelected', 'selectionEnded', 'selectedRemoved']);

function isExportEffect(effect: Effect): boolean {
  return effect.kind === 'exportRead' || effect.kind === 'exportStart' || effect.kind === 'exportCancel' || effect.kind === 'exportSave';
}

function exportedEntries(exporting: Export): readonly EntryId[] {
  return exporting.kind === 'idle' ? [] : exporting.subject.entries;
}

function idsOf(list: Playlist): readonly EntryId[] {
  return list.entries.map((entry) => entry.id);
}

function assertExportInvariants(before: AppState, message: Message, step: Step, where: string): void {
  const { state, effects } = step;
  const ids = idsOf(state.playlist);
  assert.ok(exportedEntries(state.export).every((entry) => ids.includes(entry)), `I9 ${where}: a song of the export is not in the playlist`);
  if (state.export.kind === 'choosing' || state.export.kind === 'reading' || state.export.kind === 'rendering') {
    if (state.export.subject.from === 'selection') assert.equal(state.export.channels, 'all', `I23 ${where}: selection export has channels ${state.export.channels}`);
    else if (state.export.subject.muted.length === 0) assert.equal(state.export.channels, 'all', `I23 ${where}: screen export with 0 mutes has channels ${state.export.channels}`);
  }
  if ((before.export.kind === 'reading' || before.export.kind === 'rendering') && message.kind === 'exportCanceled') {
    assert.ok(state.export.kind === 'choosing' && state.export.channels === before.export.channels && state.export.subject === before.export.subject, `I23 ${where}: cancel dropped channels or subject`);
  }
  if (state.export.kind === 'rendering') {
    const render = state.export;
    const { done, song, songs, missing, subject } = render;
    assert.ok(done >= 0 && done <= 1 && Number.isInteger(song) && song >= 0 && song < songs.length, `I11 ${where}: song ${song} of ${songs.length}, done ${done}`);
    const rendered = songs.map((one) => one.entry);
    assert.deepEqual(subject.entries.filter((entry) => rendered.includes(entry) || missing.includes(entry)), subject.entries, `I11 ${where}: songs and missing are the subject`);
    assert.deepEqual([...rendered, ...missing].toSorted((a, b) => a - b), [...subject.entries].toSorted((a, b) => a - b), `I11 ${where}: each song once`);
    assert.ok(songs.every((one) => one.weight > 0), `I11 ${where}: a weight that is not positive`);
    if (before.export.kind === 'rendering' && before.export.job === render.job) assert.ok(exportShare(render) >= exportShare(before.export), `I11 ${where}: the bar moved back`);
  }
  if (before.export.kind === 'idle' && state.export.kind !== 'idle') {
    assert.ok(message.kind === 'exportOpened', `I12 ${where}: the dialog opened on ${message.kind}`);
    assert.deepEqual(state.export.subject, exportSubjectOf(before), `I12 ${where}: not the selection, or the song on screen`);
  }
  const kinds = JSON.stringify(effects.map((effect) => effect.kind));
  if (EXPORT_MESSAGES.has(message.kind)) {
    assert.ok(effects.every(isExportEffect), `I13 ${where}: an export reached beyond the worker: ${kinds}`);
    assert.ok(state.player === before.player && state.playlist === before.playlist && state.loads === before.loads, `I13 ${where}: an export moved the player`);
  } else {
    assert.ok(!effects.some((effect) => effect.kind === 'exportRead' || effect.kind === 'exportStart' || effect.kind === 'exportSave'), `I13 ${where}: ${kinds}`);
    const closes = (CHOOSING.has(message.kind) && subjectFrom(before.export) === 'screen') || LIST_WRITES.has(message.kind);
    assert.ok(state.export === before.export || (closes && state.export.kind === 'idle'), `I13 ${where}: ${message.kind} changed the export`);
  }
  const was = exportedEntries(before.export);
  if (CHOOSING.has(message.kind) && state.player.kind === 'loading' && state.loads > before.loads && was.length > 0 && !was.includes(state.player.entry)) {
    const from = subjectFrom(before.export);
    assert.ok(from === 'screen' ? state.export.kind === 'idle' : state.export === before.export, `I14 ${where}: another song was chosen during an export from the ${String(from)}`);
  }
  for (const effect of effects) {
    if (effect.kind === 'exportRead' || effect.kind === 'exportStart') {
      const named = effect.kind === 'exportRead' ? effect.entries : renderOf(state).songs.map((song) => song.entry);
      assert.ok(named.every((entry) => ids.includes(entry) && idsOf(before.playlist).includes(entry)), `I20 ${where}: a song of the job is not in the playlist as it starts`);
    }
    if (effect.kind === 'exportStart') {
      const render = renderOf(state);
      const expectedMuted = render.subject.from === 'screen' && render.channels === 'unmuted' ? render.subject.muted : [];
      assert.ok(
        effect.songs.every((song) => song.muted.length === expectedMuted.length && song.muted.every((ch, idx) => ch === expectedMuted[idx])),
        `I23 ${where}: exportStart muted channels mismatch`,
      );
    }
    if (effect.kind !== 'exportSave') continue;
    assert.ok(message.kind === 'exportDone' && before.export.kind === 'rendering' && message.job === before.export.job, `I15 ${where}: a save without its job done`);
    const { subject, format, songs, missing } = before.export;
    const allNames = subjectNames(before.playlist, subject);
    const [names, ...others] = allNames;
    assert.ok(names !== undefined);
    assert.equal(effect.name, others.length === 0 ? fileName(names.title, names.file, format, names.subsong) : ARCHIVE_NAME, `I15 ${where}: the name`);
    assert.equal(effect.file, message.file, `I15 ${where}: the file`);
    assert.equal(effect.songs, subject.entries.length, `I15 ${where}: the songs`);
    const unread = new Set([...missing, ...message.unread.map((index) => songs[index]?.entry)]);
    const unreadFiles = allNames
      .filter((_, index) => {
        const entry = subject.entries[index];
        return entry !== undefined && unread.has(entry);
      })
      .map((entry) => entry.file);
    assert.deepEqual(effect.unread, unreadFiles, `I15 ${where}: the songs left out`);
  }
}

function subjectFrom(exporting: Export): ExportSubject['from'] | undefined {
  return exporting.kind === 'idle' ? undefined : exporting.subject.from;
}

function assertSelectionInvariants(before: AppState, message: Message, step: Step, where: string): void {
  const { state, effects } = step;
  const { selection } = state;
  const ids = idsOf(state.playlist);
  if (selection !== undefined) {
    assert.ok(ids.length > 0, `I17 ${where}: selecting an empty list`);
    const places = selection.ids.map((id) => ids.indexOf(id));
    assert.ok(places.every((place, index) => place >= 0 && (index === 0 || place > (places[index - 1] ?? -1))), `I17 ${where}: ${JSON.stringify(selection.ids)} is not a part of ${JSON.stringify(ids)} in its order`);
    assert.ok(selection.anchor === undefined || ids.includes(selection.anchor), `I17 ${where}: the anchor ${selection.anchor} is not in the list`);
  }
  const sameList = ids.length === before.playlist.entries.length && ids.every((id, index) => id === before.playlist.entries[index]?.id);
  if (!SELECTION_MESSAGES.has(message.kind) && sameList) assert.equal(state.selection, before.selection, `I18 ${where}: ${message.kind} changed the selection`);
  if (!SELECTION_MESSAGES.has(message.kind) && !sameList && before.selection !== undefined && selection !== undefined) {
    assert.deepEqual(selection.ids, before.selection.ids.filter((id) => ids.includes(id)).toSorted((a, b) => ids.indexOf(a) - ids.indexOf(b)), `I18 ${where}: the list changed and the selection took what it did not hold`);
  }
  if (SELECTION_MESSAGES.has(message.kind) && message.kind !== 'selectedRemoved') {
    assert.deepEqual(effects, [], `I19 ${where}: ${JSON.stringify(effects.map((effect) => effect.kind))}`);
    assert.deepEqual({ ...state, selection: before.selection }, before, `I19 ${where}: ${message.kind} changed more than the selection`);
  }
}

function assertInvariants(before: AppState, message: Message, step: Step, where: string): void {
  const { state, effects } = step;
  const ids = state.playlist.entries.map((entry) => entry.id);
  const held = heldEntry(state.player);
  assert.ok(held === undefined || ids.includes(held), `I1 ${where}: the player's entry is not in the playlist`);
  const { current } = state.playlist;
  assert.ok(current === undefined || ids.includes(current), `I2 ${where}: playlist.current is not in the playlist`);
  if (state.player.kind === 'ready') {
    const { muted, module } = state.player.song;
    for (const [index, channel] of muted.entries()) {
      const within = Number.isInteger(channel) && channel >= 0 && channel < module.channels;
      assert.ok(within, `I3 ${where}: muted channel ${channel} of ${module.channels}`);
      const before = muted[index - 1];
      assert.ok(before === undefined || before < channel, `I3 ${where}: muted ${JSON.stringify(muted)} is not ascending and unique`);
    }
  }
  assert.ok(state.volume >= 0 && state.volume <= 1, `I4 ${where}: volume ${state.volume}`);
  const wakes = effects.filter((effect) => effect.kind === 'wake').length;
  const kinds = JSON.stringify(effects.map((effect) => effect.kind));
  assert.ok(wakes === 0 || (wakes === 1 && effects[0]?.kind === 'wake'), `I6 ${where}: effects ${kinds}`);
  if (isStale(before, message)) assert.deepEqual(step, { state: before, effects: [] }, `I7 ${where}: a stale ${message.kind} changed something`);
  if (before.audio !== undefined || state.audio !== undefined) assert.ok(!effects.some(isPostPlay), `I8 ${where}: play posted with the audio failed`);
  assertExportInvariants(before, message, step, where);
  assertSelectionInvariants(before, message, step, where);
}

interface Trace {
  readonly removedLoads: Set<number>;
  readonly endedEntries: Set<EntryId>;
  readonly soughtLoads: Set<number>;
  readonly playedLoads: Set<number>;
}

function reachedBy(before: AppState, message: Message, step: Step, trace: Trace): readonly string[] {
  const { state, effects } = step;
  const labels = [`message ${message.kind}`];
  const current = currentLoad(before.player);
  if (isStale(before, message) && (message.kind === 'read' || message.kind === 'audio')) labels.push(message.kind === 'read' ? 'a stale read changes nothing' : 'a stale engine report changes nothing');
  if (
    (message.kind === 'read' && message.load === current && !message.outcome.ok) ||
    (message.kind === 'audio' && message.message.id === current && message.message.kind === 'refused' && before.player.kind === 'loading')
  ) {
    labels.push('a load fails');
    const afterEnd = before.player.kind === 'loading' && before.player.cause === 'end';
    if (afterEnd && effects.some((effect) => effect.kind === 'read')) labels.push('a load after an end fails and the next is tried');
  }
  if (before.player.kind === 'ready') {
    const { song } = before.player;
    if (message.kind === 'audio' && message.message.id === song.load && message.message.kind === 'ended') {
      labels.push('a ready song ends');
      trace.endedEntries.add(song.entry);
    }
    if ((message.kind === 'removed' || message.kind === 'currentRemoved') && state.player.kind === 'idle') {
      labels.push('a ready song is removed');
      trace.removedLoads.add(song.load);
    }
    if (message.kind === 'audioFailed') labels.push('the audio fails under a ready song');
    if (message.kind === 'seekRequested' || message.kind === 'seekedBy' || message.kind === 'orderChosen') {
      if (trace.playedLoads.has(song.load)) labels.push('a ready song plays, then is sought');
      trace.soughtLoads.add(song.load);
    }
  }
  if (message.kind === 'subsongChosen' && effects.some((effect) => effect.kind === 'read')) labels.push("another of a file's songs is chosen");
  if (state.player.kind === 'ready') {
    const { song } = state.player;
    const wasPlaying = before.player.kind === 'ready' && before.player.song.load === song.load && before.player.song.transport === 'playing';
    if (song.transport === 'playing' && !wasPlaying) labels.push('a ready song starts playing');
    if (song.subsong > 0 && before.player.kind === 'loading') labels.push("a file's later song is ready");
    if (effects.some(isPostPlay)) {
      if (trace.soughtLoads.has(song.load)) labels.push('a ready song is sought, then plays');
      trace.playedLoads.add(song.load);
    }
  }
  if (message.kind === 'audio' && message.message.kind === 'ended' && trace.removedLoads.has(message.message.id)) {
    labels.push('a ready song is removed, then its end is reported');
  }
  if (message.kind === 'removed' || message.kind === 'currentRemoved') {
    const kept = new Set(state.playlist.entries.map((entry) => entry.id));
    const endedGone = before.playlist.entries.some((entry) => trace.endedEntries.has(entry.id) && !kept.has(entry.id));
    if (endedGone) labels.push('a song ends, then its entry is removed');
  }
  labels.push(...exportReached(before, message, step), ...selectionReached(before, message, step));
  labels.push(...soloReached(before, message, step));
  return labels;
}

function exportReached(before: AppState, message: Message, step: Step): readonly string[] {
  const { state, effects } = step;
  const labels: string[] = [];
  if (before.export.kind === 'idle' && state.export.kind === 'choosing') labels.push(`an export of the ${state.export.subject.from} opens`);
  if (effects.some((effect) => effect.kind === 'exportRead')) labels.push("an export reads its songs' files");
  if (effects.some((effect) => effect.kind === 'exportStart')) labels.push('an export renders');
  if (effects.some((effect) => effect.kind === 'exportStart' && effect.songs.some((song) => song.muted.length > 0))) labels.push('an export renders without muted channels');
  if (effects.some((effect) => effect.kind === 'exportStart' && effect.modFilter !== DEFAULT_MOD_FILTER)) labels.push('an export renders through an Amiga output');
  if (effects.some((effect) => effect.kind === 'exportStart' && effect.playAs !== DEFAULT_PLAY_AS)) labels.push('an export renders as OpenMPT');
  if (state.export.kind === 'rendering' && state.export.songs.length > 1 && before.export.kind === 'reading') labels.push('an export renders several songs');
  if (state.export.kind === 'rendering' && state.export.missing.length > 0 && before.export.kind === 'reading') labels.push("a song's file is missing");
  if (before.export.kind === 'reading' && state.export.kind === 'failed') labels.push('no file is read');
  for (const effect of effects) {
    if (effect.kind !== 'exportSave') continue;
    labels.push(effect.name === ARCHIVE_NAME ? 'an archive is saved' : 'an export is saved');
    if (effect.unread.length > 0) labels.push('a save leaves songs out');
  }
  if ((message.kind === 'exportFilesRead' || isExportReply(message)) && isStale(before, message)) labels.push('a stale export reply changes nothing');
  if (message.kind === 'exportProgress' && state.export.kind === 'rendering' && before.export.kind === 'rendering') {
    if (state.export.song > before.export.song) labels.push('progress moves to a later song');
    else if (state.export.done > before.export.done) labels.push('progress moves the bar');
  }
  if (before.export.kind === 'reading' && message.kind === 'exportCanceled') labels.push('a read is canceled back to the choices');
  if (before.export.kind === 'rendering') {
    if (state.export.kind === 'failed') labels.push('an export fails');
    if (message.kind === 'exportCanceled') labels.push('a render is canceled back to the choices');
    if (CHOOSING.has(message.kind) && state.export.kind === 'idle') labels.push('choosing another song closes a render');
    if (CHOOSING.has(message.kind) && before.export.subject.from === 'selection' && state.loads > before.loads) labels.push("choosing another song keeps a selection's render");
    if (LIST_WRITES.has(message.kind) && state.export.kind === 'idle') labels.push('a song of the export leaves the list during a render');
    const ended = message.kind === 'audio' && message.message.kind === 'ended' && message.message.id === currentLoad(before.player);
    if (ended && state.export === before.export) labels.push('a song ends during its render, which goes on');
  }
  if (before.export.kind === 'choosing' && message.kind === 'exportCanceled') labels.push('the choices close');
  return labels;
}

function selectionReached(before: AppState, message: Message, step: Step): readonly string[] {
  const { selection } = step.state;
  const labels: string[] = [];
  if (before.selection === undefined && selection !== undefined) labels.push(`a selection starts by ${message.kind}`);
  if (before.selection !== undefined && selection !== undefined) {
    const grown = selection.ids.length - before.selection.ids.length;
    if (message.kind === 'selectionToggled') labels.push(grown > 0 ? 'a row joins the selection' : 'a row leaves the selection');
    if (message.kind === 'selectionRanged' && grown > 1) labels.push('a range joins the selection');
    if (!SELECTION_MESSAGES.has(message.kind) && grown < 0) labels.push('a selected entry leaves the list');
  }
  if (before.selection !== undefined && selection === undefined) labels.push(`a selection ends by ${message.kind}`);
  return labels;
}

const PREMISES = [
  'a ready song starts playing',
  "another of a file's songs is chosen",
  "a file's later song is ready",
  'a ready song ends',
  'a load fails',
  'a load after an end fails and the next is tried',
  'the audio fails under a ready song',
  'a ready song is removed',
  'a ready song is removed, then its end is reported',
  'a song ends, then its entry is removed',
  'a ready song is sought, then plays',
  'a ready song plays, then is sought',
  'a stale read changes nothing',
  'a stale engine report changes nothing',
  'an export of the screen opens',
  'an export of the selection opens',
  "an export reads its songs' files",
  'an export renders',
  'an export renders without muted channels',
  'an export renders through an Amiga output',
  'an export renders as OpenMPT',
  'an export renders several songs',
  "a song's file is missing",
  'no file is read',
  'progress moves the bar',
  'progress moves to a later song',
  'an export is saved',
  'an archive is saved',
  'a save leaves songs out',
  'an export fails',
  'a read is canceled back to the choices',
  'a render is canceled back to the choices',
  'the choices close',
  'choosing another song closes a render',
  "choosing another song keeps a selection's render",
  'a song of the export leaves the list during a render',
  'a song ends during its render, which goes on',
  'a stale export reply changes nothing',
  'a selection starts by selectionStarted',
  'a selection starts by selectionToggled',
  'a selection starts by selectionRanged',
  'a row joins the selection',
  'a row leaves the selection',
  'a range joins the selection',
  'a selected entry leaves the list',
  'a selection ends by selectionEnded',
  'a selection ends by selectedRemoved',
];

function followWorker(running: number | undefined, highestJob: number, before: AppState, message: Message, step: Step, where: string): { readonly running: number | undefined; readonly highestJob: number } {
  let worker = (message.kind === 'exportDone' || message.kind === 'exportFailed') && message.job === running ? undefined : running;
  let highest = highestJob;
  for (const effect of step.effects) {
    if (effect.kind === 'exportRead') {
      assert.ok(effect.job > highest && step.state.exports === effect.job, `I16 ${where}: job ${effect.job} after ${highest}, exports ${step.state.exports}`);
      highest = effect.job;
    } else if (effect.kind === 'exportStart') {
      assert.equal(worker, undefined, `I10 ${where}: a second worker started`);
      assert.equal(effect.job, jobIn(before.export, 'reading'), `I16 ${where}: a worker started for job ${effect.job}, which was not reading`);
      worker = effect.job;
    } else if (effect.kind === 'exportCancel') {
      assert.notEqual(worker, undefined, `I10 ${where}: a cancel with no worker`);
      worker = undefined;
    }
  }
  assert.equal(worker, jobIn(step.state.export, 'rendering'), `I10 ${where}: the worker and the render differ`);
  return { running: worker, highestJob: highest };
}

function soloReached(before: AppState, message: Message, step: Step): readonly string[] {
  if (before.player.kind !== 'ready' || step.state.player.kind !== 'ready') return [];
  const was = before.player.song.solo;
  const is = step.state.player.song.solo;
  if (message.kind === 'channelToggled' && was !== undefined && step.effects.length > 0) return ['a toggle during a solo'];
  if (message.kind !== 'channelSoloed') return [];
  if (was === undefined && is !== undefined) return ['a channel is soloed'];
  if (was !== undefined && is === undefined) return ['a solo ends, restoring the mutes from before it'];
  if (was !== undefined && is !== undefined && was.channel !== is.channel) return ['a solo moves to another channel'];
  return [];
}

const SOLO_PREMISES = ['a channel is soloed', 'a solo ends, restoring the mutes from before it', 'a solo moves to another channel', 'a toggle during a solo'];

function followMutes(engine: readonly number[], before: AppState, message: Message, step: Step, where: string): readonly number[] {
  let held = engine;
  for (const effect of step.effects) {
    if (effect.kind === 'post' && effect.message.kind === 'load') held = [];
    else held = engineAfter(held, [effect]);
  }
  const { player } = step.state;
  if (player.kind !== 'ready') return held;
  const { solo, module, muted } = player.song;
  if (solo !== undefined) {
    const within = (channel: number): boolean => Number.isInteger(channel) && channel >= 0 && channel < module.channels;
    assert.ok(within(solo.channel), `I21 ${where}: soloed channel ${solo.channel} of ${module.channels}`);
    assert.ok(solo.mutedBefore.every((channel, index) => within(channel) && (solo.mutedBefore[index - 1] ?? -1) < channel), `I21 ${where}: ${JSON.stringify(solo.mutedBefore)}`);
  }
  assert.deepEqual(held, muted, `I22 ${where}: the engine's mutes are not the song's after ${message.kind} (from ${before.player.kind})`);
  return held;
}

function followSeparation(told: number, message: Message, step: Step, where: string): number {
  let held = told;
  for (const effect of step.effects) if (effect.kind === 'stereoSeparation') held = effect.percent;
  const { stereoSeparation } = step.state;
  assert.ok(SEPARATION_GRID.includes(stereoSeparation), `I24 ${where}: ${stereoSeparation} is not on the page's grid`);
  assert.equal(separationNote(stereoSeparation) === undefined, stereoSeparation === STEREO_SEPARATION.neutral, `I24 ${where}: the export's sentence at ${stereoSeparation}`);
  assert.equal(held, stereoSeparation, `I24 ${where}: the shell holds ${held}, the state ${stereoSeparation} after ${message.kind}`);
  return held;
}

function followInterpolation(told: InterpolationMode, message: Message, step: Step, where: string): InterpolationMode {
  let held = told;
  for (const effect of step.effects) {
    if (effect.kind === 'interpolation') held = effect.mode;
    if (effect.kind === 'exportStart') assert.equal(effect.interpolation, step.state.interpolation, `I25 ${where}: the render reads samples otherwise than the page`);
  }
  assert.equal(held, step.state.interpolation, `I25 ${where}: the shell holds ${held}, the state ${step.state.interpolation} after ${message.kind}`);
  return held;
}

function followModFilter(told: ModFilter, message: Message, step: Step, where: string): ModFilter {
  let held = told;
  for (const effect of step.effects) {
    if (effect.kind === 'modFilter') held = effect.model;
    if (effect.kind === 'exportStart') assert.equal(effect.modFilter, step.state.modFilter, `I27 ${where}: the render hears MOD songs otherwise than the page`);
  }
  assert.equal(held, step.state.modFilter, `I27 ${where}: the shell holds ${held}, the state ${step.state.modFilter} after ${message.kind}`);
  return held;
}

function followPlayAs(asked: ReadonlyMap<number, PlayAs>, step: Step, where: string): ReadonlyMap<number, PlayAs> {
  const held = new Map(asked);
  for (const effect of step.effects) {
    if (effect.kind === 'read') {
      assert.equal(effect.playAs, step.state.playAs, `I28 ${where}: read asked for ${effect.playAs}, state holds ${step.state.playAs}`);
      held.set(effect.load, effect.playAs);
    }
    if (effect.kind === 'inspect') {
      assert.equal(effect.playAs, step.state.playAs, `I28 ${where}: inspect asked for ${effect.playAs}, state holds ${step.state.playAs}`);
    }
    if (effect.kind === 'exportStart') {
      assert.equal(effect.playAs, step.state.playAs, `I28 ${where}: exportStart asked for ${effect.playAs}, state holds ${step.state.playAs}`);
    }
    if (effect.kind === 'post' && effect.message.kind === 'load') {
      assert.equal(effect.message.playAs, held.get(effect.message.id), `I28 ${where}: load ${effect.message.id} posted playAs ${effect.message.playAs}`);
      assert.equal(effect.message.playAs, step.state.playAs, `I28 ${where}: load ${effect.message.id} posted playAs ${effect.message.playAs}, state holds ${step.state.playAs}`);
    }
  }
  return held;
}

function followSubsongs(asked: ReadonlyMap<number, number>, step: Step, where: string): ReadonlyMap<number, number> {
  const held = new Map(asked);
  for (const effect of step.effects) {
    if (effect.kind === 'read') held.set(effect.load, effect.subsong);
    if (effect.kind === 'post' && effect.message.kind === 'load') {
      assert.equal(effect.message.song, held.get(effect.message.id), `I26 ${where}: load ${effect.message.id} posted song ${effect.message.song}`);
    }
  }
  const { player } = step.state;
  if (player.kind === 'loading') assert.equal(held.get(player.load), player.subsong, `I26 ${where}: the load's read asked for another song`);
  if (player.kind === 'ready') {
    const { subsong, subsongs, load } = player.song;
    assert.ok(Number.isInteger(subsong) && subsong >= 0 && subsong < subsongs, `I26 ${where}: song ${subsong} of ${subsongs}`);
    const wanted = held.get(load) ?? 0;
    assert.equal(subsong, wanted < subsongs ? wanted : 0, `I26 ${where}: load ${load} asked for song ${wanted}`);
  }
  return held;
}

function walkThrough(run: readonly Command[], reached: Map<string, number>): void {
  let walk: Walk = { state: INITIAL, minted: 0, loads: [], jobs: [] };
  let worker: { readonly running: number | undefined; readonly highestJob: number } = { running: undefined, highestJob: -Infinity };
  let highest = -Infinity;
  let engineMutes: readonly number[] = [];
  let toldSeparation: number = STEREO_SEPARATION.neutral;
  let toldInterpolation: InterpolationMode = DEFAULT_INTERPOLATION;
  let toldModFilter: ModFilter = DEFAULT_MOD_FILTER;
  let askedPlayAs: ReadonlyMap<number, PlayAs> = new Map();
  let askedSubsongs: ReadonlyMap<number, number> = new Map();
  const trace: Trace = { removedLoads: new Set(), endedEntries: new Set(), soughtLoads: new Set(), playedLoads: new Set() };
  for (const [index, command] of run.entries()) {
    const before = walk.state;
    const message = messageOf(walk, command);
    const step = transition(before, message);
    const where = `step ${index} (${message.kind})`;
    assertInvariants(before, message, step, where);
    const loads = step.effects.filter((effect) => effect.kind === 'read').map((effect) => effect.load);
    for (const load of loads) {
      assert.ok(load > highest, `I5 ${where}: load ${load} after ${highest}`);
      highest = load;
    }
    worker = followWorker(worker.running, worker.highestJob, before, message, step, where);
    engineMutes = followMutes(engineMutes, before, message, step, where);
    toldSeparation = followSeparation(toldSeparation, message, step, where);
    toldInterpolation = followInterpolation(toldInterpolation, message, step, where);
    toldModFilter = followModFilter(toldModFilter, message, step, where);
    askedPlayAs = followPlayAs(askedPlayAs, step, where);
    askedSubsongs = followSubsongs(askedSubsongs, step, where);
    for (const label of reachedBy(before, message, step, trace)) reached.set(label, (reached.get(label) ?? 0) + 1);
    const jobs = step.effects.filter((effect) => effect.kind === 'exportRead').map((effect) => effect.job);
    walk = { state: step.state, minted: walk.minted + mintedBy(command), loads: [...walk.loads, ...loads], jobs: [...walk.jobs, ...jobs] };
  }
}

function drawn(focus: ReadonlySet<string>, boost: number): fc.Arbitrary<Command> {
  return fc.oneof(...Object.entries(COMMANDS).map(([kind, weighted]) => ({ ...weighted, weight: focus.has(kind) ? weighted.weight * boost : weighted.weight })));
}

function walks(draws: fc.Arbitrary<Command>, runs: number, reached: Map<string, number>): void {
  const details = fc.check(
    fc.property(fc.array(draws, { minLength: WALK_STEPS, maxLength: WALK_STEPS }), (run) => {
      walkThrough(run, reached);
    }),
    { seed: SEED, numRuns: runs, endOnFailure: true },
  );
  if (details.counterexample === null) return;
  // Fixed-length walks cannot shrink by dropping steps; replay with minLength: 1 to shrink to a minimal counterexample.
  fc.assert(
    fc.property(fc.array(draws, { minLength: 1, maxLength: WALK_STEPS }), (run) => {
      walkThrough(run, new Map());
    }),
    { ...PROPERTY_RUNS, numRuns: 1, examples: [details.counterexample] },
  );
  assert.fail('premise: the failing walk fails again when replayed');
}

test(`I1-I28 hold after every step of ${WALK_RUNS} + ${FOCUS_RUNS} + ${SCREEN_EXPORT_RUNS} seeded random walks of ${WALK_STEPS} messages over every Message case (seed ${SEED})`, (t) => {
  const reached = new Map<string, number>();
  walks(commands, WALK_RUNS, reached);
  walks(drawn(new Set([...EXPORT_MESSAGES, ...SELECTION_MESSAGES]), FOCUS), FOCUS_RUNS, reached);
  walks(
    drawn(
      new Set([
        'added',
        'fileRead',
        'read',
        'channelToggled',
        'channelSoloed',
        'selectionEnded',
        'exportOpened',
        'exportChannelsSet',
        'exportChosen',
        'exportFilesRead',
      ]),
      16,
    ),
    SCREEN_EXPORT_RUNS,
    reached,
  );
  const expected = [...PREMISES, ...SOLO_PREMISES, ...Object.keys(COMMANDS).map((kind) => `message ${kind}`)];
  const counts = expected.map((label) => `${label} ${reached.get(label) ?? 0}`).join('; ');
  t.diagnostic(`seed ${SEED}, ${WALK_RUNS} + ${FOCUS_RUNS} + ${SCREEN_EXPORT_RUNS} runs x ${WALK_STEPS} steps; reached: ${counts}`);
  assert.deepEqual(
    expected.filter((label) => !reached.has(label)),
    [],
    'the walks never reached these',
  );
});
