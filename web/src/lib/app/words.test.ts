import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { EVERY_FAILURE } from '../../../../test/support/fixtures.ts';
import {
  MOD_FILTERS,
  INTERPOLATION_MODES,
  PLAY_AS_MODES,
  nextModFilter,
  nextInterpolation,
  nextPlayAs,
} from '../engine/protocol.ts';
import type { ParseWarning } from '../module.ts';
import type { Failure } from './failure.ts';
import {
  MOD_FILTER_HINT,
  MOD_FILTER_WORDS,
  modFilterNote,
  failureWords,
  INTERPOLATION_WORDS,
  interpolationNote,
  PLAY_AS_HINT,
  PLAY_AS_WORDS,
  playAsNote,
  warningDetails,
  warningWords,
} from './words.ts';

test('failureWords produces a complete sentence for every Failure variant and collapses every silent AudioError', () => {
  for (const failure of EVERY_FAILURE) {
    const sentence = failureWords(failure);
    assert.ok(sentence.length > 0 && sentence.endsWith('.'), JSON.stringify({ failure, sentence }));
    if (failure.kind === 'silent') {
      assert.equal(sentence, 'This browser cannot make the sound.', JSON.stringify(failure));
    }
  }
});

test('the sentences name what went wrong (written out by hand)', () => {
  assert.equal(failureWords({ kind: 'unreadable' }), 'The browser could not read that file.');
  assert.equal(failureWords({ kind: 'notKept' }), 'The browser did not keep this file. Add it again to play it.');
  assert.equal(failureWords({ kind: 'engineUnavailable' }), 'The audio engine could not be loaded.');
  assert.equal(failureWords({ kind: 'silent', error: { kind: 'noWorklet' } }), 'This browser cannot make the sound.');
  assert.equal(failureWords({ kind: 'format', error: { kind: 'tooLarge', bytes: 1e9 } }), 'That file is larger than 64 MB, more than any module holds.');
  assert.equal(failureWords({ kind: 'format', error: { kind: 'unknownFormat' } }), 'That is not a module LightTracker plays.');
  assert.equal(
    failureWords({ kind: 'format', error: { kind: 'refused', format: 'xm', reason: { kind: 'oldVersion', version: 0x0103 } } }),
    'That module is older than FastTracker 2 version 1.04.',
  );
  assert.equal(
    failureWords({ kind: 'format', error: { kind: 'refused', format: 'xm', reason: { kind: 'invalidHeader', field: 'channels' } } }),
    "That FastTracker 2 module's header is wrong: channels.",
  );
  assert.equal(
    failureWords({ kind: 'format', error: { kind: 'refused', format: 'xm', reason: { kind: 'truncated', what: 'the header' } } }),
    'That FastTracker 2 module ends early, inside the header.',
  );
});

test('additional XM header refusal fields read as complete sentences (written out by hand)', () => {
  const refused = (field: 'pattern 0 header size' | 'instrument 2 header size' | 'instrument 4 samples'): string =>
    failureWords({ kind: 'format', error: { kind: 'refused', format: 'xm', reason: { kind: 'invalidHeader', field } } });
  assert.equal(refused('pattern 0 header size'), "That FastTracker 2 module's header is wrong: pattern 0 header size.");
  assert.equal(refused('instrument 2 header size'), "That FastTracker 2 module's header is wrong: instrument 2 header size.");
  assert.equal(refused('instrument 4 samples'), "That FastTracker 2 module's header is wrong: instrument 4 samples.");
});

test('an S3M\'s refusals name Scream Tracker 3 (written out by hand)', () => {
  assert.equal(
    failureWords({ kind: 'format', error: { kind: 'refused', format: 's3m', reason: { kind: 'invalidHeader', field: 'orders' } } }),
    "That Scream Tracker 3 module's header is wrong: orders.",
  );
  assert.equal(
    failureWords({ kind: 'format', error: { kind: 'refused', format: 's3m', reason: { kind: 'truncated', what: 'pattern 3' } } }),
    'That Scream Tracker 3 module ends early, inside pattern 3.',
  );
});

test('the note over a song says its OPL FM instruments are silent, and counts the parts repaired (written out by hand)', () => {
  const opl: ParseWarning = { kind: 'oplSilent', what: 'instrument 2' };
  const repair: ParseWarning = { kind: 'sampleVolumeOutOfRange', what: 'instrument 1 sample 1', volume: 70 };
  assert.equal(warningWords([]), undefined);
  assert.equal(warningWords([opl, { ...opl, what: 'instrument 5' }]), 'OPL FM instruments are silent');
  assert.equal(warningWords([repair]), 'Repaired while reading: 1 part of this file');
  assert.equal(warningWords([repair, opl, repair]), 'OPL FM instruments are silent · Repaired while reading: 2 parts of this file');
});

