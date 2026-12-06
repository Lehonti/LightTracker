import engineWasmUrl from '../../../target/wasm-shipped/lighttracker_wasm_bg.wasm?url';
import { err, ok, type Result } from '../lib/result.ts';
import { logOnce } from './log.ts';

interface EngineUnavailable {
  readonly kind: 'engineUnavailable';
}

let cachedCompile: Promise<Result<WebAssembly.Module, EngineUnavailable>> | undefined;

const FETCH_DEADLINE_MS = 30_000;

/** Fetches and compiles WASM at `url` (streaming if `application/wasm`), returning undefined and logging once as `what` on failure. */
export async function compileWasmAt(url: string, what: string): Promise<WebAssembly.Module | undefined> {
  if (!('WebAssembly' in globalThis)) {
    logOnce(`${what} could not be compiled`, 'WebAssembly unavailable');
    return undefined;
  }
  let response: Response;
  try {
    response = await fetch(url, { signal: AbortSignal.timeout(FETCH_DEADLINE_MS) });
  } catch (error: unknown) {
    if (error instanceof DOMException && error.name === 'TimeoutError') {
      logOnce(`${what} timed out`, error);
      return undefined;
    }
    if (!(error instanceof TypeError)) throw error;
    logOnce(`${what} could not be fetched`, error);
    return undefined;
  }
  if (!response.ok) {
    logOnce(`${what} could not be fetched`, response.status);
    return undefined;
  }
  try {
    const contentType = response.headers.get('content-type')?.split(';', 1)[0]?.trim().toLowerCase();
    const streamable = contentType === 'application/wasm' && typeof WebAssembly.compileStreaming === 'function';
    return streamable ? await WebAssembly.compileStreaming(response) : await WebAssembly.compile(await response.arrayBuffer());
  } catch (error: unknown) {
    if (error instanceof DOMException && error.name === 'TimeoutError') {
      logOnce(`${what} timed out`, error);
      return undefined;
    }
    if (!(error instanceof WebAssembly.CompileError) && !(error instanceof TypeError)) throw error;
    logOnce(`${what} could not be compiled`, error);
    return undefined;
  }
}

export function compileEngineWasm(): Promise<Result<WebAssembly.Module, EngineUnavailable>> {
  if (cachedCompile !== undefined) return cachedCompile;
  const pending = compileWasmAt(engineWasmUrl, 'the audio engine').then(
    (module): Result<WebAssembly.Module, EngineUnavailable> => {
      if (module !== undefined) return ok(module);
      if (cachedCompile === pending) cachedCompile = undefined;
      return err({ kind: 'engineUnavailable' });
    },
    (error: unknown) => {
      if (cachedCompile === pending) cachedCompile = undefined;
      throw error;
    },
  );
  cachedCompile = pending;
  return pending;
}
