import assert from 'node:assert/strict';
import { test } from 'node:test';
import { specialFixtureBytes } from '../../../../test/support/corpus.ts';
import { firstDifference } from '../../../../test/support/difference.ts';
import { counting, DEFAULT_LISTENING, encoderOf, expectedPcm } from '../../../../test/support/export.ts';
import { modFilterSong } from '../../../../test/support/mod-filter-song.ts';
import { multiSongS3m } from '../../../../test/support/multi-song.ts';
import { getShippedHost } from '../../../../test/support/wasm-host.ts';
import { MOD_FILTERS, INTERPOLATION_MODES, type ModFilter, type InterpolationMode } from '../engine/protocol.ts';
import type { ShippedWasmHost, SongSession } from '../wasm-host.ts';
import type { FileBytes, StreamEncoder } from './encoder.ts';
import { FORMATS } from './job.ts';
import { EXPORT_BLOCK_FRAMES, renderSong } from './render.ts';

const RATE = 48000;
const BLOCKS = [1, 100, 128, 640, 1152, EXPORT_BLOCK_FRAMES, 1 << 20] as const;

const HOST = getShippedHost();
const EDGE_BYTES = specialFixtureBytes('render-edge.xm');
const BAND_BYTES = specialFixtureBytes('render-band.xm');
const DUET_BYTES = specialFixtureBytes('render-duet.xm');

const SONGS: readonly (readonly [string, Uint8Array])[] = [
  ['the call-edge song', EDGE_BYTES],
  ['a four-channel song', BAND_BYTES],
];

function withSongSession<T>(impl: ShippedWasmHost, bytes: Uint8Array, run: (session: SongSession) => T): T {
  const opened = impl.openSong(bytes);
  if (!opened.ok) return assert.fail(`fixture refused: ${JSON.stringify(opened.error)}`);
  try {
    return run(opened.value);
  } finally {
    opened.value.free();
  }
}

function framesOf(impl: ShippedWasmHost, bytes: Uint8Array): number {
  return withSongSession(impl, bytes, (session) => session.measure(RATE, 'none').frames);
}


for (const [name, song] of SONGS) {
  test(`${name}: every encoder is given exactly the song's frames, as measure measures it`, () => {
    assert.equal(EXPORT_BLOCK_FRAMES, 8_192);
    const frames = framesOf(HOST, song);
    assert.ok(frames % 128 !== 0, `premise: the song (${frames} frames) ends off a 128-frame boundary`);
    for (const format of FORMATS) {
      const { encoder, written } = counting(encoderOf(format, RATE));
      const rendered = withSongSession(HOST, song, (session) =>
        renderSong(session, RATE, EXPORT_BLOCK_FRAMES, encoder, () => undefined, DEFAULT_LISTENING),
      );
      encoder.free();
      assert.equal(rendered.frames, frames, format);
      assert.equal(written(), frames, `${format}: frames written`);
    }
  });

  test(`${name}: a WAV export is the engine's 'pass' render, quantized, at every block size`, async () => {
    const frames = framesOf(HOST, song);
    const expected = expectedPcm(song, RATE, frames, DEFAULT_LISTENING, HOST);
    assert.ok(expected.some((byte) => byte !== 0), `premise: ${name} renders non-silent PCM`);
    for (const block of BLOCKS) {
      const encoder = encoderOf('wav', RATE);
      const rendered = withSongSession(HOST, song, (session) =>
        renderSong(session, RATE, block, encoder, () => undefined, DEFAULT_LISTENING),
      );
      const file = await rendered.file.bytes();
      encoder.free();
      assert.equal(file.length, 44 + 4 * frames, `block ${block}: the size`);
      assert.equal(new TextDecoder().decode(file.subarray(0, 4)), 'RIFF');
      assert.equal(new DataView(file.buffer).getUint32(40, true), 4 * frames, `block ${block}: the data chunk's size`);
      assert.equal(firstDifference(file.subarray(44), expected), undefined, `block ${block}: the samples`);
    }
  });

  test(`${name}: the block size changes no byte of any format's file`, async () => {
    for (const format of FORMATS) {
      const files: Uint8Array[] = [];
      for (const block of BLOCKS) {
        const encoder = encoderOf(format, RATE);
        const rendered = withSongSession(HOST, song, (session) =>
          renderSong(session, RATE, block, encoder, () => undefined, DEFAULT_LISTENING),
        );
        files.push(await rendered.file.bytes());
        encoder.free();
      }
      const [first, ...rest] = files;
      assert.ok(first !== undefined && first.length > 0, `premise: ${format} made a file`);
      if (format === 'wav') assert.ok(first.subarray(44).some((byte) => byte !== 0), `premise: ${name} WAV audio is not silent`);
      for (const [index, file] of rest.entries()) assert.equal(firstDifference(file, first), undefined, `${format}: block ${BLOCKS[index + 1]} against ${BLOCKS[0]}`);
    }
  });

  test(`${name}: progress is reported after every block, rising, and is 1 after the last`, () => {
    const frames = framesOf(HOST, song);
    for (const block of BLOCKS) {
      const reported: number[] = [];
      const encoder = encoderOf('wav', RATE);
      withSongSession(HOST, song, (session) =>
        renderSong(session, RATE, block, encoder, (done) => { reported.push(done); }, DEFAULT_LISTENING),
      );
      encoder.free();
      assert.equal(reported.length, Math.ceil(frames / block), `block ${block}: one report a block`);
      assert.ok(reported.every((done, index) => done > (reported[index - 1] ?? 0) && done <= 1), `block ${block}: rising within (0, 1]: ${reported.join(' ')}`);
      assert.equal(reported.at(-1), 1, `block ${block}: done at the end`);
    }
  });
}

