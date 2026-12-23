// Replays fixtures/kit/list_state.json through the typed wrappers, the same check the iOS kit runs.
import { describe, expect, it } from "vitest";
import { type SectionKind, type StateChat, listSections, rowRight, snoozeChoices } from "./lists";
import type * as Wire from "./wire";

interface Case {
  name: string;
  view: "state" | "project";
  now_ms: number;
  list: Wire.ChatList;
  chats: StateChat[];
  master?: string;
  want: { kind: SectionKind; id?: string; count: number; folded?: boolean; mark?: string; rows: string[] }[];
}

import fixture from "../../../fixtures/kit/list_state.json";

describe("list sections", () => {
  for (const c of fixture as Case[]) {
    it(c.name, () => {
      const got = listSections(c.view, c.list, c.chats, c.now_ms);
      expect(got.master).toEqual(c.master);
      expect(got.sections.map((s) => s.kind)).toEqual(c.want.map((w) => w.kind));
      got.sections.forEach((section, i) => {
        const want = c.want[i];
        if (want.id) expect(section.id).toBe(want.id);
        expect(section.count).toBe(want.count);
        expect(section.count).toBe(section.rows.length);
        expect(section.folded).toBe(!!want.folded);
        expect(section.mark).toBe(want.mark);
        expect(section.rows.map((r) => " ".repeat(2 * r.depth) + r.topic)).toEqual(want.rows);
      });
    });
  }

  it("names a row's project beside the project's group", () => {
    const c = (fixture as Case[])[0];
    const rows = listSections("state", c.list, c.chats, c.now_ms).sections.flatMap((s) => s.rows);
    expect(rows.find((r) => r.topic === "q1")).toMatchObject({ project: "g1", projectName: "web" });
  });
});

describe("snooze and the right column", () => {
  it("offers an hour, tonight, tomorrow morning and a custom time", () => {
    const noon = Date.UTC(2026, 11, 19, 12, 0);
    const choices = snoozeChoices(noon, 0);
    expect(choices.map((c) => c.id)).toEqual(["hour", "tonight", "tomorrow", "custom"]);
    expect(choices[0].untilMs).toBe(noon + 3_600_000);
    expect(choices[3].untilMs).toBeNull();
  });

  it("writes the wait, then changes or the pull request", () => {
    expect(rowRight(1, 5 * 60_000 + 1, { added: 14, removed: 2 })).toEqual({ waited: "5m", git: "+14 −2", pull: null });
    expect(rowRight(undefined, 1000, { added: 0, removed: 0, pr: { number: 412, state: "merged" } })).toMatchObject({ git: "#412", pull: "merged" });
    expect(rowRight(0, Date.now(), undefined).waited).toBeNull();
  });
});
