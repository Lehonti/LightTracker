import { compileEngineWasm } from './wasm-compile.ts';

export type WasmCompilerReply =
  | { readonly ok: true; readonly module: WebAssembly.Module }
  | { readonly ok: false; readonly reason: string };

// DedicatedWorkerGlobalScope subset not in DOM lib.
declare const self: {
  onmessage: ((event: MessageEvent<unknown>) => void) | null;
  postMessage(message: WasmCompilerReply): void;
};

async function run(): Promise<void> {
  const compiled = await compileEngineWasm();
  if (!compiled.ok) {
    self.postMessage({ ok: false, reason: 'engineUnavailable' });
    return;
  }
  self.postMessage({ ok: true, module: compiled.value });
}

self.onmessage = () => {
  run().catch((error: unknown) => {
    const reason = error instanceof Error ? `${error.name}: ${error.message}` : String(error);
    self.postMessage({ ok: false, reason });
  });
};
