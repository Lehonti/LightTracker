import { MODULE_EXTENSIONS } from '../formats.ts';
import { MODULE_MAX_BYTES } from '../module.ts';

export interface Candidate {
  readonly name: string;
  /** Folder-relative path (or bare filename for a lone file). */
  readonly path: string;
  readonly bytes: number;
}

export const MAX_IMPORT_FILES = 5000;

interface ImportPlan<T extends Candidate> {
  readonly accepted: readonly T[];
  readonly notModules: number;
  readonly tooLarge: number;
  readonly overLimit: number;
}

function isModuleName(name: string): boolean {
  const lower = name.toLowerCase();
  return MODULE_EXTENSIONS.some((extension) => lower.endsWith(extension) && lower.length > extension.length);
}

// Fixed 'en' locale so numeric reading order is identical across machines.
const collator = new Intl.Collator('en', { numeric: true, sensitivity: 'base' });

// Code-point tiebreaker ensures total order independent of filesystem discovery order.
function byReadingOrder(a: Candidate, b: Candidate): number {
  const an = a.path.normalize('NFC');
  const bn = b.path.normalize('NFC');
  return collator.compare(an, bn) || (an < bn ? -1 : an > bn ? 1 : 0);
}

export function planImport<T extends Candidate>(candidates: readonly T[], maxAccepted = MAX_IMPORT_FILES): ImportPlan<T> {
  const limit = Math.max(0, Math.min(MAX_IMPORT_FILES, Math.floor(maxAccepted)));
  const modules = candidates.filter((candidate) => isModuleName(candidate.name));
  const fitting = modules.filter((candidate) => candidate.bytes <= MODULE_MAX_BYTES);
  const ordered = fitting.toSorted(byReadingOrder);
  return {
    accepted: ordered.slice(0, limit),
    notModules: candidates.length - modules.length,
    tooLarge: modules.length - fitting.length,
    overLimit: Math.max(0, ordered.length - limit),
  };
}