test('what the player leaves unplayed is no repair: effects, volumes and notes counted by cell, packed samples by sample (written out by hand)', () => {
  const effects = (what: `pattern ${number}`, cells: number): ParseWarning => ({ kind: 'effectNotPlayed', what, cells });
  const nineteen = Array.from({ length: 19 }, (_, index) => effects(`pattern ${index + 8}`, 4));
  assert.equal(warningWords(nineteen), 'Not played: 76 effects');
  assert.equal(warningWords([effects('pattern 0', 1)]), 'Not played: 1 effect');
  assert.equal(
    warningWords([
      { kind: 'samplePacked', what: 'instrument 3 sample 1' },
      { kind: 'noteOutOfRange', what: 'pattern 2', cells: 2 },
      { kind: 'volumeNotPlayed', what: 'pattern 2', cells: 1 },
      effects('pattern 1', 3),
      { kind: 'truncated', what: 'instrument 3 sample 1' },
    ]),
    '1 sample is silent · Not played: 3 effects, 1 volume, 2 notes out of range · Repaired while reading: 1 part of this file',
  );
  assert.equal(
    warningWords([
      { kind: 'cellsPastLastChannel', what: 'pattern 1', cells: 120 },
      { kind: 'envelopeSustainOutOfRange', what: 'instrument 1', envelope: 'volume', sustainPoint: 9 },
      { kind: 'patternRowLeftOut', what: 'pattern 2' },
      { kind: 'patternRowsOutOfRange', what: 'pattern 3', rows: 0 },
    ]),
    'Not played: 120 cells past channel 64, 2 other parts · Repaired while reading: 1 part of this file',
  );
  assert.equal(warningWords([{ kind: 'sampleCountOutOfRange', samples: 300 }]), 'Not played: 1 other part');
  assert.deepEqual(warningDetails([effects('pattern 8', 4), { kind: 'orderOutOfRange', order: 3, pattern: 9 }]), [
    'Pattern 8: 4 effects not played',
    'Order 3 names pattern 9, which the file lacks: it plays as an empty pattern',
  ]);
});

const BY_KIND: { readonly [K in ParseWarning['kind']]: Extract<ParseWarning, { readonly kind: K }> } = {
  truncated: { kind: 'truncated', what: 'pattern 1' },
  shortHeader: { kind: 'shortHeader', what: 'instrument 1', bytes: 30 },
  orderOutOfRange: { kind: 'orderOutOfRange', order: 2, pattern: 7 },
  restartOutOfRange: { kind: 'restartOutOfRange', restartOrder: 9 },
  speedOutOfRange: { kind: 'speedOutOfRange', speed: 0 },
  tempoOutOfRange: { kind: 'tempoOutOfRange', tempo: 20 },
  globalVolumeOutOfRange: { kind: 'globalVolumeOutOfRange', globalVolume: 70 },
  keymapOutOfRange: { kind: 'keymapOutOfRange', what: 'instrument 1', notes: 3 },
  vibratoTypeOutOfRange: { kind: 'vibratoTypeOutOfRange', what: 'instrument 1', vibratoType: 5 },
  envelopePointsOutOfRange: { kind: 'envelopePointsOutOfRange', what: 'instrument 1', envelope: 'volume', points: 13, kept: 12 },
  envelopeValueOutOfRange: { kind: 'envelopeValueOutOfRange', what: 'instrument 1', envelope: 'panning', points: 2 },
  envelopeSustainOutOfRange: { kind: 'envelopeSustainOutOfRange', what: 'instrument 1', envelope: 'volume', sustainPoint: 9 },
  envelopeLoopOutOfRange: { kind: 'envelopeLoopOutOfRange', what: 'instrument 1', envelope: 'volume', loopName: 'loop', loopStart: 5, loopEnd: 2 },
  sampleVolumeOutOfRange: { kind: 'sampleVolumeOutOfRange', what: 'instrument 1 sample 1', volume: 70 },
  sampleLoopOutOfRange: { kind: 'sampleLoopOutOfRange', what: 'instrument 1 sample 1', loopName: 'loop', loopStart: 10, loopLength: 900 },
  sampleRateOutOfRange: { kind: 'sampleRateOutOfRange', what: 'instrument 1 sample 1', rate: 70000 },
  samplePacked: { kind: 'samplePacked', what: 'instrument 1 sample 1' },
  oplSilent: { kind: 'oplSilent', what: 'instrument 1' },
  noteOutOfRange: { kind: 'noteOutOfRange', what: 'pattern 0', cells: 1 },
  notePastModRange: { kind: 'notePastModRange', what: 'pattern 0', cells: 1 },
  volumeOutOfRange: { kind: 'volumeOutOfRange', what: 'pattern 0', cells: 1 },
  effectNotPlayed: { kind: 'effectNotPlayed', what: 'pattern 0', cells: 1 },
  volumeNotPlayed: { kind: 'volumeNotPlayed', what: 'pattern 0', cells: 1 },
  impulseValueOutOfRange: { kind: 'impulseValueOutOfRange', what: 'instrument 1', field: 'pitchPanSeparation', value: -40, played: -32 },
  envelopeLoopCut: { kind: 'envelopeLoopCut', what: 'instrument 1', envelope: 'pitch', loopName: 'sustain' },
  sampleCountOutOfRange: { kind: 'sampleCountOutOfRange', samples: 300 },
  patternRowsOutOfRange: { kind: 'patternRowsOutOfRange', what: 'pattern 0', rows: 2000 },
  patternRowLeftOut: { kind: 'patternRowLeftOut', what: 'pattern 0' },
  cellsPastLastChannel: { kind: 'cellsPastLastChannel', what: 'pattern 0', cells: 1 },
};
const EVERY_WARNING: readonly ParseWarning[] = Object.values(BY_KIND);

