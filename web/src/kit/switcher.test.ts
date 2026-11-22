import { describe, expect, test } from "vitest";
import { type SwitcherEntry, VISITS_KEPT, chatVisit, projectVisit, rankSwitcher, readVisits, withVisit } from "./switcher";

const chat = (title: string, project: string, activity: number, more: Partial<SwitcherEntry> = {}): SwitcherEntry => ({ title, project, activity, ...more });
const project = (title: string, activity: number, more: Partial<SwitcherEntry> = {}): SwitcherEntry => ({ title, activity, isProject: true, ...more });

describe("the jump dialog's order", () => {
  test("nothing typed and nothing visited: newest first, a chat before its project", () => {
    const entries = [chat("Old", "alpha", 1), chat("New", "beta", 9), project("beta", 9), project("alpha", 1)];
    expect(rankSwitcher(entries, "", 60)).toEqual([1, 2, 0, 3]);
    expect(rankSwitcher(entries, " ", 2)).toEqual([1, 2]);
  });

  test("nothing typed: the last visited first, the one shown now second, then by activity", () => {
    const entries = [
      chat("Busy, never opened here", "p", 100),
      chat("Opened before", "p", 1, { visited: 10 }),
      chat("Open now", "p", 2, { visited: 20, current: true }),
      chat("Opened long ago", "p", 3, { visited: 5 }),
      project("p", 100),
    ];
    // Enter goes back to the chat before this one.
    expect(rankSwitcher(entries, "", 60)).toEqual([1, 2, 3, 0, 4]);
    // A visited project counts as any visit.
    entries[4] = project("p", 100, { visited: 15 });
    expect(rankSwitcher(entries, "", 60)).toEqual([4, 2, 1, 3, 0]);
  });

  test("a query matches names, then projects, exited below live", () => {
    const entries = [chat("Fix login", "web", 5), chat("Deploy web", "infra", 9, { exited: true }), chat("Deploy web", "infra", 1), project("web", 5), chat("Unrelated", "other", 10)];
    expect(rankSwitcher(entries, "web", 60)).toEqual([3, 2, 0, 1]);
    expect(rankSwitcher(entries, "zzz", 60)).toEqual([]);
  });

  test("a chat in no project and an empty list", () => {
    expect(rankSwitcher([{ title: "Master", activity: 3 }, chat("A", "p", 1)], "mast", 60)).toEqual([0]);
    expect(rankSwitcher([], "", 60)).toEqual([]);
  });
});

describe("visits", () => {
  test("keeps each key's newest time and only the newest few", () => {
    let visits: Record<string, number> = {};
    visits = withVisit(visits, chatVisit("t1"), 1);
    visits = withVisit(visits, projectVisit("web"), 2);
    visits = withVisit(visits, chatVisit("t1"), 3);
    expect(visits).toEqual({ "chat:t1": 3, "project:web": 2 });
    for (let i = 0; i < VISITS_KEPT + 5; i++) visits = withVisit(visits, chatVisit(`x${i}`), 10 + i);
    expect(Object.keys(visits)).toHaveLength(VISITS_KEPT);
    expect(visits["chat:t1"]).toBeUndefined();
    expect(visits[chatVisit(`x${VISITS_KEPT + 4}`)]).toBe(VISITS_KEPT + 14);
  });

  test("reads only times from storage", () => {
    expect(readVisits(null)).toEqual({});
    expect(readVisits([1, 2])).toEqual({});
    expect(readVisits("x")).toEqual({});
    expect(readVisits({ "chat:a": 4, "chat:b": "5", "chat:c": null, "chat:d": Infinity })).toEqual({ "chat:a": 4 });
  });
});

test("a leading or whole-word match ranks above letters scattered", () => {
  const names = ["web-shortcuts", "overview dashboard", "shared web tools", "wbs"];
  const entries = names.map((title) => ({ title, activity: 0 }));
  expect(rankSwitcher(entries, "web", 60).map((i) => names[i])).toEqual(["web-shortcuts", "shared web tools"]);
  expect(rankSwitcher(entries, "wbsc", 60).map((i) => names[i])).toEqual(["web-shortcuts"]);
});
