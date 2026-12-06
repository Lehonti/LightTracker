import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { MOD_FILTERS, INTERPOLATION_MODES, PLAY_AS_MODES, STEREO_SEPARATION } from '../engine/protocol.ts';
import { MAX_IMPORT_FILES } from '../import/plan.ts';
import { entryId, REPEATS } from '../playlist/playlist.ts';
import { parseSession, restoredPlaylist, sessionRecord, type SessionProblem, type StoredSession } from './session.ts';

type SessionField = Extract<SessionProblem, { readonly kind: 'invalidField' }>['field'];

const SEED = 20261113;

const session: fc.Arbitrary<StoredSession> = fc
  .uniqueArray(fc.integer({ min: 1, max: 1_000_000 }), { maxLength: 30 })
  .chain((ids) =>
    fc.record(
      {
        entries: fc.tuple(...ids.map((id) =>
          fc.record({ name: fc.string({ minLength: 1, maxLength: 12 }), folder: fc.constantFrom('', 'a/', 'a/b/'), bytes: fc.nat() }, { noNullPrototype: true })
            .map(({ name, folder, bytes }) => ({ id: entryId(id), name, path: `${folder}${name}`, bytes })))),
        current: ids.length === 0 ? fc.constant(undefined) : fc.option(fc.constantFrom(...ids).map(entryId), { nil: undefined }),
        repeat: fc.constantFrom(...REPEATS),
        shuffle: fc.option(fc.shuffledSubarray(ids, { minLength: ids.length, maxLength: ids.length }).map((order) => order.map(entryId)), { nil: undefined }),
        position: fc.double({ min: 0, max: 3600, noNaN: true }),
        volume: fc.double({ min: 0, max: 1, noNaN: true }),
        stereoSeparation: fc.double({ min: STEREO_SEPARATION.least, max: STEREO_SEPARATION.most, noNaN: true }),
        interpolation: fc.constantFrom(...INTERPOLATION_MODES),
        modFilter: fc.constantFrom(...MOD_FILTERS),
        playAs: fc.constantFrom(...PLAY_AS_MODES),
        subsong: fc.nat({ max: 9 }),
      },
      { noNullPrototype: true },
    ),
  );

test(`a session stored and read back is the same session (seed ${SEED})`, () => {
  let withEntries = 0;
  fc.assert(
    fc.property(session, (original) => {
      if (original.entries.length > 0) withEntries++;
      // JSON round-trip is at least as strict as IndexedDB structured clone for these plain records.
      const stored: unknown = JSON.parse(JSON.stringify(sessionRecord(original)));
      assert.deepEqual(parseSession(stored), { ok: true, value: original });
    }),
    { seed: SEED, numRuns: 300 },
  );
  assert.ok(withEntries > 200, `only ${withEntries} sessions had entries`);
});

const VALID = {
  version: 1,
  entries: [{ id: 1, name: 'a.xm', path: 'x/a.xm', bytes: 10 }, { id: 2, name: 'b.xm', path: 'b.xm', bytes: 20 }],
  current: 2,
  repeat: 'all',
  shuffle: [2, 1],
  position: 12.5,
  volume: 0.8,
  stereoSeparation: 150,
  interpolation: 'cubic',
  subsong: 2,
  modFilter: 'a500',
  playAs: 'openmpt',
};

// Captured outputs of sessionRecord() from prior schema commits; verifies backward-compatible restore.
const BEFORE_SEPARATION_TEXT =
  '{"version":1,"entries":[{"id":1,"name":"a.xm","path":"x/a.xm","bytes":10},{"id":2,"name":"b.xm","path":"b.xm","bytes":20}],"current":2,"repeat":"all","shuffle":[2,1],"position":12.5,"volume":0.8}';