test('the page and the desktop player word and classify every kind of warning alike: both held to test/fixtures/warning-details.txt', () => {
  // Shared with crates/lighttracker-gtk/src/warning_words_tests.rs.
  const fixture = readFileSync(new URL('../../../../test/fixtures/warning-details.txt', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
  const lines = fixture.trimEnd().split('\n').map((line) => line.split('\t') as [string, string, string]);
  assert.deepEqual(lines.map(([kind]) => kind), Object.keys(BY_KIND), 'one line per kind, in the list\'s order');
  const isRepaired = (warning: ParseWarning): boolean =>
    warningWords([warning]) === 'Repaired while reading: 1 part of this file';
  for (const [kind, role, line] of lines) {
    assert.ok(role === 'repair' || role === 'unplayed', `${kind}: unexpected role '${role}'`);
    const warning = BY_KIND[kind as ParseWarning['kind']];
    assert.equal(isRepaired(warning), role === 'repair', `${kind}: isRepair matches shared fixture`);
    assert.deepEqual(warningDetails([warning]), [line], kind);
  }
  assert.ok(EVERY_WARNING.some(isRepaired) && !EVERY_WARNING.every(isRepaired), 'premise: both answers occur');
  assert.equal(warningDetails(EVERY_WARNING).length, EVERY_WARNING.length);
  assert.deepEqual(warningDetails([{ ...BY_KIND.keymapOutOfRange, notes: 1 }, { ...BY_KIND.noteOutOfRange, cells: 2 }]), [
    'Instrument 1: 1 note names a sample it lacks and plays its first',
    'Pattern 0: 2 notes past B-7 play no note',
  ]);
  assert.deepEqual(
    warningDetails([
      { ...BY_KIND.envelopeLoopOutOfRange, loopName: 'sustain', loopStart: 1, loopEnd: 5 },
      { ...BY_KIND.sampleLoopOutOfRange, loopName: 'sustain' },
    ]),
    [
      "Instrument 1: its volume envelope's sustain loop is out of range: it does not sustain",
      'Instrument 1 sample 1: its sustain loop runs past its end or is too short: cut to the sample, or not played',
    ],
  );
});

test('the interpolations go by the names people know them by, the export naming each but the first, and I turns through them in order (written out by hand)', () => {
  assert.deepEqual(
    INTERPOLATION_MODES.map((mode) => [INTERPOLATION_WORDS[mode].name, interpolationNote(mode)]),
    [
      ['Nearest', 'Files are read with Nearest interpolation, as you listen.'],
      ['Linear', undefined],
      ['Cubic', 'Files are read with Cubic interpolation, as you listen.'],
    ],
  );
  assert.equal(INTERPOLATION_WORDS.none.sound, 'Zero-order hold, crisp and aliased');
  assert.deepEqual(INTERPOLATION_MODES.map(nextInterpolation), ['linear', 'cubic', 'none']);
});

test('the MOD filters go by the names people know them by, the export naming each but off, the hint saying what they are, and F turns through them in order (written out by hand)', () => {
  assert.deepEqual(
    MOD_FILTERS.map((model) => [MOD_FILTER_WORDS[model], modFilterNote(model)]),
    [
      ['Off', undefined],
      ['A500', "MOD files are heard through the A500 filter, as you listen."],
      ['A1200', "MOD files are heard through the A1200 filter, as you listen."],
    ],
  );
  assert.equal(MOD_FILTER_HINT, "Hardware low-pass and LED filter stage, on MOD files only.");
  assert.deepEqual(MOD_FILTERS.map(nextModFilter), ['a500', 'a1200', 'off']);
});

test('"Play as" modes go by the names people know them by, the export naming OpenMPT, the hint saying what they are, and C turns through them in order (written out by hand)', () => {
  assert.deepEqual(
    PLAY_AS_MODES.map((mode) => [PLAY_AS_WORDS[mode], playAsNote(mode)]),
    [
      ['Tracker', undefined],
      ['OpenMPT', 'Files are read as OpenMPT plays them, as you listen.'],
    ],
  );
  assert.equal(PLAY_AS_HINT, "How files are read: each format's tracker, or OpenMPT.");
  assert.deepEqual(PLAY_AS_MODES.map(nextPlayAs), ['openmpt', 'tracker']);
});

test('an MTM\'s, an STM\'s and a ULT\'s refusals name MultiTracker, Scream Tracker 2 and UltraTracker (written out by hand)', () => {
  const refused = (error: Extract<Failure, { readonly kind: 'format' }>['error']): string => failureWords({ kind: 'format', error });
  assert.equal(refused({ kind: 'refused', format: 'mtm', reason: { kind: 'invalidHeader', field: 'rows' } }), "That MultiTracker module's header is wrong: rows.");
  assert.equal(refused({ kind: 'refused', format: 'mtm', reason: { kind: 'truncated', what: 'track 2' } }), 'That MultiTracker module ends early, inside track 2.');
  assert.equal(refused({ kind: 'refused', format: 'stm', reason: { kind: 'invalidHeader', field: 'global volume' } }), "That Scream Tracker 2 module's header is wrong: global volume.");
  assert.equal(refused({ kind: 'refused', format: 'stm', reason: { kind: 'truncated', what: 'the order table' } }), 'That Scream Tracker 2 module ends early, inside the order table.');
  assert.equal(refused({ kind: 'refused', format: 'ult', reason: { kind: 'invalidHeader', field: 'channels' } }), "That UltraTracker module's header is wrong: channels.");
  assert.equal(refused({ kind: 'refused', format: 'ult', reason: { kind: 'truncated', what: 'instrument 3' } }), 'That UltraTracker module ends early, inside instrument 3.');
});

test('a 669\'s and a FAR\'s refusals name Composer 669 and Farandole Composer (written out by hand)', () => {
  assert.equal(
    failureWords({ kind: 'format', error: { kind: 'refused', format: '669', reason: { kind: 'invalidHeader', field: 'sample length' } } }),
    "That Composer 669 module's header is wrong: sample length.",
  );
  assert.equal(
    failureWords({ kind: 'format', error: { kind: 'refused', format: '669', reason: { kind: 'truncated', what: 'pattern 2' } } }),
    'That Composer 669 module ends early, inside pattern 2.',
  );
  assert.equal(
    failureWords({ kind: 'format', error: { kind: 'refused', format: 'far', reason: { kind: 'invalidHeader', field: 'header length' } } }),
    "That Farandole Composer module's header is wrong: header length.",
  );
  assert.equal(
    failureWords({ kind: 'format', error: { kind: 'refused', format: 'far', reason: { kind: 'truncated', what: 'the order table' } } }),
    'That Farandole Composer module ends early, inside the order table.',
  );
});

test('a MOD\'s refusals name ProTracker (written out by hand)', () => {
  const refused = (error: Extract<Failure, { readonly kind: 'format' }>['error']): string => failureWords({ kind: 'format', error });
  assert.equal(refused({ kind: 'refused', format: 'mod', reason: { kind: 'invalidHeader', field: 'samples' } }), "That ProTracker module's header is wrong: samples.");
  assert.equal(refused({ kind: 'refused', format: 'mod', reason: { kind: 'truncated', what: 'pattern 3' } }), 'That ProTracker module ends early, inside pattern 3.');
});
