import type { FileFailure } from '../lib/app/failure.ts';
import type { PlayAs } from '../lib/engine/protocol.ts';
import { MODULE_MAX_BYTES } from '../lib/module.ts';
import { err, ok, type Result } from '../lib/result.ts';
import type { ShippedWasmHost, SongSession } from '../lib/wasm-host.ts';

/** Opens `file` on `host` under `playAs`. Caller owns and must `free()` the returned session. */
export async function openModuleFile(
  file: Blob,
  host: Pick<ShippedWasmHost, 'openSongWith'>,
  playAs: PlayAs,
): Promise<Result<SongSession, FileFailure>> {
  if (file.size > MODULE_MAX_BYTES) return err({ kind: 'format', error: { kind: 'tooLarge', bytes: file.size } });
  let buffer: ArrayBuffer;
  try {
    buffer = await file.arrayBuffer();
  } catch (error) {
    // File moved or revoked since selection rejects with DOMException.
    if (error instanceof DOMException) return err({ kind: 'unreadable' });
    throw error;
  }
  const opened = host.openSongWith(new Uint8Array(buffer), playAs);
  return opened.ok ? ok(opened.value) : err({ kind: 'format', error: opened.error });
}
