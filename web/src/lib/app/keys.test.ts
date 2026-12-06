import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  actionOf,
  ORDERS_KEYS,
  PAGE_KEYS,
  PLAYLIST_KEYS,
  SHEET,
  STRIP_KEYS,
  WELCOME_KEYS,
  type PageAction,
  type Press,
} from './keys.ts';

type Chord = (typeof SHEET)[number]['rows'][number]['chords'][number][0];

const BROWSER_KEY: Readonly<Record<string, string>> = {
  ' ': ' ',
  arrowleft: 'ArrowLeft',
  arrowright: 'ArrowRight',
  arrowup: 'ArrowUp',
  arrowdown: 'ArrowDown',
  pageup: 'PageUp',
  pagedown: 'PageDown',
  home: 'Home',
  end: 'End',
  delete: 'Delete',
  backspace: 'Backspace',
  escape: 'Escape',
};

const BARE: Press = { key: '', code: '', shift: false, command: false, alt: false, altGraph: false };

function press(changes: Partial<Press>): Press {
  return { ...BARE, ...changes };
}

function typed(name: string, shift: boolean): string {
  const named = BROWSER_KEY[name];
  if (named !== undefined) return named;
  assert.match(name, /^[a-z]$/, `premise: ${JSON.stringify(name)} is a letter or a named key`);
  return shift ? name.toUpperCase() : name;
}

function pressesOf(chord: Chord): readonly Press[] {
  switch (chord.by) {
    case 'key': {
      const shifts = chord.shift === 'either' ? [false, true] : [chord.shift === 'with'];
      return shifts.map((shift) => press({ key: typed(chord.key, shift), code: 'KeyX', shift, alt: chord.alt }));
    }
    case 'character':
      return [false, true].map((shift) => press({ key: chord.character, code: 'Slash', shift }));
    case 'place':
      return [press({ key: chord.shift ? '!' : chord.code.slice(-1), code: chord.code, shift: chord.shift })];
    case 'command':
      return [press({ key: chord.key, code: 'KeyZ', command: true })];
    default:
      return assert.fail(`a chord of no kind: ${JSON.stringify(chord)}`);
  }
}

const SCOPES: readonly (readonly [string, typeof SHEET])[] = [
  ['page', PAGE_KEYS],
  ['strip', [STRIP_KEYS]],
  ['orders', [ORDERS_KEYS]],
  ['playlist', [PLAYLIST_KEYS]],
];

test('every chord of every row is answered with its own action in its scope, and is no other row\'s', () => {
  let chords = 0;
  for (const [scope, groups] of SCOPES) {
    const rows = groups.flatMap((group) => group.rows);
    for (const row of rows) {
      for (const [chord, action] of row.chords) {
        chords++;
        for (const each of pressesOf(chord)) {
          const where = `${scope}: ${row.caps.join(' ')} as ${JSON.stringify(each)}`;
          assert.deepEqual(actionOf(groups, each), action, where);
          const claimants = rows.filter((other) => actionOf([{ title: '', rows: [other] }], each) !== undefined);
          assert.equal(claimants.length, 1, `${where}: claimed by ${claimants.map((other) => other.caps.join(' ')).join(', ')}`);
        }
      }
    }
  }
  assert.ok(chords > 50, `premise: the table has its chords (${chords})`);
});

