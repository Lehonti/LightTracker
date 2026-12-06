import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { ROOT, workspaceVersion } from '../scripts/version.ts';
import { crateMetadata, licenseExpression, linkedPackages } from './support/crate-licenses.ts';

const SPEC = 'packaging/fedora/lighttracker.spec';
const read = (path: string): string => readFileSync(join(ROOT, path), 'utf8');

function packages(): readonly (readonly [string, string, string])[] {
  const dir = mkdtempSync(join(tmpdir(), 'lighttracker-rpm-'));
  try {
    // Stub Fedora macros needed only for rpmspec -q.
    const macros = ['%_metainfodir %{_datadir}/metainfo', '%bash_completions_dir /b', '%zsh_completions_dir /z', '%fish_completions_dir /f', '%__cargo cargo', '%cargo_prep %{nil}', '%cargo_vendor_manifest %{nil}', '%cargo_license_summary(naf:) %{nil}', '%cargo_license(naf:) %{nil}'];
    writeFileSync(join(dir, 'macros'), `${macros.join('\n')}\n`);
    const res = spawnSync('rpmspec', ['--load', join(dir, 'macros'), '-q', '--qf', '%{name}\t%{version}\t%{license}\n', join(ROOT, SPEC)], { encoding: 'utf8' });
    assert.equal(res.status, 0, `rpmspec: ${res.stderr}`);
    return res.stdout.split('\n').filter((line) => line !== '').map((line) => {
      const [name = '', version = '', license = ''] = line.split('\t');
      return [name, version, license] as const;
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("the spec's packages are the CLI, the desktop player, the C library and its development files, at the workspace's version, each under the licenses of what it links", () => {
  const metadata = crateMetadata(ROOT, false);
  const version = workspaceVersion();
  assert.deepEqual(packages(), [
    ['lighttracker', version, licenseExpression(metadata, 'lighttracker-cli')],
    ['lighttracker-gtk', version, licenseExpression(metadata, 'lighttracker-gtk')],
    ['lighttracker-libs', version, licenseExpression(metadata, 'lighttracker-c')],
    ['lighttracker-devel', version, licenseExpression(metadata, 'lighttracker-c')],
  ]);
  assert.notEqual(licenseExpression(metadata, 'lighttracker-gtk'), 'MIT');
  const names = (each: ReturnType<typeof crateMetadata>): string[] => each.packages.map((pkg) => pkg.name);
  assert.ok(names(crateMetadata(ROOT, true)).includes('wasmi') && !names(metadata).includes('wasmi'));
  // libs omits cargo-vendor.txt, so it declares bundled(crate()) Provides directly.
  const spec = read(SPEC);
  const libs = spec.slice(spec.indexOf('%package        libs'), spec.indexOf('%description    libs'));
  const bundled = [...libs.matchAll(/^Provides: +bundled\(crate\(([\w-]+)\)\) = ([\d.]+)$/gm)].map((match) => `${match[1] ?? ''} ${match[2] ?? ''}`);
  const linked = linkedPackages(metadata, 'lighttracker-c').filter((pkg) => pkg.source !== null).map((pkg) => `${pkg.name} ${pkg.version}`);
  assert.deepEqual(bundled.sort(), linked.sort());
  for (const files of ['%files\n', '%files gtk\n']) {
    assert.match(spec.slice(spec.indexOf(files)), /^%license LICENSE LICENSE\.dependencies cargo-vendor\.txt$/m, files.trim());
  }
});

test('the spec builds and installs without the Ogg Vorbis encoder, and its library carries the SONAME of the pinned interface', () => {
  const spec = read(SPEC);
  assert.match(spec, /^rm crates\/lighttracker-encoders\/vendor\/ogg\.wasm$/m);
  assert.match(spec, /^%make_build .* VORBIS=0$/m);
  assert.match(spec, /^%\{__make\} install-cli install-gtk install-lib VORBIS=0 /m);
  const pinned = /^interface_version=(\d+)$/m.exec(read('crates/lighttracker-c/abi-pin.txt'))?.[1];
  assert.equal(/^%global interface (\d+)$/m.exec(spec)?.[1], pinned);
});
