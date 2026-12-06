import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { InspectorReply, InspectorRequest } from '../lib/inspect.ts';
import { ok } from '../lib/result.ts';
import { Inspector } from './inspector.ts';

class FakeWorker {
  #onMessage: ((reply: InspectorReply) => void) | undefined;
  #onError: ((error: unknown) => void) | undefined;
  readonly posted: InspectorRequest[] = [];
  terminated = false;
  throwOnPost = false;

  onMessage(handler: (reply: InspectorReply) => void): void {
    this.#onMessage = handler;
  }

  onError(handler: (error: unknown) => void): void {
    this.#onError = handler;
  }

  postMessage(message: InspectorRequest): void {
    if (this.throwOnPost) throw new Error('postMessage failed');
    this.posted.push(message);
  }

  terminate(): void {
    this.terminated = true;
    this.#onMessage = undefined;
    this.#onError = undefined;
  }

  reply(data: InspectorReply): void {
    this.#onMessage?.(data);
  }

  crash(message: string): void {
    this.#onError?.(new Error(message));
  }

  messageError(): void {
    this.#onError?.(new Error('inspector worker reply could not be deserialized'));
  }
}

test('Inspector settles pending requests on worker error, messageerror, and postMessage throw without deadlocking later summaries', async () => {
  const bugs: unknown[] = [];
  const worker = new FakeWorker();
  const inspector = new Inspector((error) => { bugs.push(error); }, worker);
  const blob = new Blob([new Uint8Array([1, 2, 3])]);

  const firstSummary = inspector.summary(blob, 'tracker');
  const secondSummary = inspector.summary(blob, 'tracker');
  const firstSong = inspector.song(blob, 0, 'tracker');
  await Promise.resolve();
  assert.equal(worker.posted.length, 2, 'only first summary and song posted while summary queue is serialized');
  worker.crash('worker exploded');

  const [r1, rSong] = await Promise.all([firstSummary, firstSong]);
  assert.deepEqual(r1, { ok: false, error: { kind: 'unreadable' } });
  assert.deepEqual(rSong, { ok: false, error: { kind: 'unreadable' } });
  assert.equal(bugs.length, 1);

  await Promise.resolve();
  const secondReq = worker.posted.at(-1);
  assert.ok(secondReq !== undefined && secondReq.kind === 'summary');
  worker.reply({ id: secondReq.id, kind: 'summary', outcome: ok({ title: 'Recovered', channels: 4, seconds: 12 }) });
  assert.deepEqual(await secondSummary, ok({ title: 'Recovered', channels: 4, seconds: 12 }));

  const thirdSummary = inspector.summary(blob, 'tracker');
  await Promise.resolve();
  worker.messageError();
  assert.deepEqual(await thirdSummary, { ok: false, error: { kind: 'unreadable' } });
  assert.equal(bugs.length, 2);

  worker.throwOnPost = true;
  const fourthSummary = inspector.summary(blob, 'tracker');
  assert.deepEqual(await fourthSummary, { ok: false, error: { kind: 'unreadable' } });
  assert.equal(bugs.length, 3);

  worker.throwOnPost = false;
  const fifthSummary = inspector.summary(blob, 'tracker');
  await Promise.resolve();
  const fifthReq = worker.posted.at(-1);
  assert.ok(fifthReq !== undefined && fifthReq.kind === 'summary');
  worker.reply({ id: fifthReq.id, kind: 'summary', outcome: ok({ title: 'Alive', channels: 2, seconds: 5 }) });
  assert.deepEqual(await fifthSummary, ok({ title: 'Alive', channels: 2, seconds: 5 }));

  const sixth = inspector.summary(blob, 'tracker');
  await Promise.resolve();
  inspector.dispose();
  assert.equal(worker.terminated, true);
  assert.deepEqual(await sixth, { ok: false, error: { kind: 'unreadable' } });
});
