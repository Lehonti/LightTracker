import {
  DEFAULT_MOD_FILTER,
  DEFAULT_INTERPOLATION,
  PROCESSOR_NAME,
  STEREO_SEPARATION,
  type ModFilter,
  type FromEngine,
  type InterpolationMode,
  type ToEngine,
} from '../lib/engine/protocol.ts';
import { PendingEngineQueue } from '../lib/engine/pending-queue.ts';
import type { AudioError } from '../lib/app/failure.ts';
import { err, ok, type Result } from '../lib/result.ts';
import wasmCompilerWorkerUrl from './wasm-compiler.worker.ts?worker&url';
import type { WasmCompilerReply } from './wasm-compiler.worker.ts';
import workletUrl from './worklet.ts?worker&url';
import type { WorkletPortMessage } from './worklet.ts';

const COMPILER_DEADLINE_MS = 30_000;
const WORKLET_READY_DEADLINE_MS = 15_000;

function sendToPort(port: MessagePort, message: ToEngine): void {
  port.postMessage(message, message.kind === 'load' ? [message.bytes.buffer] : []);
}

function disposeWorkletNode(node: AudioWorkletNode): void {
  node.port.onmessage = null;
  node.port.close();
  node.onprocessorerror = null;
  try {
    node.disconnect();
  } catch {
    // Already disconnected.
  }
}

function compileEngineInWorker(): Promise<Result<WebAssembly.Module, AudioError>> {
  if (typeof Worker === 'undefined') {
    return Promise.resolve(err({ kind: 'workletFailed', reason: 'dedicated workers are unavailable' }));
  }
  return new Promise<Result<WebAssembly.Module, AudioError>>((resolve) => {
    let settled = false;
    let worker: Worker;
    try {
      worker = new Worker(wasmCompilerWorkerUrl, { type: 'module' });
    } catch (error: unknown) {
      const reason = error instanceof Error ? error.message : String(error);
      resolve(err({ kind: 'workletFailed', reason }));
      return;
    }
    const deadline = setTimeout(() => {
      finish(err({ kind: 'workletFailed', reason: 'engine compilation timed out' }));
    }, COMPILER_DEADLINE_MS);
    const finish = (result: Result<WebAssembly.Module, AudioError>): void => {
      if (settled) return;
      settled = true;
      clearTimeout(deadline);
      worker.onmessage = null;
      worker.onerror = null;
      worker.onmessageerror = null;
      worker.terminate();
      resolve(result);
    };
    worker.onmessage = (event: MessageEvent<WasmCompilerReply>) => {
      const reply = event.data;
      if (reply.ok) {
        finish(ok(reply.module));
      } else {
        finish(err({ kind: 'workletFailed', reason: reply.reason }));
      }
    };
    worker.onerror = (event: ErrorEvent) => {
      event.preventDefault();
      finish(err({ kind: 'workletFailed', reason: event.message || 'engine compiler worker failed' }));
    };
    worker.onmessageerror = () => {
      finish(err({ kind: 'workletFailed', reason: 'compiled engine module could not be deserialized' }));
    };
    try {
      worker.postMessage('compile');
    } catch (error: unknown) {
      const reason = error instanceof Error ? error.message : String(error);
      finish(err({ kind: 'workletFailed', reason }));
    }
  });
}

export class AudioOut {
  readonly #onMessage: (message: FromEngine) => void;
  readonly #onFailure: (error: AudioError) => void;
  readonly #onBug: (error: unknown) => void;
  readonly #onTrapped: (id: number) => void;
  #node: Promise<Result<AudioWorkletNode, AudioError>> | undefined;
  #liveNode: AudioWorkletNode | undefined;
  #failed: AudioError | undefined;
  #context: AudioContext | undefined;
  #moduleLoaded = false;
  #compiledModule: Promise<Result<WebAssembly.Module, AudioError>> | undefined;
  #gain: GainNode | undefined;
  #activeLoadId = 0;
  // 0..1; gain uses volume^2 for perceptual loudness.
  #volume = 1;
  // Session-scoped settings; flushed ahead of queued loads on startup so queued loads can't drop them.
  #stereoSeparation: number = STEREO_SEPARATION.neutral;
  #interpolation = DEFAULT_INTERPOLATION;
  #modFilter = DEFAULT_MOD_FILTER;
  readonly #queued = new PendingEngineQueue();

