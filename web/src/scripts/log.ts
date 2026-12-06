// Single deduplicated console sink for diagnostic causes omitted from user-facing notices.
const logged = new Set<string>();

export function logOnce(event: string, detail: unknown): void {
  if (logged.has(event)) return;
  logged.add(event);
  console.error(`lighttracker: ${event}`, detail);
}
