import { readFileSync } from 'node:fs';
import { PRODUCT } from '../web/src/lib/product.ts';
import { ROOT, workspaceVersion } from './version.ts';

export const MANIFEST = 'packaging/flatpak/io.github.lehonti.LightTracker.yml';

interface Package {
  readonly name: string;
  readonly version: string;
  readonly source?: string;
  readonly checksum?: string;
}

export function lockedPackages(lock: string): readonly Package[] {
  return lock
    .split(/^\[\[package\]\]$/m)
    .slice(1)
    .map((table) => {
      const field = (key: string): string | undefined => new RegExp(`^${key} = "([^"]*)"$`, 'm').exec(table)?.[1];
      const name = field('name');
      const version = field('version');
      if (name === undefined || version === undefined) throw new Error(`a package without a name or version:\n${table}`);
      const source = field('source');
      const checksum = field('checksum');
      return { name, version, ...(source === undefined ? {} : { source }), ...(checksum === undefined ? {} : { checksum }) };
    });
}

const CRATES_IO = 'registry+https://github.com/rust-lang/crates.io-index';

export function cargoSources(lock: string): readonly object[] {
  const sources: object[] = [];
  for (const { name, version, source, checksum } of lockedPackages(lock)) {
    if (source === undefined) continue;
    if (source !== CRATES_IO || checksum === undefined) throw new Error(`${name} ${version} comes from ${source}, not crates.io`);
    const dest = `cargo/vendor/${name}-${version}`;
    sources.push(
      { type: 'archive', 'archive-type': 'tar-gzip', url: `https://static.crates.io/crates/${name}/${name}-${version}.crate`, sha256: checksum, dest },
      { type: 'inline', contents: JSON.stringify({ package: checksum, files: {} }), dest, 'dest-filename': '.cargo-checksum.json' },
    );
  }
  sources.push({
    type: 'inline',
    contents: '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n[source.crates-io]\nreplace-with = "vendored-sources"\n',
    dest: 'cargo',
    'dest-filename': 'config.toml',
  });
  return sources;
}

// flatpak-builder defaults to `master` if branch is omitted; Flathub replaces this local git source with the release tag.
const CHECKOUT = '      - type: git\n        path: ../..\n        branch: HEAD\n';

export function flathubManifest(manifest: string, version: string, commit: string): string {
  if (!/^[0-9a-f]{40}$/.test(commit)) throw new Error(`${commit} is not a full commit hash`);
  if (manifest.split(CHECKOUT).length !== 2) throw new Error('the manifest builds no single checkout to replace');
  const body = manifest.replace(/^(#.*\n)+/, '').replace(CHECKOUT, `      - type: git\n        url: ${PRODUCT.repository}.git\n        tag: v${version}\n        commit: ${commit}\n`);
  return `# LightTracker ${version}, from ${PRODUCT.repository} (packaging/flatpak there; node scripts/flatpak.ts flathub).\n${body}`;
}

if (import.meta.main) {
  const [command, commit] = process.argv.slice(2);
  if (command === 'sources') {
    process.stdout.write(`${JSON.stringify(cargoSources(readFileSync(`${ROOT}Cargo.lock`, 'utf8')), null, 2)}\n`);
  } else if (command === 'flathub' && commit !== undefined) {
    process.stdout.write(flathubManifest(readFileSync(`${ROOT}${MANIFEST}`, 'utf8'), workspaceVersion(), commit));
  } else {
    process.stderr.write('usage: node scripts/flatpak.ts sources | flathub <commit>\n');
    process.exitCode = 2;
  }
}
