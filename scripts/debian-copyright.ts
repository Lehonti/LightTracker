import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { ROOT } from './version.ts';

export const TEMPLATE = 'packaging/debian/copyright.in';
export const COPYRIGHT = 'packaging/debian/copyright';

const DEP5_NAMES: ReadonlyMap<string, string> = new Map([
  ['Apache-2.0', 'Apache-2.0'],
  ['Apache-2.0 WITH LLVM-exception', 'Apache-2.0 with LLVM exception'],
  ['BSD-2-Clause', 'BSD-2-clause'],
  ['BSD-3-Clause', 'BSD-3-clause'],
  ['LGPL-2.1-or-later', 'LGPL-2.1+'],
  ['MIT', 'Expat'],
  ['Unicode-3.0', 'Unicode-3.0'],
  ['Unlicense', 'Unlicense'],
  ['Zlib', 'Zlib'],
]);

// DEP-5 `and` binds tighter than `or`, so separate choice terms with `, and `.
export function dep5(expression: string): string {
  const terms = expression.split(' AND ').map((term) =>
    term
      .trim()
      .replace(/^\(/, '')
      .replace(/\)$/, '')
      .split(/ OR |\//)
      .map((choice) => {
        const name = DEP5_NAMES.get(choice.trim());
        if (name === undefined) throw new Error(`no DEP-5 name for ${choice.trim()} (in ${expression})`);
        return name;
      })
      .sort()
      .join(' or '),
  );
  terms.sort();
  return terms.join(terms.some((term) => term.includes(' or ')) ? ', and ' : ' and ');
}

interface Crate {
  readonly name: string;
  readonly version: string;
  readonly license: string | null;
  readonly authors: readonly string[];
  readonly source: string | null;
}

function parseMetadataPackages(raw: unknown): readonly Crate[] {
  if (typeof raw !== 'object' || raw === null || !('packages' in raw) || !Array.isArray(raw.packages)) {
    throw new Error('cargo metadata JSON lacked a packages array');
  }
  return raw.packages.map((entry: unknown): Crate => {
    if (typeof entry !== 'object' || entry === null) {
      throw new Error('cargo metadata package entry was not an object');
    }
    const name = 'name' in entry && typeof entry.name === 'string' ? entry.name : undefined;
    const version = 'version' in entry && typeof entry.version === 'string' ? entry.version : undefined;
    const license =
      'license' in entry && (typeof entry.license === 'string' || entry.license === null) ? entry.license : undefined;
    const source =
      'source' in entry && (typeof entry.source === 'string' || entry.source === null) ? entry.source : undefined;
    const authors =
      'authors' in entry && Array.isArray(entry.authors) && entry.authors.every((a): a is string => typeof a === 'string')
        ? entry.authors
        : undefined;
    if (name === undefined || version === undefined || license === undefined || source === undefined || authors === undefined) {
      throw new Error(`cargo metadata package entry had unexpected shape: ${JSON.stringify(entry)}`);
    }
    return { name, version, license, authors, source };
  });
}

function vendoredCrates(root: string): readonly Crate[] {
  const res = spawnSync('cargo', ['metadata', '--locked', '--format-version', '1', '--all-features'], {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (res.status !== 0) throw new Error(`cargo metadata: ${res.stderr}`);
  const parsed: unknown = JSON.parse(res.stdout);
  return parseMetadataPackages(parsed).filter((crate) => crate.source !== null);
}

export function vendoredStanzas(crates: readonly Crate[]): string {
  const byLicense = new Map<string, Crate[]>();
  for (const crate of crates) {
    if (crate.license === null) throw new Error(`${crate.name} ${crate.version} names no license`);
    const license = dep5(crate.license);
    byLicense.set(license, [...(byLicense.get(license) ?? []), crate]);
  }
  return [...byLicense.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([license, members]) => {
      const folders = members.map((crate) => `vendor/vendor/${crate.name}-${crate.version}/*`).sort();
      const holders = [...new Set(members.flatMap((crate) => (crate.authors.length > 0 ? crate.authors.map((author) => author.replace(/\s*<[^>]*>\s*$/, '').trim()) : [`the ${crate.name} developers`])))].sort();
      return `Files: ${folders.join('\n ')}\nCopyright: ${holders.join('\n ')}\nLicense: ${license}\n`;
    })
    .join('\n');
}

export function debianCopyright(root: string = ROOT): string {
  const template = readFileSync(`${root}${TEMPLATE}`, 'utf8');
  if (template.split('@VENDORED_CRATES@\n').length !== 2) throw new Error(`${TEMPLATE} holds no single @VENDORED_CRATES@ line`);
  // Blank line terminates last stanza (DEP-5 paragraph separator).
  return template.replace('@VENDORED_CRATES@\n', `${vendoredStanzas(vendoredCrates(root))}\n`);
}

if (import.meta.main) process.stdout.write(debianCopyright());
