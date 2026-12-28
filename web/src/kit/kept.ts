// Values that arrive anew, as the kit's JSON does, though they read the same.

/** Whether two plain values read the same: strings, numbers, lists and records of them. A field left out reads as one undefined. */
export function reads(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || !a || !b) return false;
  if (Array.isArray(a) || Array.isArray(b)) return Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((x, i) => reads(x, b[i]));
  const [x, y] = [a as Record<string, unknown>, b as Record<string, unknown>];
  for (const key in x) if (!reads(x[key], y[key])) return false;
  for (const key in y) if (y[key] !== undefined && !(key in x)) return false;
  return true;
}

/** `last` while `next` reads the same, so that what draws from it holds still. */
export const kept = <T>(last: T | undefined, next: T): T => (last !== undefined && reads(last, next) ? last : next);
