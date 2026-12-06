/** Uppercase hex, at least 2 digits (wider values are not truncated). */
export function hex2(value: number): string {
  return value.toString(16).toUpperCase().padStart(2, '0');
}

/** Formats seconds as 'mm:ss' (floored; negatives clamp to '00:00'; minutes do not wrap at 60). */
export function clock(seconds: number): string {
  const whole = Math.max(0, Math.floor(seconds));
  return `${Math.floor(whole / 60).toString().padStart(2, '0')}:${(whole % 60).toString().padStart(2, '0')}`;
}
