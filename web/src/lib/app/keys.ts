// Single source of truth for keydown handlers, KeysSheet.astro, and the welcome hint.
import { unreachable } from '../result.ts';

export interface Press {
  readonly key: string;
  /** Physical key (KeyboardEvent.code, layout-independent). */
  readonly code: string;
  readonly shift: boolean;
  /** Ctrl on Windows/Linux or Meta (Cmd) on macOS. */
  readonly command: boolean;
  /** Alt or Option. */
  readonly alt: boolean;
  /** AltGr (Windows may also set Ctrl+Alt). */
  readonly altGraph: boolean;
}

type Shift = 'with' | 'without' | 'either';

// key: case-insensitive, no Ctrl/Cmd/AltGr; character: allows Shift/AltGr/Option (for '['/'?' across layouts);
// place: physical code (digits vary by layout/Shift); command: Ctrl/Cmd only.
type Chord =
  | { readonly by: 'key'; readonly key: string; readonly shift: Shift; readonly alt: boolean }
  | { readonly by: 'character'; readonly character: string }
  | { readonly by: 'place'; readonly code: string; readonly shift: boolean }
  | { readonly by: 'command'; readonly key: string };

/** lane in laneMuted/laneSoloed is a 0-based visible-screen index, not a song channel index. */
export type PageAction =
  | { readonly kind: 'playToggled' }
  | { readonly kind: 'stopped' }
  | { readonly kind: 'song'; readonly step: -1 | 1 }
  | { readonly kind: 'order'; readonly step: -1 | 1 }
  | { readonly kind: 'subsong'; readonly step: -1 | 1 }
  | { readonly kind: 'seek'; readonly seconds: -10 | 10 }
  | { readonly kind: 'sound' }
  | { readonly kind: 'interpolation' }
  | { readonly kind: 'modFilter' }
  | { readonly kind: 'playAs' }
  | { readonly kind: 'laneMuted'; readonly lane: number }
  | { readonly kind: 'laneSoloed'; readonly lane: number }
  | { readonly kind: 'lanes'; readonly step: -1 | 1 }
  | { readonly kind: 'zoom'; readonly direction: 'in' | 'out' }
  | { readonly kind: 'playlist' }
  | { readonly kind: 'add'; readonly what: 'files' | 'folder' }
  | { readonly kind: 'export' }
  | { readonly kind: 'doneSelecting' }
  | { readonly kind: 'undo' }
  | { readonly kind: 'songText' }
  | { readonly kind: 'keys' };

export type StripAction =
  | { readonly kind: 'lanes'; readonly step: -1 | 1 }
  | { readonly kind: 'screens'; readonly step: -1 | 1 }
  | { readonly kind: 'end'; readonly which: 'first' | 'last' };

type OrdersAction =
  | { readonly kind: 'focus'; readonly step: -1 | 1 }
  | { readonly kind: 'page'; readonly step: -1 | 1 }
  | { readonly kind: 'end'; readonly which: 'first' | 'last' };

type PlaylistAction =
  | { readonly kind: 'focus'; readonly step: -1 | 1 }
  | { readonly kind: 'move'; readonly step: -1 | 1 }
  | { readonly kind: 'remove' };

interface KeyRow<Action> {
  // '…' denotes a range in caps (e.g. '1 … 0').
  readonly caps: readonly string[];
  readonly does: string;
  readonly chords: readonly (readonly [Chord, Action])[];
}

interface KeyGroup<Action> {
  readonly title: string;
  readonly rows: readonly KeyRow<Action>[];
}

type KeyAction = PageAction | StripAction | OrdersAction | PlaylistAction;

function key(name: string, shift: Shift): Chord {
  return { by: 'key', key: name, shift, alt: false };
}

function character(typed: string): Chord {
  return { by: 'character', character: typed };
}

// Digit order maps 1..9,0 -> lanes 0..9; unshifted also accepts numpad.
const DIGITS = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'] as const;

function digits(shift: boolean, act: (lane: number) => PageAction): readonly (readonly [Chord, PageAction])[] {
  return DIGITS.flatMap((digit, lane) => {
    const places = shift ? [`Digit${digit}`] : [`Digit${digit}`, `Numpad${digit}`];
    return places.map((code) => [{ by: 'place', code, shift }, act(lane)] as const);
  });
}

