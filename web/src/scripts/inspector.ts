import type { PlayAs } from '../lib/engine/protocol.ts';
import type { InspectorReply, InspectorRequest, SongOutcome, SummaryOutcome } from '../lib/inspect.ts';
import { err } from '../lib/result.ts';

type Waiting =
  | { readonly kind: 'summary'; readonly resolve: (outcome: SummaryOutcome) => void }
  | { readonly kind: 'song'; readonly resolve: (outcome: SongOutcome) => void };

interface InspectorWorkerPort {
  onMessage(handler: (reply: InspectorReply) => void): void;
  onError(handler: (error: unknown) => void): void;
  postMessage(message: InspectorRequest): void;
  terminate(): void;
}

function browserWorker(): InspectorWorkerPort {
  const worker = new Worker(new URL('./inspector.worker.ts', import.meta.url), { type: 'module' });
  return {
    onMessage(handler): void {
      worker.onmessage = (event: MessageEvent<InspectorReply>) => { handler(event.data); };
    },
    onError(handler): void {
      worker.onerror = (event) => {
        event.preventDefault();
        handler(event.error ?? new Error(event.message || 'inspector worker failed'));
      };
      worker.onmessageerror = () => {
        handler(new Error('inspector worker reply could not be deserialized'));
      };
    },
    postMessage(message): void {
      worker.postMessage(message);
    },
    terminate(): void {
      worker.onmessage = null;
      worker.onerror = null;
      worker.onmessageerror = null;
      worker.terminate();
    },
  };
}

export class Inspector {
  readonly #worker: InspectorWorkerPort;
  readonly #onBug: (error: unknown) => void;
  readonly #waiting = new Map<number, Waiting>();
  // Serializes summaries so interactive song loads jump ahead; kept resolved so errors never deadlock the chain.
  #summarized = Promise.resolve();
  #next = 0;

  constructor(onBug: (error: unknown) => void, worker: InspectorWorkerPort = browserWorker()) {
    this.#onBug = onBug;
    this.#worker = worker;
    this.#worker.onMessage((reply) => { this.#settle(reply); });
    this.#worker.onError((error) => { this.#failAll(error); });
  }

  #failAll(error: unknown): void {
    const pending = [...this.#waiting.values()];
    this.#waiting.clear();
    for (const waiting of pending) waiting.resolve(err({ kind: 'unreadable' }));
    this.#onBug(error);
  }

  #settle(reply: InspectorReply): void {
    const waiting = this.#waiting.get(reply.id);
    if (waiting === undefined) return;
    this.#waiting.delete(reply.id);
    if (waiting.kind === 'summary' && reply.kind === 'summary') {
      waiting.resolve(reply.outcome);
    } else if (waiting.kind === 'song' && reply.kind === 'song') {
      waiting.resolve(reply.outcome);
    } else {
      waiting.resolve(err({ kind: 'unreadable' }));
      this.#onBug(new Error(`the inspector answered a ${waiting.kind} request with a ${reply.kind}`));
    }
  }

  #ask(waiting: Waiting, request: (id: number) => InspectorRequest): void {
    const id = ++this.#next;
    this.#waiting.set(id, waiting);
    try {
      this.#worker.postMessage(request(id));
    } catch (error: unknown) {
      this.#waiting.delete(id);
      waiting.resolve(err({ kind: 'unreadable' }));
      this.#onBug(error);
    }
  }

  summary(file: Blob, playAs: PlayAs): Promise<SummaryOutcome> {
    const outcome = this.#summarized.then(
      () => new Promise<SummaryOutcome>((resolve) => { this.#ask({ kind: 'summary', resolve }, (id) => ({ id, kind: 'summary', file, playAs })); }),
    );
    this.#summarized = outcome.then(() => undefined, () => undefined);
    return outcome;
  }

  /** Reads `subsong` (0-based) under `playAs`. */
  song(file: Blob, subsong: number, playAs: PlayAs): Promise<SongOutcome> {
    return new Promise((resolve) => { this.#ask({ kind: 'song', resolve }, (id) => ({ id, kind: 'song', file, subsong, playAs })); });
  }

  /** Terminates the worker and settles in-flight requests so callers never hang. */
  dispose(): void {
    this.#worker.terminate();
    const pending = [...this.#waiting.values()];
    this.#waiting.clear();
    for (const waiting of pending) waiting.resolve(err({ kind: 'unreadable' }));
  }
}