test('presses as real keyboards send them land where the sheet says', () => {
  const cases: readonly (readonly [string, Press, PageAction | undefined])[] = [
    ['Space', press({ key: ' ', code: 'Space' }), { kind: 'playToggled' }],
    ['Shift Space', press({ key: ' ', code: 'Space', shift: true }), { kind: 'playToggled' }],
    ['S under Caps Lock', press({ key: 'S', code: 'KeyS' }), { kind: 'stopped' }],
    ['F', press({ key: 'f', code: 'KeyF' }), { kind: 'modFilter' }],
    ['F under Caps Lock', press({ key: 'F', code: 'KeyF' }), { kind: 'modFilter' }],
    ["Ctrl F, the browser's own find", press({ key: 'f', code: 'KeyF', command: true }), undefined],
    ['C', press({ key: 'c', code: 'KeyC' }), { kind: 'playAs' }],
    ['C under Caps Lock', press({ key: 'C', code: 'KeyC' }), { kind: 'playAs' }],
    ["Ctrl C, the browser's own copy", press({ key: 'c', code: 'KeyC', command: true }), undefined],
    ['O', press({ key: 'o', code: 'KeyO' }), { kind: 'add', what: 'files' }],
    ['Shift O', press({ key: 'O', code: 'KeyO', shift: true }), { kind: 'add', what: 'folder' }],
    ['ArrowLeft', press({ key: 'ArrowLeft', code: 'ArrowLeft' }), { kind: 'order', step: -1 }],
    ['Shift ArrowRight', press({ key: 'ArrowRight', code: 'ArrowRight', shift: true }), { kind: 'seek', seconds: 10 }],
    ['US 1', press({ key: '1', code: 'Digit1' }), { kind: 'laneMuted', lane: 0 }],
    ['US 0', press({ key: '0', code: 'Digit0' }), { kind: 'laneMuted', lane: 9 }],
    ['number pad 7', press({ key: '7', code: 'Numpad7' }), { kind: 'laneMuted', lane: 6 }],
    ['US Shift 1 types !', press({ key: '!', code: 'Digit1', shift: true }), { kind: 'laneSoloed', lane: 0 }],
    ['US Shift 0 types )', press({ key: ')', code: 'Digit0', shift: true }), { kind: 'laneSoloed', lane: 9 }],
    ['AZERTY 1 types &', press({ key: '&', code: 'Digit1' }), { kind: 'laneMuted', lane: 0 }],
    ['AZERTY Shift 1 types 1', press({ key: '1', code: 'Digit1', shift: true }), { kind: 'laneSoloed', lane: 0 }],
    ['US [', press({ key: '[', code: 'BracketLeft' }), { kind: 'lanes', step: -1 }],
    ['US ]', press({ key: ']', code: 'BracketRight' }), { kind: 'lanes', step: 1 }],
    ['German AltGr 8 types [', press({ key: '[', code: 'Digit8', altGraph: true }), { kind: 'lanes', step: -1 }],
    ["a Mac's German Option 6 types ]", press({ key: ']', code: 'Digit6', alt: true }), { kind: 'lanes', step: 1 }],
    ['US -', press({ key: '-', code: 'Minus' }), { kind: 'zoom', direction: 'out' }],
    ['US =', press({ key: '=', code: 'Equal' }), { kind: 'zoom', direction: 'in' }],
    ['US Shift = types +', press({ key: '+', code: 'Equal', shift: true }), { kind: 'zoom', direction: 'in' }],
    ['number pad +', press({ key: '+', code: 'NumpadAdd' }), { kind: 'zoom', direction: 'in' }],
    ['US Shift / types ?', press({ key: '?', code: 'Slash', shift: true }), { kind: 'keys' }],
    ['Escape', press({ key: 'Escape', code: 'Escape' }), { kind: 'doneSelecting' }],
    ['Ctrl Z', press({ key: 'z', code: 'KeyZ', command: true }), { kind: 'undo' }],
    ['Ctrl Shift Z', press({ key: 'Z', code: 'KeyZ', command: true, shift: true }), undefined],
    ['Ctrl S', press({ key: 's', code: 'KeyS', command: true }), undefined],
    ['Ctrl 1', press({ key: '1', code: 'Digit1', command: true }), undefined],
    ['Alt S', press({ key: 's', code: 'KeyS', alt: true }), undefined],
    ['Alt 1', press({ key: '1', code: 'Digit1', alt: true }), undefined],
    ['Ctrl Alt ←, which Windows reports as AltGr', press({ key: 'ArrowLeft', code: 'ArrowLeft', altGraph: true }), undefined],
    ['Tab', press({ key: 'Tab', code: 'Tab' }), undefined],
    ['Enter', press({ key: 'Enter', code: 'Enter' }), undefined],
    ['X', press({ key: 'x', code: 'KeyX' }), undefined],
    ['PageDown', press({ key: 'PageDown', code: 'PageDown' }), undefined],
  ];
  for (const [name, each, action] of cases) assert.deepEqual(actionOf(PAGE_KEYS, each), action, name);

  assert.deepEqual(actionOf([STRIP_KEYS], press({ key: 'ArrowLeft', code: 'ArrowLeft' })), { kind: 'lanes', step: -1 }, 'the strip takes the arrows');
  assert.deepEqual(actionOf([STRIP_KEYS], press({ key: 'PageDown', code: 'PageDown' })), { kind: 'screens', step: 1 });
  assert.deepEqual(actionOf([STRIP_KEYS], press({ key: 'Home', code: 'Home' })), { kind: 'end', which: 'first' });
  assert.equal(actionOf([STRIP_KEYS], press({ key: '[', code: 'BracketLeft' })), undefined, 'a key the strip lacks is left to the page');
  assert.deepEqual(actionOf([ORDERS_KEYS], press({ key: 'ArrowRight', code: 'ArrowRight' })), { kind: 'focus', step: 1 });
  assert.deepEqual(actionOf([ORDERS_KEYS], press({ key: 'End', code: 'End' })), { kind: 'end', which: 'last' });
  assert.deepEqual(actionOf([ORDERS_KEYS], press({ key: 'PageUp', code: 'PageUp' })), { kind: 'page', step: -1 }, 'the order strip pages too');
  assert.equal(actionOf([ORDERS_KEYS], press({ key: 'ArrowRight', code: 'ArrowRight', shift: true })), undefined, 'Shift ArrowRight stays with the page');
  assert.deepEqual(actionOf([PLAYLIST_KEYS], press({ key: 'ArrowUp', code: 'ArrowUp', alt: true })), { kind: 'move', step: -1 });
  assert.deepEqual(actionOf([PLAYLIST_KEYS], press({ key: 'Backspace', code: 'Backspace' })), { kind: 'remove' });
});

