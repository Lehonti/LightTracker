// Dedicated worker per export (terminated to cancel). Compiles WASM off the main thread (CSP allows 'wasm-unsafe-eval',
// not 'unsafe-eval') and streams one song at a time to Blobs to avoid holding all rendered bytes in RAM.
import oggWasmUrl from 'wasm-media-encoders/wasm/ogg.wasm?url';
import type { StreamEncoder } from '../lib/export/encoder.ts';
import { EXPORT_RATE, fileName, FORMAT_TABLE, uniquelyNamed, type ExportFailure, type ExportReply, type ExportRequest, type Format } from '../lib/export/job.ts';
import { EXPORT_BLOCK_FRAMES, renderSong } from '../lib/export/render.ts';
import { createVorbisEncoder } from '../lib/export/vorbis.ts';
import { createWasmEncoder } from '../lib/export/wasm-encoder.ts';
import { checksummed, zipOf, zipTimeOf } from '../lib/export/zip.ts';
import { err, ok, unreachable, type Result } from '../lib/result.ts';
import { createShippedWasmHost } from '../lib/wasm-host.ts';
import { openModuleFile } from './module-file.ts';
import { compileEngineWasm, compileWasmAt } from './wasm-compile.ts';

// DedicatedWorkerGlobalScope subset not in DOM lib.
declare const self: {
  onmessage: ((event: MessageEvent<ExportRequest>) => void) | null;
  postMessage(message: ExportReply): void;
};

const PROGRESS_MS = 100;

async function encodersOf(engineModule: WebAssembly.Module, format: Format): Promise<Result<() => StreamEncoder, ExportFailure>> {
  switch (format) {
    case 'wav':
    case 'flac':
    case 'mp3':
      return ok(() => createWasmEncoder(engineModule, format, EXPORT_RATE));
    case 'ogg': {
      const compiled = await compileWasmAt(oggWasmUrl, 'the Ogg Vorbis encoder');
      return compiled === undefined ? err({ kind: 'vorbisUnavailable' }) : ok(() => createVorbisEncoder(compiled, EXPORT_RATE));
    }
    default:
      return unreachable(format);
  }
}

async function run(request: ExportRequest): Promise<void> {
  const engineModule = await compileEngineWasm();
  if (!engineModule.ok) {
    self.postMessage({ kind: 'exportFailed', job: request.job, reason: engineModule.error });
    return;
  }
  const encoders = await encodersOf(engineModule.value, request.format);
  if (!encoders.ok) {
    self.postMessage({ kind: 'exportFailed', job: request.job, reason: encoders.error });
    return;
  }
  const engineHost = createShippedWasmHost(engineModule.value, { cacheRenderViews: false });
  let reportedAt = -Infinity;
  const made: { readonly name: string; readonly crc: number; readonly file: Blob }[] = [];
  const unread: number[] = [];
  for (const [song, { name, file, muted, song: subsong }] of request.songs.entries()) {
    const opened = await openModuleFile(file, engineHost, request.playAs);
    if (!opened.ok) {
      unread.push(song);
      continue;
    }
    const session = opened.value;
    let encoder: StreamEncoder | undefined;
    try {
      const { title } = session.facts().module;
      encoder = encoders.value();
      const checked = checksummed(encoder);
      const rendered = renderSong(session, EXPORT_RATE, EXPORT_BLOCK_FRAMES, checked.encoder, (done) => {
        const now = performance.now();
        if (now - reportedAt < PROGRESS_MS) return;
        reportedAt = now;
        self.postMessage({ kind: 'exportProgress', job: request.job, song, done });
      }, { muted, interpolation: request.interpolation, modFilter: request.modFilter }, subsong);
      made.push({ name: fileName(title, name, request.format, subsong), crc: checked.crc(), file: rendered.file });
    } finally {
      try {
        encoder?.free();
      } finally {
        session.free();
      }
    }
  }
  const [first] = made;
  if (first === undefined) {
    self.postMessage({ kind: 'exportFailed', job: request.job, reason: { kind: 'unreadable' } });
    return;
  }
  // Blob([blob]) re-types without copying underlying bytes.
  const exported =
    request.songs.length === 1 ? new Blob([first.file], { type: FORMAT_TABLE[request.format].mimeType }) : zipOf(uniquelyNamed(made), zipTimeOf(new Date()));
  self.postMessage({ kind: 'exportDone', job: request.job, file: exported, unread });
}

self.onmessage = (event: MessageEvent<ExportRequest>) => {
  // Surface unexpected rejections as worker error events.
  run(event.data).catch(reportError);
};
