// Astro 7.4 stages prerendered files in .astro/.prerender/ before renaming to --outDir; serialize parallel builds.
import { mkdir, open, readFile, rm, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { performance } from 'node:perf_hooks';

const POLL_INTERVAL_MS = 100;
const LOCK_TIMEOUT_MS = 120_000;
const STALE_LOCK_MS = 120_000;

function isProcessAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error: unknown) {
    if (error instanceof Error && 'code' in error && error.code === 'EPERM') {
      return true;
    }
    return false;
  }
}

async function isLockStale(lockPath: string): Promise<boolean> {
  try {
    const info = await stat(lockPath);
    if (Date.now() - info.mtimeMs > STALE_LOCK_MS) return true;
    const raw = await readFile(lockPath, 'utf8');
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed === 'object' && parsed !== null && 'pid' in parsed) {
      const pid = parsed.pid;
      if (typeof pid === 'number' && Number.isInteger(pid) && pid > 0) {
        return !isProcessAlive(pid);
      }
    }
    return false;
  } catch {
    return false;
  }
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

export async function withAstroBuildLock<T>(repoRoot: string, build: () => Promise<T>): Promise<T> {
  const astroRoot = join(repoRoot, 'web/.astro');
  await mkdir(astroRoot, { recursive: true });
  const lockPath = join(astroRoot, '.astro-build.lock');
  const deadline = performance.now() + LOCK_TIMEOUT_MS;

  let acquired = false;
  while (!acquired) {
    try {
      const handle = await open(lockPath, 'wx');
      let wrote = false;
      try {
        await handle.writeFile(JSON.stringify({ pid: process.pid, startedAt: Date.now() }), 'utf8');
        wrote = true;
      } finally {
        await handle.close();
        if (!wrote) await rm(lockPath, { force: true });
      }
      acquired = true;
    } catch (error: unknown) {
      if (!(error instanceof Error) || !('code' in error) || error.code !== 'EEXIST') {
        throw error;
      }
      if (await isLockStale(lockPath)) {
        await rm(lockPath, { force: true });
        continue;
      }
      if (performance.now() >= deadline) {
        throw new Error(`timed out waiting for Astro build lock at ${lockPath}`, { cause: error });
      }
      await delay(POLL_INTERVAL_MS);
    }
  }

  try {
    return await build();
  } finally {
    await rm(lockPath, { force: true });
  }
}
