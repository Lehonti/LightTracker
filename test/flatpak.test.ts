import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { cargoSources, flathubManifest, lockedPackages, MANIFEST } from '../scripts/flatpak.ts';
import { ROOT, workspaceVersion } from '../scripts/version.ts';
import { PRODUCT } from '../web/src/lib/product.ts';

const APP = 'io.github.lehonti.LightTracker';
const read = (path: string): string => readFileSync(join(ROOT, path), 'utf8');
const LOCK = read('Cargo.lock');
const COMMIT = '0123456789abcdef0123456789abcdef01234567';
const SOURCES = 'packaging/flatpak/cargo-sources.json';

function at(value: unknown, ...path: readonly (string | number)[]): unknown {
  let here = value;
  for (const step of path) {
    if (typeof here !== 'object' || here === null) return undefined;
    here = Object.entries(here).find(([key]) => key === String(step))?.[1];
  }
  return here;
}

function shown(manifest: string): unknown {
  const dir = mkdtempSync(join(tmpdir(), 'lighttracker-flatpak-'));
  try {
    writeFileSync(join(dir, `${APP}.yml`), manifest);
    writeFileSync(join(dir, 'cargo-sources.json'), read(SOURCES));
    const res = spawnSync('flatpak-builder', ['--show-manifest', `${APP}.yml`], { cwd: dir, encoding: 'utf8' });
    assert.equal(res.status, 0, `flatpak-builder --show-manifest: ${res.stderr}`);
    const parsed: unknown = JSON.parse(res.stdout);
    return parsed;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test('the Flatpak runs the desktop player under its app ID, reaching no files and no network but the desktop, sound and player controls', () => {
  const manifest = shown(read(MANIFEST));
  assert.equal(at(manifest, 'id'), APP);
  assert.equal(at(manifest, 'command'), /^Exec=(\S+) /m.exec(read(`data/${APP}.desktop`))?.[1], "the desktop entry's program");
  assert.deepEqual([at(manifest, 'runtime'), at(manifest, 'sdk'), at(manifest, 'sdk-extensions')], ['org.gnome.Platform', 'org.gnome.Sdk', ['org.freedesktop.Sdk.Extension.rust-stable']]);
  // The player's MPRIS name is the app ID's own, which the sandbox lets it take without a --own-name.
  const mpris = /^pub const DEFAULT_MPRIS_BUS_NAME: &str = "([^"]+)";$/m.exec(read('crates/lighttracker-gtk/src/mpris_os.rs'))?.[1];
  assert.equal(mpris, `org.mpris.MediaPlayer2.${APP}`);
  assert.deepEqual(at(manifest, 'finish-args'), ['--share=ipc', '--socket=fallback-x11', '--socket=wayland', '--device=dri', '--socket=pulseaudio']);
});

test("the Flatpak builds and installs with the Makefile's own targets, offline, from the checkout and every crate Cargo.lock names", () => {
  const manifest = shown(read(MANIFEST));
  const phony = /^\.PHONY: (.+)$/m.exec(read('Makefile'))?.[1]?.split(' ') ?? [];
  const commands = at(manifest, 'modules', 0, 'build-commands');
  assert.ok(Array.isArray(commands) && commands.length > 0);
  for (const command of commands) {
    assert.ok(typeof command === 'string' && command.startsWith('make '), String(command));
    const words = command.split(' ').slice(1);
    const assignment = words.findIndex((word) => word.includes('='));
    const targets = assignment === -1 ? words : words.slice(0, assignment);
    assert.ok(targets.length > 0 && targets.every((target) => phony.includes(target)), `${command}: a target the Makefile lacks`);
    // Flathub disallows prebuilt ogg.wasm.
    assert.ok(words.includes('VORBIS=0'), `${command}: builds and installs without Ogg Vorbis`);
  }
  assert.equal(at(manifest, 'build-options', 'env', 'CARGO_NET_OFFLINE'), 'true');
  assert.deepEqual(at(manifest, 'modules', 0, 'sources'), [{ type: 'git', path: '../..', branch: 'HEAD' }, ...cargoSources(LOCK)]);
});

test("the crate sources beside the manifest are in git and are Cargo.lock's, as scripts/flatpak.ts writes them", () => {
  const tracked = spawnSync('git', ['ls-files', '--error-unmatch', SOURCES], { cwd: ROOT, encoding: 'utf8' });
  assert.equal(tracked.status, 0, `${SOURCES} is not in git: a checkout of the tag would build without it`);
  assert.equal(read(SOURCES), `${JSON.stringify(cargoSources(LOCK), null, 2)}\n`, 'run: node scripts/flatpak.ts sources > packaging/flatpak/cargo-sources.json');
});

test('the crate sources vendor each crates.io package of Cargo.lock once, by its lock checksum, and point Cargo at them', () => {
  const sources = cargoSources(LOCK);
  const registry = lockedPackages(LOCK).filter((pkg) => pkg.source !== undefined);
  assert.ok(lockedPackages(LOCK).filter((pkg) => pkg.source === undefined).every((pkg) => pkg.name.startsWith('lighttracker')));
  assert.ok(registry.length > 100, String(registry.length));
  const archives = sources.filter((source) => at(source, 'type') === 'archive');
  assert.equal(archives.length, registry.length);
  assert.equal(new Set(archives.map((source) => at(source, 'dest'))).size, registry.length, 'one folder each');
  for (const { name, version, checksum } of registry) {
    const dest = `cargo/vendor/${name}-${version}`;
    assert.deepEqual(
      sources.filter((source) => at(source, 'dest') === dest),
      [
        { type: 'archive', 'archive-type': 'tar-gzip', url: `https://static.crates.io/crates/${name}/${name}-${version}.crate`, sha256: checksum, dest },
        { type: 'inline', contents: JSON.stringify({ package: checksum, files: {} }), dest, 'dest-filename': '.cargo-checksum.json' },
      ],
      `${name} ${version}`,
    );
  }
  assert.deepEqual(sources.at(-1), {
    type: 'inline',
    contents: '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n[source.crates-io]\nreplace-with = "vendored-sources"\n',
    dest: 'cargo',
    'dest-filename': 'config.toml',
  });
  const gitLock = '[[package]]\nname = "x"\nversion = "1.0.0"\nsource = "git+https://example.org/x#0123"\n';
  assert.throws(() => cargoSources(gitLock), /x 1\.0\.0 comes from git\+/);
});

test("Flathub's copy builds the release's tag at its commit from the repository the page links to, and differs in nothing else", () => {
  const version = workspaceVersion();
  const ours = shown(read(MANIFEST));
  const flathub = shown(flathubManifest(read(MANIFEST), version, COMMIT));
  const sources = at(flathub, 'modules', 0, 'sources');
  assert.ok(Array.isArray(sources));
  assert.deepEqual(sources[0], { type: 'git', url: `${PRODUCT.repository}.git`, tag: `v${version}`, commit: COMMIT });
  const checkoutOut = (manifest: unknown): string => JSON.stringify(manifest).replace(JSON.stringify(at(manifest, 'modules', 0, 'sources', 0)), '"checkout"');
  assert.equal(checkoutOut(flathub), checkoutOut(ours));
  assert.throws(() => flathubManifest(read(MANIFEST), version, 'HEAD'), /not a full commit hash/);
});
