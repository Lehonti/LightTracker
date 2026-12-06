import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { ROOT } from './version.ts';

const TRIPLE = 'x86_64-pc-windows-gnu';

export function stagedFiles(targetDir: string): Readonly<Record<'cli' | 'library', readonly (readonly [string, string])[]>> {
  const built = (profile: string, name: string): string => join(targetDir, TRIPLE, profile, name);
  return {
    cli: [['bin/lighttracker.exe', built('program', 'lighttracker.exe')]],
    library: [
      ['bin/lighttracker_c.dll', built('library', 'lighttracker_c.dll')],
      ['lib/liblighttracker_c.dll.a', built('library', 'liblighttracker_c.dll.a')],
      ['lib/liblighttracker_c.a', built('library', 'liblighttracker_c.a')],
      ['include/lighttracker.h', join(ROOT, 'crates/lighttracker-c/include/lighttracker.h')],
    ],
  };
}

// LICENSE.txt acts as the NSIS installation marker.
export const LICENSES: readonly (readonly [string, string])[] = [
  ['LICENSE.txt', 'LICENSE'],
  ['THIRD-PARTY-LICENSES.txt', 'data/THIRD-PARTY-LICENSES.txt'],
  ['LICENSES-ogg-vorbis.txt', 'crates/lighttracker-encoders/vendor/LICENSES.txt'],
];

export function notice(): string {
  return `${readFileSync(join(ROOT, 'LICENSE'), 'utf8').trimEnd()}

LightTracker is built with other people's work, each part under its own license:

- the Rust crates the programs link, whose notices THIRD-PARTY-LICENSES.txt holds;
- libvorbis and libogg, for Ogg Vorbis export (BSD-3-Clause), in LICENSES-ogg-vorbis.txt;
- with the desktop player, the GTK runtime from MSYS2 (GTK, GLib, Pango, cairo and the libraries they use, many under
  the GNU LGPL): share\\licenses holds each package's license, and RUNTIME-PACKAGES.txt names each package and its
  version, whose source MSYS2 publishes at https://packages.msys2.org.

These files are installed in share\\licenses\\lighttracker.
`;
}

export function stageWindows(stage: string, targetDir: string, player?: string): void {
  rmSync(stage, { recursive: true, force: true });
  for (const [component, files] of Object.entries(stagedFiles(targetDir))) {
    for (const [to, from] of files) {
      mkdirSync(join(stage, component, to, '..'), { recursive: true });
      cpSync(from, join(stage, component, to));
    }
  }
  if (player !== undefined) cpSync(player, join(stage, 'player'), { recursive: true });
  mkdirSync(join(stage, 'licenses'), { recursive: true });
  const crlf = (text: string): string => text.replace(/\r?\n/g, '\r\n');
  for (const [to, from] of LICENSES) writeFileSync(join(stage, 'licenses', to), crlf(readFileSync(join(ROOT, from), 'utf8')));
  writeFileSync(join(stage, 'NOTICE.txt'), crlf(notice()));
  cpSync(join(stage, 'licenses'), join(stage, 'cli', 'share', 'licenses', 'lighttracker'), { recursive: true });
}

if (import.meta.main) {
  const [stage] = process.argv.slice(2);
  const option = (name: string): string | undefined => {
    const at = process.argv.indexOf(name);
    return at < 0 ? undefined : process.argv[at + 1];
  };
  if (stage === undefined || stage.startsWith('--')) {
    process.stderr.write('usage: node scripts/windows-stage.ts <stage> [--player <tree>] [--target-dir target/windows]\n');
    process.exitCode = 2;
  } else {
    stageWindows(stage, option('--target-dir') ?? join(ROOT, 'target/windows'), option('--player'));
  }
}
