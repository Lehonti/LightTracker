import { spawnSync } from 'node:child_process';
import { ROOT } from './version.ts';

export const PKGBUILD = 'packaging/arch/PKGBUILD';
export const SRCINFO = 'packaging/arch/.SRCINFO';

// makepkg field order (scripts/libmakepkg/srcinfo.sh.in).
const SUMS = ['ck', 'md5', 'sha1', 'sha224', 'sha256', 'sha384', 'sha512', 'b2'].map((algorithm) => `${algorithm}sums`);
const BASE = ['pkgdesc', 'pkgver', 'pkgrel', 'epoch', 'url', 'install', 'changelog', 'arch', 'groups', 'license', 'checkdepends', 'makedepends', 'depends', 'optdepends', 'provides', 'conflicts', 'replaces', 'noextract', 'options', 'backup', 'source', 'validpgpkeys', ...SUMS];
const PACKAGE = ['pkgdesc', 'url', 'install', 'changelog', 'arch', 'groups', 'license', 'checkdepends', 'depends', 'optdepends', 'provides', 'conflicts', 'replaces', 'options', 'backup'];

const READER = String.raw`
set -euo pipefail
source "$1"
emit() { local section=$1; shift; local field; for field in "$@"; do
  if declare -p "$field" >/dev/null 2>&1; then local -n values=$field; local value
    for value in "${"$"}{values[@]}"; do printf '%s\t%s\t%s\n' "$section" "$field" "$value"; done; unset -n values; fi; done; }
emit pkgbase pkgbase pkgname ${BASE.join(' ')}
for package in "${"$"}{pkgname[@]}"; do (
  unset ${PACKAGE.join(' ')}
  cd() { :; }; make() { :; }; install() { :; }; ln() { :; }
  pkgname=$package srcdir=/ pkgdir=/
  "package_$package"
  emit "$package" ${PACKAGE.join(' ')}
) done
`;

export function srcinfo(root: string = ROOT): string {
  const res = spawnSync('bash', ['-c', READER, 'srcinfo', `${root}${PKGBUILD}`], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  if (res.status !== 0) throw new Error(`bash could not read ${PKGBUILD}: ${res.stderr}`);
  const values = new Map<string, string[]>();
  for (const line of res.stdout.split('\n').filter((each) => each !== '')) {
    const [section = '', field = '', value = ''] = line.split('\t');
    const key = `${section}\t${field}`;
    values.set(key, [...(values.get(key) ?? []), value]);
  }
  const fields = (section: string, names: readonly string[]): string =>
    names.flatMap((name) => (values.get(`${section}\t${name}`) ?? []).map((value) => `\t${name} = ${value}\n`)).join('');
  const base = values.get('pkgbase\tpkgbase')?.[0] ?? values.get('pkgbase\tpkgname')?.[0] ?? '';
  const packages = values.get('pkgbase\tpkgname') ?? [];
  return [`pkgbase = ${base}\n${fields('pkgbase', BASE)}`, ...packages.map((name) => `pkgname = ${name}\n${fields(name, PACKAGE)}`)].map((section) => `${section}\n`).join('');
}

if (import.meta.main) process.stdout.write(srcinfo());
