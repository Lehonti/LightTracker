import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { crateMetadata, linkedPackages } from '../test/support/crate-licenses.ts';
import { ROOT } from './version.ts';

export const NOTICES = 'data/THIRD-PARTY-LICENSES.txt';
const PROGRAMS = ['lighttracker-cli', 'lighttracker-gtk', 'lighttracker-c'] as const;
const PLATFORMS = ['x86_64-unknown-linux-gnu', 'x86_64-pc-windows-gnu'] as const;
const LICENSE_FILE = /^(?:LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)(?:[-._].*)?$/i;
const RULE = '='.repeat(78);

interface Crate {
  readonly name: string;
  readonly version: string;
  readonly license: string | null;
  readonly folder: string;
}

export function linkedCrates(root: string = ROOT): readonly Crate[] {
  const crates = new Map<string, Crate>();
  for (const platform of PLATFORMS) {
    const metadata = crateMetadata(root, true, platform);
    for (const program of PROGRAMS) {
      for (const linked of linkedPackages(metadata, program)) {
        if (linked.source === null) continue;
        crates.set(`${linked.name} ${linked.version}`, { name: linked.name, version: linked.version, license: linked.license, folder: dirname(linked.manifest_path) });
      }
    }
  }
  return [...crates.values()].sort((a, b) => (a.name === b.name ? a.version.localeCompare(b.version) : a.name < b.name ? -1 : 1));
}

export function thirdPartyNotices(crates: readonly Crate[] = linkedCrates()): string {
  const printed = new Map<string, string>();
  const sections = crates.map((crate) => {
    const files = readdirSync(crate.folder).filter((name) => LICENSE_FILE.test(name)).sort();
    const head = `${RULE}\n${crate.name} ${crate.version} (${crate.license ?? 'no license named'})\n${RULE}\n`;
    if (files.length === 0) return `${head}The crate ships no license file: it is offered under the licenses its manifest names above, whose texts the\nsections of other crates here hold.\n`;
    const bodies = files.map((file) => {
      const text = `${readFileSync(join(crate.folder, file), 'utf8').replace(/\r\n?/g, '\n').replace(/[ \t]+$/gm, '').trim()}\n`;
      const digest = createHash('sha256').update(text).digest('hex');
      const first = printed.get(digest);
      if (first !== undefined) return `--- ${file}: the same text as ${first}\n`;
      printed.set(digest, `${crate.name} ${crate.version}'s ${file}`);
      return `--- ${file}\n${text}`;
    });
    return `${head}${bodies.join('\n')}`;
  });
  return `The crates LightTracker's command-line tool, desktop player and C library are built from, besides LightTracker's
own, each with the license files it ships. LightTracker's own license is LICENSE beside this file. Written by
node scripts/third-party.ts from Cargo.lock.

${sections.join('\n')}`;
}

if (import.meta.main) process.stdout.write(thirdPartyNotices());
