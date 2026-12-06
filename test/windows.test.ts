import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { ROOT } from '../scripts/version.ts';
import { LICENSES, stagedFiles, stageWindows } from '../scripts/windows-stage.ts';
import { MODULE_EXTENSIONS } from '../web/src/lib/formats.ts';

const SCRIPT = join(ROOT, 'packaging/windows/lighttracker.nsi');

function compiledSections(withPlayer: boolean): readonly string[] {
  const dir = mkdtempSync(join(tmpdir(), 'lighttracker-nsis-'));
  try {
    const target = join(dir, 'target');
    for (const [, from] of Object.values(stagedFiles(target)).flat()) {
      if (from.startsWith(target)) {
        mkdirSync(join(from, '..'), { recursive: true });
        writeFileSync(from, 'MZ');
      }
    }
    const player = join(dir, 'player');
    mkdirSync(join(player, 'bin'), { recursive: true });
    writeFileSync(join(player, 'bin', 'lighttracker-gtk.exe'), 'MZ');
    const stage = join(dir, 'stage');
    stageWindows(stage, target, withPlayer ? player : undefined);
    const page = readFileSync(join(stage, 'NOTICE.txt'), 'utf8');
    assert.ok(page.includes('\r\n') && page.includes('THIRD-PARTY-LICENSES.txt') && page.includes('RUNTIME-PACKAGES.txt'));
    for (const [to] of LICENSES) assert.ok(existsSync(join(stage, 'cli', 'share', 'licenses', 'lighttracker', to)), to);
    // Not setup.exe: Windows loads compatibility shims for that name, which makensis warns of.
    const out = join(dir, 'lighttracker-setup.exe');
    const res = spawnSync('makensis', ['-WX', '-V4', `-DSTAGE=${stage}`, `-DOUTFILE=${out}`, SCRIPT], { encoding: 'utf8' });
    assert.equal(res.status, 0, `makensis: ${res.stdout.slice(-2000)}${res.stderr}`);
    assert.ok(existsSync(out), 'makensis wrote the installer');
    return [...res.stdout.matchAll(/^Section: "([^"]+)"/gm)].map((match) => match[1] ?? '');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test('the installer offers the desktop player in "Open with" for each extension the player reads', () => {
  const nsi = readFileSync(SCRIPT, 'utf8');
  const listed = [...nsi.matchAll(/^ {2}!insertmacro \$\{MACRO\} "([^"]+)"$/gm)].map((match) => `.${match[1] ?? ''}`);
  assert.deepEqual([...listed].sort(), [...MODULE_EXTENSIONS].sort());
  assert.equal(new Set(listed).size, listed.length);
  assert.match(nsi, /^ {2}!insertmacro ForEachModuleExtension OfferPlayer$/m);
  assert.match(nsi, /^ {2}!insertmacro ForEachModuleExtension WithdrawPlayer$/m);
});

test('makensis compiles the CLI and the C library always, and the desktop player when its tree is staged', () => {
  assert.deepEqual(compiledSections(false), ['-Licenses and uninstaller', 'Command-line tool', 'C library', 'Uninstall']);
  assert.deepEqual(compiledSections(true), ['-Licenses and uninstaller', 'Desktop player', 'Command-line tool', 'C library', 'Uninstall']);
  assert.deepEqual(LICENSES.map(([to]) => to), ['LICENSE.txt', 'THIRD-PARTY-LICENSES.txt', 'LICENSES-ogg-vorbis.txt']);
});

test("the installer goes only into a new, empty or LightTracker's folder, silent or not, and the uninstaller empties only such a folder", () => {
  const nsi = readFileSync(SCRIPT, 'utf8').replaceAll('\r\n', '\n');
  const code = nsi
    .split('\n')
    .filter((line) => !/^\s*[;#]/.test(line))
    .join('\n');
  const functionBody = (name: string): string => {
    const escaped = name.replaceAll('.', '\\.');
    const match = new RegExp(`^\\s*Function\\s+${escaped}\\b([\\s\\S]*?)^\\s*FunctionEnd\\b`, 'm').exec(code);
    assert.ok(match !== null, `Function ${name} present`);
    return match[1] ?? '';
  };
  const marker = /^!define MARKER "([^"]+)"$/m.exec(code)?.[1];
  assert.equal(marker, 'share\\licenses\\lighttracker\\LICENSE.txt');
  assert.ok(LICENSES.some(([to]) => to === 'LICENSE.txt'), 'premise: LICENSE.txt is installed');
  assert.match(functionBody('.onVerifyInstDir'), /^\s*Call\s+CheckDir\b/m, '.onVerifyInstDir calls CheckDir');
  assert.match(
    functionBody('.onInit'),
    /\$\{If\}\s+\$\{Silent\}(?:(?!\$\{EndIf\})[\s\S])*?^\s*Call\s+CheckDir\b/m,
    'silent install calls CheckDir',
  );
  const uninstall = code.slice(code.indexOf('Section "Uninstall"'));
  const guard = uninstall.indexOf('${If} ${FileExists} "$INSTDIR\\${MARKER}"');
  const removals = [...uninstall.matchAll(/RMDir\s+\/r\s+/g)].map((match) => match.index);
  assert.ok(
    guard > 0 && removals.length > 0 && removals.every((at) => at > guard && at < uninstall.indexOf('${EndIf}', guard)),
    'every RMDir /r inside the marker check',
  );
  // InstallDirRegKey reads the 32-bit registry before .onInit runs SetRegView 64.
  assert.doesNotMatch(code, /^\s*InstallDirRegKey\b/m);
  for (const init of ['.onInit', 'un.onInit']) {
    const body = functionBody(init);
    assert.match(body, /^\s*SetRegView\s+64\b/m, `${init}: SetRegView 64`);
    assert.match(body, /^\s*SetShellVarContext\s+all\b/m, `${init}: SetShellVarContext all`);
  }
});