  constructor(
    onMessage: (message: FromEngine) => void,
    onFailure: (error: AudioError) => void,
    onBug: (error: unknown) => void,
    onTrapped: (id: number) => void,
  ) {
    this.#onMessage = onMessage;
    this.#onFailure = onFailure;
    this.#onBug = onBug;
    this.#onTrapped = onTrapped;
  }

  #postToNode(port: MessagePort, message: ToEngine): void {
    if (message.kind === 'load') this.#activeLoadId = message.id;
    else if (message.kind === 'unload') this.#activeLoadId = 0;
    sendToPort(port, message);
  }

  post(message: ToEngine): void {
    if (this.#liveNode !== undefined) {
      this.#postToNode(this.#liveNode.port, message);
      return;
    }
    const detached =
      message.kind === 'load' ? structuredClone(message, { transfer: [message.bytes.buffer] }) : message;
    if (this.#failed !== undefined) {
      this.#onFailure(this.#failed);
      return;
    }
    this.#queued.push(detached);
    if (detached.kind === 'load') {
      // Pre-warm worker WASM compilation while cued so Play skips worker boot.
      this.#getCompiledModule().catch(this.#onBug);
    }
  }

  setVolume(volume: number): void {
    this.#volume = volume;
    const gain = this.#gain;
    const context = this.#context;
    // Short ramp avoids gain clicks.
    if (gain !== undefined && context !== undefined) gain.gain.setTargetAtTime(volume * volume, context.currentTime, 0.015);
  }

  setStereoSeparation(percent: number): void {
    this.#stereoSeparation = percent;
    if (this.#liveNode !== undefined) sendToPort(this.#liveNode.port, { kind: 'stereoSeparation', percent });
  }

  setInterpolation(mode: InterpolationMode): void {
    this.#interpolation = mode;
    if (this.#liveNode !== undefined) sendToPort(this.#liveNode.port, { kind: 'interpolation', mode });
  }

  setModFilter(model: ModFilter): void {
    this.#modFilter = model;
    if (this.#liveNode !== undefined) sendToPort(this.#liveNode.port, { kind: 'modFilter', model });
  }

  wake(): void {
    if (this.#failed !== undefined) {
      this.#onFailure(this.#failed);
      return;
    }
    this.#node ??= this.#start();
    this.#node
      .then(async (node) => {
        if (!node.ok) {
          this.#onFailure(node.error);
          return;
        }
        await this.#context?.resume();
      })
      .catch(this.#onBug);
  }

  #fail(error: AudioError): Result<never, AudioError> {
    this.#failed = error;
    this.#queued.clear();
    const context = this.#context;
    this.#context = undefined;
    this.#gain = undefined;
    this.#moduleLoaded = false;
    context?.close().catch(() => undefined);
    return err(error);
  }

  #getCompiledModule(): Promise<Result<WebAssembly.Module, AudioError>> {
    if (this.#compiledModule !== undefined) return this.#compiledModule;
    const pending = compileEngineInWorker().then((result) => {
      if (!result.ok && this.#compiledModule === pending) this.#compiledModule = undefined;
      return result;
    });
    this.#compiledModule = pending;
    return pending;
  }

  #recoverFromTrap(deadNode: AudioWorkletNode, id: number): void {
    if (this.#liveNode !== deadNode) return;
    this.#liveNode = undefined;
    this.#node = undefined;
    this.#queued.clear();
    this.#activeLoadId = 0;
    disposeWorkletNode(deadNode);
    this.#onTrapped(id);
  }

  async #start(): Promise<Result<AudioWorkletNode, AudioError>> {
    if (typeof AudioContext === 'undefined') return this.#fail({ kind: 'noWebAudio' });
    let createdNode: AudioWorkletNode | undefined;
    try {
      // Create AudioContext synchronously before first await to stay inside the user gesture.
      const context = this.#context ?? new AudioContext({ latencyHint: 'interactive' });
      this.#context = context;
      // lib.dom types audioWorklet as non-optional, but browsers without worklets leave it undefined.
      if ((context.audioWorklet as AudioWorklet | undefined) === undefined) return this.#fail({ kind: 'noWorklet' });
      const moduleLoad = this.#moduleLoaded
        ? Promise.resolve()
        : context.audioWorklet.addModule(workletUrl).then(() => {
            this.#moduleLoaded = true;
          });
      const [, compiled] = await Promise.all([moduleLoad, this.#getCompiledModule()]);
      if (!compiled.ok) return this.#fail(compiled.error);
      const node = new AudioWorkletNode(context, PROCESSOR_NAME, {
        numberOfInputs: 0,
        numberOfOutputs: 1,
        outputChannelCount: [2],
        processorOptions: {
          engineModule: compiled.value,
          reportReady: true,
        },
      });
      createdNode = node;
      const startup = { erroredAfterReady: false };
      const ready = await new Promise<Result<void, AudioError>>((resolve) => {
        let settled = false;
        const deadline = setTimeout(() => {
          settle(err({ kind: 'workletFailed', reason: 'the audio processor did not become ready in time' }));
        }, WORKLET_READY_DEADLINE_MS);
        const settle = (result: Result<void, AudioError>): void => {
          if (settled) return;
          settled = true;
          clearTimeout(deadline);
          resolve(result);
        };
        node.port.onmessage = (event: MessageEvent<WorkletPortMessage>) => {
          const message = event.data;
          if (message.kind === 'ready') {
            settle(ok(undefined));
            return;
          }
          if (message.kind === 'trapped') {
            if (!settled) {
              settle(err({ kind: 'workletFailed', reason: 'the audio processor stopped during startup' }));
              return;
            }
            // Ignore traps from superseded loads; the processor already reset for the newer load in flight.
            if (message.id !== this.#activeLoadId) return;
            this.#recoverFromTrap(node, message.id);
            return;
          }
          this.#onMessage(message);
        };
        // Chromium fires the onprocessorerror property rather than addEventListener.
        node.onprocessorerror = () => {
          if (!settled) {
            settle(err({ kind: 'workletFailed', reason: 'the audio processor stopped on an error' }));
            return;
          }
          if (this.#liveNode !== node) {
            startup.erroredAfterReady = true;
            return;
          }
          this.#recoverFromTrap(node, this.#activeLoadId);
        };
      });
      if (!ready.ok || startup.erroredAfterReady) {
        disposeWorkletNode(node);
        return this.#fail(
          ready.ok ? { kind: 'workletFailed', reason: 'the audio processor stopped during startup' } : ready.error,
        );
      }
      if (this.#gain === undefined) {
        const gain = new GainNode(context, { gain: this.#volume * this.#volume });
        gain.connect(context.destination);
        this.#gain = gain;
      }
      node.connect(this.#gain);
      // Flush session settings and queued loads before exposing #liveNode synchronously.
      sendToPort(node.port, { kind: 'stereoSeparation', percent: this.#stereoSeparation });
      sendToPort(node.port, { kind: 'interpolation', mode: this.#interpolation });
      sendToPort(node.port, { kind: 'modFilter', model: this.#modFilter });
      for (const message of this.#queued.drain()) this.#postToNode(node.port, message);
      this.#liveNode = node;
      return ok(node);
    } catch (error) {
      if (createdNode !== undefined) disposeWorkletNode(createdNode);
      if (error instanceof DOMException || error instanceof Error) return this.#fail({ kind: 'workletFailed', reason: error.message });
      throw error;
    }
  }
}