const BEFORE_SEPARATION: unknown = JSON.parse(BEFORE_SEPARATION_TEXT);
const BEFORE_INTERPOLATION_TEXT =
  '{"version":1,"entries":[{"id":1,"name":"a.xm","path":"x/a.xm","bytes":10},{"id":2,"name":"b.xm","path":"b.xm","bytes":20}],"current":2,"repeat":"all","shuffle":[2,1],"position":12.5,"volume":0.8,"stereoSeparation":150}';
const BEFORE_INTERPOLATION: unknown = JSON.parse(BEFORE_INTERPOLATION_TEXT);
const BEFORE_SUBSONG_TEXT =
  '{"version":1,"entries":[{"id":1,"name":"a.xm","path":"x/a.xm","bytes":10},{"id":2,"name":"b.xm","path":"b.xm","bytes":20}],"current":2,"repeat":"all","shuffle":[2,1],"position":12.5,"volume":0.8,"stereoSeparation":150,"interpolation":"cubic"}';
const BEFORE_SUBSONG: unknown = JSON.parse(BEFORE_SUBSONG_TEXT);
const BEFORE_MOD_FILTER_TEXT =
  '{"version":1,"entries":[{"id":1,"name":"a.xm","path":"x/a.xm","bytes":10},{"id":2,"name":"b.xm","path":"b.xm","bytes":20}],"current":2,"repeat":"all","shuffle":[2,1],"position":12.5,"volume":0.8,"stereoSeparation":150,"interpolation":"cubic","subsong":2}';
const BEFORE_MOD_FILTER: unknown = JSON.parse(BEFORE_MOD_FILTER_TEXT);
const BEFORE_PLAY_AS_TEXT =
  '{"version":1,"entries":[{"id":1,"name":"a.xm","path":"x/a.xm","bytes":10},{"id":2,"name":"b.xm","path":"b.xm","bytes":20}],"current":2,"repeat":"all","shuffle":[2,1],"position":12.5,"volume":0.8,"stereoSeparation":150,"interpolation":"cubic","subsong":2,"modFilter":"a500"}';
const BEFORE_PLAY_AS: unknown = JSON.parse(BEFORE_PLAY_AS_TEXT);

test('what this build keeps, its later fields taken out, is the record each build before it kept', () => {
  const read = parseSession(VALID);
  assert.ok(read.ok, JSON.stringify(read));
  const record = sessionRecord(read.value);
  const without = (later: readonly string[]): unknown =>
    JSON.parse(JSON.stringify(Object.fromEntries(Object.entries(record).filter(([key]) => !later.includes(key)))));
  assert.deepEqual(without(['playAs']), BEFORE_PLAY_AS, '0f42dab');
  assert.deepEqual(without(['modFilter', 'playAs']), BEFORE_MOD_FILTER, '0815587');
  assert.deepEqual(without(['subsong', 'modFilter', 'playAs']), BEFORE_SUBSONG, '10b1bcb');
  assert.deepEqual(without(['interpolation', 'subsong', 'modFilter', 'playAs']), BEFORE_INTERPOLATION, 'c8eba36');
  assert.deepEqual(without(['stereoSeparation', 'interpolation', 'subsong', 'modFilter', 'playAs']), BEFORE_SEPARATION, '31d5893');
  assert.deepEqual(
    [record['stereoSeparation'], record['interpolation'], record['subsong'], record['modFilter'], record['playAs']],
    [150, 'cubic', 2, 'a500', 'openmpt'],
    'the premise: the record does hold them',
  );
});

test('a session kept before the stereo separation existed resumes as it was, at 100', () => {
  const read = parseSession(BEFORE_SEPARATION);
  assert.ok(read.ok, JSON.stringify(read));
  assert.deepEqual(read.value, {
    entries: VALID.entries.map((entry) => ({ ...entry, id: entryId(entry.id) })),
    current: entryId(2),
    repeat: 'all',
    shuffle: [entryId(2), entryId(1)],
    position: 12.5,
    volume: 0.8,
    stereoSeparation: STEREO_SEPARATION.neutral,
    interpolation: 'linear',
    modFilter: 'off',
    playAs: 'tracker',
    subsong: 0,
  });
});

