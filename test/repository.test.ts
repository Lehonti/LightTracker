import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { PRODUCT } from '../web/src/lib/product.ts';

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const read = (file: string): string => readFileSync(join(REPO_ROOT, file), 'utf8');

test('Cargo, npm, the metainfo, the manual page and the packages name the repository the page links to', () => {
  const repository = PRODUCT.repository;
  assert.ok(read('Cargo.toml').split('\n').includes(`repository = "${repository}"`), 'Cargo.toml [workspace.package]');
  const npm: unknown = JSON.parse(read('package.json'));
  const npmUrl = typeof npm === 'object' && npm !== null && 'repository' in npm && typeof npm.repository === 'object' && npm.repository !== null && 'url' in npm.repository ? npm.repository.url : undefined;
  assert.equal(npmUrl, `git+${repository}.git`);
  const metainfo = read('data/io.github.lehonti.LightTracker.metainfo.xml');
  for (const [type, url] of [['homepage', repository], ['vcs-browser', repository], ['bugtracker', `${repository}/issues`]] as const) {
    assert.ok(metainfo.includes(`<url type="${type}">${url}</url>`), `the metainfo's ${type}`);
  }
  const raw = repository.replace('https://github.com/', 'https://raw.githubusercontent.com/');
  const images = [...metainfo.matchAll(/<image[^>]*>([^<]+)<\/image>/g)].map((match) => match[1] ?? '');
  assert.ok(images.length > 0 && images.every((image) => image.startsWith(`${raw}/`)), images.join(', '));
  assert.ok(read('data/man/lighttracker-gtk.1').split('\n').includes(repository), 'lighttracker-gtk.1 SEE ALSO');
  assert.ok(read('packaging/arch/PKGBUILD').split('\n').includes(`url='${repository}'`), 'the PKGBUILD');
  assert.ok(read('packaging/arch/.SRCINFO').split('\n').includes(`\turl = ${repository}`), 'the .SRCINFO');
});

test('every GitHub address the packages name is the repository the page links to', () => {
  const files = (dir: string): string[] =>
    readdirSync(join(REPO_ROOT, dir), { withFileTypes: true }).flatMap((entry) => (entry.isDirectory() ? files(`${dir}/${entry.name}`) : [`${dir}/${entry.name}`]));
  const named = files('packaging').flatMap((file) =>
    [...read(file).matchAll(/https:\/\/github\.com\/([\w.-]+)\/([\w-]+)/g)].map((match) => `${file}: ${match[1] ?? ''}/${match[2] ?? ''}`),
  );
  assert.ok(named.length > 10, named.join('\n'));
  const own = PRODUCT.repository.replace('https://github.com/', '');
  assert.deepEqual(named.filter((place) => !place.endsWith(`: ${own}`)), []);
});
