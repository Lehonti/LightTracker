import assert from 'node:assert/strict';
import { test } from 'node:test';
import fc from 'fast-check';
import { precache, WORKER_FILE, type BuiltFile } from './precache.ts';

const SEED = 20261114;
const RUNS = 300;

const servedPath = fc
  .array(fc.stringMatching(/^[A-Za-z0-9_~-][A-Za-z0-9._~-]{0,7}$/), { minLength: 1, maxLength: 3 })
  .map((segments) => segments.join('/'))
  .filter((path) => !path.endsWith('.map') && path !== WORKER_FILE);

const file = (path: string, bytes: Uint8Array): BuiltFile => ({ path, bytes });

const site: fc.Arbitrary<readonly BuiltFile[]> = fc
  .tuple(
    fc.uniqueArray(fc.record({ path: servedPath, bytes: fc.uint8Array({ maxLength: 48 }) }, { noNullPrototype: true }), { selector: (built) => built.path, maxLength: 16 }),
    fc.uint8Array({ maxLength: 48 }),
  )
  .map(([files, page]) => [...files.filter((built) => built.path !== 'index.html'), file('index.html', page)]);

const copy = (files: readonly BuiltFile[]): readonly BuiltFile[] => files.map((built) => file(built.path, Uint8Array.from(built.bytes)));

test(`the order the files are found in changes nothing (seed ${SEED})`, () => {
  fc.assert(
    fc.property(site.chain((files) => fc.tuple(fc.constant(files), fc.shuffledSubarray([...files], { minLength: files.length }))), ([files, shuffled]) => {
      assert.deepEqual(precache(shuffled), precache(files));
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`an unchanged tree keeps its version, and its entries are sorted by URL (seed ${SEED})`, () => {
  fc.assert(
    fc.property(site, (files) => {
      const first = precache(files);
      assert.deepEqual(precache(copy(files)), first);
      const urls = first.entries.map((entry) => entry.url);
      assert.deepEqual(urls, files.map((built) => built.path).toSorted());
      assert.match(first.version, /^[0-9a-f]{64}$/);
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`one changed byte in any served file changes the version and that file's integrity only (seed ${SEED})`, () => {
  let changedEmpty = 0;
  fc.assert(
    fc.property(site, fc.nat(), fc.nat(), fc.integer({ min: 1, max: 255 }), (files, which, where, flip) => {
      const before = precache(files);
      const target = files[which % files.length];
      if (target === undefined) throw new Error('a site always has a file');
      const bytes = Uint8Array.from(target.bytes);
      let changed: Uint8Array;
      if (bytes.length === 0) {
        changedEmpty++;
        changed = Uint8Array.of(flip);
      } else {
        bytes[where % bytes.length] = (bytes[where % bytes.length] ?? 0) ^ flip;
        changed = bytes;
      }
      const after = precache(files.map((built) => (built === target ? file(built.path, changed) : built)));
      assert.notEqual(after.version, before.version);
      for (const [index, entry] of after.entries.entries()) {
        assert.equal(entry.integrity === before.entries[index]?.integrity, entry.url !== target.path, entry.url);
      }
    }),
    { seed: SEED, numRuns: RUNS },
  );
  assert.ok(changedEmpty > 0, 'the walk also grew an empty file by one byte');
});

test(`a renamed file changes the version (seed ${SEED})`, () => {
  fc.assert(
    fc.property(site, servedPath, (files, renamed) => {
      const target = files.find((built) => built.path !== 'index.html');
      fc.pre(target !== undefined && !files.some((built) => built.path === renamed));
      const after = precache(files.map((built) => (built === target ? file(renamed, built.bytes) : built)));
      assert.notEqual(after.version, precache(files).version);
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test(`source maps, the worker, the host's dotfiles and the stores' screenshots are never listed, nor move the version (seed ${SEED})`, () => {
  const unserved = ['_astro/main.js.map', 'index.js.map', WORKER_FILE, '.nojekyll', '.well-known/assetlinks.json', 'screenshots/wide.png', 'screenshots/narrow.png'];
  fc.assert(
    fc.property(site, fc.array(fc.uint8Array({ maxLength: 32 }), { minLength: unserved.length, maxLength: unserved.length }), (files, contents) => {
      const extra = unserved.map((path, index) => file(path, contents[index] ?? new Uint8Array()));
      const listed = precache([...files, ...extra]);
      assert.deepEqual(listed, precache(files));
      assert.ok(listed.entries.every((entry) => !unserved.includes(entry.url)));
    }),
    { seed: SEED, numRuns: RUNS },
  );
});

test('the integrity is the SHA-256 of the bytes, as Subresource Integrity writes it', () => {
  // FIPS 180-2 B.1 test vector for SHA-256("abc").
  const listed = precache([file('index.html', new TextEncoder().encode('abc'))]);
  assert.deepEqual(listed.entries, [{ url: 'index.html', integrity: 'sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=' }]);
});

test('a site that cannot be precached faithfully fails the build, naming why', () => {
  const page = file('index.html', new Uint8Array());
  for (const path of ['a b.png', 'x#y.js', 'q?.css', 'é.js', 'a//b.js', '/abs.js', 'dir/']) {
    assert.throws(() => precache([page, file(path, new Uint8Array())]), /must be URL-safe/, path);
  }
  assert.throws(() => precache([file('about/index.html', new Uint8Array())]), /without index\.html/);
  assert.throws(() => precache([page, file('a.js', new Uint8Array()), file('a.js', Uint8Array.of(1))]), /twice/);
});