test('the stereo separation round-trips at 0, 50 and 200, and is refused, as the volume is, out of range or not a number', () => {
  for (const stereoSeparation of [0, 50, 200]) {
    const read = parseSession(JSON.parse(JSON.stringify({ ...VALID, stereoSeparation })));
    assert.ok(read.ok && read.value.stereoSeparation === stereoSeparation, `${stereoSeparation}`);
    assert.deepEqual(parseSession(sessionRecord(read.value)), read, `${stereoSeparation}: written and read again`);
  }
  const { stereoSeparation: _left, ...withoutField } = VALID;
  assert.deepEqual(parseSession(withoutField), { ok: true, value: { ...parseSessionValue(VALID), stereoSeparation: 100 } }, 'a record without the field is at 100');
  for (const stereoSeparation of [-1, 200.5, Number.NaN, Infinity, '100', null]) {
    assert.deepEqual(parseSession({ ...VALID, stereoSeparation }), { ok: false, error: { kind: 'invalidField', field: 'stereo separation' } }, String(stereoSeparation));
  }
});

test('a session kept before the interpolation could be chosen resumes linear, as its page played it', () => {
  assert.deepEqual(parseSession(BEFORE_INTERPOLATION), { ok: true, value: { ...parseSessionValue(VALID), interpolation: 'linear', subsong: 0, modFilter: 'off', playAs: 'tracker' } });
});

test('a session kept before a file\'s later songs could be chosen resumes its first song', () => {
  assert.deepEqual(parseSession(BEFORE_SUBSONG), { ok: true, value: { ...parseSessionValue(VALID), subsong: 0, modFilter: 'off', playAs: 'tracker' } });
});

test('a session kept before the Amiga output could be chosen resumes with none, as its page played every song', () => {
  assert.deepEqual(parseSession(BEFORE_MOD_FILTER), { ok: true, value: { ...parseSessionValue(VALID), modFilter: 'off', playAs: 'tracker' } });
});

test('a session kept before "Play as" could be chosen resumes as Tracker, as its page played every song', () => {
  assert.deepEqual(parseSession(BEFORE_PLAY_AS), { ok: true, value: { ...parseSessionValue(VALID), playAs: 'tracker' } });
});

test('each "Play as" mode round-trips, and anything but one of the engine\'s modes is refused by name', () => {
  for (const playAs of PLAY_AS_MODES) {
    const read = parseSession(JSON.parse(JSON.stringify({ ...VALID, playAs })));
    assert.ok(read.ok && read.value.playAs === playAs, playAs);
    assert.deepEqual(parseSession(sessionRecord(read.value)), read, `${playAs}: written and read again`);
  }
  for (const playAs of ['Tracker', 'OpenMPT', 'libopenmpt', '', 1, null, ['openmpt']]) {
    assert.deepEqual(parseSession({ ...VALID, playAs }), { ok: false, error: { kind: 'invalidField', field: 'Play as' } }, JSON.stringify(playAs));
  }
});

test('each Amiga output round-trips, and anything but one of the engine\'s outputs is refused by name', () => {
  for (const modFilter of MOD_FILTERS) {
    const read = parseSession(JSON.parse(JSON.stringify({ ...VALID, modFilter })));
    assert.ok(read.ok && read.value.modFilter === modFilter, modFilter);
    assert.deepEqual(parseSession(sessionRecord(read.value)), read, `${modFilter}: written and read again`);
  }
  for (const modFilter of ['A500', 'A1200', 'on', '', 1, null, ['a1200']]) {
    assert.deepEqual(parseSession({ ...VALID, modFilter }), { ok: false, error: { kind: 'invalidField', field: 'MOD filter' } }, JSON.stringify(modFilter));
  }
});

