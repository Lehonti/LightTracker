// Windows reports AltGr as Ctrl+Alt; exclude it from command/alt shortcuts.
import type { Press } from '../../lib/app/keys.ts';

export function pressOf(event: KeyboardEvent): Press {
  const altGraph = event.getModifierState('AltGraph');
  return {
    key: event.key,
    code: event.code,
    shift: event.shiftKey,
    command: (event.ctrlKey || event.metaKey) && !altGraph,
    alt: event.altKey && !altGraph,
    altGraph,
  };
}
