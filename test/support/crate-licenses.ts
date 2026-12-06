import { spawnSync } from 'node:child_process';

interface Metadata {
  readonly packages: readonly {
    readonly id: string;
    readonly name: string;
    readonly version: string;
    readonly license: string | null;
    readonly source: string | null;
    readonly manifest_path: string;
    readonly targets: readonly { readonly kind: readonly string[] }[];
  }[];
  readonly resolve: { readonly nodes: readonly { readonly id: string; readonly deps: readonly { readonly pkg: string; readonly dep_kinds: readonly { readonly kind: string | null }[] }[] }[] };
}

export function crateMetadata(root: string, defaultFeatures: boolean, platform = 'x86_64-unknown-linux-gnu'): Metadata {
  const args = ['metadata', '--locked', '--format-version', '1', '--filter-platform', platform, ...(defaultFeatures ? [] : ['--no-default-features'])];
  const res = spawnSync('cargo', args, { cwd: root, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'] });
  if (res.status !== 0) throw new Error(`cargo metadata: ${res.stderr}`);
  const parsed: unknown = JSON.parse(res.stdout);
  return parsed as Metadata; // Documented cargo metadata --format-version 1 schema.
}

export function linkedPackages(metadata: Metadata, program: string): readonly Metadata['packages'][number][] {
  const packages = new Map(metadata.packages.map((each) => [each.id, each]));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const start = metadata.packages.find((each) => each.name === program && each.source === null);
  if (start === undefined) throw new Error(`${program} is no workspace crate`);
  const reached = new Set<string>();
  const pending = [start.id];
  // Proc-macro crates run at compile time and are not linked into the binary.
  const procMacro = (id: string): boolean => packages.get(id)?.targets.some((target) => target.kind.includes('proc-macro')) ?? false;
  for (let id = pending.pop(); id !== undefined; id = pending.pop()) {
    if (reached.has(id) || procMacro(id)) continue;
    reached.add(id);
    for (const dep of nodes.get(id)?.deps ?? []) if (dep.dep_kinds.some((kind) => kind.kind === null)) pending.push(dep.pkg);
  }
  return [...reached].flatMap((id) => packages.get(id) ?? []);
}

export function licenseExpression(metadata: Metadata, program: string): string {
  const terms = new Set<string>();
  for (const linked of linkedPackages(metadata, program)) {
    const license = linked.license;
    if (license === null) throw new Error(`${linked.name} names no license`);
    for (const term of license.split(' AND ')) {
      const choices = term.trim().replace(/^\(/, '').replace(/\)$/, '').split(/ OR |\//).map((choice) => choice.trim()).sort();
      terms.add(choices.length === 1 ? (choices[0] ?? '') : `(${choices.join(' OR ')})`);
    }
  }
  const sorted = [...terms].sort();
  return [...sorted.filter((term) => !term.startsWith('(')), ...sorted.filter((term) => term.startsWith('('))].join(' AND ');
}
