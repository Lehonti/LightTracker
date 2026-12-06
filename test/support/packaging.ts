import { spawnSync, type SpawnSyncReturns } from 'node:child_process';
import { lstatSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export interface PackagingFacts {
  readonly installed: readonly string[];
  readonly sonameLink: string;
  readonly soname: string;
  readonly desktopValidates: boolean;
  readonly metainfoValidates: boolean;
  readonly pkgConfigFlags: string;
  readonly standinFormats: string;
  readonly cliDescribes: boolean;
  readonly gtkUsage: string;
  readonly leftAfterUninstall: readonly string[];
  readonly withoutVorbis: readonly string[];
  readonly oggDocs: { readonly byDefault: readonly string[]; readonly withoutVorbis: readonly string[] };
  readonly withoutVorbisMetainfoValidates: boolean;
  readonly projectLicenses: { readonly byDefault: string; readonly withoutVorbis: string };
}

function run(command: string, args: readonly string[], cwd: string, env: NodeJS.ProcessEnv = {}): SpawnSyncReturns<string> {
  const res = spawnSync(command, args, { cwd, encoding: 'utf8', env: { ...process.env, ...env }, maxBuffer: 16 * 1024 * 1024 });
  if (res.error !== undefined) throw new Error(`${command} could not start: ${res.error.message}`);
  return res;
}

function must(res: SpawnSyncReturns<string>, what: string): string {
  if (res.status !== 0) throw new Error(`${what} exited ${String(res.status)}:\n${res.stdout}\n${res.stderr}`);
  return res.stdout;
}

function filesUnder(root: string, at = ''): string[] {
  const found: string[] = [];
  for (const name of readdirSync(join(root, at))) {
    const rel = at === '' ? name : `${at}/${name}`;
    const stat = lstatSync(join(root, rel));
    if (stat.isDirectory()) found.push(...filesUnder(root, rel));
    else found.push(rel);
  }
  return found.sort();
}

export function stageInstall(repoRoot: string): PackagingFacts {
  const work = mkdtempSync(join(tmpdir(), 'lt-packaging-'));
  try {
    const stage = join(work, 'stage');
    const make = (target: string, extra: readonly string[] = []): string =>
      must(run('make', [target, 'PREFIX=/usr', `DESTDIR=${stage}`, 'PROGRAM_DIR=target/verify-bins', ...extra], repoRoot), `make ${target}`);
    must(run('make', ['lib'], repoRoot), 'make lib');
    make('install');
    const installed = filesUnder(stage);
    const lib = join(stage, 'usr/lib');

    const readelf = must(run('readelf', ['-d', join(lib, 'liblighttracker_c.so')], repoRoot), 'readelf');
    const soname = /Library soname: \[([^\]]+)\]/.exec(readelf)?.[1] ?? '';

    const desktopValidates =
      run('desktop-file-validate', [join(stage, 'usr/share/applications/io.github.lehonti.LightTracker.desktop')], repoRoot).status === 0;
    const metainfoValidates =
      run('appstreamcli', ['validate', '--no-net', join(stage, 'usr/share/metainfo/io.github.lehonti.LightTracker.metainfo.xml')], repoRoot)
        .status === 0;

    const pkgEnv = { PKG_CONFIG_PATH: join(lib, 'pkgconfig'), PKG_CONFIG_SYSROOT_DIR: stage };
    const pkgConfigFlags = must(run('pkg-config', ['--cflags', '--libs', 'lighttracker-c'], repoRoot, pkgEnv), 'pkg-config').trim();
    const standin = join(work, 'standin');
    must(
      run(
        'cc',
        ['-std=c99', '-Wall', '-Wextra', '-Wpedantic', '-Werror', 'crates/lighttracker-c/examples/standin.c', ...pkgConfigFlags.split(/\s+/), '-o', standin],
        repoRoot,
      ),
      'cc standin.c',
    );
    const standinFormats = must(run(standin, ['formats'], repoRoot, { LD_LIBRARY_PATH: lib }), 'standin formats');

    const cliDescribes = run(join(stage, 'usr/bin/lighttracker'), ['describe'], repoRoot).status === 0;
    const gtkUsage = must(run(join(stage, 'usr/bin/lighttracker-gtk'), ['--help'], repoRoot), 'lighttracker-gtk --help').trim();

    const sonameLink = readlinkSync(join(lib, 'liblighttracker_c.so'));
    make('uninstall');
    const leftAfterUninstall = filesUnder(stage);

    const withoutVorbis = must(run('make', ['-n', 'cli', 'gtk', 'VORBIS=0'], repoRoot), 'make -n VORBIS=0')
      .split('\n')
      .filter((line) => line.startsWith('cargo '));
    const oggDocsIn = (root: string): string[] =>
      filesUnder(root).filter((file) => file.startsWith('usr/share/') && !file.includes('/licenses/') && /ogg/i.test(readFileSync(join(root, file), 'utf8')));
    make('install-cli');
    make('install-gtk');
    const byDefault = oggDocsIn(stage);
    const lean = join(work, 'without-vorbis');
    for (const target of ['install-cli', 'install-gtk']) {
      must(run('make', [target, 'PREFIX=/usr', `DESTDIR=${lean}`, 'PROGRAM_DIR=target/verify-bins', 'VORBIS=0'], repoRoot), `make ${target} VORBIS=0`);
    }
    const metainfo = 'usr/share/metainfo/io.github.lehonti.LightTracker.metainfo.xml';
    const withoutVorbisMetainfoValidates = run('appstreamcli', ['validate', '--no-net', join(lean, metainfo)], repoRoot).status === 0;
    const projectLicense = (root: string): string => /<project_license>([^<]*)<\/project_license>/.exec(readFileSync(join(root, metainfo), 'utf8'))?.[1] ?? '';
    return {
      installed,
      sonameLink,
      soname,
      desktopValidates,
      metainfoValidates,
      pkgConfigFlags: pkgConfigFlags.replaceAll(stage, '<stage>'),
      standinFormats,
      cliDescribes,
      gtkUsage,
      leftAfterUninstall,
      withoutVorbis,
      oggDocs: { byDefault, withoutVorbis: oggDocsIn(lean) },
      withoutVorbisMetainfoValidates,
      projectLicenses: { byDefault: projectLicense(stage), withoutVorbis: projectLicense(lean) },
    };
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}
