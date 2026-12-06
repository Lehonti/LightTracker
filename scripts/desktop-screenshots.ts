import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const ROOT = fileURLToPath(new URL('../', import.meta.url));
const OUT = `${ROOT}data/screenshots`;

const build = spawnSync(
  'cargo',
  ['build', '--locked', '--profile', 'program', '-p', 'lighttracker-gtk', '--example', 'store_screenshots'],
  { cwd: ROOT, stdio: 'inherit' },
);
if (build.status !== 0) throw new Error(`cargo build exited ${String(build.status)}`);

let display = 90;
while (existsSync(`/tmp/.X${String(display)}-lock`)) display += 1;
const xvfb = spawn('Xvfb', [`:${String(display)}`, '-screen', '0', '1920x1200x24', '-nolisten', 'tcp'], { stdio: 'ignore' });
try {
  await new Promise((resolve) => setTimeout(resolve, 1000));
  mkdirSync(OUT, { recursive: true });
  const shots = spawnSync('dbus-run-session', ['--', `${ROOT}target/program/examples/store_screenshots`, OUT], {
    cwd: ROOT,
    encoding: 'utf8',
    env: { ...process.env, DISPLAY: `:${String(display)}`, GDK_BACKEND: 'x11', GSK_RENDERER: 'cairo' },
    timeout: 120_000,
  });
  if (shots.status !== 0) throw new Error(`store_screenshots exited ${String(shots.status)}:\n${shots.stderr}`);
  process.stdout.write(shots.stdout);
} finally {
  xvfb.kill();
}