test('every action the page carries out has a key', () => {
  const KINDS = {
    playToggled: true, stopped: true, song: true, order: true, subsong: true, seek: true, sound: true, interpolation: true, modFilter: true, playAs: true,
    laneMuted: true, laneSoloed: true, lanes: true, zoom: true, playlist: true, add: true, export: true, doneSelecting: true, undo: true,
    songText: true, keys: true,
  } as const satisfies Record<PageAction['kind'], true>;
  const keyed = new Set<string>(PAGE_KEYS.flatMap((group) => group.rows.flatMap((row) => row.chords.map(([, action]) => action.kind))));
  assert.deepEqual(Object.keys(KINDS).filter((kind) => !keyed.has(kind)), []);
  for (const kind of ['laneMuted', 'laneSoloed'] as const) {
    const lanes = PAGE_KEYS.flatMap((group) => group.rows.flatMap((row) => row.chords.flatMap(([, action]) => (action.kind === kind ? [action.lane] : []))));
    assert.deepEqual([...new Set(lanes)].toSorted((a, b) => a - b), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9], kind);
  }
});

function capOf(chord: Chord): string {
  const SHOWN: Readonly<Record<string, string>> = {
    ' ': 'Space', arrowleft: '←', arrowright: '→', arrowup: '↑', arrowdown: '↓', pageup: 'PgUp', pagedown: 'PgDn',
    home: 'Home', end: 'End', delete: 'Delete', backspace: 'Backspace', escape: 'Esc', '-': '−', '=': '+',
  };
  switch (chord.by) {
    case 'key':
    case 'command':
      return SHOWN[chord.key] ?? chord.key.toUpperCase();
    case 'character':
      return SHOWN[chord.character] ?? chord.character;
    case 'place':
      return chord.code.slice(-1);
    default:
      return assert.fail(`a chord of no kind: ${JSON.stringify(chord)}`);
  }
}

test("each row's caps name its chords' keys, and Shift, Alt or Ctrl exactly where a chord needs them", () => {
  for (const group of SHEET) {
    for (const row of group.rows) {
      const where = `${group.title}: ${row.caps.join(' ')}`;
      for (const [chord] of row.chords) {
        const cap = capOf(chord);
        const run = row.caps.includes('…') ? row.caps.filter((each) => /^\d$/.test(each)) : [];
        const inRun = run.length === 2 && /^\d$/.test(cap);
        assert.ok(row.caps.includes(cap) || inRun, `${where}: no cap for ${cap}`);
        const shift = (chord.by === 'key' && chord.shift === 'with') || (chord.by === 'place' && chord.shift);
        assert.equal(row.caps.includes('Shift'), shift, `${where}: Shift`);
        assert.equal(row.caps.includes('Alt'), chord.by === 'key' && chord.alt, `${where}: Alt`);
        assert.equal(row.caps.includes('Ctrl'), chord.by === 'command', `${where}: Ctrl`);
      }
    }
  }
});

test("the welcome's keys are rows of the page's table", () => {
  const rows = new Set(PAGE_KEYS.flatMap((group) => group.rows));
  for (const [row, word] of WELCOME_KEYS) assert.ok(rows.has(row), `${row.caps.join(' ')} ${word}`);
  assert.ok(WELCOME_KEYS.length >= 5, 'premise: the welcome names keys');
});