test(`the call-edge song: whole-pass, 128-frame, and 1-frame engine calls render bit-identical audio and views`, () => {
  const frames = framesOf(HOST, EDGE_BYTES);
  withSongSession(HOST, EDGE_BYTES, (session) => {
    let oneCall;
    let inQuanta;
    let singleFrames;
    try {
      oneCall = session.engine({ sampleRate: RATE, mode: 'pass', snapshotFrames: 'none' });
      inQuanta = session.engine({ sampleRate: RATE, mode: 'pass', snapshotFrames: 'none' });
      singleFrames = session.engine({ sampleRate: RATE, mode: 'pass', snapshotFrames: 'none' });
      const wholeLeft = new Float32Array(frames);
      const wholeRight = new Float32Array(frames);
      oneCall.render(wholeLeft, wholeRight, frames, 0);

      const quantumLeft = new Float32Array(frames);
      const quantumRight = new Float32Array(frames);
      for (let at = 0; at < frames; at += 128) inQuanta.render(quantumLeft, quantumRight, Math.min(128, frames - at), at);

      const frameLeft = new Float32Array(frames);
      const frameRight = new Float32Array(frames);
      for (let at = 0; at < frames; at++) singleFrames.render(frameLeft, frameRight, 1, at);

      assert.ok(wholeLeft.some((sample) => sample !== 0) || wholeRight.some((sample) => sample !== 0), 'premise: call-edge song renders audible frames');
      assert.equal(firstDifference(wholeLeft, quantumLeft), undefined, 'whole-pass vs 128-frame left');
      assert.equal(firstDifference(wholeRight, quantumRight), undefined, 'whole-pass vs 128-frame right');
      assert.equal(firstDifference(wholeLeft, frameLeft), undefined, 'whole-pass vs 1-frame left');
      assert.equal(firstDifference(wholeRight, frameRight), undefined, 'whole-pass vs 1-frame right');
      assert.equal(firstDifference(oneCall.view(), inQuanta.view()), undefined, 'whole-pass vs 128-frame view');
      assert.equal(firstDifference(oneCall.view(), singleFrames.view()), undefined, 'whole-pass vs 1-frame view');
    } finally {
      singleFrames?.free();
      inQuanta?.free();
      oneCall?.free();
    }
  });
});

