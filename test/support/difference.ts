// Stops at the first difference; assert.deepStrictEqual OOMs (>13 GB) diffing large typed arrays.
import { Buffer } from 'node:buffer';
import { isDeepStrictEqual } from 'node:util';

export function firstDifference(actual: unknown, expected: unknown): string | undefined {
  return differenceAt('$', actual, expected);
}

function differenceAt(path: string, actual: unknown, expected: unknown): string | undefined {
  if (Object.is(actual, expected)) return undefined;
  if (typeof actual !== 'object' || actual === null || typeof expected !== 'object' || expected === null) {
    return `${path}: ${shown(actual)}, expected ${shown(expected)}`;
  }
  if (Object.getPrototypeOf(actual) !== Object.getPrototypeOf(expected)) {
    return `${path}: ${kindOf(actual)}, expected ${kindOf(expected)}`;
  }
  if (isTypedArray(actual) && isTypedArray(expected)) {
    if (
      actual.length === expected.length &&
      actual.byteLength === expected.byteLength &&
      Buffer.compare(
        new Uint8Array(actual.buffer, actual.byteOffset, actual.byteLength),
        new Uint8Array(expected.buffer, expected.byteOffset, expected.byteLength),
      ) === 0
    ) {
      return undefined;
    }
    return listDifference(path, actual, expected);
  }
  if (Array.isArray(actual) && Array.isArray(expected)) return listDifference(path, actual, expected);
  if (Object.getPrototypeOf(actual) !== Object.prototype && Object.getPrototypeOf(actual) !== null) {
    return isDeepStrictEqual(actual, expected) ? undefined : `${path}: ${kindOf(actual)} values differ`;
  }
  const actualKeys = Object.keys(actual);
  const expectedKeys = Object.keys(expected);
  const missing = expectedKeys.find((key) => !actualKeys.includes(key));
  if (missing !== undefined) return `${path}.${missing}: missing, expected ${shown(Reflect.get(expected, missing))}`;
  const extra = actualKeys.find((key) => !expectedKeys.includes(key));
  if (extra !== undefined) return `${path}.${extra}: ${shown(Reflect.get(actual, extra))}, expected no such key`;
  for (const key of expectedKeys) {
    const difference = differenceAt(`${path}.${key}`, Reflect.get(actual, key), Reflect.get(expected, key));
    if (difference !== undefined) return difference;
  }
  return undefined;
}

function listDifference(path: string, actual: ArrayLike<unknown>, expected: ArrayLike<unknown>): string | undefined {
  const shared = Math.min(actual.length, expected.length);
  for (let index = 0; index < shared; index++) {
    if (Object.is(actual[index], expected[index])) continue; // Avoid path allocation on equal frames.
    const difference = differenceAt(`${path}[${index}]`, actual[index], expected[index]);
    if (difference !== undefined) return difference;
  }
  return actual.length === expected.length ? undefined : `${path}.length: ${actual.length}, expected ${expected.length}`;
}

type TypedArrayView = ArrayBufferView & ArrayLike<unknown>;

function isTypedArray(value: object): value is TypedArrayView {
  return ArrayBuffer.isView(value) && !(value instanceof DataView);
}

function kindOf(value: object): string {
  return `a ${Object.prototype.toString.call(value).slice('[object '.length, -1)}`;
}

function shown(value: unknown): string {
  if (typeof value === 'string') return JSON.stringify(value);
  if (typeof value === 'bigint') return `${value}n`;
  if (typeof value === 'object' && value !== null) return kindOf(value);
  if (typeof value === 'function') return 'a function';
  if (Object.is(value, -0)) return '-0';
  return String(value);
}
