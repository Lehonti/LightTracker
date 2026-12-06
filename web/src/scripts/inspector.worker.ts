import { MEASURE_RATE, transferableBuffers, type InspectorReply, type InspectorRequest } from '../lib/inspect.ts';
import { err, ok } from '../lib/result.ts';
import { createShippedWasmHost, type ShippedWasmHost } from '../lib/wasm-host.ts';
import { openModuleFile } from './module-file.ts';
import { compileEngineWasm } from './wasm-compile.ts';

// DedicatedWorkerGlobalScope subset not in DOM lib.
declare const self: {
  onmessage: ((event: MessageEvent<InspectorRequest>) => void) | null;
  postMessage(message: InspectorReply, transfer?: Transferable[]): void;
};

let host: ShippedWasmHost | undefined;

async function ensureHost(): Promise<ShippedWasmHost | undefined> {
  if (host !== undefined) return host;
  const compiled = await compileEngineWasm();
  if (!compiled.ok) return undefined;
  host = createShippedWasmHost(compiled.value, { cacheRenderViews: false });
  return host;
}

async function answer(request: InspectorRequest): Promise<void> {
  const engineHost = await ensureHost();
  if (engineHost === undefined) {
    self.postMessage({ id: request.id, kind: request.kind, outcome: err({ kind: 'engineUnavailable' }) });
    return;
  }
  const opened = await openModuleFile(request.file, engineHost, request.playAs);
  if (!opened.ok) {
    self.postMessage({ id: request.id, kind: request.kind, outcome: opened });
    return;
  }
  const song = opened.value;
  try {
    const parsed = song.facts();
    const pass = song.measure(MEASURE_RATE);
    if (request.kind === 'summary') {
      const { module } = parsed;
      self.postMessage({
        id: request.id,
        kind: 'summary',
        outcome: ok({ title: module.title, channels: module.channels, seconds: pass.seconds }),
      });
      return;
    }
    // Fall back to subsong 0 if a restored session asks for a subsong this file no longer has.
    const subsongs = song.songCount();
    const subsong = Number.isInteger(request.subsong) && request.subsong > 0 && request.subsong < subsongs ? request.subsong : 0;
    const measured = subsong === 0 ? pass : song.measureSong(subsong, MEASURE_RATE);
    const timeline = { seconds: measured.seconds, orderStarts: measured.orderStarts };
    const words = song.words();
    self.postMessage(
      { id: request.id, kind: 'song', outcome: ok({ parsed, timeline, words, subsong, subsongs, firstSeconds: pass.seconds }) },
      transferableBuffers(parsed, words),
    );
  } finally {
    song.free();
  }
}

let queue = Promise.resolve();
self.onmessage = (event: MessageEvent<InspectorRequest>) => {
  const request = event.data;
  // Always reply on unexpected throw so the page's serialized summary queue never deadlocks.
  queue = queue.then(async () => {
    try {
      await answer(request);
    } catch (error: unknown) {
      self.postMessage({ id: request.id, kind: request.kind, outcome: err({ kind: 'unreadable' }) });
      reportError(error);
    }
  });
};
