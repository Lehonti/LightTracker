import { err, ok, type Result } from '../lib/result.ts';
import { parseZoom, type Zoom } from '../lib/view/lanes.ts';
import type { StoreError } from './library.ts';
import { refused } from './session-store.ts';

type ZoomRefusal = StoreError | { readonly kind: 'unknownZoom'; readonly word: string };

interface ZoomStore {
  load(): Result<Zoom | undefined, ZoomRefusal>;
  save(zoom: Zoom): Result<undefined, StoreError>;
}

/** Calls `open()` lazily on each access (touching `localStorage` throws when storage is blocked). */
export function zoomStore(open: () => Storage, key: string): ZoomStore {
  return {
    load() {
      let word: string | null;
      try {
        word = open().getItem(key);
      } catch (error) {
        return err(refused(error));
      }
      if (word === null) return ok(undefined);
      const zoom = parseZoom(word);
      return zoom === undefined ? err({ kind: 'unknownZoom', word }) : ok(zoom);
    },
    save(zoom) {
      try {
        open().setItem(key, zoom);
        return ok(undefined);
      } catch (error) {
        return err(refused(error));
      }
    },
  };
}
