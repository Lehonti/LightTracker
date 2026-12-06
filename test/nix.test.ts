import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { ROOT } from '../scripts/version.ts';

const PACKAGE = 'packaging/nix/package.nix';
const read = (path: string): string => readFileSync(join(ROOT, path), 'utf8');

test('the Nix package and the flake parse, and the package runs only targets the Makefile has', () => {
  for (const file of [PACKAGE, 'flake.nix']) {
    const res = spawnSync('nix-instantiate', ['--parse', join(ROOT, file)], { encoding: 'utf8' });
    assert.equal(res.status, 0, `${file}: ${res.stderr}`);
  }
  const phony = /^\.PHONY: (.+)$/m.exec(read('Makefile'))?.[1]?.split(' ') ?? [];
  const nix = read(PACKAGE);
  const targets = [...nix.matchAll(/\$\{make\} ([a-z -]+?)(?: PREFIX=|\n)/g)].flatMap((match) => (match[1] ?? '').trim().split(' '));
  assert.deepEqual(targets, ['cli', 'gtk', 'lib', 'install'], 'the build and install phases');
  assert.ok(targets.every((target) => phony.includes(target)), targets.join(' '));
  assert.match(nix, /\btag\s*=\s*"v\$\{finalAttrs\.version\}";/);
  assert.match(nix, /\bcargoHash\s*=/);
  assert.match(nix, /\bmaintainers\s*=/);
  assert.doesNotMatch(nix, /^\s*src\s*,$|\bcargoLock\b/m, 'no src argument and no Cargo.lock: nixpkgs calls it with no arguments');
  const flake = read('flake.nix');
  assert.match(flake, /\(\s*pkgs\.callPackage\s+\.\/packaging\/nix\/package\.nix\s+\{\s*\}\s*\)\.overrideAttrs\s*\{/);
  assert.match(flake, /\bsrc\s*=\s*self\s*;/);
  assert.match(flake, /\bcargoDeps\s*=\s*pkgs\.rustPlatform\.importCargoLock\s*\{\s*lockFile\s*=\s*\.\/Cargo\.lock\s*;\s*\}\s*;/);
  for (const program of ['lighttracker-gtk', 'lighttracker']) assert.match(flake, new RegExp(`app "${program}" "`));
});