const PLAY: KeyRow<PageAction> = { caps: ['Space'], does: 'Play or pause', chords: [[key(' ', 'either'), { kind: 'playToggled' }]] };
const STOP: KeyRow<PageAction> = { caps: ['S'], does: 'Stop, back to the start', chords: [[key('s', 'either'), { kind: 'stopped' }]] };
const SONGS: KeyRow<PageAction> = {
  caps: ['N', 'P'],
  does: 'The next or the previous song',
  chords: [[key('n', 'either'), { kind: 'song', step: 1 }], [key('p', 'either'), { kind: 'song', step: -1 }]],
};
const ORDERS: KeyRow<PageAction> = {
  caps: ['←', '→'],
  does: 'The previous or the next order',
  chords: [[key('arrowleft', 'without'), { kind: 'order', step: -1 }], [key('arrowright', 'without'), { kind: 'order', step: 1 }]],
};
const PLAYLIST: KeyRow<PageAction> = { caps: ['L'], does: 'Show or hide the playlist', chords: [[key('l', 'either'), { kind: 'playlist' }]] };
const KEYS: KeyRow<PageAction> = { caps: ['?'], does: 'These keys', chords: [[character('?'), { kind: 'keys' }]] };

export const PAGE_KEYS: readonly KeyGroup<PageAction>[] = [
  {
    title: 'Playing',
    rows: [
      PLAY,
      STOP,
      SONGS,
      ORDERS,
      {
        caps: [',', '.'],
        does: 'The previous or the next song in the file',
        chords: [[character(','), { kind: 'subsong', step: -1 }], [character('.'), { kind: 'subsong', step: 1 }]],
      },
      {
        caps: ['Shift', '←', '→'],
        does: 'Back or forward ten seconds',
        chords: [[key('arrowleft', 'with'), { kind: 'seek', seconds: -10 }], [key('arrowright', 'with'), { kind: 'seek', seconds: 10 }]],
      },
      { caps: ['M'], does: 'Sound off or on', chords: [[key('m', 'either'), { kind: 'sound' }]] },
      { caps: ['I'], does: 'Nearest, linear or cubic interpolation, in turn', chords: [[key('i', 'either'), { kind: 'interpolation' }]] },
      { caps: ['F'], does: 'MOD filter off, A500 or A1200, in turn', chords: [[key('f', 'either'), { kind: 'modFilter' }]] },
      { caps: ['C'], does: 'Play as each tracker or OpenMPT, in turn', chords: [[key('c', 'either'), { kind: 'playAs' }]] },
    ],
  },
  {
    title: 'Channels',
    rows: [
      { caps: ['1', '…', '0'], does: 'Mute or unmute a lane: 1 is the first on screen, 0 the tenth', chords: digits(false, (lane) => ({ kind: 'laneMuted', lane })) },
      { caps: ['Shift', '1', '…', '0'], does: 'Hear that lane alone; again, as it was before', chords: digits(true, (lane) => ({ kind: 'laneSoloed', lane })) },
      { caps: ['[', ']'], does: 'One lane to the left or the right', chords: [[character('['), { kind: 'lanes', step: -1 }], [character(']'), { kind: 'lanes', step: 1 }]] },
      {
        caps: ['−', '+'],
        does: 'More lanes, or more in each lane',
        chords: [[character('-'), { kind: 'zoom', direction: 'out' }], [character('+'), { kind: 'zoom', direction: 'in' }], [character('='), { kind: 'zoom', direction: 'in' }]],
      },
    ],
  },
  {
    title: 'Songs and files',
    rows: [
      PLAYLIST,
      { caps: ['O'], does: 'Add files', chords: [[key('o', 'without'), { kind: 'add', what: 'files' }]] },
      { caps: ['Shift', 'O'], does: 'Add a folder', chords: [[key('o', 'with'), { kind: 'add', what: 'folder' }]] },
      { caps: ['E'], does: 'Export this song, or the songs selected', chords: [[key('e', 'either'), { kind: 'export' }]] },
      { caps: ['Esc'], does: 'Stop selecting songs', chords: [[key('escape', 'either'), { kind: 'doneSelecting' }]] },
      { caps: ['Ctrl', 'Z'], does: 'Undo the last removal (⌘ Z on a Mac)', chords: [[{ by: 'command', key: 'z' }, { kind: 'undo' }]] },
      { caps: ['T'], does: "The song's text: its message, its instruments' names", chords: [[key('t', 'either'), { kind: 'songText' }]] },
      KEYS,
    ],
  },
];

