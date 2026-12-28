import { expect, test } from "vitest";
import { kept, reads } from "./kept";

test("what reads the same is kept, and any difference is not", () => {
  const last = { id: "a", blobs: [{ id: "b", size: 1 }], ts: 1 };
  expect(kept(last, structuredClone(last))).toBe(last);
  expect(kept(last, { ...last, note: undefined } as typeof last)).toBe(last);
  for (const next of [{ ...last, ts: 2 }, { ...last, blobs: [] }, { ...last, blobs: [{ id: "b", size: 0 }] }, { ...last, more: null }, { id: "a", ts: 1 }]) expect(kept<object>(last, next)).toBe(next);
  expect(kept(undefined, last)).toBe(last);
  expect(reads([], {})).toBe(false);
  expect(reads(null, {})).toBe(false);
  expect(reads(null, undefined)).toBe(false);
});
