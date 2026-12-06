import { mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Page } from 'playwright';
import { cellAt, cellTexts } from '../../web/src/lib/view/cells.ts';
import { specialFixtureBytes } from '../support/corpus.ts';
import { getShippedHost } from '../support/wasm-host.ts';

export interface CraftedSong {
  readonly path: string;
  readonly title: string;
  readonly text: string;
  readonly letters: readonly string[];
}

function songs(): readonly { readonly file: string; readonly bytes: Uint8Array; readonly letters: readonly string[] }[] {
  return [
    { file: 'crafted.mod', bytes: specialFixtureBytes('e2e-crafted/crafted.mod'), letters: ['C-2', 'E53'] },
    { file: 'crafted.mtm', bytes: specialFixtureBytes('e2e-crafted/crafted.mtm'), letters: ['448'] },
    { file: 'crafted.stm', bytes: specialFixtureBytes('e2e-crafted/crafted.stm'), letters: ['C-2', 'J37'] },
    { file: 'crafted.ult', bytes: specialFixtureBytes('e2e-crafted/crafted.ult'), letters: ['C80'] },
    { file: 'crafted.669', bytes: specialFixtureBytes('e2e-crafted/crafted.669'), letters: ['A02'] },
    { file: 'crafted.far', bytes: specialFixtureBytes('e2e-crafted/crafted.far'), letters: ['504'] },
  ];
}

export async function craftedSongs(): Promise<{ readonly folder: string; readonly songs: readonly CraftedSong[] }> {
  const folder = await mkdtemp(join(tmpdir(), 'lighttracker-crafted-'));
  const host = getShippedHost();
  const written: CraftedSong[] = [];
  for (const { file, bytes, letters } of songs()) {
    const path = join(folder, file);
    await writeFile(path, bytes);
    const read = host.openSong(bytes);
    if (!read.ok) throw new Error(`${file} is refused: ${JSON.stringify(read.error)}`);
    try {
      const { module } = read.value.facts();
      const texts = cellTexts(module, read.value.words(), 'full');
      const text = texts.texts[texts.textOf[cellAt(texts, 0, 0, 0) ?? 0] ?? 0] ?? '';
      written.push({ path, title: module.title, text, letters });
    } finally {
      read.value.free();
    }
  }
  return { folder, songs: written };
}

export function recordDrawnTexts(): void {
  const drawn = new Set<string>();
  Object.assign(globalThis, { drawnTexts: drawn });
  const fillText: unknown = Reflect.get(CanvasRenderingContext2D.prototype, 'fillText');
  if (typeof fillText !== 'function') return;
  CanvasRenderingContext2D.prototype.fillText = function fillTextKept(this: CanvasRenderingContext2D, ...drawing: Parameters<CanvasRenderingContext2D['fillText']>): void {
    drawn.add(drawing[0]);
    Reflect.apply(fillText, this, drawing);
  };
}

export function drawnTexts(page: Page): Promise<readonly string[]> {
  return page.evaluate(() => {
    const drawn: unknown = Reflect.get(globalThis, 'drawnTexts');
    return drawn instanceof Set ? [...drawn].filter((text): text is string => typeof text === 'string') : [];
  });
}
