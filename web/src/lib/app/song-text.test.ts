import assert from 'node:assert/strict';
import { test } from 'node:test';
import { showcaseModule, type ShowcaseName } from '../../../../test/support/showcase-modules.ts';
import { getShippedHost } from '../../../../test/support/wasm-host.ts';
import { CELL_BYTES, type CellWords, type Module, type PlaybackRules } from '../module.ts';
import { songText } from './song-text.ts';
import { warningDetails } from './words.ts';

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

function textOf(name: ShowcaseName): ReturnType<typeof songText> {
  const read = getShippedHost().openSong(showcaseModule(name));
  if (!read.ok) return assert.fail(`${name} refused`);
  try {
    const { module, warnings } = read.value.facts();
    return songText(module, read.value.words(), warnings, name);
  } finally {
    read.value.free();
  }
}

test("a FastTracker 2 song's greeting reads as its instruments' and samples' names, numbered as its patterns show them", () => {
  const lead = textOf('showcase-lead.xm');
  assert.equal(lead.origin, 'FastTracker 2 module, saved by FastTracker v2.00');
  assert.deepEqual(lead.message, []);
  assert.deepEqual(lead.instruments.slice(0, 4).map(({ number, name }) => [number, name]), [
    ['01', 'Lead Synth'],
    ['02', 'Pingpong Pad'],
    ['03', 'Pluck Bass'],
    ['04', ''],
  ]);
  assert.deepEqual(lead.instruments.find((instrument) => instrument.number === '01'), { number: '01', name: 'Lead Synth', samples: ['Saw Lead', 'Detune Saw'] });
  assert.deepEqual(lead.instruments.at(-1), { number: '08', name: 'FX Tail', samples: ['Snare'] }, 'the empty slots after the last name are left out');
  assert.deepEqual(lead.instruments.find((instrument) => instrument.number === '04'), { number: '04', name: '', samples: [] }, 'blank names inside the greeting keep their line');
});

test("a Scream Tracker 3 song names its tracker, and a sample named as its instrument is not named twice", () => {
  const stereo = textOf('showcase-stereo.s3m');
  assert.equal(stereo.origin, 'Scream Tracker 3 module, saved by Imago Orpheus 1.00');
  assert.deepEqual(stereo.instruments.map(({ name }) => name).slice(0, 3), ['Showcase Lead', '', 'Time: 0:54']);
  assert.ok(stereo.instruments.every((instrument) => instrument.samples.length === 0));
  assert.equal(stereo.instruments.at(-1)?.number, '08');
});

test('a message comes line by line, the title falls back to the file, and each warning is a note', () => {
  const module: Module = {
    format: 'mtm',
    rules: DUMMY_RULES,
    title: ' ',
    tracker: 'MultiTracker',
    channels: 1,
    channelPans: undefined,
    orders: [0, 3],
    sequenceEnds: [],
    jumpTargets: undefined,
    restartOrder: 0,
    patterns: [{ rows: 64, cells: new Uint8Array(64 * CELL_BYTES) }],
    instruments: [],
    defaultSpeed: 6,
    defaultTempo: 125,
    globalVolume: 64,
    amplification: 1,
    message: ['Hello,', '', '  world'],
  };
  const warnings = [{ kind: 'orderOutOfRange', order: 1, pattern: 3 }] as const;
  const shown = songText(module, EMPTY_WORDS, warnings, 'hello.mtm');
  assert.deepEqual(shown, {
    title: 'hello.mtm',
    origin: 'MultiTracker module',
    message: ['Hello,', '', '  world'],
    instruments: [],
    notes: warningDetails(warnings),
  });
  assert.equal(shown.notes.length, 1);
});
