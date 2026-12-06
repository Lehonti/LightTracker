import {
  clampStereoSeparation,
  DEFAULT_MOD_FILTER,
  DEFAULT_INTERPOLATION,
  PROCESSOR_NAME,
  STEREO_SEPARATION,
  type FromEngine,
  type ToEngine,
} from '../lib/engine/protocol.ts';
import { unreachable } from '../lib/result.ts';
import { createShippedWasmHost, type EngineSession, type ShippedWasmHost } from '../lib/wasm-host.ts';

/** Worklet port messages extending `FromEngine` with startup/trap control signals. */
export type WorkletPortMessage =
  | FromEngine
  | { readonly kind: 'ready' }
  | { readonly kind: 'trapped'; readonly id: number };

interface WorkletProcessorOptions {
  readonly engineModule?: unknown;
  readonly reportReady?: unknown;
}

interface WorkletNodeOptions {
  readonly processorOptions?: WorkletProcessorOptions;
}

// AudioWorkletGlobalScope declarations omitted from TS libs.
declare const sampleRate: number;
declare abstract class AudioWorkletProcessor {
  readonly port: MessagePort;
  constructor(options?: WorkletNodeOptions);
}
declare function registerProcessor(
  name: string,
  processor: new (options?: WorkletNodeOptions) => AudioWorkletProcessor,
): void;

// ~21 ms at 48 kHz.
const REPORT_FRAMES = 1024;

class TrackerProcessor extends AudioWorkletProcessor {
  readonly #host: ShippedWasmHost;
  #engine: EngineSession | undefined;
  #id = 0;
  #playing = false;
  #sinceReport = 0;
  #endReported = false;
  #stereoSeparation: number = STEREO_SEPARATION.neutral;
  #interpolation = DEFAULT_INTERPOLATION;
  #modFilter = DEFAULT_MOD_FILTER;

  constructor(options?: WorkletNodeOptions) {
    super(options);
    const engineModule = options?.processorOptions?.engineModule;
    if (!(engineModule instanceof WebAssembly.Module)) {
      throw new TypeError('TrackerProcessor requires a compiled WebAssembly.Module in processorOptions.engineModule');
    }
    this.#host = createShippedWasmHost(engineModule, { cacheRenderViews: true });
    this.port.onmessage = (event: MessageEvent<ToEngine>) => { this.#receive(event.data); };
    if (options?.processorOptions?.reportReady === true) this.#sendControl({ kind: 'ready' });
  }

  #send(message: FromEngine): void {
    this.port.postMessage(message);
  }

  #sendControl(message: WorkletPortMessage): void {
    this.port.postMessage(message);
  }

  #report(): void {
    if (this.#engine !== undefined) this.#send({ kind: 'view', id: this.#id, view: this.#engine.view() });
  }

  #reset(id: number): void {
    const previous = this.#engine;
    this.#engine = undefined;
    this.#id = id;
    this.#playing = false;
    this.#endReported = false;
    this.#sinceReport = 0;
    previous?.free();
  }

  #handleTrap(error: unknown): void {
    if (!(error instanceof WebAssembly.RuntimeError)) throw error;
    const id = this.#id;
    this.#reset(id);
    this.#sendControl({ kind: 'trapped', id });
  }

  #receive(message: ToEngine): void {
    try {
      switch (message.kind) {
        case 'load': {
          this.#reset(message.id);
          const host = this.#host;
          const opened = host.openSongWith(message.bytes, message.playAs);
          if (!opened.ok) {
            this.#send({ kind: 'refused', id: this.#id, error: opened.error });
            break;
          }
          const song = opened.value;
          let nextEngine: EngineSession | undefined;
          try {
            // Avoid songCount() (measures pass 0) unless a later subsong was requested.
            const index = message.song > 0 && Number.isInteger(message.song) && message.song < song.songCount() ? message.song : 0;
            nextEngine = song.engine({ sampleRate, mode: message.mode, song: index });
            nextEngine.setStereoSeparation(this.#stereoSeparation);
            nextEngine.setInterpolation(this.#interpolation);
            nextEngine.setModFilter(this.#modFilter);
            const view = nextEngine.view();
            this.#engine = nextEngine;
            nextEngine = undefined;
            this.#send({ kind: 'loaded', id: this.#id, view });
          } finally {
            nextEngine?.free();
            song.free();
          }
          break;
        }
        case 'unload':
          this.#reset(this.#id);
          break;
        case 'play':
          this.#playing = true;
          break;
        case 'pause':
          this.#playing = false;
          this.#report();
          break;
        case 'seek':
          this.#engine?.seek(message.order, message.row);
          this.#endReported = false;
          this.#report();
          break;
        case 'seekTime':
          // Lands on the tick boundary at or before the rounded frame.
          this.#engine?.seekFrame(Math.round(message.seconds * sampleRate));
          this.#endReported = false;
          this.#report();
          break;
        case 'mute':
          this.#engine?.setMuted(message.channel, message.muted);
          break;
        case 'mode':
          this.#engine?.setMode(message.mode);
          break;
        case 'stereoSeparation':
          this.#stereoSeparation = clampStereoSeparation(message.percent);
          this.#engine?.setStereoSeparation(this.#stereoSeparation);
          break;
        case 'interpolation':
          this.#interpolation = message.mode;
          this.#engine?.setInterpolation(message.mode);
          break;
        case 'modFilter':
          this.#modFilter = message.model;
          this.#engine?.setModFilter(message.model);
          break;
        default:
          unreachable(message);
      }
    } catch (error: unknown) {
      this.#handleTrap(error);
    }
  }

  process(_inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const left = outputs[0]?.[0];
    const right = outputs[0]?.[1] ?? left;
    const engine = this.#engine;
    if (left === undefined || right === undefined || engine === undefined || !this.#playing) return true;
    try {
      engine.render(left, right, left.length, 0);
      this.#sinceReport += left.length;
      if (engine.ended() && !this.#endReported) {
        this.#endReported = true;
        this.#playing = false;
        this.#send({ kind: 'ended', id: this.#id, view: engine.view() });
      } else if (this.#sinceReport >= REPORT_FRAMES) {
        this.#sinceReport = 0;
        this.#report();
      }
    } catch (error: unknown) {
      this.#handleTrap(error);
    }
    return true;
  }
}

registerProcessor(PROCESSOR_NAME, TrackerProcessor);
