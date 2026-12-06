import type { ModFilter, InterpolationMode, PlayAs } from '../lib/engine/protocol.ts';
import type { ExportFile, ExportReply, ExportRequest, Format } from '../lib/export/job.ts';
import workerUrl from './export.worker.ts?worker&url';

export class Exporter {
  readonly #onReply: (reply: ExportReply) => void;
  readonly #onStopped: (job: number, cause: string) => void;
  #worker: Worker | undefined;

  constructor(onReply: (reply: ExportReply) => void, onStopped: (job: number, cause: string) => void) {
    this.#onReply = onReply;
    this.#onStopped = onStopped;
  }

  /** Starts a worker for `job`; throws if another export is already running. */
  start(
    job: number,
    songs: readonly ExportFile[],
    format: Format,
    interpolation: InterpolationMode,
    modFilter: ModFilter,
    playAs: PlayAs,
  ): void {
    if (this.#worker !== undefined) throw new Error(`export ${job} started while another runs`);
    const worker = new Worker(workerUrl, { type: 'module' });
    this.#worker = worker;
    worker.onmessage = (event: MessageEvent<ExportReply>) => {
      const reply = event.data;
      if (reply.kind !== 'exportProgress') this.cancel();
      this.#onReply(reply);
    };
    worker.onerror = (event) => {
      event.preventDefault(); // page logs once in its own handler
      this.cancel();
      this.#onStopped(job, event.message);
    };
    worker.onmessageerror = () => {
      this.cancel();
      this.#onStopped(job, 'a reply could not be read');
    };
    const request: ExportRequest = { kind: 'export', job, songs, format, interpolation, modFilter, playAs };
    try {
      worker.postMessage(request);
    } catch (error: unknown) {
      this.cancel();
      const cause = error instanceof Error ? error.message : String(error);
      this.#onStopped(job, cause);
    }
  }

  /** Terminates any active export worker and suppresses further replies. */
  cancel(): void {
    const worker = this.#worker;
    if (worker === undefined) return;
    worker.onmessage = null;
    worker.onerror = null;
    worker.onmessageerror = null;
    worker.terminate();
    this.#worker = undefined;
  }
}
