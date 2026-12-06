import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { evenly, labeled, showcaseModules, type Labeled } from '../../../../test/support/fixtures.ts';
import type { ChannelView } from '../engine/protocol.ts';
import type { Module, Sample } from '../module.ts';
import { sampleAt, scopeOf } from './scope.ts';

const SEED = 20261113;
const MODULES = showcaseModules();

const SAMPLES: readonly Labeled<Sample>[] = MODULES.flatMap(({ label, value }) =>
  value.instruments.flatMap((instrument, index) =>
    instrument.samples.map((sample, sampleIndex) => labeled(`${label}: instrument ${index + 1}, sample ${sampleIndex}`, sample)),
  ),
);

const LOOPED = SAMPLES.filter(({ value }) => value.loop.kind !== 'none');

const loopEnd = (sample: Sample): number => (sample.loop.kind === 'none' ? 0 : sample.loop.start + sample.loop.length);

function expectedSampleAt(sample: Sample, position: number): number {
  let at = position;
  if (sample.loop.kind === 'forward' && at >= sample.loop.start + sample.loop.length) {
    at = sample.loop.start + ((at - (sample.loop.start + sample.loop.length)) % sample.loop.length);
  } else if (sample.loop.kind === 'pingpong' && at >= sample.loop.start + sample.loop.length) {
    const phase = (at - sample.loop.start) % (2 * sample.loop.length);
    at = sample.loop.start + (phase < sample.loop.length ? phase : 2 * sample.loop.length - phase);
  }
  const frame = Math.floor(at);
  if (frame < 0 || frame >= sample.data.length) return 0;
  const here = sample.data[frame] ?? 0;
  const next = frame + 1 < sample.data.length ? (sample.data[frame + 1] ?? here) : here;
  return here + (next - here) * (at - frame);
}

test('the showcase samples hold every loop kind', () => {
  const kinds = new Set(SAMPLES.map(({ value }) => value.loop.kind));
  assert.deepStrictEqual([...kinds].sort(), ['forward', 'none', 'pingpong']);
});

