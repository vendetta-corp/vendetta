// This browser's small values, in localStorage, and whether what it was given to keep was kept.

const PREFIX = "vendetta.";

/** Writes under way, and what this browser refused to keep, by name. */
const writing = new Set<Promise<void>>();
const refused = new Set<string>();

export function readLocal<T>(name: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(PREFIX + name);
    return raw === null ? fallback : (JSON.parse(raw) as T);
  } catch {
    return fallback;
  }
}

export function writeLocal(name: string, value: unknown) {
  try {
    if (value === undefined || value === null) localStorage.removeItem(PREFIX + name);
    else localStorage.setItem(PREFIX + name, JSON.stringify(value));
    refused.delete(name);
  } catch {
    // Private windows and full storage still work for this session.
    refused.add(name);
  }
}

/** Whether this browser takes a value as long as a pairing's. */
export function hasRoom(): boolean {
  try {
    localStorage.setItem(`${PREFIX}room`, "x".repeat(2048));
    localStorage.removeItem(`${PREFIX}room`);
    return true;
  } catch {
    return false;
  }
}

/** Changes `key` of the map kept as `name`, leaving what other tabs put in it. */
export function writeEntry(name: string, key: string, value: unknown) {
  const { [key]: _, ...others } = readLocal<Record<string, unknown>>(name, {});
  writeLocal(name, value === undefined ? others : { ...others, [key]: value });
}

/** The names kept that start with `start`. */
export function localNames(start: string): string[] {
  try {
    return Object.keys(localStorage).filter((name) => name.startsWith(PREFIX + start)).map((name) => name.slice(PREFIX.length));
  } catch {
    return [];
  }
}

/** Forgets every value whose name starts with `start`. */
export function dropLocal(start: string) {
  try {
    for (const name of Object.keys(localStorage)) if (name.startsWith(PREFIX + start)) localStorage.removeItem(name);
  } catch {
    // Nothing was kept.
  }
}

/** Follows a write of `name` to its end; one that fails is remembered until it is written or dropped. */
export function keeping(name: string, write: Promise<unknown>): Promise<void> {
  const done: Promise<void> = write
    .then(
      () => void refused.delete(name),
      () => void refused.add(name),
    )
    .finally(() => writing.delete(done));
  writing.add(done);
  return done;
}

/** This browser did not keep `name`. */
export const refuse = (name: string) => void refused.add(name);

/** `name` is kept, or need not be any more. */
export const unneeded = (name: string) => void refused.delete(name);

/** Waits for the writes under way: whether this browser kept all it was given. */
export async function allKept(): Promise<boolean> {
  while (writing.size) await Promise.all(writing);
  return !refused.size;
}
