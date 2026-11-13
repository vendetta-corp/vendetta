import { describe, expect, test } from "vitest";
import { MANAGER_COLORS, boardColors, fnv1a32, managerColor, managerIndex, recolored } from "./colors";
import { parseCanvas } from "./canvas";

// COLOR-DECISIONS.md's test vectors, which iOS checks too.
describe("a manager's colour", () => {
  const rows: [string, number, number | undefined, number][] = [
    ["", 0x811c9dc5, undefined, 5],
    ["a", 0xe40c292c, undefined, 8],
    ["t1762681234567000", 0xc78b59d9, undefined, 9],
    ["t1762681234567000", 0xc78b59d9, 9, 4],
    ["t1762681234567001", 0xc68b5846, 4, 5],
    ["t-lead", 0x93a0aba8, undefined, 8],
    ["t-store", 0x1ece318b, 3, 5],
    ["t-checkout", 0x83b9b8ce, undefined, 8],
    ["tΩβ", 0xb2c89a8a, undefined, 8],
  ];
  for (const [key, hash, project, index] of rows) {
    test(`${JSON.stringify(key)} with project colour ${project ?? "none"} is ${index}`, () => {
      expect(fnv1a32(key)).toBe(hash);
      expect(managerColor(key, project)).toBe(index);
    });
  }
  test("one past the last allowed colour wraps to the first", () => {
    expect(managerIndex(0x00000005, 9)).toBe(4);
  });
  test("a manager never wears amber, lime, green, emerald, rose or orange", () => {
    for (let hash = 0; hash < 64; hash++) for (const project of [undefined, ...Array.from({ length: 12 }, (_, i) => i)]) expect(MANAGER_COLORS).toContain(managerIndex(hash, project));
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
  test("every kept colour, a project with no live agent's too; a shared one's only by its frame", () => {
    const kept = parseCanvas({
      windows: [],
      frames: [{ project: "atlas", state: "ready", color: 7, x: 0, y: 0, w: 14, h: 9 }],
      colors: [{ project: "atlas", color: 7 }, { project: "ended", color: 2 }, { project: "theirs", person: "ana", color: 9 }, { project: "bad", color: 12 }, { project: "half", color: 1.5 }],
    });
    expect(boardColors(kept)).toEqual(new Map([["atlas", 7], ["ended", 2]]));
    // With the shares that name its person, a shared project's colour is under the name the lists give it.
    const received = [{ id: "r1", project: "theirs", group: "g9", by: "Ana", person: "ana", state: "linked" as const }];
    expect(boardColors(kept, received).get("theirs · Ana")).toBe(9);
    expect(boardColors(recolored(kept!, "theirs", 3, "ana"), received).get("theirs · Ana")).toBe(3);
  });
  test("a recolour shows at once in the frame and the lists, and the manager moves off it", () => {
    const red = recolored(canvas!, "atlas", 4);
    expect(red.frames[0].color).toBe(4);
    expect(boardColors(red).get("atlas")).toBe(4);
    expect(boardColors(recolored(red, "ended", 11)).get("ended")).toBe(11);
    // Whichever colour the project takes, its manager keeps another.
    for (let color = 0; color < 12; color++) expect(managerColor("t-manager", boardColors(recolored(canvas!, "atlas", color)).get("atlas"))).not.toBe(color);
    // A shared frame of the same name keeps its own colour.
    const shared = parseCanvas({ windows: [], frames: [{ project: "atlas", person: "ana", shared_by: "Ana", state: "ready", color: 1, x: 0, y: 0, w: 14, h: 9 }] })!;
    expect(recolored(shared, "atlas", 5).frames[0].color).toBe(1);
    expect(recolored(shared, "atlas", 5, "ana").frames[0].color).toBe(5);
  });
});
