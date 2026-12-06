import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { RULE_VALUES, type PlaybackRules } from '../web/src/lib/module.ts';

const REPO_ROOT = fileURLToPath(new URL('../', import.meta.url));
const DECISIONS_PATH = join(REPO_ROOT, 'docs/playback-decisions.md');

type RuleFlip<K extends keyof PlaybackRules = keyof PlaybackRules> = {
  readonly kind: 'ruleFlip';
  readonly rule: K;
  readonly openmptValue: PlaybackRules[K];
  readonly testFile: string;
};

type ReaderFlip = {
  readonly kind: 'readerFlip';
  readonly mechanism: string;
  readonly testFile: string;
};

type ExclusionEntry = {
  readonly kind: 'exclusion';
  readonly exclusion: 1 | 2 | 3 | 4 | 5;
  readonly reason: string;
  readonly partialFlip?: {
    readonly rule: keyof PlaybackRules;
    readonly openmptValue: string;
    readonly testFile: string;
  };
};

type AgreesEntry = {
  readonly kind: 'agrees';
  readonly reason: string;
};

type Disposition = RuleFlip | ReaderFlip | ExclusionEntry | AgreesEntry;

interface DecisionCensusEntry {
  readonly prefix: string;
  readonly disposition: Disposition;
}

const DECISION_CENSUS: readonly DecisionCensusEntry[] = [
  {
    prefix: "- An XM's E8x plays nothing >",
    disposition: { kind: 'ruleFlip', rule: 'extendedPan', openmptValue: 's3m15', testFile: 'crates/lighttracker-fixtures/tests/engine_xm.rs' },
  },
  {
    prefix: '- The fourth vibrato and tremolo wave (E43, E73) is a square >',
    disposition: { kind: 'ruleFlip', rule: 'randomWave', openmptValue: 'table', testFile: 'crates/lighttracker-fixtures/tests/engine_xm.rs' },
  },
  {
    prefix: "- An STM's Cxy breaks to decimal row xy >",
    disposition: { kind: 'exclusion', exclusion: 1, reason: 'libopenmpt Load_stm.cpp BCD arithmetic bug' },
  },
  {
    prefix: "- An XM's tick keeps its exact length, the fraction of a frame carried >",
    disposition: { kind: 'ruleFlip', rule: 'tickFrames', openmptValue: 'truncated', testFile: 'crates/lighttracker-fixtures/tests/engine_xm.rs' },
  },
  {
    prefix: "- Every XM plays by FastTracker 2's rules >",
    disposition: {
      kind: 'exclusion',
      exclusion: 5,
      reason: 'ModPlug Tracker XM ~40 compat effect resets are not built; MixLevels::Original + linear pan law flip',
      partialFlip: { rule: 'panLaw', openmptValue: 'linear', testFile: 'crates/lighttracker-fixtures/tests/engine_xm.rs' },
    },
  },
  {
    prefix: "- An S3M plays by its header's stereo bit and by Scream Tracker 3's periods >",
    disposition: { kind: 'ruleFlip', rule: 'middleCNotes', openmptValue: 'wholeHertz', testFile: 'crates/lighttracker-fixtures/tests/engine_s3m.rs' },
  },
  {
    prefix: "- A MOD's note beside a tone portamento, on a channel that plays nothing, stays silent >",
    disposition: { kind: 'ruleFlip', rule: 'tonePortaOnStopped', openmptValue: 'startsOnUntouched', testFile: 'crates/lighttracker-fixtures/tests/engine_mod.rs' },
  },
  {
    prefix: "- A MOD's sample number with no note started (alone, or beside a tone portamento)",
    disposition: { kind: 'ruleFlip', rule: 'sampleVolume', openmptValue: 'swapsPlayingAtLoopEnd', testFile: 'crates/lighttracker-fixtures/tests/engine_mod.rs' },
  },
  {
    prefix: "- A loop that starts at its sample's first frame and ends before its last, in a MOD",
    disposition: { kind: 'ruleFlip', rule: 'sampleLoops', openmptValue: 'plain', testFile: 'crates/lighttracker-fixtures/tests/engine_mod.rs' },
  },
  {
    prefix: "- A MOD's 8xx pans, 0x00 left to 0xFF right",
    disposition: { kind: 'ruleFlip', rule: 'extendedPan', openmptValue: 's3m15', testFile: 'crates/lighttracker-fixtures/tests/engine_mod.rs' },
  },
  {
    prefix: "- A MOD's EFx inverts its channel's named sample's loop",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 in every MOD' },
  },
  {
    prefix: "- A MOD's pattern delay (EEx), in a file read in ProTracker's mode",
    disposition: { kind: 'ruleFlip', rule: 'patternDelayRepeats', openmptValue: 'holdFirstTick', testFile: 'crates/lighttracker-fixtures/tests/engine_mod.rs' },
  },
  {
    prefix: "- A MOD read outside ProTracker's mode (a note outside the 3-octave MOD range",
    disposition: { kind: 'ruleFlip', rule: 'channelFinetune', openmptValue: 'sticky', testFile: 'crates/lighttracker-fixtures/tests/engine_mod.rs' },
  },
  {
    prefix: "- A MOD read outside ProTracker's mode holds its periods within the frequency model's bounds",
    disposition: { kind: 'ruleFlip', rule: 'periodLimits', openmptValue: 'openmptMod', testFile: 'crates/lighttracker-fixtures/tests/engine_mod.rs' },
  },
  {
    prefix: '- An order that names a pattern the file never stored plays as a blank pattern',
    disposition: { kind: 'ruleFlip', rule: 'missingPattern', openmptValue: 'skip', testFile: 'crates/lighttracker-fixtures/tests/engine_core.rs' },
  },
  {
    prefix: "- A jump across an order list's end code is followed",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 order-list traversal' },
  },
  {
    prefix: '- An order list that starts with end codes or markers plays from its first entry',
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3' },
  },
  {
    prefix: "- Where a song's own pass leaves its order list",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 restart and break handling' },
  },
  {
    prefix: "- A UltraTracker module's notes play at rates in whole hertz",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 ULT rates' },
  },
  {
    prefix: "- A MultiTracker module's notes play by FastTracker 2's period table",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 MTM periods' },
  },
  {
    prefix: "- A FAR's note beside a tone portamento, on a voice whose sample has ended",
    disposition: { kind: 'ruleFlip', rule: 'tonePortaOnStopped', openmptValue: 'restartsSample', testFile: 'crates/lighttracker-fixtures/tests/engine_ult.rs' },
  },
  {
    prefix: "- An XM's sample finetune is read in FastTracker 2's steps",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 XM finetune precision' },
  },
  {
    prefix: '- A voice whose sample ends above silence stops there >',
    disposition: { kind: 'ruleFlip', rule: 'sampleEndDecay', openmptValue: 'offsetDecay', testFile: 'crates/lighttracker-fixtures/tests/engine_stm.rs' },
  },
  {
    prefix: "- A module's sub-songs start at the first order inside the format's order list",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 sub-song discovery' },
  },
  {
    prefix: '- An unwritten pattern played into during a later song plays 64 blank rows',
    disposition: { kind: 'ruleFlip', rule: 'missingPattern', openmptValue: 'skip', testFile: 'crates/lighttracker-engine/tests/subsongs.rs' },
  },
  {
    prefix: "- An STM's Cxy breaks to decimal row xy in later songs as in the first song >",
    disposition: { kind: 'exclusion', exclusion: 1, reason: 'libopenmpt Load_stm.cpp BCD arithmetic bug' },
  },
  {
    prefix: '- A FAR or 669 order list that starts with an end code stays refused',
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 restart past end code' },
  },
  {
    prefix: "- Every sub-song's measured pass stops at the first row boundary at or past 3,600 seconds >",
    disposition: { kind: 'exclusion', exclusion: 4, reason: 'resource bound on pass measurement duration' },
  },
  {
    prefix: '- A parameter stored without a command plays nothing and is no repair',
    disposition: { kind: 'readerFlip', mechanism: 'S3M reader drops SD0 cells in OpenMPT mode; .0A already matches', testFile: 'crates/lighttracker-fixtures/tests/engine_s3m.rs' },
  },
  {
    prefix: "- A FAR's command nibble 0 holds Farandole Composer's global functions",
    disposition: { kind: 'readerFlip', mechanism: 'FAR reader leaves nibble-0 global functions 03/04 unwarned in OpenMPT mode', testFile: 'crates/lighttracker-fixtures/tests/engine_far.rs' },
  },
  {
    prefix: '- Scream Tracker 2 keeps no parameter memory',
    disposition: { kind: 'ruleFlip', rule: 'effectMemory', openmptValue: 'shared', testFile: 'crates/lighttracker-fixtures/tests/engine_stm.rs' },
  },
  {
    prefix: '- An Impulse Tracker voice goes to a background voice by its New Note Action whether or not the listener has muted',
    disposition: { kind: 'exclusion', exclusion: 2, reason: 'listener mute control' },
  },
  {
    prefix: '- An Impulse Tracker background voice carries no row command',
    disposition: { kind: 'exclusion', exclusion: 3, reason: 'accident of libopenmpt leftover rowCommand copy' },
  },
  {
    prefix: '- An Impulse Tracker module mixes 64 background voices after its pattern channels',
    disposition: { kind: 'exclusion', exclusion: 4, reason: 'resource bound (64 snapshot slots vs 256)' },
  },
  {
    prefix: '- An Impulse Tracker file saved before version 2.14 plays nothing for `Zxx`',
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 pre-2.14 Zxx clearing' },
  },
  {
    prefix: "- Every IT file's resonant filter takes Impulse Tracker's coefficients",
    disposition: {
      kind: 'exclusion',
      exclusion: 5,
      reason: 'ModPlug Tracker IT ~55 compat effect resets are not built; ModPlug filter coefficients + MixLevels::Original flip',
      partialFlip: { rule: 'impulseFilter', openmptValue: 'modPlug', testFile: 'crates/lighttracker-fixtures/tests/engine_it.rs' },
    },
  },
  {
    prefix: '- An Impulse Tracker surround voice sounds at the center with its right side inverted',
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 stereo vs mono surround' },
  },
  {
    prefix: "- An Impulse Tracker sample's or instrument's default pan of 100 plays surround >",
    disposition: { kind: 'readerFlip', mechanism: 'IT reader maps default pan 100 to 64 (sample) and 32 (instrument) in OpenMPT mode', testFile: 'crates/lighttracker-fixtures/tests/engine_it.rs' },
  },
  {
    prefix: '- `S9E` and `S9F` in an Impulse Tracker file play nothing and are warned',
    disposition: { kind: 'ruleFlip', rule: 'impulseExtensions', openmptValue: 'openmpt', testFile: 'crates/lighttracker-fixtures/tests/engine_it.rs' },
  },
  {
    prefix: "- An XM under period frequencies plays FastTracker 2's own period table",
    disposition: { kind: 'ruleFlip', rule: 'relativeNotes', openmptValue: 'fastTrackerTableClamped', testFile: 'crates/lighttracker-fixtures/tests/engine_xm.rs' },
  },
  {
    prefix: "- An XM instrument's auto-vibrato type above 3 plays a sine",
    disposition: { kind: 'readerFlip', mechanism: 'XM reader maps auto-vibrato type 4 to VibratoType::Random unwarned in OpenMPT mode', testFile: 'crates/lighttracker-fixtures/tests/engine_xm.rs' },
  },
  {
    prefix: "- An XM's E3x plays FastTracker 2's glissando",
    disposition: { kind: 'ruleFlip', rule: 'glissando', openmptValue: 'whileSliding', testFile: 'crates/lighttracker-fixtures/tests/engine_xm.rs' },
  },
  {
    prefix: "- An S3M's S2x sets the middle-C rate of the channel's next notes",
    disposition: { kind: 'ruleFlip', rule: 'setFinetune', openmptValue: 'retunesPlaying', testFile: 'crates/lighttracker-fixtures/tests/engine_s3m.rs' },
  },
  {
    prefix: "- The note a channel holds follows a tone portamento under the trackers' commands",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 held note under portamento' },
  },
  {
    prefix: "- An MTM's arpeggio after a pitch slide, or a portamento midway",
    disposition: { kind: 'ruleFlip', rule: 'arpeggio', openmptValue: 'fromChannelNote', testFile: 'crates/lighttracker-fixtures/tests/engine_mtm.rs' },
  },
  {
    prefix: "- A MOD heard through the MOD filter plays libopenmpt 0.7.3's measured models",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 analog filter models' },
  },
  {
    prefix: '- Through a MOD filter every MOD the engine reads is filtered and plays its E0x as written',
    disposition: { kind: 'ruleFlip', rule: 'modFilterRule', openmptValue: 'off', testFile: 'crates/lighttracker-engine/tests/mod_filter.rs' },
  },
  {
    prefix: "- An Impulse Tracker header's tempo plays as the file states it",
    disposition: { kind: 'ruleFlip', rule: 'impulseExtensions', openmptValue: 'openmpt', testFile: 'crates/lighttracker-fixtures/tests/engine_it.rs' },
  },
  {
    prefix: "- A module's text (its title, its instruments' and samples' names, its message) reads in the character set",
    disposition: { kind: 'readerFlip', mechanism: 'XM reader selects Windows-1252 on ModPlug-marked files in OpenMPT mode', testFile: 'crates/lighttracker-fixtures/tests/engine_xm.rs' },
  },
  {
    prefix: "- A MultiTracker module's commands keep Scream Tracker 3's shared parameter memory",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 MTM shared memory' },
  },
  {
    prefix: "- An S3M's OPL FM drum instruments (types 3 to 7",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 silent unwarned OPL drums' },
  },
  {
    prefix: "- A FAR's note-port (3x) reaches its note in x eighths of a second",
    disposition: { kind: 'readerFlip', mechanism: 'FAR reader maps 3x to TonePorta(x << 2) in OpenMPT mode', testFile: 'crates/lighttracker-fixtures/tests/engine_far.rs' },
  },
  {
    prefix: "- A FAR's fine tempo (Dx, Ex) takes x ticks a second",
    disposition: { kind: 'readerFlip', mechanism: 'FAR reader ignores Dx/Ex in OpenMPT mode', testFile: 'crates/lighttracker-fixtures/tests/engine_far.rs' },
  },
  {
    prefix: "- A FAR's note offset (Cx) plays its cell's note and again",
    disposition: { kind: 'readerFlip', mechanism: 'FAR reader ignores Cx while keeping break slot in OpenMPT mode', testFile: 'crates/lighttracker-fixtures/tests/engine_far.rs' },
  },
  {
    prefix: "- An XM's arpeggio steps by FastTracker 2's tick timer",
    disposition: { kind: 'agrees', reason: 'matches libopenmpt 0.7.3 XM arpeggio and ProTracker arp table' },
  },
  {
    prefix: '- A sample played faster than the output rate is read by linear interpolation',
    disposition: { kind: 'exclusion', exclusion: 2, reason: 'listener interpolation option (band-limited sinc resampler)' },
  },
  {
    prefix: "- A FAR's retrigger (`4x`) repeats a cell's note",
    disposition: { kind: 'ruleFlip', rule: 'retrigger', openmptValue: 'laterTicks', testFile: 'crates/lighttracker-fixtures/tests/engine_far.rs' },
  },
];

