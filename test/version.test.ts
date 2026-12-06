import assert from 'node:assert/strict';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { PACKAGE_CHANGELOGS, ROOT, bump, disagreements, notesOf, parseVersionCli, release, releasesOf, sites, workspaceVersion } from '../scripts/version.ts';

test('every file that names the version names the workspace version, and the metainfo carries the changelog as its releases', () => {
  assert.deepEqual(disagreements(), []);
  const newest = releasesOf(readFileSync(join(ROOT, 'CHANGELOG.md'), 'utf8'))[0];
  assert.equal(newest?.version, workspaceVersion());
});

test('bump moves every site to the new version and opens its changelog section; release dates it; a stale site is named', () => {
  const copy = `${mkdtempSync(join(tmpdir(), 'lt-version-'))}/`;
  try {
    for (const file of new Set([...sites().map((site) => site.file), ...PACKAGE_CHANGELOGS.map((changelog) => changelog.file)])) {
      mkdirSync(dirname(join(copy, file)), { recursive: true });
      copyFileSync(join(ROOT, file), join(copy, file));
    }
    const before = workspaceVersion(copy);
    bump('9.8.7', '2027-01-02', copy);
    assert.equal(workspaceVersion(copy), '9.8.7');
    assert.deepEqual(disagreements(copy), []);
    const releases = releasesOf(readFileSync(join(copy, 'CHANGELOG.md'), 'utf8'));
    assert.deepEqual(
      releases.slice(0, 2).map((each) => [each.version, each.date]),
      [
        ['9.8.7', '2027-01-02'],
        [before, releasesOf(readFileSync(join(ROOT, 'CHANGELOG.md'), 'utf8'))[0]?.date],
      ],
    );
    for (const site of sites(copy).filter((each) => each.first !== true)) {
      assert.ok(!readFileSync(join(copy, site.file), 'utf8').match(site.pattern)?.some((place) => place.includes(before)), site.file);
    }

    const packageEntries = (): unknown[] =>
      PACKAGE_CHANGELOGS.map((changelog) => {
        const text = readFileSync(join(copy, changelog.file), 'utf8');
        return [changelog.newest(text), text.includes(before)];
      });
    assert.deepEqual(packageEntries(), PACKAGE_CHANGELOGS.map(() => [{ version: '9.8.7', date: '2027-01-02' }, true]));
    release('2027-02-03', copy);
    assert.deepEqual(packageEntries(), PACKAGE_CHANGELOGS.map(() => [{ version: '9.8.7', date: '2027-02-03' }, true]));
    assert.equal(releasesOf(readFileSync(join(copy, 'CHANGELOG.md'), 'utf8'))[0]?.date, '2027-02-03');
    assert.deepEqual(disagreements(copy), []);
    assert.ok(readFileSync(join(copy, 'data/io.github.lehonti.LightTracker.metainfo.xml'), 'utf8').includes('<release version="9.8.7" date="2027-02-03">'));

    const manifest = join(copy, 'package.json');
    writeFileSync(manifest, readFileSync(manifest, 'utf8').replace('"version": "9.8.7"', '"version": "9.8.6"'));
    assert.deepEqual(disagreements(copy), ['package.json: 9.8.6, not 9.8.7']);
  } finally {
    rmSync(copy, { recursive: true, force: true });
  }
});

test("a release's notes are its changelog section as written, and a version without notes has none to give (written out by hand)", () => {
  const changelog = [
    '# Changelog',
    '',
    '## 1.2.0 — 2027-03-04',
    '',
    'The second release.',
    '',
    '- One thing',
    '  that wraps',
    '',
    '## 1.1.0 — 2027-01-02',
    '',
    'The first.',
    '',
  ].join('\n');
  assert.equal(notesOf('1.2.0', changelog), 'The second release.\n\n- One thing\n  that wraps\n');
  assert.equal(notesOf('1.1.0', changelog), 'The first.\n');
  assert.throws(() => notesOf('1.0.0', changelog), /has no 1\.0\.0 section/);
  assert.throws(() => notesOf('1.2.0', '## 1.2.0 — 2027-03-04\n\n## 1.1.0 — 2027-01-02\n\nThe first.\n'), /holds no notes/);
  assert.ok(notesOf(workspaceVersion(), readFileSync(join(ROOT, 'CHANGELOG.md'), 'utf8')).length > 0);
});

test('version CLI parser accepts valid commands and rejects unknown flags or stray arguments', () => {
  assert.deepEqual(parseVersionCli([], '2027-01-02'), { kind: 'check' });
  assert.deepEqual(parseVersionCli(['notes', '1.2.3'], '2027-01-02'), { kind: 'notes', version: '1.2.3' });
  assert.deepEqual(parseVersionCli(['bump', '1.2.3'], '2027-01-02'), { kind: 'bump', version: '1.2.3', date: '2027-01-02' });
  assert.deepEqual(parseVersionCli(['bump', '1.2.3', '--date', '2027-03-04'], '2027-01-02'), { kind: 'bump', version: '1.2.3', date: '2027-03-04' });
  assert.deepEqual(parseVersionCli(['release', '--date', '2027-03-04'], '2027-01-02'), { kind: 'release', date: '2027-03-04' });
  assert.throws(() => parseVersionCli(['--bogus'], '2027-01-02'), /unknown option/);
  assert.throws(() => parseVersionCli(['release', '--bogus'], '2027-01-02'), /unknown option/);
  assert.throws(() => parseVersionCli(['--date', '2027-01-02'], '2027-01-02'), /only valid with bump or release/);
  assert.throws(() => parseVersionCli(['notes', '1.2.3', '--date', '2027-01-02'], '2027-01-02'), /not valid with notes/);
  assert.throws(() => parseVersionCli(['release', '--date'], '2027-01-02'), /requires a YYYY-MM-DD value/);
  assert.throws(() => parseVersionCli(['release', 'extra'], '2027-01-02'), /no positional arguments/);
  assert.throws(() => parseVersionCli(['bump', '1.2.3', 'extra'], '2027-01-02'), /one version argument/);
});
