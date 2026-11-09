import { describe, expect, test } from "vitest";
import { boardColors, fnv1a32, managerColor, managerIndex } from "./colors";
import { parseCanvas } from "./canvas";

// COLOR-DECISIONS.md's test vectors, which iOS checks too.
describe("a manager's colour", () => {
  const rows: [string, number, number | undefined, number][] = [
    ["", 0x811c9dc5, undefined, 1],
    ["a", 0xe40c292c, undefined, 4],
    ["t1762681234567000", 0xc78b59d9, undefined, 5],
    ["t1762681234567000", 0xc78b59d9, 5, 6],
    ["t1762681234567001", 0xc68b5846, 3, 6],
    ["t-lead", 0x93a0aba8, undefined, 4],
    ["t-store", 0x1ece318b, undefined, 7],
    ["t-checkout", 0x83b9b8ce, undefined, 10],
    ["tΩβ", 0xb2c89a8a, undefined, 10],
  ];
  for (const [key, hash, project, index] of rows) {
    test(`${JSON.stringify(key)} with project colour ${project ?? "none"} is ${index}`, () => {
      expect(fnv1a32(key)).toBe(hash);
      expect(managerColor(key, project)).toBe(index);
    });
  }
  test("one past the last colour wraps to the first", () => {
    expect(managerIndex(0x0000000b, 11)).toBe(0);
    expect(managerIndex(23, 11)).toBe(0);
  });
});

describe("what the lists colour from", () => {
  const canvas = parseCanvas({
    windows: [{ key: "k1", title: "a", provider: "claude", project: "atlas", state: "idle", topic: "t1", conversation_key: "claude:1", x: 0, y: 0, w: 10, h: 5 }],
    frames: [{ project: "atlas", state: "ready", color: 7, x: 0, y: 0, w: 14, h: 9 }],
  });
  test("each project's frame colour, by name", () => {
    expect(boardColors(canvas)).toEqual(new Map([["atlas", 7]]));
    expect(boardColors(undefined).size).toBe(0);
  });
});
