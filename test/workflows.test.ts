import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const ROOT = fileURLToPath(new URL('../', import.meta.url));
const DIR = join(ROOT, '.github/workflows');
const WORKFLOWS = readdirSync(DIR)
  .filter((name) => name.endsWith('.yml'))
  .sort()
  .map((name) => ({ name, text: readFileSync(join(DIR, name), 'utf8') }));

const TRACKED = new Set(spawnSync('git', ['ls-files', '-z'], { cwd: ROOT, encoding: 'utf8' }).stdout.split('\0'));

function pinned(text: string, name: string): string[] {
  return [...text.matchAll(new RegExp(String.raw`^\s*${name}:\s*'?([^'\s#]+)'?\s*(?:#.*)?$`, 'gm'))].map((match) => match[1] ?? '');
}

test('the workflows are ci.yml, pages.yml, and release.yml', () => {
  assert.deepEqual(
    WORKFLOWS.map(({ name }) => name),
    ['ci.yml', 'pages.yml', 'release.yml'],
  );
});

test('every action is pinned by its commit, the release it is beside it', () => {
  let uses = 0;
  for (const { name, text } of WORKFLOWS) {
    for (const line of text.split('\n').filter((each) => /^\s*(?:-\s+)?uses:/.test(each))) {
      uses += 1;
      assert.match(line, /uses: [\w.-]+\/[\w./-]+@[0-9a-f]{40} # v\d+(?:\.\d+)*$/, `${name}: ${line.trim()}`);
    }
  }
  assert.ok(uses >= WORKFLOWS.length, `premise: ${uses} actions, at least one a workflow`);
});

const WRITES: Readonly<Record<string, Readonly<Record<string, readonly string[]>>>> = {
  'ci.yml': {},
  'pages.yml': { deploy: ['id-token', 'pages'] },
  'release.yml': { release: ['attestations', 'contents', 'id-token'] },
};

function jobs(text: string): Map<string, string> {
  const body = text.slice(text.indexOf('\njobs:\n'));
  return new Map([...body.matchAll(/^ {2}([\w-]+):\n((?: {4}.*\n|\n)*)/gm)].map((match) => [match[1] ?? '', match[2] ?? '']));
}

test('a workflow reads the repository: only the jobs that publish write, and only what they publish', () => {
  for (const { name, text } of WORKFLOWS) {
    const head = text.slice(0, text.indexOf('\njobs:\n'));
    assert.match(head, /^permissions:\n {2}contents: read\n(?! )/m, `${name}: the workflow's own permissions read the contents alone`);
    const writing = Object.fromEntries(
      [...jobs(text)]
        .map(([job, lines]) => [job, [...lines.matchAll(/^ {6}([\w-]+): write$/gm)].map((match) => match[1] ?? '').sort()] as const)
        .filter(([, scopes]) => scopes.length > 0),
    );
    assert.deepEqual(writing, WRITES[name], name);
  }
});

test('what a workflow fetches is checked: the container image by its digest, each download by its checksum or its packager\'s signature', () => {
  let images = 0;
  let signed = 0;
  for (const { name, text } of WORKFLOWS) {
    for (const [, image = ''] of text.matchAll(/^\s*image: (\S+)$/gm)) {
      images += 1;
      assert.match(image, /@sha256:[0-9a-f]{64}$/, `${name}: ${image}`);
    }
    // Dynamic MSYS2 source archives have no pinned checksum; pacman-key --verify replaces sha256sum.
    const verified = text.match(/pacman-key --verify /g)?.length ?? 0;
    signed += verified;
    assert.equal((text.match(/sha256sum -c -/g)?.length ?? 0) + verified, text.match(/\bcurl -fsSL/g)?.length ?? 0, `${name}: a checksum or a signature for each download`);
  }
  assert.ok(images > 0, 'premise: the Flatpak job runs in an image');
  assert.equal(signed, 1, 'premise: the release checks the runtime sources by their signatures');
});

test("a Windows release carries the source of each MSYS2 package the installer holds, at the version it holds", () => {
  const release = WORKFLOWS.find(({ name }) => name === 'release.yml')?.text ?? '';
  const windows = jobs(release).get('windows') ?? '';
  const step = windows.slice(windows.indexOf("- name: The runtime's sources"), windows.indexOf('- name: Installer and zip'));
  assert.match(step, /done < "\$\{sources\}\/RUNTIME-PACKAGES\.txt"/, 'the list the installer carries names the packages fetched');
  assert.match(step, /https:\/\/repo\.msys2\.org\/mingw\/sources\//, "MSYS2's own source archives");
  assert.match(step, /pacman-key --verify "\$\{sources\}\/\$\{file\}\.sig" "\$\{sources\}\/\$\{file\}"/, 'each archive checked by its signature');
  const asset = 'lighttracker-${VERSION}-windows-x86_64-runtime-sources.tar';
  assert.ok(step.includes(`tar -cf "${asset}"`), 'the archives packed into one file');
  assert.ok(windows.includes('lighttracker-${{ needs.verify.outputs.version }}-windows-x86_64-runtime-sources.tar'), 'uploaded by the Windows job');
  assert.ok((jobs(release).get('release') ?? '').includes(`"${asset}"`), "among the release job's expected files");
});

test('a release is built from nothing an earlier run left, and a file missing from it stops the run', () => {
  const release = WORKFLOWS.find(({ name }) => name === 'release.yml')?.text ?? '';
  for (const { name, text } of WORKFLOWS) {
    const uploads = text.match(/uses: actions\/upload-artifact@/g)?.length ?? 0;
    assert.equal(text.match(/^\s*if-no-files-found: error$/gm)?.length ?? 0, uploads, `${name}: each upload stops on a missing file`);
  }
  assert.match(release, /flatpak-builder@[0-9a-f]{40} # v[\d.]+\n(?: {8}.*\n)*? {10}cache: false\n/, 'the Flatpak build restores and saves no cache');
  assert.doesNotMatch(release, /actions\/cache@|cache: npm/, 'no cache in the release');
  assert.match(release, /^concurrency:\n {2}group: release-/m, 'one run of a tag at a time');
});

test("each toolchain a workflow installs is the tree's", () => {
  const toolchain = /^channel = "([\d.]+)"$/m.exec(readFileSync(join(ROOT, 'rust-toolchain.toml'), 'utf8'))?.[1];
  const bindgen = /^name = "wasm-bindgen"\nversion = "([\d.]+)"$/m.exec(readFileSync(join(ROOT, 'Cargo.lock'), 'utf8'))?.[1];
  const pages = WORKFLOWS.find(({ name }) => name === 'pages.yml')?.text ?? '';
  const [node] = pinned(pages, 'node-version');
  const [binaryen] = pinned(pages, 'BINARYEN_VERSION');
  const [binaryenSum] = pinned(pages, 'BINARYEN_SHA256');
  assert.ok(toolchain !== undefined && bindgen !== undefined && node !== undefined && binaryen !== undefined && binaryenSum !== undefined, 'premise: the pins are read');
  for (const { name, text } of WORKFLOWS) {
    for (const value of pinned(text, 'RUST_VERSION')) assert.equal(value, toolchain, `${name}: RUST_VERSION`);
    for (const value of pinned(text, 'RUSTUP_TOOLCHAIN')) assert.ok(value.startsWith(toolchain), `${name}: RUSTUP_TOOLCHAIN ${value}`);
    for (const value of pinned(text, 'WASM_BINDGEN_VERSION')) assert.equal(value, bindgen, `${name}: WASM_BINDGEN_VERSION`);
    for (const value of pinned(text, 'BINARYEN_VERSION')) assert.equal(value, binaryen, `${name}: BINARYEN_VERSION`);
    for (const value of pinned(text, 'BINARYEN_SHA256')) assert.equal(value, binaryenSum, `${name}: BINARYEN_SHA256`);
    for (const value of [...pinned(text, 'NODE_VERSION'), ...pinned(text, 'node-version').filter((each) => !each.startsWith('$'))]) {
      assert.equal(value, node, `${name}: Node`);
    }
  }
});

test('every script, npm script, make target and file a workflow runs is in git, as is each file the Flatpak manifest names', () => {
  const pkg: unknown = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8'));
  const scripts = typeof pkg === 'object' && pkg !== null && 'scripts' in pkg && typeof pkg.scripts === 'object' && pkg.scripts !== null ? pkg.scripts : assert.fail('package.json lacks scripts');
  const makefile = readFileSync(join(ROOT, 'Makefile'), 'utf8');
  const named = { files: 0, npm: 0, make: 0 };
  for (const { name, text } of WORKFLOWS) {
    for (const [, file = ''] of text.matchAll(/\b((?:scripts|packaging|data)\/[\w./-]+\.\w+)/g)) {
      named.files += 1;
      assert.ok(TRACKED.has(file), `${name}: ${file} is not in git, so a checkout of the tag lacks it`);
    }
    for (const [, script = ''] of text.matchAll(/\bnpm run ([\w:-]+)/g)) {
      named.npm += 1;
      assert.ok(script in scripts, `${name}: npm run ${script}`);
    }
    for (const [, target = ''] of text.matchAll(/^\s*(?:- run: |run: )?make(?: ([a-z-]+))?(?:\s|$)/gm)) {
      named.make += 1;
      assert.match(makefile, new RegExp(String.raw`^${target === '' ? 'all' : target}:`, 'm'), `${name}: make ${target}`);
    }
  }
  assert.ok(named.files > 0 && named.npm > 0 && named.make > 0, `premise: ${JSON.stringify(named)}`);
  const manifest = 'packaging/flatpak/io.github.lehonti.LightTracker.yml';
  const sources = [...readFileSync(join(ROOT, manifest), 'utf8').matchAll(/^\s+- ([\w.-]+\.json)$/gm)].map((match) => join(dirname(manifest), match[1] ?? ''));
  assert.ok(sources.length > 0, 'premise: the manifest names its crate sources');
  for (const file of sources) assert.ok(TRACKED.has(file), `${manifest}: ${file} is not in git`);
});

test('Dockerfile, .npmrc, and CI workflows verify downloads and lock dependency commands', () => {
  const dockerfile = readFileSync(join(ROOT, 'Dockerfile'), 'utf8');
  const pages = WORKFLOWS.find(({ name }) => name === 'pages.yml')?.text ?? '';
  const [binaryenSum] = pinned(pages, 'BINARYEN_SHA256');
  assert.ok(binaryenSum !== undefined, 'premise: pages.yml pins BINARYEN_SHA256');
  assert.ok(dockerfile.includes(`BINARYEN_SHA256_X86_64=${binaryenSum}`), 'Dockerfile pins x86_64 binaryen SHA-256 matching pages.yml');
  assert.match(dockerfile, /BINARYEN_SHA256_AARCH64=[0-9a-f]{64}/, 'Dockerfile pins aarch64 binaryen SHA-256');
  assert.equal(dockerfile.match(/sha256sum -c -/g)?.length ?? 0, dockerfile.match(/\bcurl -fsSL/g)?.length ?? 0, 'Dockerfile verifies every curl download with sha256sum');
  const npmrc = readFileSync(join(ROOT, '.npmrc'), 'utf8').split(/\r?\n/);
  assert.ok(npmrc.includes('ignore-scripts=true'), '.npmrc disables lifecycle scripts on install');
  for (const { name, text } of WORKFLOWS) {
    assert.doesNotMatch(text, /\bcargo deny check\b/, `${name}: cargo deny must pass --locked`);
    assert.doesNotMatch(text, /\bnpx (?!.*--no-install)/, `${name}: npx must pass --no-install`);
  }
  const rustGate = readFileSync(join(ROOT, 'scripts/rust-gate.ts'), 'utf8');
  const ci = WORKFLOWS.find(({ name }) => name === 'ci.yml')?.text ?? '';
  const [denyVersion] = pinned(ci, 'CARGO_DENY_VERSION');
  assert.ok(denyVersion !== undefined && rustGate.includes(`PINNED_CARGO_DENY_VERSION = '${denyVersion}'`), 'rust-gate pins cargo-deny to match ci.yml');
  assert.doesNotMatch(rustGate, /'deny', 'check'/, 'rust-gate passes --locked to cargo deny');
});
