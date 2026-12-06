import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { READ_FORMATS } from '../web/src/lib/formats.ts';
import { stageInstall, type PackagingFacts } from './support/packaging.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

const INTERFACE = /^interface_version=(\d+)$/m.exec(readFileSync(join(REPO_ROOT, 'crates/lighttracker-c/abi-pin.txt'), 'utf8'))?.[1] ?? '';
const SONAME = `liblighttracker_c.so.${INTERFACE}`;
const APP = 'io.github.lehonti.LightTracker';
let staged: PackagingFacts | undefined;
const stagedFacts = (): PackagingFacts => (staged ??= stageInstall(REPO_ROOT));

test('make install stages every program, library, desktop, man, completion and license file, each where its kind belongs, and make uninstall takes them back', () => {
  const facts = stagedFacts();
  assert.deepEqual(
    facts.installed,
    [
      'usr/bin/lighttracker',
      'usr/bin/lighttracker-gtk',
      'usr/include/lighttracker.h',
      'usr/lib/liblighttracker_c.a',
      'usr/lib/liblighttracker_c.so',
      `usr/lib/${SONAME}`,
      'usr/lib/pkgconfig/lighttracker-c.pc',
      `usr/share/applications/${APP}.desktop`,
      'usr/share/bash-completion/completions/lighttracker',
      'usr/share/fish/vendor_completions.d/lighttracker.fish',
      `usr/share/icons/hicolor/scalable/apps/${APP}.svg`,
      'usr/share/licenses/lighttracker/LICENSE',
      'usr/share/licenses/lighttracker/LICENSES-ogg-vorbis.txt',
      'usr/share/licenses/lighttracker/THIRD-PARTY-LICENSES.txt',
      'usr/share/man/man1/lighttracker-gtk.1',
      'usr/share/man/man1/lighttracker.1',
      `usr/share/metainfo/${APP}.metainfo.xml`,
      `usr/share/mime/packages/${APP}.xml`,
      'usr/share/zsh/site-functions/_lighttracker',
    ].sort(),
  );
  assert.equal(facts.soname, SONAME);
  assert.equal(facts.sonameLink, SONAME);
  assert.ok(facts.desktopValidates, 'desktop-file-validate refused the staged entry');
  assert.ok(facts.metainfoValidates, 'appstreamcli refused the staged metainfo');
  assert.equal(facts.pkgConfigFlags, '-I<stage>/usr/include -L<stage>/usr/lib -llighttracker_c');
  assert.ok(facts.standinFormats.startsWith(`interface_version=${INTERFACE}\n`), facts.standinFormats);
  for (const [index, format] of READ_FORMATS.entries()) {
    assert.ok(facts.standinFormats.includes(`format[${String(index)}]=${format}|`), `standin formats lacks ${format}`);
  }
  assert.ok(facts.cliDescribes, 'the staged lighttracker describe failed');
  assert.equal(facts.gtkUsage, 'Usage: lighttracker-gtk [--install-desktop] [MODULE_FILES...]');
  assert.deepEqual(facts.leftAfterUninstall, []);
  assert.equal(facts.withoutVorbis.length, 2);
  for (const command of facts.withoutVorbis) assert.ok(command.includes(' --no-default-features '), command);
});

test('a VORBIS=0 install names no Ogg Vorbis in its manual pages, completions or metainfo, which still validates', () => {
  const facts = stagedFacts();
  assert.deepEqual(facts.oggDocs.byDefault, [
    'usr/share/bash-completion/completions/lighttracker',
    'usr/share/fish/vendor_completions.d/lighttracker.fish',
    `usr/share/man/man1/lighttracker-gtk.1`,
    'usr/share/man/man1/lighttracker.1',
    `usr/share/metainfo/${APP}.metainfo.xml`,
    'usr/share/zsh/site-functions/_lighttracker',
  ]);
  assert.deepEqual(facts.oggDocs.withoutVorbis, []);
  assert.ok(facts.withoutVorbisMetainfoValidates, 'appstreamcli refused the VORBIS=0 metainfo');
  // BSD-3-Clause comes from libvorbis/libogg, omitted under VORBIS=0.
  assert.deepEqual(facts.projectLicenses, { byDefault: 'MIT AND BSD-3-Clause', withoutVorbis: 'MIT' });
});
