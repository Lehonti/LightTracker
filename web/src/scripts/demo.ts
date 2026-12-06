import { PRODUCT } from '../lib/product.ts';
import { err, ok, type Result } from '../lib/result.ts';

const DEMO_NAME = `${PRODUCT.name} demo.xm`;

const DEADLINE_MS = 15_000;

type DemoUnavailable =
  | { readonly kind: 'refused'; readonly status: number }
  | { readonly kind: 'unreachable'; readonly cause: TypeError | DOMException };

export async function fetchDemo(): Promise<Result<File, DemoUnavailable>> {
  try {
    const response = await fetch(`${import.meta.env.BASE_URL}demo.xm`, { signal: AbortSignal.timeout(DEADLINE_MS) });
    if (!response.ok) return err({ kind: 'refused', status: response.status });
    return ok(new File([await response.blob()], DEMO_NAME));
  } catch (error) {
    // fetch/blob reject with TypeError on network error and DOMException('TimeoutError') on timeout.
    if (error instanceof TypeError || (error instanceof DOMException && error.name === 'TimeoutError')) return err({ kind: 'unreachable', cause: error });
    throw error;
  }
}
