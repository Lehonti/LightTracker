import assert from 'node:assert/strict';
import { test } from 'node:test';
import { specialFixtureBytes } from '../../../test/support/corpus.ts';
import { getShippedHost } from '../../../test/support/wasm-host.ts';
import { transferableBuffers } from './inspect.ts';
import { CELL_BYTES, type CellWords, type Instrument, type Parsed, type PlaybackRules } from './module.ts';

const PATTERN_ROWS = 64;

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

test(`transferableBuffers transfers parsed S3M left data, stereo rightData, AdLib patch, and owned effectKeys buffers once each`, () => {
  const opened = getShippedHost().openSong(specialFixtureBytes('inspect-stereo-opl.s3m'));
  assert.equal(opened.ok, true, 'premise: inspect-stereo-opl.s3m opens through openSong');
  if (!opened.ok) return;
  let parsed: Parsed;
  let words: CellWords;
  try {
    parsed = opened.value.facts();
    words = opened.value.words();
  } finally {
    opened.value.free();
  }

  const parsedStereo = parsed.module.instruments[0]?.samples[0];
  const parsedOpl = parsed.module.instruments[1]?.samples[0];
  assert.ok(parsedStereo?.rightData !== undefined, 'premise: stereo S3M sample carries rightData');
  assert.ok(parsedOpl?.opl !== undefined, 'premise: AdLib S3M sample carries 11-byte patch');
  assert.ok(words.effectKeys.byteLength > 0, 'premise: effectKeys carries non-empty Uint16Array');

  const leftBuf = parsedStereo.data.buffer;
  const rightBuf = parsedStereo.rightData.buffer;
  const oplBuf = parsedOpl.opl.buffer;
  const keysBuf = words.effectKeys.buffer;
  assert.ok(leftBuf instanceof ArrayBuffer);
  assert.ok(rightBuf instanceof ArrayBuffer);
  assert.ok(oplBuf instanceof ArrayBuffer);
  assert.ok(keysBuf instanceof ArrayBuffer);
  assert.equal(leftBuf.byteLength, 16);
  assert.equal(rightBuf.byteLength, 16);
  assert.equal(oplBuf.byteLength, 11);

  const transfers = transferableBuffers(parsed, words);
  assert.ok(transfers.includes(leftBuf), 'includes mono/left sample.data ArrayBuffer');
  assert.ok(transfers.includes(rightBuf), 'includes stereo sample.rightData ArrayBuffer');
  assert.ok(transfers.includes(oplBuf), 'includes AdLib sample.opl ArrayBuffer');
  assert.ok(transfers.includes(keysBuf), 'includes words.effectKeys ArrayBuffer');
  assert.equal(new Set(transfers).size, transfers.length, 'deduplicates transferable ArrayBuffers');

  const received = structuredClone({ parsed, words }, { transfer: transfers });
  assert.equal(leftBuf.byteLength, 0, 'source sample.data buffer detached after transfer');
  assert.equal(rightBuf.byteLength, 0, 'source sample.rightData buffer detached after transfer');
  assert.equal(oplBuf.byteLength, 0, 'source sample.opl buffer detached after transfer');
  assert.equal(keysBuf.byteLength, 0, 'source words.effectKeys buffer detached after transfer');
  assert.deepEqual(
    Array.from(received.parsed.module.instruments[0]?.samples[0]?.rightData ?? []),
    [-0.25, 0.5, -0.5, 0.25],
    'cloned module preserves transferred rightData samples',
  );
  assert.equal(received.parsed.module.instruments[1]?.samples[0]?.opl?.byteLength, 11, 'cloned module preserves opl patch');
});

test(`transferableBuffers skips subarray views sharing a larger ArrayBuffer and deduplicates aliased buffers`, () => {
  const sharedSlab = new ArrayBuffer(512);
  const cells = new Uint8Array(sharedSlab, 0, PATTERN_ROWS * CELL_BYTES);
  const sharedPatch = new Uint8Array(sharedSlab, 400, 11);
  const sharedKeys = new Uint16Array(sharedSlab, 420, 4);
  const aliasedPcm = Float32Array.of(0.25, -0.25);
  const inst: Instrument = {
    name: 'shared',
    samples: [
      {
        name: 'shared',
        data: aliasedPcm,
        rightData: new Float32Array(aliasedPcm.buffer),
        opl: sharedPatch,
        loop: { kind: 'none' },
        volume: 64,
        panning: undefined,
        tuning: { kind: 'middleC', rate: 8363 },
      },
    ],
    keymap: new Uint8Array(96),
    volumeEnvelope: undefined,
    panningEnvelope: undefined,
    vibratoType: 0,
    vibratoSweep: 0,
    vibratoDepth: 0,
    vibratoRate: 0,
    fadeout: 0,
  };
  const synthetic: Parsed = {
    module: {
      format: 's3m',
      rules: DUMMY_RULES,
      title: '',
      tracker: 'Scream Tracker 3.20',
      channels: 1,
      channelPans: [136],
      orders: [0],
      sequenceEnds: [],
      jumpTargets: undefined,
      restartOrder: 0,
      patterns: [{ rows: PATTERN_ROWS, cells }],
      instruments: [inst],
      defaultSpeed: 6,
      defaultTempo: 125,
      globalVolume: 64,
      amplification: 1,
    },
    warnings: [],
  };
  const syntheticWords: CellWords = {
    notes: [],
    instruments: [],
    volumes: [],
    effectKeys: sharedKeys,
    effectWords: ['A06', 'A07', 'A08', 'A09'],
  };

  const transfers = transferableBuffers(synthetic, syntheticWords);
  assert.deepEqual(transfers, [aliasedPcm.buffer], 'transfers owned buffer once and omits shared subarray buffers');
  const received = structuredClone({ synthetic, syntheticWords }, { transfer: transfers });
  assert.equal(sharedSlab.byteLength, 512, 'shared pattern/subarray slab remains attached');
  assert.equal(aliasedPcm.buffer.byteLength, 0, 'owned PCM buffer detaches cleanly');
  assert.equal(received.synthetic.module.patterns[0]?.cells.byteLength, PATTERN_ROWS * CELL_BYTES);
});