export const STRIP_KEYS: KeyGroup<StripAction> = {
  title: 'On the channel strip',
  rows: [
    {
      caps: ['←', '→'],
      does: 'One lane to the left or the right',
      chords: [[key('arrowleft', 'either'), { kind: 'lanes', step: -1 }], [key('arrowright', 'either'), { kind: 'lanes', step: 1 }]],
    },
    {
      caps: ['PgUp', 'PgDn'],
      does: 'A screen of lanes to the left or the right',
      chords: [[key('pageup', 'either'), { kind: 'screens', step: -1 }], [key('pagedown', 'either'), { kind: 'screens', step: 1 }]],
    },
    {
      caps: ['Home', 'End'],
      does: 'The first lanes, or the last',
      chords: [[key('home', 'either'), { kind: 'end', which: 'first' }], [key('end', 'either'), { kind: 'end', which: 'last' }]],
    },
  ],
};

export const ORDERS_KEYS: KeyGroup<OrdersAction> = {
  title: 'In the order strip',
  rows: [
    {
      caps: ['←', '→'],
      does: 'Another order',
      chords: [[key('arrowleft', 'without'), { kind: 'focus', step: -1 }], [key('arrowright', 'without'), { kind: 'focus', step: 1 }]],
    },
    {
      caps: ['PgUp', 'PgDn'],
      does: 'As many orders back or on as the strip shows',
      chords: [[key('pageup', 'either'), { kind: 'page', step: -1 }], [key('pagedown', 'either'), { kind: 'page', step: 1 }]],
    },
    {
      caps: ['Home', 'End'],
      does: 'The first or the last order',
      chords: [[key('home', 'either'), { kind: 'end', which: 'first' }], [key('end', 'either'), { kind: 'end', which: 'last' }]],
    },
  ],
};

export const PLAYLIST_KEYS: KeyGroup<PlaylistAction> = {
  title: 'In the playlist',
  rows: [
    {
      caps: ['↑', '↓'],
      does: 'The song above or below',
      chords: [[key('arrowup', 'either'), { kind: 'focus', step: -1 }], [key('arrowdown', 'either'), { kind: 'focus', step: 1 }]],
    },
    {
      caps: ['Alt', '↑', '↓'],
      does: 'Move the song up or down',
      chords: [[{ by: 'key', key: 'arrowup', shift: 'either', alt: true }, { kind: 'move', step: -1 }], [{ by: 'key', key: 'arrowdown', shift: 'either', alt: true }, { kind: 'move', step: 1 }]],
    },
    {
      caps: ['Delete', 'Backspace'],
      does: 'Remove the song',
      chords: [[key('delete', 'either'), { kind: 'remove' }], [key('backspace', 'either'), { kind: 'remove' }]],
    },
  ],
};

export const SHEET: readonly KeyGroup<KeyAction>[] = [...PAGE_KEYS, STRIP_KEYS, ORDERS_KEYS, PLAYLIST_KEYS];

export const WELCOME_KEYS: readonly (readonly [KeyRow<PageAction>, string])[] = [
  [PLAY, 'play'],
  [STOP, 'stop'],
  [SONGS, 'next and previous'],
  [ORDERS, 'orders'],
  [PLAYLIST, 'playlist'],
  [KEYS, 'every key'],
];

function shiftFits(wanted: Shift, held: boolean): boolean {
  switch (wanted) {
    case 'with':
      return held;
    case 'without':
      return !held;
    case 'either':
      return true;
    default:
      return unreachable(wanted);
  }
}

function pressed(chord: Chord, press: Press): boolean {
  switch (chord.by) {
    case 'key':
      return !press.command && !press.altGraph && press.alt === chord.alt && shiftFits(chord.shift, press.shift) && press.key.toLowerCase() === chord.key;
    case 'character':
      return !press.command && press.key === chord.character;
    case 'place':
      return !press.command && !press.alt && !press.altGraph && press.shift === chord.shift && press.code === chord.code;
    case 'command':
      return press.command && !press.alt && !press.altGraph && !press.shift && press.key.toLowerCase() === chord.key;
    default:
      return unreachable(chord);
  }
}

export function actionOf<Action>(groups: readonly KeyGroup<Action>[], press: Press): Action | undefined {
  for (const group of groups) {
    for (const row of group.rows) {
      for (const [chord, action] of row.chords) if (pressed(chord, press)) return action;
    }
  }
  return undefined;
}
