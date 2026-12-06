import assert from 'node:assert/strict';
import { test } from 'node:test';
import { MODULE_MAX_BYTES } from '../web/src/lib/module.ts';
import { CORPUS } from './support/corpus.ts';
import { showcaseModule } from './support/showcase-modules.ts';
import { createNodeShippedHost } from './support/wasm-host.ts';

const STEREO_S3M_BYTES = showcaseModule('showcase-stereo.s3m');

function assertPlainOwnedData(value: unknown, path: string): void {
  if (value === null || value === undefined) return;
  const kind = typeof value;
  if (kind === 'boolean' || kind === 'number' || kind === 'string') return;
  assert.notEqual(kind, 'function', `${path}: function crossed host boundary`);
  assert.notEqual(kind, 'symbol', `${path}: symbol crossed host boundary`);
  if (ArrayBuffer.isView(value)) {
    assert.ok(!(value instanceof DataView), `${path}: DataView crossed host boundary`);
    assert.equal(value.byteOffset, 0, `${path}: TypedArray view has non-zero byteOffset`);
    assert.equal(value.byteLength, value.buffer.byteLength, `${path}: TypedArray shares larger ArrayBuffer`);
    return;
  }
  if (Array.isArray(value)) {
    for (const [index, item] of value.entries()) assertPlainOwnedData(item, `${path}[${index}]`);
    return;
  }
  assert.equal(Object.getPrototypeOf(value), Object.prototype, `${path}: non-plain class/Set/Map instance`);
  for (const [key, child] of Object.entries(value as Record<string, unknown>)) {
    assertPlainOwnedData(child, `${path}.${key}`);
  }
}

test('every host and session return value is structured-cloneable plain owned data and survives reuse and free()', () => {
  const host = createNodeShippedHost({ cacheRenderViews: false });
  const beforeLive = host.liveSessions();
  assert.equal(host.formatOf(STEREO_S3M_BYTES), 's3m');
  assert.equal(host.formatOf(new Uint8Array(0)), undefined);

  const callerBytes = STEREO_S3M_BYTES.slice();
  const opened = host.openSong(callerBytes);
  assert.equal(opened.ok, true);
  if (!opened.ok) return;
  const song = opened.value;
  assert.equal(host.liveSessions(), beforeLive + 1);

  callerBytes.fill(0);

  const facts = song.facts();
  const words = song.words();
  const pass48 = song.measure(48_000);

  for (const [label, item] of [
    ['facts', facts],
    ['words', words],
    ['pass48', pass48],
  ] as const) {
    assertPlainOwnedData(item, label);
    assert.deepEqual(structuredClone(item), item, `${label}: structuredClone mismatch`);
  }

  const factsSnapshot = structuredClone(facts);
  const wordsSnapshot = structuredClone(words);
  const passSnapshot = structuredClone(pass48);

  const engine = song.engine({ sampleRate: 48_000, mode: 'pass' });
  assert.equal(host.liveSessions(), beforeLive + 2);

  song.free();
  song.free();
  assert.equal(host.liveSessions(), beforeLive + 1);
  assert.throws(() => song.facts());
  assert.throws(() => song.words());
  assert.throws(() => song.measure(48_000));
  assert.throws(() => song.engine({ sampleRate: 48_000, mode: 'pass' }));

  const left = new Float32Array(256);
  const right = new Float32Array(256);
  engine.render(left, right, 256, 0);
  const view = engine.view();
  assertPlainOwnedData(view, 'view');
  assert.deepEqual(structuredClone(view), view);
  const viewSnapshot = structuredClone(view);

  engine.render(left, right, 256, 0);
  engine.free();
  engine.free();
  assert.equal(host.liveSessions(), beforeLive);

  assert.deepEqual(facts, factsSnapshot);
  assert.deepEqual(words, wordsSnapshot);
  assert.deepEqual(pass48, passSnapshot);
  assert.deepEqual(view, viewSnapshot);

  assert.throws(() => engine.view());
  assert.throws(() => engine.ended());
  assert.throws(() => engine.songFrame());
  assert.throws(() => engine.mode());
  assert.throws(() => engine.setMode('loop'));
  assert.throws(() => engine.stereoSeparation());
  assert.throws(() => engine.setStereoSeparation(100));
  assert.throws(() => engine.setMuted(0, true));
  assert.throws(() => engine.seek(0, 0));
  assert.throws(() => engine.seekFrame(0));
  assert.throws(() => engine.render(left, right, 16, 0));
});