test('the current entry\'s song round-trips, and anything but a whole number from 0 is refused by name', () => {
  for (const subsong of [0, 1, 7]) {
    const read = parseSession(JSON.parse(JSON.stringify({ ...VALID, subsong })));
    assert.ok(read.ok && read.value.subsong === subsong, `${subsong}`);
    assert.deepEqual(parseSession(sessionRecord(read.value)), read, `${subsong}: written and read again`);
  }
  for (const subsong of [-1, 1.5, Number.NaN, Infinity, '1', null]) {
    assert.deepEqual(parseSession({ ...VALID, subsong }), { ok: false, error: { kind: 'invalidField', field: 'subsong' } }, String(subsong));
  }
});

test('each interpolation round-trips, and anything but one of the engine\'s modes is refused by name', () => {
  for (const interpolation of INTERPOLATION_MODES) {
    const read = parseSession(JSON.parse(JSON.stringify({ ...VALID, interpolation })));
    assert.ok(read.ok && read.value.interpolation === interpolation, interpolation);
    assert.deepEqual(parseSession(sessionRecord(read.value)), read, `${interpolation}: written and read again`);
  }
  for (const interpolation of ['nearest', 'Linear', '', 1, null, ['cubic']]) {
    assert.deepEqual(parseSession({ ...VALID, interpolation }), { ok: false, error: { kind: 'invalidField', field: 'interpolation' } }, JSON.stringify(interpolation));
  }
});

function parseSessionValue(raw: unknown): StoredSession {
  const read = parseSession(raw);
  if (!read.ok) throw new Error(`refused: ${JSON.stringify(read.error)}`);
  return read.value;
}

test('the valid record reads as its session, and its entries come back pending', () => {
  const read = parseSession(VALID);
  assert.ok(read.ok);
  assert.equal(read.value.current, 2);
  assert.deepEqual(restoredPlaylist(read.value).entries.map((entry) => entry.info.kind), ['pending', 'pending']);
});

test('a record that is not this version of a session says so', () => {
  assert.deepEqual(parseSession(null), { ok: false, error: { kind: 'notASession' } });
  assert.deepEqual(parseSession('x'), { ok: false, error: { kind: 'notASession' } });
  assert.deepEqual(parseSession({ ...VALID, version: 2 }), { ok: false, error: { kind: 'otherVersion', version: 2 } });
});

test('each field outside its range is refused by name, never read as a default', () => {
  const cases: readonly (readonly [SessionField, Record<string, unknown>])[] = [
    ['entries', { entries: 'many' }],
    ['entries', { entries: [null] }],
    ['entry id', { entries: [{ ...VALID.entries[0], id: 0 }] }],
    ['entry id', { entries: [{ ...VALID.entries[0], id: 1.5 }] }],
    ['entry name', { entries: [{ ...VALID.entries[0], name: '' }] }],
    ['entry path', { entries: [{ ...VALID.entries[0], path: 7 }] }],
    ['entry bytes', { entries: [{ ...VALID.entries[0], bytes: -1 }] }],
    ['duplicate entry id', { entries: [VALID.entries[0], VALID.entries[0]], current: 1, shuffle: null }],
    ['current', { current: 3 }],
    ['current', { current: undefined }],
    ['repeat', { repeat: 'twice' }],
    ['shuffle', { shuffle: [2] }],
    ['shuffle', { shuffle: [2, 2] }],
    ['shuffle', { shuffle: [2, 3] }],
    ['position', { position: -1 }],
    ['position', { position: Number.NaN }],
    ['volume', { volume: 1.5 }],
    ['volume', { volume: '1' }],
    [
      'entries',
      {
        entries: Array.from({ length: MAX_IMPORT_FILES + 1 }, (_, i) => ({
          id: i + 1,
          name: `s${i}.xm`,
          path: `s${i}.xm`,
          bytes: 10,
        })),
        current: null,
        shuffle: null,
      },
    ],
  ];
  for (const [name, change] of cases) {
    assert.deepEqual(parseSession({ ...VALID, ...change }), { ok: false, error: { kind: 'invalidField', field: name } }, `${name}: ${JSON.stringify(change)}`);
  }
});
