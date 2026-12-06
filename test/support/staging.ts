// Atomic temp+rename staging avoids partial reads across parallel suites and Linux ETXTBSY on running binaries.
import { randomBytes } from 'node:crypto';
import { chmodSync, constants, copyFileSync, renameSync, rmSync } from 'node:fs';

export function installStaged(src: string, dst: string, mode = 0o755): void {
  const tmp = `${dst}.tmp.${randomBytes(6).toString('hex')}`;
  try {
    copyFileSync(src, tmp, constants.COPYFILE_EXCL);
    chmodSync(tmp, mode);
    renameSync(tmp, dst);
  } catch (error) {
    rmSync(tmp, { force: true });
    throw error;
  }
}
