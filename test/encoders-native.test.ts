import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { nativeFile, pageFile, referenceSong, testSignals, type NativeFormat } from './support/encoders-native.ts';
import { SHOWCASE_S3M, SHOWCASE_XM } from './support/showcase-modules.ts';

const FORMATS: readonly NativeFormat[] = ['wav', 'flac', 'mp3', 'ogg'];
// Ogg runs ogg.wasm in an interpreter (~6x realtime), so cap it shorter.
const SONG_SECONDS: Readonly<Record<NativeFormat, number>> = { wav: 40, flac: 40, mp3: 40, ogg: 20 };

test("the crate's Ogg Vorbis runs the page's own ogg.wasm, under the page's notices", () => {
  const read = (path: string): Buffer => readFileSync(new URL(path, import.meta.url));
  assert.equal(read('../crates/lighttracker-encoders/vendor/ogg.wasm').equals(read('../node_modules/wasm-media-encoders/wasm/ogg.wasm')), true);
  const notices = read('../crates/lighttracker-encoders/vendor/LICENSES.txt').toString();
  const sections = notices.slice(notices.indexOf('='.repeat(78)));
  assert.ok(sections.includes('libvorbis and libogg') && sections.includes('wasm-media-encoders'), 'premise: both notices');
  assert.ok(read('../web/public/licenses.txt').toString().includes(sections), "vendor/LICENSES.txt is web/public/licenses.txt's");
});

for (const format of FORMATS) {
  for (const { name, frames } of testSignals()) {
    test(`${format}: ${name}: the native crate's file is the shipped WebAssembly file, byte for byte`, () => {
      const page = pageFile(format, frames);
      assert.ok(page.length > 0, 'premise: the page wrote a file');
      assert.deepEqual(Buffer.from(nativeFile(format, frames)).equals(Buffer.from(page)), true);
    });
  }
  for (const name of [SHOWCASE_XM[0], SHOWCASE_S3M[0]]) {
    const seconds = SONG_SECONDS[format];
    test(`${format}: the first ${seconds} s of ${name}: native and WebAssembly files are byte-identical at every chunk size`, () => {
      const frames = referenceSong(name, seconds);
      assert.ok(frames.left.some((sample) => Math.abs(sample) > 0.1), 'premise: the song is playing');
      const page = pageFile(format, frames);
      assert.equal(Buffer.from(nativeFile(format, frames)).equals(Buffer.from(page)), true, 'writes of a render block');
      assert.equal(Buffer.from(nativeFile(format, frames, 1000)).equals(Buffer.from(page)), true, 'writes of 1000 frames');
    });
  }
}