test('pass cache scopes by (song, sampleRate) and out-of-domain inputs obey total contracts', () => {
  const host = createNodeShippedHost({ cacheRenderViews: false });
  const craft = CORPUS.find((entry) => entry.kind === 'crafted' && entry.format === 'xm');
  assert.ok(craft !== undefined);
  const opened = host.openSong(craft.bytes());
  assert.equal(opened.ok, true);
  if (!opened.ok) return;
  const song = opened.value;
  try {
    const measuredBefore = host.passesMeasured();
    const p44 = song.measure(44_100);
    assert.equal(host.passesMeasured(), measuredBefore + 1);
    const p48 = song.measure(48_000);
    assert.equal(host.passesMeasured(), measuredBefore + 2);
    assert.notEqual(p44.frames, p48.frames);

    const p48None = song.measure(48_000, 'none');
    assert.equal(host.passesMeasured(), measuredBefore + 2);
    assert.equal(p48None.frames, p48.frames);
    const p48Custom = song.measure(48_000, 24_000);
    assert.equal(host.passesMeasured(), measuredBefore + 2);
    assert.equal(p48Custom.frames, p48.frames);
    const p22 = song.measure(22_050);
    assert.equal(host.passesMeasured(), measuredBefore + 3);
    assert.notEqual(p22.frames, p48.frames);
    assert.equal(song.measure(22_050).frames, p22.frames);
    assert.equal(host.passesMeasured(), measuredBefore + 3);

    const lastOrder = song.facts().module.orders.length - 1;
    const eng48 = song.engine({ sampleRate: 48_000, mode: 'pass' });
    try {
      assert.equal(host.passesMeasured(), measuredBefore + 3);
      assert.throws(() => eng48.setStereoSeparation(Number.NaN), RangeError);
      eng48.setStereoSeparation(-50);
      assert.equal(eng48.stereoSeparation(), 0);
      eng48.setStereoSeparation(Number.POSITIVE_INFINITY);
      assert.equal(eng48.stereoSeparation(), 200);
      eng48.setStereoSeparation(100);

      assert.throws(() => eng48.seek(Number.NaN, 0), RangeError);
      assert.throws(() => eng48.seek(0, Number.NaN), RangeError);
      eng48.seek(-5, -3);
      assert.equal(eng48.view().order, 0);
      assert.equal(eng48.view().row, 0);
      eng48.seek(999, 999);
      assert.equal(eng48.view().order, lastOrder);

      eng48.seekFrame(Number.NaN);
      assert.equal(eng48.songFrame(), 0);
      eng48.seekFrame(-100);
      assert.equal(eng48.songFrame(), 0);

      const baseL = new Float32Array(2_048);
      const baseR = new Float32Array(2_048);
      eng48.render(baseL, baseR, baseL.length, 0);
      assert.ok(baseL.some((sample) => sample !== 0) || baseR.some((sample) => sample !== 0), 'premise: audible before out-of-range mutes');

      eng48.seekFrame(0);
      eng48.setMuted(-1, true);
      eng48.setMuted(999, true);
      eng48.setMuted(1.5, true);
      const afterL = new Float32Array(2_048);
      const afterR = new Float32Array(2_048);
      eng48.render(afterL, afterR, afterL.length, 0);
      assert.deepEqual(afterL, baseL);
      assert.deepEqual(afterR, baseR);

      const buf = new Float32Array(16);
      assert.throws(() => eng48.render(buf, buf, -1, 0), RangeError);
      assert.throws(() => eng48.render(buf, buf, 4, -1), RangeError);
      assert.throws(() => eng48.render(buf, buf, 1.5, 0), RangeError);
      assert.throws(() => eng48.render(buf, buf, 16, 1), RangeError);
    } finally {
      eng48.free();
    }

    assert.throws(() => song.measure(48_000, 0), RangeError);
    assert.throws(() => song.measure(48_000, Number.NaN), RangeError);
  } finally {
    song.free();
  }

  const oversized = host.openSong(new Uint8Array(MODULE_MAX_BYTES + 1));
  assert.deepEqual(oversized, { ok: false, error: { kind: 'tooLarge', bytes: MODULE_MAX_BYTES + 1 } });
});
