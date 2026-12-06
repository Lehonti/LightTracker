// XM with "FastTracker v2.00" header at 122 BPM whose level and pass length differ between Tracker and OpenMPT modes.
import { specialFixtureBytes } from './corpus.ts';

export const PLAY_AS_XM_TITLE = 'Play as';

export function playAsXm(): Uint8Array<ArrayBuffer> {
  return specialFixtureBytes('play-as.xm');
}
