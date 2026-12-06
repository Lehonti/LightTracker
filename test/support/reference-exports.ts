import assert from 'node:assert/strict';
import { test } from 'node:test';
import { estimatedBytes, EXPORT_RATE, type Format } from '../../web/src/lib/export/job.ts';
import { EXPORT_BLOCK_FRAMES, renderSong } from '../../web/src/lib/export/render.ts';
import type { ShippedWasmHost } from '../../web/src/lib/wasm-host.ts';
import { firstDifference } from './difference.ts';
import { SHOWCASE_XM, showcaseModule, type ShowcaseXmName } from './showcase-modules.ts';
import { counting, DEFAULT_LISTENING, encoderOf, expectedPcm } from './export.ts';
import { decode, probe } from './ffmpeg.ts';
import { getShippedHost } from './wasm-host.ts';

function songOf(name: ShowcaseXmName, impl: ShippedWasmHost): Song {
  const bytes = showcaseModule(name);
  const opened = impl.openSong(bytes);
  if (!opened.ok) return assert.fail(`premise: ${name} parses`);
  try {
    const seconds = opened.value.measure(EXPORT_RATE).seconds;
    return { bytes, seconds, frames: Math.round(seconds * EXPORT_RATE), impl };
  } finally {
    opened.value.free();
  }
}

async function exported(
  bytes: Uint8Array,
  format: Format,
  impl: ShippedWasmHost,
): Promise<{ readonly file: Uint8Array; readonly frames: number; readonly written: number }> {
  const { encoder, written } = counting(encoderOf(format, EXPORT_RATE));
  const opened = impl.openSong(bytes);
  if (!opened.ok) {
    encoder.free();
    return assert.fail(`premise: showcase bytes parse (${opened.error.kind})`);
  }
  const session = opened.value;
  try {
    const rendered = renderSong(session, EXPORT_RATE, EXPORT_BLOCK_FRAMES, encoder, () => undefined, DEFAULT_LISTENING);
    return { file: await rendered.file.bytes(), frames: rendered.frames, written: written() };
  } finally {
    session.free();
    encoder.free();
  }
}

interface Song {
  readonly bytes: Uint8Array;
  readonly seconds: number;
  readonly frames: number;
  readonly impl: ShippedWasmHost;
}

const CHECKS = {
  wav: {
    title: 'the WAV export is the song, frame for frame and sample for sample',
    async check({ bytes, seconds, frames, impl }: Song): Promise<void> {
      const wav = await exported(bytes, 'wav', impl);
      assert.deepEqual([wav.frames, wav.written], [frames, frames], 'rendered and written');
      assert.equal(wav.file.length, 44 + 4 * frames, 'the size');
      assert.equal(wav.file.length, estimatedBytes('wav', seconds), 'the size the dialog shows');
      const view = new DataView(wav.file.buffer);
      const ascii = (at: number): string => String.fromCharCode(...wav.file.subarray(at, at + 4));
      assert.deepEqual([ascii(0), ascii(8), ascii(12), ascii(36)], ['RIFF', 'WAVE', 'fmt ', 'data']);
      assert.deepEqual([view.getUint16(22, true), view.getUint32(24, true), view.getUint16(34, true)], [2, 48000, 16], 'stereo, 48 kHz, 16-bit');
      assert.equal(view.getUint32(40, true), 4 * frames, "the data chunk's size");
      const expected = expectedPcm(bytes, EXPORT_RATE, frames, DEFAULT_LISTENING, impl);
      assert.ok(expected.some((byte) => byte !== 0), 'premise: exported PCM is not silent');
      assert.equal(firstDifference(wav.file.subarray(44), expected), undefined, 'the samples');
    },
  },
  flac: {
    title: "the FLAC export states and decodes to exactly the song's frames",
    async check({ bytes, frames, impl }: Song): Promise<void> {
      const flac = await exported(bytes, 'flac', impl);
      assert.deepEqual([flac.frames, flac.written], [frames, frames], 'rendered and written');
      assert.equal(String.fromCharCode(...flac.file.subarray(0, 4)), 'fLaC');
      // STREAMINFO (RFC 9639 8.2), after "fLaC" and its 4-byte block header: total samples, 36 bits from bit 108.
      const info = flac.file.subarray(8, 8 + 34);
      const total = ((info[13] ?? 0) & 0x0f) * 2 ** 32 + new DataView(info.buffer, info.byteOffset).getUint32(14);
      assert.equal(total, frames, "STREAMINFO's total samples");
      const decoded = decode(flac.file, 'flac', 's16');
      assert.equal(decoded.left.length, frames, 'decoded frames');
      assert.ok(decoded.left.some((sample) => sample !== 0), 'premise: decoded FLAC is not silent');
    },
  },
  mp3: {
    title: "the MP3 export holds the MPEG frames the song needs and decodes to exactly the song's frames",
    async check({ bytes, frames, impl }: Song): Promise<void> {
      const mp3 = await exported(bytes, 'mp3', impl);
      assert.deepEqual([mp3.frames, mp3.written], [frames, frames], 'rendered and written');
      assert.ok(mp3.file[0] === 0xff && ((mp3.file[1] ?? 0) & 0xe0) === 0xe0, 'an MPEG frame sync first');
      const { codecName, sampleRate, channels, frames: packets } = probe(mp3.file, 'mp3');
      assert.deepEqual([codecName, sampleRate, channels], ['mp3', 48000, 2]);
      // 1152-sample MPEG frames covering 481 + 576 decoder delay samples (Info/LAME header trims gaplessly to frames).
      assert.equal(packets, Math.ceil((frames + 481 + 576) / 1152), 'MPEG frames');
      const decoded = decode(mp3.file, 'mp3', 'f32');
      assert.equal(decoded.left.length, frames, 'decoded frames');
      assert.ok(decoded.left.some((sample) => Math.abs(sample) > 1e-3), 'premise: decoded MP3 is not silent');
    },
  },
  ogg: {
    title: "the Ogg Vorbis export decodes to exactly the song's frames",
    async check({ bytes, frames, impl }: Song): Promise<void> {
      const ogg = await exported(bytes, 'ogg', impl);
      assert.deepEqual([ogg.frames, ogg.written], [frames, frames], 'rendered and written');
      assert.equal(String.fromCharCode(...ogg.file.subarray(0, 4)), 'OggS');
      const { codecName, sampleRate, channels } = probe(ogg.file, 'ogg');
      assert.deepEqual([codecName, sampleRate, channels], ['vorbis', 48000, 2]);
      const decoded = decode(ogg.file, 'ogg', 'f32');
      assert.equal(decoded.left.length, frames, 'decoded frames');
      assert.ok(decoded.left.some((sample) => Math.abs(sample) > 1e-3), 'premise: decoded Vorbis is not silent');
    },
  },
} satisfies Record<Format, { readonly title: string; readonly check: (song: Song) => Promise<void> }>;

export function testReferenceExports(format: Format): void {
  const host = getShippedHost();
  for (const name of SHOWCASE_XM) {
    const song = songOf(name, host);
    test(`${name}: ${CHECKS[format].title}`, () => CHECKS[format].check(song));
  }
}