test(`the file is the head, then every write in order, then the tail, across the parts it is gathered into; the owner frees`, async () => {
  const frames = framesOf(HOST, EDGE_BYTES);
  const block = 128;
  const writes = Math.ceil(frames / block);
  const megabyte = 1024 * 1024;
  const { encoder, calls } = marking(megabyte);
  const rendered = withSongSession(HOST, EDGE_BYTES, (session) =>
    renderSong(session, RATE, block, encoder, () => undefined, DEFAULT_LISTENING),
  );
  assert.ok(writes * megabyte > 2 * 8 * megabyte, `premise: the writes (${writes} MB) fill more than two gathered parts`);
  assert.deepEqual(calls, [...Array.from({ length: writes }, () => 'write'), 'finish'], 'written, finished once, not freed');
  const file = await rendered.file.bytes();
  assert.equal(file.length, 3 + writes * megabyte + 5);
  assert.ok(file.subarray(0, 3).every((byte) => byte === 0xfe), 'the head first');
  for (let write = 1; write <= writes; write++) {
    const at = 3 + (write - 1) * megabyte;
    const expected = write % 251;
    assert.ok(file[at] === expected && file[at + megabyte - 1] === expected, `write ${write} in its place`);
  }
  assert.ok(file.subarray(file.length - 5).every((byte) => byte === 0xff), 'the tail last');
});

test(`a block that is not a positive integer is refused before anything is rendered`, () => {
  for (const block of [0, -128, 1.5, Number.NaN, Number.POSITIVE_INFINITY]) {
    const { encoder, calls } = marking(1);
    withSongSession(HOST, EDGE_BYTES, (session) => {
      assert.throws(() => renderSong(session, RATE, block, encoder, () => undefined, DEFAULT_LISTENING), RangeError, `block ${block}`);
    });
    assert.deepEqual(calls, [], `block ${block}: the encoder untouched`);
  }
});

test(`muting channels omits their voices sample for sample, and muting all channels renders digital zero`, async () => {
  const frames = framesOf(HOST, DUET_BYTES);
  const renderPcm = async (muted: readonly number[]): Promise<Uint8Array> => {
    const encoder = encoderOf('wav', RATE);
    const rendered = withSongSession(HOST, DUET_BYTES, (session) =>
      renderSong(session, RATE, 1024, encoder, () => undefined, { ...DEFAULT_LISTENING, muted }),
    );
    const bytes = await rendered.file.bytes();
    encoder.free();
    return bytes.subarray(44);
  };
  const all = await renderPcm([]);
  const without0 = await renderPcm([0]);
  const without1 = await renderPcm([1]);
  const silent = await renderPcm([0, 1]);
  assert.equal(firstDifference(all, expectedPcm(DUET_BYTES, RATE, frames, DEFAULT_LISTENING, HOST)), undefined, 'all channels match unmuted engine');
  assert.equal(firstDifference(without0, expectedPcm(DUET_BYTES, RATE, frames, { ...DEFAULT_LISTENING, muted: [0] }, HOST)), undefined, 'muting 0 matches engine setMuted(0, true)');
  assert.equal(firstDifference(without1, expectedPcm(DUET_BYTES, RATE, frames, { ...DEFAULT_LISTENING, muted: [1] }, HOST)), undefined, 'muting 1 matches engine setMuted(1, true)');
  assert.notEqual(firstDifference(all, without0), undefined, 'channel 0 contributes audible signal');
  assert.notEqual(firstDifference(without0, without1), undefined, 'channels 0 and 1 have distinct signals');
  assert.ok(without0.some((byte) => byte !== 0) && without1.some((byte) => byte !== 0), 'each unmuted channel is audible');
  assert.ok(silent.every((byte) => byte === 0), 'all channels muted renders exact digital zero');
});

test(`a later song of the file renders as the engine plays that song, as long as its own pass`, async () => {
  const opened = HOST.openSong(multiSongS3m());
  if (!opened.ok) return assert.fail('the three songs refused');
  const session = opened.value;
  try {
    const pcmOf = async (subsong: number): Promise<Uint8Array> => {
      const encoder = encoderOf('wav', RATE);
      const rendered = renderSong(session, RATE, 1000, encoder, () => undefined, DEFAULT_LISTENING, subsong);
      assert.equal(rendered.frames, session.measureSong(subsong, RATE, 'none').frames, `song ${subsong}: its pass`);
      const bytes = await rendered.file.bytes();
      encoder.free();
      return bytes.subarray(44);
    };
    const engine = session.engine({ sampleRate: RATE, mode: 'pass', snapshotFrames: 'none', song: 2 });
    const left = new Float32Array(1000);
    const right = new Float32Array(1000);
    engine.render(left, right, 1000, 0);
    engine.free();
    const third = await pcmOf(2);
    const first = await pcmOf(0);
    assert.ok(third.length !== first.length, 'premise: the songs differ in length');
    const headWav = encoderOf('wav', RATE);
    let head: Uint8Array;
    try {
      head = headWav.write(left, right);
      headWav.finish();
    } finally {
      headWav.free();
    }
    assert.equal(firstDifference(third.subarray(0, 4000), head), undefined, 'the third song from its start');
    assert.notEqual(firstDifference(first.subarray(0, 4000), head), undefined, 'and not the first song');
  } finally {
    session.free();
  }
});

