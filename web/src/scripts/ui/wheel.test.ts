import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Lanes } from './channel-strip.ts';
import { LaneWheel } from './wheel.ts';

function wheelEvent(deltaY: number, deltaMode: number, timeStamp: number): WheelEvent {
  return {
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    deltaX: 0,
    deltaY,
    deltaMode,
    timeStamp,
    preventDefault() {},
  } as unknown as WheelEvent; // LaneWheel.over reads only these WheelEvent fields
}

function stepper(): (delta: number, mode: number, now: number) => number {
  let current = 0;
  const lanes: Lanes = {
    layout: () => undefined,
    first: () => current,
    scrollTo: (next) => { current = next; },
    canZoom: () => false,
    zoom: () => {},
  };
  const wheel = new LaneWheel(lanes);
  return (delta, mode, now) => {
    const before = current;
    wheel.over(wheelEvent(delta, mode, now), true);
    return current - before;
  };
}

function stepsOf(deltas: readonly number[], mode: number): readonly number[] {
  const take = stepper();
  return deltas.map((delta, index) => take(delta, mode, index * 16));
}

test('a notch is one step, whatever its size, in its direction', () => {
  assert.deepEqual(stepsOf([100, 100, -100], 0), [1, 1, -1]);
  assert.deepEqual(stepsOf([53, 53, 53], 0), [1, 1, 1], "a 53 px notch is a step, not half of one");
  assert.deepEqual(stepsOf([120, -53], 0), [1, -1]);
});

test("a trackpad's small deltas add up to a step every 100 px, and turning back takes back what was gathered", () => {
  assert.deepEqual(stepsOf([30, 30, 30, 30, 30, 30, 30], 0), [0, 0, 0, 1, 0, 0, 1]);
  assert.deepEqual(stepsOf([40, 40, -40, -40, -40, -40, -40], 0), [0, 0, 0, 0, 0, 0, -1]);
});

test('a pause lets the remainder go: the next gesture starts from nothing', () => {
  const take = stepper();
  assert.deepEqual([take(45, 0, 0), take(45, 0, 10)], [0, 0]);
  assert.equal(take(45, 0, 400), 0, 'after 390 ms, 90 px gathered before are gone');
  assert.equal(take(45, 0, 410), 0);
  assert.equal(take(45, 0, 420), 1, '135 px since the pause');
});

test('lines and pages: three lines are a notch, a page is three', () => {
  assert.deepEqual(stepsOf([3, 3, -3], 1), [1, 1, -1]);
  assert.deepEqual(stepsOf([1, 1, 1], 1), [0, 0, 1]);
  assert.deepEqual(stepsOf([1], 2), [3]);
});
