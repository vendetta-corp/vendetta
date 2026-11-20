// The harnesses the client last heard of, which the kit's provider names and
// schedule targets read: the store sets it from each snapshot, welcome, and
// `harnesses` event.
import type * as Wire from "./wire";

let json = "[]";

export function setKnownHarnesses(harnesses: readonly Wire.Harness[]): void {
  json = JSON.stringify(harnesses);
}

/** The list as the kit's bindings take it. */
export const knownHarnesses = (): string => json;
