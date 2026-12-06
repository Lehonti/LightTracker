import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { PKGBUILD, SRCINFO, srcinfo } from '../scripts/srcinfo.ts';
import { ROOT } from '../scripts/version.ts';

const read = (path: string): string => readFileSync(join(ROOT, path), 'utf8');

function makeArguments(): ReadonlyMap<string, readonly string[]> {
  const script = String.raw`
set -euo pipefail
source "$1"
for package in "${'$'}{pkgname[@]}"; do (
  cd() { :; }; make() { printf '%s' "$package"; printf '\t%s' "$@"; printf '\n'; }
  pkgname=$package srcdir=/SRCDIR pkgdir=/PKGDIR
  "package_$package"
) done`;
  const res = spawnSync('bash', ['-c', script, 'make-arguments', join(ROOT, PKGBUILD)], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  assert.equal(res.status, 0, res.stderr);
  const calls = new Map<string, string[]>();
  for (const line of res.stdout.split('\n').filter((each) => each !== '')) {
    const [name = '', ...args] = line.split('\t');
    assert.ok(!calls.has(name), `${name} runs make once`);
    calls.set(name, args);
  }
  return calls;
}

test('bash reads the PKGBUILD, and its .SRCINFO is what makepkg --printsrcinfo writes of it', () => {
  const syntax = spawnSync('bash', ['-n', join(ROOT, PKGBUILD)], { encoding: 'utf8' });
  assert.equal(syntax.status, 0, syntax.stderr);
  assert.equal(read(SRCINFO), srcinfo(), 'node scripts/srcinfo.ts > packaging/arch/.SRCINFO');
});

test('the split packages install everything make install does, each part once, under /usr, each with its own licenses', () => {
  const calls = makeArguments();
  const install = /^install: (.+)$/m.exec(read('Makefile'))?.[1]?.split(' ') ?? [];
  assert.ok(install.length > 2 && install.includes('install-licenses'), install.join(' '));
  const parts = [...calls.values()].flatMap((args) => args.filter((arg) => install.includes(arg) && arg !== 'install-licenses'));
  assert.deepEqual(parts.sort(), install.filter((target) => target !== 'install-licenses').sort());
  for (const [name, args] of calls) {
    for (const wanted of ['install-licenses', 'DESTDIR=/PKGDIR', 'PREFIX=/usr', `LICENSEDIR=/usr/share/licenses/${name}`]) {
      assert.ok(args.includes(wanted), `${name}: make ${args.join(' ')} lacks ${wanted}`);
    }
  }
  const library = [...calls].find(([, args]) => args.includes('install-lib'));
  assert.ok(library !== undefined && library[1].includes('VORBIS=0'), JSON.stringify(library));
  assert.ok(!/^lighttracker-encoders = /m.test(read('crates/lighttracker-c/Cargo.toml')), 'the C library builds no encoder');
  const section = read(SRCINFO).split('\n\n').find((each) => each.startsWith(`pkgname = ${library[0]}\n`)) ?? '';
  assert.deepEqual([...section.matchAll(/^\tlicense = (.+)$/gm)].map((match) => match[1]), ['MIT']);
});