function decisionBullets(): readonly string[] {
  const text = readFileSync(DECISIONS_PATH, 'utf8');
  const marker = '## Decisions';
  const start = text.indexOf(marker);
  assert.ok(start >= 0, `missing ${marker} heading in docs/playback-decisions.md`);
  return text
    .slice(start + marker.length)
    .split(/\r?\n/)
    .filter((line) => line.startsWith('- '));
}

function assertValidRuleValue(rule: keyof PlaybackRules, value: string, label: string): void {
  const allowed: readonly string[] = RULE_VALUES[rule];
  assert.ok(allowed.includes(value), `${label}: ${rule}=${value} not in RULE_VALUES (${allowed.join(', ')})`);
}

test('census: every decision line in playback-decisions.md is classified under PlayAs::Openmpt with valid rules and existing tests', () => {
  const bullets = decisionBullets();
  assert.ok(bullets.length >= 57, `premise: expected at least 57 decision bullets, found ${bullets.length}`);

  const matchedEntryIndices = new Set<number>();
  const unmatchedBullets: string[] = [];

  for (const bullet of bullets) {
    const matches = DECISION_CENSUS.map((entry, idx) => ({ entry, idx })).filter(({ entry }) => bullet.startsWith(entry.prefix));
    if (matches.length !== 1) {
      unmatchedBullets.push(`matches=${matches.length}: ${bullet.slice(0, 90)}`);
      continue;
    }
    const only = matches[0];
    if (only !== undefined) matchedEntryIndices.add(only.idx);
  }
  assert.deepEqual(unmatchedBullets, [], `unclassified or ambiguous decision bullets:\n${unmatchedBullets.join('\n')}`);

  const staleEntries = DECISION_CENSUS.filter((_, idx) => !matchedEntryIndices.has(idx)).map((entry) => entry.prefix);
  assert.deepEqual(staleEntries, [], `census entries with no matching decision bullet:\n${staleEntries.join('\n')}`);

  for (const { prefix, disposition } of DECISION_CENSUS) {
    if (disposition.kind === 'ruleFlip') {
      assertValidRuleValue(disposition.rule, disposition.openmptValue, prefix);
      assert.ok(existsSync(join(REPO_ROOT, disposition.testFile)), `missing test file ${disposition.testFile} for ${prefix}`);
    } else if (disposition.kind === 'readerFlip') {
      assert.ok(existsSync(join(REPO_ROOT, disposition.testFile)), `missing test file ${disposition.testFile} for ${prefix}`);
    } else if (disposition.kind === 'exclusion' && disposition.partialFlip !== undefined) {
      assertValidRuleValue(disposition.partialFlip.rule, disposition.partialFlip.openmptValue, prefix);
      assert.ok(existsSync(join(REPO_ROOT, disposition.partialFlip.testFile)), `missing test file ${disposition.partialFlip.testFile} for ${prefix}`);
    }
  }
});