test(`sampleAt folds loops and linearly interpolates at seeded random positions in every showcase sample (seed ${SEED})`, () => {
  const seen = { pastLoopEnd: 0, outside: 0, inside: 0 };
  const readings = fc.oneof(fc.constantFrom(...SAMPLES), fc.constantFrom(...LOOPED)).chain((sample) => {
    const { data, loop } = sample.value;
    const loopLength = loop.kind === 'none' ? 0 : loop.length;
    const end = loopEnd(sample.value);
    return fc.tuple(
      fc.constant(sample),
      fc.oneof(
        evenly(-4, data.length + 4),
        evenly(end - 2, end + 4 * loopLength + 2),
        fc.double({ min: -4, max: data.length + 4, noNaN: true }),
        fc.integer({ min: -8, max: 3 * Math.max(data.length, end) }),
      ),
    );
  });
  fc.assert(
    fc.property(readings, ([{ value: sample }, position]) => {
      assert.equal(sampleAt(sample, position), expectedSampleAt(sample, position), `sampleAt(${position})`);
      if (sample.loop.kind !== 'none' && position >= loopEnd(sample)) seen.pastLoopEnd++;
      if (position < 0 || position >= sample.data.length) seen.outside++;
      else seen.inside++;
    }),
    { seed: SEED, numRuns: 6000 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 500, `only ${count} readings: ${kind}`);
});

test('sampleAt matches its folding and boundary law at the edges of every showcase sample and its loop', () => {
  for (const { label, value: sample } of SAMPLES) {
    const end = loopEnd(sample);
    const length = sample.data.length;
    const start = sample.loop.kind === 'none' ? 0 : sample.loop.start;
    const loopLength = sample.loop.kind === 'none' ? 0 : sample.loop.length;
    const edges = [-1, -0.5, 0, 0.5, start, end - 1, end - 0.5, end, end + 0.5, end + loopLength, end + 2 * loopLength - 0.25, length - 1, length - 0.5, length, length + 1];
    for (const position of edges) assert.equal(sampleAt(sample, position), expectedSampleAt(sample, position), `${label}: sampleAt(${position})`);
  }
});

test('sampleAt reads stored frames exactly, and a forward loop repeats every loopLength frames', () => {
  for (const { label, value: sample } of SAMPLES) {
    const end = loopEnd(sample);
    const unlooped = sample.loop.kind === 'none' ? sample.data.length : Math.min(end, sample.data.length);
    for (let frame = 0; frame < unlooped; frame += 97) assert.equal(sampleAt(sample, frame), sample.data[frame], `${label}: frame ${frame}`);
    if (sample.loop.kind !== 'forward') continue;
    const loopLength = sample.loop.length;
    let sounding = 0;
    for (let position = end; position < end + 3 * loopLength; position += 31) {
      const value = sampleAt(sample, position);
      assert.equal(sampleAt(sample, position + loopLength), value, `${label}: ${position}`);
      if (value !== 0) sounding++;
    }
    assert.ok(sounding > 0, `${label}: no position past the loop end read a frame of the loop`);
  }
});

function channelsOf(module: Labeled<Module>): fc.Arbitrary<Labeled<ChannelView>> {
  const playable = module.value.instruments.flatMap((instrument, index) =>
    instrument.samples.map((sample, sampleIndex) => ({ instrument: index + 1, sampleIndex, frames: sample.data.length })),
  );
  const playing = fc.constantFrom(...playable).chain(({ instrument, sampleIndex, frames }) =>
    fc.record(
      {
        instrument: fc.constant(instrument),
        sampleIndex: fc.constant(sampleIndex),
        position: fc.oneof(evenly(0, frames), evenly(-50, 3 * frames)),
      },
      { noNullPrototype: true },
    ),
  );
  const lacking = fc.record(
    {
      instrument: fc.option(fc.integer({ min: 1, max: module.value.instruments.length + 1 }), { nil: undefined }),
      sampleIndex: fc.option(fc.integer({ min: 0, max: 3 }), { nil: undefined }),
      position: evenly(0, 10_000),
    },
    { noNullPrototype: true },
  );
  return fc
    .record(
      {
        sound: fc.oneof({ weight: 6, arbitrary: playing }, { weight: 1, arbitrary: lacking }),
        active: fc.oneof({ weight: 6, arbitrary: fc.constant(true) }, { weight: 1, arbitrary: fc.constant(false) }),
        step: fc.oneof({ weight: 6, arbitrary: evenly(0, 4) }, { weight: 1, arbitrary: evenly(-1, 0) }),
        level: fc.oneof({ weight: 6, arbitrary: evenly(0, 1) }, { weight: 1, arbitrary: evenly(-0.25, 0) }),
        pan: fc.integer({ min: 0, max: 255 }),
        note: fc.option(fc.integer({ min: 1, max: 96 }), { nil: undefined }),
        triggeredAt: fc.option(fc.integer({ min: 0, max: 1_000_000 }), { nil: undefined }),
      },
      { noNullPrototype: true },
    )
    .map(({ sound, ...rest }) => {
      const channel: ChannelView = { ...sound, ...rest };
      return labeled(`${module.label}: ${JSON.stringify(channel)}`, channel);
    });
}

test(`scopeOf locks onto rising zero crossings and clears inactive channels over seeded random channels (seed ${SEED})`, () => {
  const seen = { silent: 0, sounding: 0, startsAtACrossing: 0 };
  const scopes = fc.constantFrom(...MODULES).chain((module) => fc.tuple(fc.constant(module), channelsOf(module), fc.integer({ min: 0, max: 320 })));
  fc.assert(
    fc.property(scopes, ([{ value: module }, { value: channel }, points]) => {
      const scope = new Float32Array(points);
      scopeOf(module, channel, scope);
      assert.equal(scope.length, points);
      assert.ok(scope.every(Number.isFinite), 'every scope point is finite');
      const sample =
        channel.instrument === undefined || channel.sampleIndex === undefined
          ? undefined
          : module.instruments[channel.instrument - 1]?.samples[channel.sampleIndex];
      if (sample === undefined || !channel.active || !(channel.level > 0)) {
        assert.ok(scope.every((value) => value === 0), 'inactive or missing sample clears scope');
        seen.silent++;
        return;
      }
      if (points === 0) {
        seen.silent++;
        return;
      }
      const stride = (channel.step * 700) / points;
      let start = 0;
      let prev = 0;
      for (let point = 0; point < points; point++) {
        const value = sampleAt(sample, channel.position + point * stride) * channel.level;
        if (point > 0 && prev < 0 && value >= 0) {
          start = point;
          break;
        }
        prev = value;
      }
      const expected = new Float32Array(points);
      for (let i = 0; i < points; i++) {
        expected[i] = sampleAt(sample, channel.position + (start + i) * stride) * channel.level;
      }
      if (expected.every((value) => value === 0)) {
        seen.silent++;
      } else {
        seen.sounding++;
        if (start > 0) {
          assert.ok((scope[0] ?? -1) >= 0, 'rising zero crossing starts at >= 0');
          seen.startsAtACrossing++;
        }
      }
      for (let i = 0; i < points; i++) {
        assert.equal(scope[i], expected[i], `point ${i}`);
      }
    }),
    { seed: SEED, numRuns: 1500 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 100, `only ${count} scopes: ${kind}`);
});

test(`a scope written over another channel's reads as one written into a fresh buffer (seed ${SEED})`, () => {
  const seen = { silencedAfterSound: 0, soundAfterSound: 0 };
  const pairs = fc.constantFrom(...MODULES).chain((module) => fc.tuple(fc.constant(module), channelsOf(module), channelsOf(module), fc.integer({ min: 1, max: 320 })));
  fc.assert(
    fc.property(pairs, ([{ value: module }, { value: before }, { value: after }, points]) => {
      const reused = new Float32Array(points);
      scopeOf(module, before, reused);
      const leftOver = reused.some((value) => value !== 0);
      scopeOf(module, after, reused);
      const fresh = new Float32Array(points);
      scopeOf(module, after, fresh);
      assert.deepStrictEqual(reused, fresh);
      if (leftOver && fresh.every((value) => value === 0)) seen.silencedAfterSound++;
      else if (leftOver) seen.soundAfterSound++;
    }),
    { seed: SEED, numRuns: 1500 },
  );
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 100, `only ${count} pairs: ${kind}`);
});

test('sampleAt and scopeOf treat runtime invalid loops (length <= 0, start < 0, or non-finite bounds) as unlooped and never produce NaN', () => {
  const baseSample = SAMPLES[0]?.value;
  assert.ok(baseSample !== undefined);
  const unlooped: Sample = { ...baseSample, data: Float32Array.of(0.5, -0.5, 0.25, -0.25), loop: { kind: 'none' } };
  const invalidLoops = [
    { start: 0, length: 0 },
    { start: 0, length: -2 },
    { start: 0, length: Number.NaN },
    { start: 0, length: Number.POSITIVE_INFINITY },
    { start: -2, length: 2 },
    { start: Number.NaN, length: 2 },
  ] as const;
  for (const kind of ['forward', 'pingpong'] as const) {
    for (const { start, length } of invalidLoops) {
      const badLoop: Sample = { ...unlooped, loop: { kind, start, length } };
      for (const position of [-1, 0, 0.5, 1, 1.5, 2, 10]) {
        const value = sampleAt(badLoop, position);
        assert.equal(Number.isFinite(value), true, `${kind} (${start}, ${length}) at ${position}`);
        assert.equal(value, sampleAt(unlooped, position), `${kind} (${start}, ${length}) at ${position} matches unlooped`);
      }
      const baseModule = MODULES[0]?.value;
      const firstInstrument = baseModule?.instruments[0];
      assert.ok(baseModule !== undefined && firstInstrument !== undefined);
      const module: Module = { ...baseModule, instruments: [{ ...firstInstrument, samples: [badLoop] }] };
      const unloopedModule: Module = { ...baseModule, instruments: [{ ...firstInstrument, samples: [unlooped] }] };
      for (const position of [0, 1, 2, 10]) {
        const channel: ChannelView = { active: true, instrument: 1, sampleIndex: 0, position, step: 1, level: 1, pan: 128, note: 49, triggeredAt: 0 };
        const actual = new Float32Array(16);
        const expected = new Float32Array(16);
        scopeOf(module, channel, actual);
        scopeOf(unloopedModule, channel, expected);
        assert.equal(actual.every(Number.isFinite), true, `scopeOf ${kind} (${start}, ${length}) at ${position} is finite`);
        assert.deepStrictEqual(actual, expected);
      }
    }
  }
});

test('scopeOf synthesizes a steady, finite preview for AdLib melody patches, scaled by level, and clears cleanly when silent', () => {
  const baseModule = MODULES[0]?.value;
  const firstInstrument = baseModule?.instruments[0];
  assert.ok(baseModule !== undefined && firstInstrument !== undefined);
  const oplSample: Sample = {
    name: 'opl',
    data: new Float32Array(0),
    opl: Uint8Array.of(0x21, 0x21, 0x14, 0x00, 0xf4, 0xf4, 0x26, 0x26, 0x00, 0x00, 0x00),
    loop: { kind: 'none' },
    volume: 64,
    panning: undefined,
    tuning: { kind: 'middleC', rate: 8363 },
  };
  const module: Module = { ...baseModule, instruments: [{ ...firstInstrument, samples: [oplSample] }] };
  const full = new Float32Array(64);
  const half = new Float32Array(64);
  const viewFull: ChannelView = { active: true, instrument: 1, sampleIndex: 0, position: 123.4, step: 8363 / 48000, level: 1, pan: 128, note: 49, triggeredAt: 0 };
  const viewHalf: ChannelView = { ...viewFull, position: 987.6, level: 0.5 };
  scopeOf(module, viewFull, full);
  scopeOf(module, viewHalf, half);
  assert.equal(full.every(Number.isFinite), true);
  assert.ok(full.some((v) => v > 0.2) && full.some((v) => v < -0.2), 'AdLib scope produces bipolar waveform');
  for (let i = 0; i < full.length; i++) {
    assert.ok(Math.abs((half[i] ?? 0) - (full[i] ?? 0) * 0.5) < 1e-6, `point ${i} scales linearly with level and stands still across positions`);
  }
  scopeOf(module, { ...viewFull, step: 0 }, half);
  assert.equal(half.every((v) => v === 0), true, 'zero step clears reused AdLib scope buffer');

  for (const badView of [
    { ...viewFull, step: Number.POSITIVE_INFINITY },
    { ...viewFull, step: 1e307 },
    { ...viewFull, step: Number.NaN },
    { ...viewFull, level: Number.NaN },
    { ...viewFull, level: Number.POSITIVE_INFINITY },
    { ...viewFull, level: 2.5 },
  ]) {
    const out = new Float32Array(64).fill(0.5);
    scopeOf(module, badView, out);
    assert.equal(out.every((v) => Number.isFinite(v) && v >= -1 && v <= 1), true, `AdLib scope finite/bounded for step=${badView.step}, level=${badView.level}`);
  }
});
