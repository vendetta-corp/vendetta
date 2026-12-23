// The part of `solid-js` the OpenCode 2 terminal plugin uses: an effect runs at once, and
// again when the fixture says its state changed (`changed`).
const effects = new Set<() => void>();

export function createRoot<T>(run: (dispose: () => void) => T): T {
  const before = new Set(effects);
  return run(() => { for (const effect of effects) if (!before.has(effect)) effects.delete(effect); });
}
/** One signal is all it has: setting it runs the effects again. */
export function createSignal<T>(value: T): [() => T, (next: (value: T) => T) => void] {
  return [() => value, next => { value = next(value); changed(); }];
}
export function createEffect(run: () => void) { effects.add(run); run(); }
export function changed() { for (const effect of [...effects]) effect(); }
