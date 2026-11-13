import { describe, expect, test } from "vitest";
import { MANAGER_COLORS, PROJECT_COLORS, PROJECT_COLOR_NAMES, PROJECT_CONTRAST, PROJECT_TONES, colorsByProject, contrast, fnv1a32, hslHex, managerColor, managerIndex, projectColor, projectHue, recolored } from "./colors";
import { parseOverview } from "./overview";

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
  const overview = (colors: unknown) =>
    parseOverview({ as_of_ms: 1, attention: [], running: [], ready: [], ended: [], projects: [], schedules: { available: false, worker_running: false, paused: 0, next: [], problems: [] }, tasks: { available: false, timezone: "", pending: 0, items: [] }, colors })!;
  test("every kept colour, a project with no live agent's too; a shared one's only with its share", () => {
    const kept = overview([{ project: "atlas", color: 7 }, { project: "ended", color: 2 }, { project: "theirs", person: "ana", color: 9 }, { project: "bad", color: 12 }, { project: "half", color: 1.5 }, { color: 3 }]).colors;
    expect(colorsByProject(kept)).toEqual(new Map([["atlas", 7], ["ended", 2]]));
    expect(colorsByProject(undefined).size).toBe(0);
    expect(colorsByProject(overview(undefined).colors).size).toBe(0);
    // With the shares that name its person, a shared project's colour is under the name the lists give it.
    const received = [{ id: "r1", project: "theirs", group: "g9", by: "Ana", person: "ana", state: "linked" as const }];
    expect(colorsByProject(kept, received).get("theirs · Ana")).toBe(9);
    expect(colorsByProject(recolored(kept!, "theirs", 3, "ana"), received).get("theirs · Ana")).toBe(3);
  });
  test("a recolour shows at once, and the manager moves off it", () => {
    const colors = overview([{ project: "atlas", color: 7 }]).colors!;
    const red = recolored(colors, "atlas", 4);
    expect(colorsByProject(red).get("atlas")).toBe(4);
    expect(colorsByProject(recolored(red, "ended", 11)).get("ended")).toBe(11);
    // Whichever colour the project takes, its manager keeps another.
    for (let color = 0; color < 12; color++) expect(managerColor("t-manager", colorsByProject(recolored(colors, "atlas", color)).get("atlas"))).not.toBe(color);
    // A shared project of the same name keeps its own colour.
    const shared = [{ project: "atlas", person: "ana", color: 1 }];
    expect(recolored(shared, "atlas", 5)).toContainEqual({ project: "atlas", person: "ana", color: 1 });
    expect(recolored(shared, "atlas", 5, "ana")).toEqual([{ project: "atlas", person: "ana", color: 5 }]);
  });
});

describe("project colors", () => {
  test("hue is 45 + 30 × color degrees, around the wheel", () => {
    expect(Array.from({ length: PROJECT_COLORS }, (_, color) => projectHue(color))).toEqual([45, 75, 105, 135, 165, 195, 225, 255, 285, 315, 345, 15]);
    expect(projectHue(12)).toBe(45);
    expect(projectHue(-1)).toBe(15);
  });

  test("each of the 12 has its own name, by its hue", () => {
    expect(PROJECT_COLOR_NAMES).toHaveLength(PROJECT_COLORS);
    expect(new Set(PROJECT_COLOR_NAMES).size).toBe(PROJECT_COLORS);
    expect([PROJECT_COLOR_NAMES[0], PROJECT_COLOR_NAMES[6], PROJECT_COLOR_NAMES[11]]).toEqual(["Amber", "Blue", "Orange"]);
  });

  test("HSL to hex", () => {
    expect(hslHex(0, 1, 0.5)).toBe("#ff0000");
    expect(hslHex(120, 1, 0.5)).toBe("#00ff00");
    expect(hslHex(240, 1, 0.25)).toBe("#000080");
    expect(hslHex(360 + 45, 0.7, 0.62)).toBe(hslHex(45, 0.7, 0.62));
    expect(hslHex(0, 0, 0.5)).toBe("#808080");
  });

  test("each theme starts from its own saturation and lightness", () => {
    // Blue reads in both themes as it is.
    expect(projectColor(6, true)).toBe(hslHex(225, 0.7, 0.62));
    expect(projectColor(6, false)).toBe(hslHex(225, 0.65, 0.42));
    expect(projectColor(6, true)).toBe("#5a7ce2");
    expect(projectColor(6, false)).toBe("#2548b1");
  });

  test("hues that would not read are darkened on light paper and lightened on dark", () => {
    // Amber at 42% is too light for light paper, so it goes darker with its hue and saturation kept.
    const amber = projectColor(0, false);
    expect(amber).not.toBe(hslHex(45, 0.65, 0.42));
    expect(contrast(amber, PROJECT_TONES.light.ground)).toBeGreaterThanOrEqual(PROJECT_CONTRAST);
    expect([0.31, 0.32, 0.33].map((l) => hslHex(45, 0.65, l))).toContain(amber);
    // Violet at 62% is too dark for dark paper.
    const violet = projectColor(7, true);
    expect(contrast(hslHex(255, 0.7, 0.62), PROJECT_TONES.dark.ground)).toBeLessThan(PROJECT_CONTRAST);
    expect(contrast(violet, PROJECT_TONES.dark.ground)).toBeGreaterThanOrEqual(PROJECT_CONTRAST);
  });

  test("every color reads on its theme's paper, and each is its own", () => {
    for (const dark of [true, false]) {
      const shown = Array.from({ length: PROJECT_COLORS }, (_, color) => projectColor(color, dark));
      for (const color of shown) expect(contrast(color, (dark ? PROJECT_TONES.dark : PROJECT_TONES.light).ground)).toBeGreaterThanOrEqual(PROJECT_CONTRAST);
      expect(new Set(shown).size).toBe(PROJECT_COLORS);
    }
    expect(projectColor(12, true)).toBe(projectColor(0, true));
  });
});
