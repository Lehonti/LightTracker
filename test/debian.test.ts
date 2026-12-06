import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { COPYRIGHT, debianCopyright, dep5 } from '../scripts/debian-copyright.ts';
import { PACKAGER, ROOT } from '../scripts/version.ts';

const read = (path: string): string => readFileSync(join(ROOT, path), 'utf8');

test('the copyright is what scripts/debian-copyright.ts writes, and every license it names has its paragraph', () => {
  const copyright = read(COPYRIGHT);
  assert.equal(copyright, debianCopyright(), 'node scripts/debian-copyright.ts > packaging/debian/copyright');
  const paragraphs = copyright.split('\n\n');
  const standalone = new Set(paragraphs.filter((paragraph) => paragraph.startsWith('License: ')).map((paragraph) => /^License: (.+)$/m.exec(paragraph)?.[1]));
  const named = paragraphs
    .filter((paragraph) => paragraph.startsWith('Files: '))
    .flatMap((paragraph) => (/^License: (.+)$/m.exec(paragraph)?.[1] ?? '').split(/,? and | or /));
  assert.ok(named.length > 10, String(named.length));
  assert.deepEqual([...new Set(named)].filter((name) => !standalone.has(name)), []);
  assert.equal(dep5('(MIT OR Apache-2.0) AND Unicode-3.0'), 'Apache-2.0 or Expat, and Unicode-3.0');
  assert.equal(dep5('Apache-2.0/MIT'), 'Apache-2.0 or Expat');
  assert.throws(() => dep5('GPL-3.0-only'), /no DEP-5 name for GPL-3.0-only/);
});

test("the C library's package is named for its SONAME's interface, and the programs build and install without Ogg Vorbis", () => {
  const interfaceVersion = /^interface_version=(\d+)$/m.exec(read('crates/lighttracker-c/abi-pin.txt'))?.[1] ?? '';
  const control = read('packaging/debian/control');
  const packages = [...control.matchAll(/^Package: (.+)$/gm)].map((match) => match[1]);
  assert.deepEqual(packages, ['lighttracker', 'lighttracker-gtk', `liblighttracker-c${interfaceVersion}`, 'liblighttracker-c-dev']);
  assert.match(control, new RegExp(`^Depends: liblighttracker-c${interfaceVersion} \\(= \\$\\{binary:Version\\}\\)`, 'm'));
  assert.equal(read(`packaging/debian/liblighttracker-c${interfaceVersion}.install`), `usr/lib/*/liblighttracker_c.so.${interfaceVersion}\n`);
  const [soname, meta, ...symbols] = read(`packaging/debian/liblighttracker-c${interfaceVersion}.symbols`).trimEnd().split('\n');
  assert.equal(soname, `liblighttracker_c.so.${interfaceVersion} liblighttracker-c${interfaceVersion} #MINVER#`);
  assert.equal(meta, '* Build-Depends-Package: liblighttracker-c-dev');
  const pinned = [...new Set([...read('crates/lighttracker-c/abi-pin.txt').matchAll(/\b(lt_\w+)\(/g)].map((match) => match[1]))].sort();
  assert.ok(pinned.length > 30, String(pinned.length));
  assert.deepEqual(symbols.map((line) => /^ (lt_\w+)@Base \d+\.\d+\.\d+$/.exec(line)?.[1]).sort(), pinned);
  assert.match(control, new RegExp(`^Maintainer: ${PACKAGER.replace(/[.()+]/g, '\\$&')}$`, 'm'));
  const rules = read('packaging/debian/rules');
  assert.match(rules, /^MAKE_VARS = .* VORBIS=0$/m);
  assert.match(rules, /^\t\$\(MAKE\) \$\(MAKE_VARS\)$/m);
  assert.match(rules, /^\t\$\(MAKE\) install-cli install-gtk install-lib \$\(MAKE_VARS\) DESTDIR=/m);
  // dh_clean deletes *.orig files, and the vendored crates' checksums name their Cargo.toml.orig.
  assert.match(rules, /^\tdh_clean -XCargo\.toml\.orig$/m);
});

test("the release's source tarball holds the workspace and packaging sources without build directories", () => {
  const res = spawnSync('git', ['archive', '--format=tar', 'HEAD'], { cwd: ROOT, maxBuffer: 256 * 1024 * 1024 });
  assert.equal(res.status, 0, String(res.stderr));
  const listed = spawnSync('tar', ['-t'], { input: res.stdout, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  const paths = listed.stdout.split('\n');
  assert.deepEqual(paths.filter((path) => path.startsWith('target/') || path.startsWith('node_modules/')), []);
  for (const kept of ['Cargo.lock', 'Makefile', 'packaging/debian/rules', 'crates/', 'docs/']) assert.ok(paths.some((path) => path.startsWith(kept)), kept);
});
