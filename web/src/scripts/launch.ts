import { MAX_IMPORT_FILES } from '../lib/import/plan.ts';
import { logOnce } from './log.ts';

const LAUNCH_READ_CONCURRENCY = 4;

// Launch Handler / File Handling API shapes not yet in lib.dom.
interface LaunchParams {
  readonly targetURL?: string;
  readonly files: readonly FileSystemHandle[];
}

interface LaunchQueue {
  setConsumer(consumer: (params: LaunchParams) => void): void;
}

declare global {
  interface Window {
    readonly launchQueue?: LaunchQueue;
  }
}

interface LaunchHandlers {
  readonly files: (files: readonly File[]) => void;
  readonly demo: () => void;
}

function read(handle: FileSystemFileHandle): Promise<readonly File[]> {
  return handle.getFile().then(
    (file) => [file],
    (error: unknown) => {
      if (!(error instanceof DOMException)) throw error;
      logOnce('launched file unreadable', error);
      return [];
    },
  );
}

/** Handles OS file launches and `?demo` shortcut launches via `window.launchQueue`. */
export function onLaunch(handlers: LaunchHandlers): void {
  const queue = window.launchQueue;
  if (queue === undefined) return;
  queue.setConsumer((params) => {
    if (typeof params.targetURL === 'string' && new URL(params.targetURL, location.href).searchParams.has('demo')) {
      handlers.demo();
    }
    const handles = params.files.filter((file) => file instanceof FileSystemFileHandle).slice(0, MAX_IMPORT_FILES);
    if (handles.length === 0) return;
    const readBounded = async (): Promise<readonly File[]> => {
      const results: (readonly File[])[] = Array.from({ length: handles.length }, () => []);
      let next = 0;
      const worker = async (): Promise<void> => {
        while (next < handles.length) {
          const index = next++;
          const handle = handles[index];
          if (handle !== undefined) results[index] = await read(handle);
        }
      };
      await Promise.all(Array.from({ length: Math.min(LAUNCH_READ_CONCURRENCY, handles.length) }, worker));
      return results.flat();
    };
    readBounded().then(
      (files) => {
        if (files.length > 0) handlers.files(files);
      },
      reportError,
    );
  });
}
