import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export const ROOT = fileURLToPath(new URL('../', import.meta.url));

// Capture group 2 is the version string (groups 1 and 3 frame it for replacement).
export interface Site {
  readonly file: string;
  readonly pattern: RegExp;
  readonly copies?: number;
  readonly first?: boolean;
}

const METAINFO = 'data/io.github.lehonti.LightTracker.metainfo.xml';
const CHANGELOG = 'CHANGELOG.md';
const VERSION = String.raw`\d+\.\d+\.\d+`;

function crateManifests(root: string): string[] {
  return readdirSync(`${root}crates`)
    .map((name) => `crates/${name}/Cargo.toml`)
    .filter((file) => existsSync(`${root}${file}`) && /lighttracker-[a-z-]+ = \{ version = /.test(readFileSync(`${root}${file}`, 'utf8')))
    .sort();
}

export function sites(root: string = ROOT): Site[] {
  return [
    { file: 'Cargo.toml', pattern: /^(version = ")([^"]+)(")$/gm, copies: 1 },
    ...crateManifests(root).map((file) => ({ file, pattern: /(lighttracker-[a-z-]+ = \{ version = ")([^"]+)(", path = )/g })),
    { file: 'Cargo.lock', pattern: /(name = "lighttracker-[a-z-]+"\nversion = ")([^"]+)(")/g },
    { file: 'crates/lighttracker-engine/dependencies.txt', pattern: /^(lighttracker-engine v)(\S+)()$/gm, copies: 1 },
    { file: 'crates/lighttracker-cli/tests/golden/screen-1-describe.txt', pattern: /^(lighttracker )(\S+)()$/gm, copies: 1 },
    { file: 'crates/lighttracker-cli/tests/golden/screen-2-help.txt', pattern: /^(lighttracker )(\S+)( — )/gm, copies: 1 },
    { file: 'package.json', pattern: /^(\{\n {2}"name": "lighttracker",\n {2}"version": ")([^"]+)(")/g, copies: 1 },
    { file: 'package-lock.json', pattern: /^(\{\n {2}"name": "lighttracker",\n {2}"version": ")([^"]+)(")/g, copies: 1 },
    { file: 'package-lock.json', pattern: /("": \{\n {6}"name": "lighttracker",\n {6}"version": ")([^"]+)(")/g, copies: 1 },
    { file: METAINFO, pattern: /(\/Lehonti\/LightTracker\/v)([^/]+)(\/data\/screenshots\/)/g, copies: 2 },
    { file: 'data/man/lighttracker.1', pattern: /^(\.TH lighttracker 1 {2}"lighttracker )([^"]+)(")/gm, copies: 1 },
    { file: 'data/man/lighttracker.1', pattern: /^(\.SH VERSION\nv)(\S+)()$/gm, copies: 1 },
    { file: 'data/man/lighttracker-gtk.1', pattern: /^(\.TH LIGHTTRACKER-GTK 1 "" "LightTracker )([^"]+)(")/gm, copies: 1 },
    { file: 'web/src/lib/product.ts', pattern: /^( {2}version: ')([^']+)(',)$/gm, copies: 1 },
    { file: 'packaging/arch/PKGBUILD', pattern: /^(pkgver=)(\S+)()$/gm, copies: 1 },
    { file: 'packaging/fedora/lighttracker.spec', pattern: /^(Version: +)(\S+)()$/gm, copies: 1 },
    { file: 'packaging/nix/package.nix', pattern: /^( {2}version = ")([^"]+)(";)$/gm, copies: 1 },
    { file: 'packaging/windows/lighttracker.nsi', pattern: /^(!define VERSION ")([^"]+)(")$/gm, copies: 1 },
    { file: 'packaging/arch/.SRCINFO', pattern: /^(\tpkgver = )(\S+)()$/gm, copies: 1 },
    { file: 'packaging/arch/.SRCINFO', pattern: /(\/releases\/download\/v)([^/]+)(\/lighttracker-)/g, copies: 1 },
    { file: 'packaging/arch/.SRCINFO', pattern: /(\/lighttracker-)([^/]+?)(\.tar\.gz)$/gm, copies: 1 },
    { file: CHANGELOG, pattern: new RegExp(String.raw`^(## )(${VERSION})( — )`, 'gm'), first: true },
  ];
}

function namedAt(text: string, site: Site): string[] {
  const found = [...text.matchAll(site.pattern)].map((match) => match[2] ?? '');
  return site.first === true ? found.slice(0, 1) : found;
}

export function workspaceVersion(root: string = ROOT): string {
  const cargo = sites(root)[0];
  const found = cargo === undefined ? [] : namedAt(readFileSync(`${root}${cargo.file}`, 'utf8'), cargo);
  if (found.length !== 1 || found[0] === undefined) throw new Error('Cargo.toml names no single workspace version');
  return found[0];
}

export interface Release {
  readonly version: string;
  readonly date: string;
  readonly blocks: readonly ({ readonly kind: 'paragraph'; readonly text: string } | { readonly kind: 'list'; readonly items: readonly string[] })[];
}

export function releasesOf(changelog: string): Release[] {
  const sections = changelog.split(/^## /m).slice(1);
  return sections.map((section) => {
    const [heading = '', ...body] = section.split('\n');
    const match = new RegExp(String.raw`^(${VERSION}) — (\d{4}-\d{2}-\d{2})$`).exec(heading);
    if (match === null) throw new Error(`changelog heading "## ${heading}" is not "## X.Y.Z — YYYY-MM-DD"`);
    const blocks: Release['blocks'][number][] = [];
    for (const chunk of body.join('\n').split(/\n\s*\n/)) {
      const lines = chunk.split('\n').filter((line) => line.trim() !== '');
      if (lines.length === 0) continue;
      if (lines[0]?.startsWith('- ') === true) {
        const items: string[] = [];
        for (const line of lines) {
          if (line.startsWith('- ')) items.push(line.slice(2).trim());
          else items[items.length - 1] = `${items.at(-1) ?? ''} ${line.trim()}`;
        }
        blocks.push({ kind: 'list', items });
      } else {
        blocks.push({ kind: 'paragraph', text: lines.map((line) => line.trim()).join(' ') });
      }
    }
    return { version: match[1] ?? '', date: match[2] ?? '', blocks };
  });
}

export function notesOf(version: string, changelog: string): string {
  for (const section of changelog.split(/^## /m).slice(1)) {
    const [heading = '', ...body] = section.split('\n');
    if (!heading.startsWith(`${version} — `)) continue;
    const notes = body.join('\n').trim();
    if (notes === '') throw new Error(`CHANGELOG.md's ${version} section holds no notes`);
    return `${notes}\n`;
  }
  throw new Error(`CHANGELOG.md has no ${version} section`);
}

const escaped = (text: string): string => text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

export function releasesXml(releases: readonly Release[]): string {
  const lines = ['  <releases>'];
  for (const release of releases) {
    lines.push(`    <release version="${release.version}" date="${release.date}">`);
    if (release.blocks.length > 0) {
      lines.push('      <description>');
      for (const block of release.blocks) {
        if (block.kind === 'paragraph') lines.push(`        <p>${escaped(block.text)}</p>`);
        else lines.push('        <ul>', ...block.items.map((item) => `          <li>${escaped(item)}</li>`), '        </ul>');
      }
      lines.push('      </description>');
    }
    lines.push('    </release>');
  }
  lines.push('  </releases>');
  return lines.join('\n');
}

export function metainfoReleases(metainfo: string): string {
  return /^ {2}<releases>\n[\s\S]*?\n {2}<\/releases>$/m.exec(metainfo)?.[0] ?? '';
}

interface Entry {
  readonly version: string;
  readonly date: string;
}

interface PackageChangelog {
  readonly file: string;
  readonly newest: (text: string) => Entry | undefined;
  readonly opened: (text: string, entry: Entry) => string;
  readonly dated: (text: string, date: string) => string;
}

export const PACKAGER = 'Lehonti Ramos <lehonti@users.noreply.github.com>';
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const WEEKDAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];

function rpmDate(date: string): string {
  const day = new Date(`${date}T00:00:00Z`);
  return `${WEEKDAYS[day.getUTCDay()] ?? ''} ${MONTHS[day.getUTCMonth()] ?? ''} ${String(day.getUTCDate()).padStart(2, '0')} ${String(day.getUTCFullYear())}`;
}

const RPM_ENTRY = /^(%changelog\n\* )(\w{3} (\w{3}) (\d{2}) (\d{4}))( .+ - )(\d+\.\d+\.\d+)(-\d+)$/m;

export const PACKAGE_CHANGELOGS: readonly PackageChangelog[] = [
  {
    file: 'packaging/fedora/lighttracker.spec',
    newest: (text) => {
      const match = RPM_ENTRY.exec(text);
      const month = String(MONTHS.indexOf(match?.[3] ?? '') + 1).padStart(2, '0');
      return match === null ? undefined : { version: match[7] ?? '', date: `${match[5] ?? ''}-${month}-${match[4] ?? ''}` };
    },
    opened: (text, { version, date }) => text.replace(/^%changelog\n/m, `%changelog\n* ${rpmDate(date)} ${PACKAGER} - ${version}-1\n- LightTracker ${version}\n\n`),
    dated: (text, date) => text.replace(RPM_ENTRY, (...groups: string[]) => `${groups[1] ?? ''}${rpmDate(date)}${groups[6] ?? ''}${groups[7] ?? ''}${groups[8] ?? ''}`),
  },
  {
    file: 'packaging/debian/changelog',
    newest: (text) => {
      const version = DEBIAN_ENTRY.exec(text)?.[1];
      const trailer = DEBIAN_TRAILER.exec(text);
      const month = String(MONTHS.indexOf(trailer?.[3] ?? '') + 1).padStart(2, '0');
      return version === undefined || trailer === null ? undefined : { version, date: `${trailer[4] ?? ''}-${month}-${trailer[2] ?? ''}` };
    },
    // +dfsg suffix reflects stripped prebuilt encoder in repacked source tarball.
    opened: (text, { version, date }) =>
      `lighttracker (${version}+dfsg-1) unstable; urgency=medium\n\n  * LightTracker ${version}.\n\n -- ${PACKAGER}  ${debianDate(date)}\n\n${text}`,
    dated: (text, date) => text.replace(DEBIAN_TRAILER, (_, maintainer: string) => `${maintainer}${debianDate(date)}`),
  },
];

function debianDate(date: string): string {
  const [weekday = '', month = '', day = '', year = ''] = rpmDate(date).split(' ');
  return `${weekday}, ${day} ${month} ${year} 00:00:00 +0000`;
}

const DEBIAN_ENTRY = /^lighttracker \((\d+\.\d+\.\d+)\+dfsg-\d+\) /;
const DEBIAN_TRAILER = /^( -- .+? {2})\w{3}, (\d{2}) (\w{3}) (\d{4}) \d{2}:\d{2}:\d{2} [+-]\d{4}$/m;

function newestRelease(root: string): Entry {
  const newest = releasesOf(readFileSync(`${root}${CHANGELOG}`, 'utf8'))[0];
  if (newest === undefined) throw new Error(`${CHANGELOG} holds no release`);
  return newest;
}

function writePackageChangelogs(root: string): void {
  const release = newestRelease(root);
  for (const changelog of PACKAGE_CHANGELOGS) {
    rewrite(root, changelog.file, (text) =>
      changelog.newest(text)?.version === release.version ? changelog.dated(text, release.date) : changelog.opened(text, release),
    );
  }
}

export function disagreements(root: string = ROOT): string[] {
  const version = workspaceVersion(root);
  const wrong: string[] = [];
  for (const site of sites(root)) {
    const found = namedAt(readFileSync(`${root}${site.file}`, 'utf8'), site);
    if (found.length === 0 || (site.copies !== undefined && found.length !== site.copies)) {
      wrong.push(`${site.file}: ${String(found.length)} places match ${String(site.pattern)}`);
    }
    for (const named of found.filter((each) => each !== version)) wrong.push(`${site.file}: ${named}, not ${version}`);
  }
  const release = newestRelease(root);
  for (const changelog of PACKAGE_CHANGELOGS) {
    const newest = changelog.newest(readFileSync(`${root}${changelog.file}`, 'utf8'));
    if (newest?.version !== release.version || newest.date !== release.date) {
      wrong.push(`${changelog.file}: its newest entry is ${JSON.stringify(newest)}, not ${release.version} of ${release.date}`);
    }
  }
  const metainfo = readFileSync(`${root}${METAINFO}`, 'utf8');
  if (metainfoReleases(metainfo) !== releasesXml(releasesOf(readFileSync(`${root}${CHANGELOG}`, 'utf8')))) {
    wrong.push(`${METAINFO}: its releases are not ${CHANGELOG}'s`);
  }
  return wrong;
}

function rewrite(root: string, file: string, change: (text: string) => string): void {
  const path = `${root}${file}`;
  writeFileSync(path, change(readFileSync(path, 'utf8')));
}

function writeReleases(root: string): void {
  const releases = releasesXml(releasesOf(readFileSync(`${root}${CHANGELOG}`, 'utf8')));
  rewrite(root, METAINFO, (text) => text.replace(metainfoReleases(text), releases));
}

export function bump(version: string, date: string, root: string = ROOT): void {
  if (!new RegExp(String.raw`^${VERSION}$`).test(version)) throw new Error(`"${version}" is not X.Y.Z`);
  for (const site of sites(root).filter((each) => each.first !== true)) {
    rewrite(root, site.file, (text) => text.replace(site.pattern, (_, before: string, _old: string, after: string) => `${before}${version}${after}`));
  }
  rewrite(root, CHANGELOG, (text) => text.replace(/^## /m, `## ${version} — ${date}\n\n## `));
  writeReleases(root);
  writePackageChangelogs(root);
}

export function release(date: string, root: string = ROOT): void {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) throw new Error(`"${date}" is not YYYY-MM-DD`);
  rewrite(root, CHANGELOG, (text) => text.replace(new RegExp(String.raw`^(## ${VERSION}) — \d{4}-\d{2}-\d{2}$`, 'm'), `$1 — ${date}`));
  writeReleases(root);
  writePackageChangelogs(root);
}

const today = (): string => new Date().toISOString().slice(0, 10);

export type VersionCli =
  | { readonly kind: 'check' }
  | { readonly kind: 'notes'; readonly version: string }
  | { readonly kind: 'bump'; readonly version: string; readonly date: string }
  | { readonly kind: 'release'; readonly date: string };

const USAGE = 'bump X.Y.Z [--date YYYY-MM-DD], release [--date YYYY-MM-DD], notes X.Y.Z, or nothing';

export function parseVersionCli(argv: readonly string[], defaultDate: string = today()): VersionCli {
  let date: string | undefined;
  const positional: string[] = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === undefined) continue;
    if (arg === '--date') {
      if (date !== undefined) throw new Error(`duplicate --date option: ${USAGE}`);
      const next = argv[++i];
      if (next === undefined || next.startsWith('-')) throw new Error(`--date requires a YYYY-MM-DD value: ${USAGE}`);
      date = next;
    } else if (arg.startsWith('-')) {
      throw new Error(`unknown option "${arg}": ${USAGE}`);
    } else {
      positional.push(arg);
    }
  }
  const [command, argument, ...rest] = positional;
  if (command === undefined) {
    if (date !== undefined) throw new Error(`--date is only valid with bump or release: ${USAGE}`);
    return { kind: 'check' };
  }
  if (command === 'notes') {
    if (date !== undefined) throw new Error(`--date is not valid with notes: ${USAGE}`);
    if (argument === undefined || rest.length > 0) throw new Error(`notes expects one version argument: ${USAGE}`);
    return { kind: 'notes', version: argument };
  }
  if (command === 'bump') {
    if (argument === undefined || rest.length > 0) throw new Error(`bump expects one version argument: ${USAGE}`);
    return { kind: 'bump', version: argument, date: date ?? defaultDate };
  }
  if (command === 'release') {
    if (argument !== undefined) throw new Error(`release takes no positional arguments (got "${argument}"): ${USAGE}`);
    return { kind: 'release', date: date ?? defaultDate };
  }
  throw new Error(`unknown command "${command}": ${USAGE}`);
}

if (import.meta.main) {
  const cli = parseVersionCli(process.argv.slice(2));
  if (cli.kind === 'notes') {
    process.stdout.write(notesOf(cli.version, readFileSync(`${ROOT}${CHANGELOG}`, 'utf8')));
    process.exit(0);
  }
  if (cli.kind === 'bump') bump(cli.version, cli.date);
  else if (cli.kind === 'release') release(cli.date);
  const wrong = disagreements();
  process.stdout.write(`${workspaceVersion()}\n`);
  if (wrong.length > 0) {
    process.stderr.write(`${wrong.join('\n')}\n`);
    process.exitCode = 1;
  }
}
