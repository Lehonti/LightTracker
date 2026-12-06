import type { Page } from 'playwright';

export function inkOnStage(page: Page): Promise<number> {
  return page.locator('#screen').evaluate((canvas) => {
    if (!(canvas instanceof HTMLCanvasElement)) throw new Error('#screen is not a canvas');
    const context = canvas.getContext('2d');
    if (context === null) throw new Error('the canvas has no 2d context');
    const { data } = context.getImageData(0, 0, canvas.width, canvas.height);
    const [r = 0, g = 0, b = 0] = data;
    let inked = 0;
    for (let index = 0; index < data.length; index += 4) {
      if (Math.abs((data[index] ?? 0) - r) + Math.abs((data[index + 1] ?? 0) - g) + Math.abs((data[index + 2] ?? 0) - b) > 24) inked++;
    }
    return inked / (data.length / 4);
  });
}

export function clockOf(text: string | null): number {
  const match = /(\d+):(\d\d)/.exec(text ?? '');
  return match === null ? -1 : Number(match[1]) * 60 + Number(match[2]);
}

// Only engine reports update #telemetry (wall-clock #elapsed extrapolation never writes it).
export function telemetryPosition(page: Page): Promise<string | null> {
  return page.evaluate(() => {
    const telemetry = document.getElementById('telemetry');
    const order = document.getElementById('telemetry-order');
    const pattern = document.getElementById('telemetry-pattern');
    const row = document.getElementById('telemetry-row');
    if (telemetry === null || order === null || pattern === null || row === null || telemetry.hidden) return null;
    const ord = order.textContent.trim();
    const pat = pattern.textContent.trim();
    const rowText = row.textContent.trim();
    if (!/^[0-9A-F]{2,}\/[0-9A-F]{2,}$/.test(ord) || !/^[0-9A-F]{2,}$/.test(pat) || !/^[0-9A-F]{2,}$/.test(rowText)) {
      return null;
    }
    return `${ord}:${pat}:${rowText}`;
  });
}

// Waits for clock advance plus >=2 distinct worklet-driven telemetry moves (prevents fake wall-clock-only pass).
export async function timeMoves(page: Page, seconds: number): Promise<void> {
  if (!Number.isFinite(seconds) || seconds <= 0) {
    throw new RangeError(`timeMoves expects a positive finite number of seconds, got ${seconds}`);
  }
  const target = Math.max(clockOf(await page.locator('#elapsed').textContent()), 0) + seconds;
  const evaluatePromise = page.evaluate(
    ([at, requested, timeoutMs]) =>
      new Promise<void>((resolve, reject) => {
        const elapsed = document.getElementById('elapsed');
        const telemetry = document.getElementById('telemetry');
        const order = document.getElementById('telemetry-order');
        const pattern = document.getElementById('telemetry-pattern');
        const row = document.getElementById('telemetry-row');
        if (elapsed === null || telemetry === null || order === null || pattern === null || row === null) {
          reject(new Error('timeMoves: missing #elapsed or #telemetry elements'));
          return;
        }
        const readClock = (): number => {
          const match = /(\d+):(\d\d)/.exec(elapsed.textContent);
          return match === null ? -1 : Number(match[1]) * 60 + Number(match[2]);
        };
        const readPosition = (): string | null => {
          if (telemetry.hidden) return null;
          const ord = order.textContent.trim();
          const pat = pattern.textContent.trim();
          const rowText = row.textContent.trim();
          if (!/^[0-9A-F]{2,}\/[0-9A-F]{2,}$/.test(ord) || !/^[0-9A-F]{2,}$/.test(pat) || !/^[0-9A-F]{2,}$/.test(rowText)) {
            return null;
          }
          return `${ord}:${pat}:${rowText}`;
        };

        let lastClock = readClock();
        let lastPos: string | null = null;
        let moves = 0;
        let movedAtOrAfterTarget = false;
        let settled = false;

        const finish = (error?: Error): void => {
          if (settled) return;
          settled = true;
          observer.disconnect();
          clearTimeout(timer);
          if (error === undefined) resolve();
          else reject(error);
        };

        const check = (): void => {
          lastClock = readClock();
          const pos = readPosition();
          if (pos === null) {
            lastPos = null;
            moves = 0;
            movedAtOrAfterTarget = false;
            return;
          }
          if (lastPos === null) {
            lastPos = pos;
          } else if (pos !== lastPos) {
            lastPos = pos;
            moves++;
            if (lastClock >= at) movedAtOrAfterTarget = true;
          }
          if (lastClock >= at && moves >= 2 && movedAtOrAfterTarget) {
            finish();
          }
        };

        const observer = new MutationObserver(check);
        const timer = setTimeout(() => {
          finish(
            new Error(
              `timeMoves(${requested}s) timed out after ${timeoutMs}ms without worklet progress: ` +
                `clock=${lastClock}/${at}, telemetryMoves=${moves}, movedAtOrAfterTarget=${String(movedAtOrAfterTarget)}, lastPos=${lastPos ?? 'none'}`,
            ),
          );
        }, timeoutMs);

        observer.observe(elapsed, { childList: true, characterData: true, subtree: true });
        observer.observe(telemetry, {
          childList: true,
          characterData: true,
          subtree: true,
          attributes: true,
          attributeFilter: ['hidden'],
        });
        check();
      }),
    [target, seconds, 15000] as const,
  );
  await new Promise<void>((resolve, reject) => {
    const hostTimer = setTimeout(() => {
      reject(new Error(`timeMoves(${seconds}s) exceeded host deadline (16500ms); browser main thread unresponsive`));
    }, 16500);
    evaluatePromise.then(
      () => {
        clearTimeout(hostTimer);
        resolve();
      },
      (error: unknown) => {
        clearTimeout(hostTimer);
        reject(error instanceof Error ? error : new Error(String(error)));
      },
    );
  });
}

// Wait until finite animations finish; ignore AbortError from canceled transitions and recheck.
export async function animationsEnded(root: Element | null): Promise<void> {
  const running = (): Animation[] =>
    (root === null ? document.getAnimations() : root.getAnimations()).filter(
      (animation) => animation.playState !== 'finished' && animation.effect?.getComputedTiming().iterations !== Infinity,
    );
  for (let waiting = running(); waiting.length > 0; waiting = running()) {
    await Promise.all(waiting.map((animation) => animation.finished.then(
      () => undefined,
      (error: unknown) => {
        if (error instanceof DOMException && error.name === 'AbortError') return undefined;
        throw error;
      },
    )));
  }
}

export function watchPolicy(): void {
  document.addEventListener('securitypolicyviolation', (event) => {
    console.error(`CSP violation: ${event.violatedDirective} ${event.blockedURI}`);
  });
}