test(`the file reads samples as the listener chose, each mode the engine's own, and no two modes alike`, async () => {
  const frames = framesOf(HOST, EDGE_BYTES);
  const pcmOf = async (interpolation: InterpolationMode): Promise<Uint8Array> => {
    const encoder = encoderOf('wav', RATE);
    const rendered = withSongSession(HOST, EDGE_BYTES, (session) =>
      renderSong(session, RATE, 1024, encoder, () => undefined, { ...DEFAULT_LISTENING, interpolation }),
    );
    const bytes = await rendered.file.bytes();
    encoder.free();
    return bytes.subarray(44);
  };
  const files: Uint8Array[] = [];
  for (const interpolation of INTERPOLATION_MODES) {
    const pcm = await pcmOf(interpolation);
    assert.equal(firstDifference(pcm, expectedPcm(EDGE_BYTES, RATE, frames, { ...DEFAULT_LISTENING, interpolation }, HOST)), undefined, interpolation);
    files.push(pcm);
  }
  const [none, linear, cubic] = files;
  assert.ok(none !== undefined && linear !== undefined && cubic !== undefined);
  for (const [a, b, what] of [[none, linear, 'nearest and linear'], [linear, cubic, 'linear and cubic'], [none, cubic, 'nearest and cubic']] as const) {
    assert.notEqual(firstDifference(a, b), undefined, `${what} differ`);
  }
});

test(`a MOD's file is heard through the Amiga output the listener chose, each the engine's own and no two alike; another format's is the song as mixed`, async () => {
  const pcmOf = async (bytes: Uint8Array, modFilter: ModFilter): Promise<Uint8Array> => {
    const encoder = encoderOf('wav', RATE);
    const rendered = withSongSession(HOST, bytes, (session) =>
      renderSong(session, RATE, 1024, encoder, () => undefined, { ...DEFAULT_LISTENING, modFilter }),
    );
    const fileBytes = await rendered.file.bytes();
    encoder.free();
    return fileBytes.subarray(44);
  };
  const mod = modFilterSong();
  const frames = framesOf(HOST, mod);
  const files: Uint8Array[] = [];
  for (const modFilter of MOD_FILTERS) {
    const pcm = await pcmOf(mod, modFilter);
    assert.equal(firstDifference(pcm, expectedPcm(mod, RATE, frames, { ...DEFAULT_LISTENING, modFilter }, HOST)), undefined, modFilter);
    files.push(pcm);
  }
  const [off, a500, a1200] = files;
  assert.ok(off !== undefined && a500 !== undefined && a1200 !== undefined);
  for (const [a, b, what] of [[off, a500, 'none and the Amiga 500'], [a500, a1200, 'the Amiga 500 and 1200'], [off, a1200, 'none and the Amiga 1200']] as const) {
    assert.notEqual(firstDifference(a, b), undefined, `${what} differ`);
  }
  assert.equal(firstDifference(await pcmOf(EDGE_BYTES, 'a500'), await pcmOf(EDGE_BYTES, 'off')), undefined, 'an XM through an Amiga 500 is the XM as mixed');
});

function marking(bytesPerWrite: number): { readonly encoder: StreamEncoder; readonly calls: string[] } {
  const calls: string[] = [];
  let writes = 0;
  const filled = (length: number, value: number): FileBytes => new Uint8Array(length).fill(value);
  return {
    encoder: {
      write(): FileBytes {
        writes += 1;
        calls.push('write');
        return filled(bytesPerWrite, writes % 251);
      },
      finish() {
        calls.push('finish');
        return { head: filled(3, 0xfe), tail: filled(5, 0xff) };
      },
      free() {
        calls.push('free');
      },
    },
    calls,
  };
}
