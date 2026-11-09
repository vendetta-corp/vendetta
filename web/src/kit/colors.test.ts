import { describe, expect, test } from "vitest";
import { boardColors, conversationKeys, fnv1a32, managerColor, managerIndex } from "./colors";
import { parseCanvas } from "./canvas";

// COLOR-DECISIONS.md's test vectors, which iOS checks too.
describe("a manager's colour", () => {
  const rows: [string, number, number | undefined, number][] = [
    ["", 0x811c9dc5, undefined, 1],
    ["a", 0xe40c292c, undefined, 4],
    ["claude:4b1d0c2e-7f3a-4e55-9c1b-2d8e6f0a9b13", 0x53d95b02, undefined, 6],
    ["codex:019a2f4e-8c1d-7b20-a3f4-5e6d7c8b9a01", 0xe0c195e0, 4, 5],
    ["codex:019a2f4e-8c1d-7b20-a3f4-5e6d7c8b9a01", 0xe0c195e0, 3, 4],
    ["conv-t-manager", 0xf6b89588, undefined, 4],
    ["omp:session-Ωβ", 0x1edd8e95, undefined, 5],
  ];
  for (const [key, hash, project, index] of rows) {
    test(`${JSON.stringify(key)} with project colour ${project ?? "none"} is ${index}`, () => {
      expect(fnv1a32(key)).toBe(hash);
      expect(managerColor(key, project)).toBe(index);
    });
  }
  test("one past the last colour wraps to the first", () => {
    expect(managerIndex(11, 11)).toBe(0);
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
  test("conversation keys from the board, then history", () => {
    const history = [
      { id: "h1", provider: "codex", project: "x", title: "b", state: "idle" as const, updatedMs: 0, exited: false, conversationKey: "codex:2", topic: "t2", kept: false },
      { id: "h2", provider: "codex", project: "x", title: "c", state: "idle" as const, updatedMs: 0, exited: false, conversationKey: "other", topic: "t1", kept: false },
    ];
    expect(conversationKeys(canvas, history)).toEqual(new Map([["t1", "claude:1"], ["t2", "codex:2"]]));
  });
});
