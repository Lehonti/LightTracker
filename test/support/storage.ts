export function storage(refuse: string | undefined): Storage {
  const items = new Map<string, string>();
  const check = (): void => { if (refuse !== undefined) throw new DOMException('refused', refuse); };
  return {
    get length() { return items.size; },
    clear() { check(); items.clear(); },
    getItem(key) { check(); return items.get(key) ?? null; },
    key(index) { return [...items.keys()][index] ?? null; },
    removeItem(key) { check(); items.delete(key); },
    setItem(key, value) { check(); items.set(key, value); },
  };
}
