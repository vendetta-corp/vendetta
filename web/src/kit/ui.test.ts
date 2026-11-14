import { describe, expect, it } from "vitest";
import { type UiPage, applyPatch, follows, homeOf, keptUiFilter, knownOn, narrows, needsUpdate, parseContributions, showsFor, slotted, visible } from "./ui";

const page = (nodes: UiPage["nodes"], root = "top"): UiPage => ({ rev: 1, title: "T", root, nodes });

describe("plugin UI", () => {
  it("reads contributions, skipping what it cannot follow, and slots them by mode and order", () => {
    const list = parseContributions([
      { plugin: "b", id: "z", slot: "nav", label: "Z", order: 1, on: { page: "z" } },
      { plugin: "a", id: "y", slot: "nav", label: "Y", modes: ["advanced"], home: true, badge: 3, on: { page: "y" } },
      { plugin: "a", id: "x", slot: "nav", label: "X", on: { navigate: { somewhere: {} } } },
      { plugin: "a", id: "w", slot: "chat_menu", label: "W", when: { live: true }, on: { action: "w" } },
      { id: "no plugin", slot: "nav", label: "N", on: { page: "n" } },
    ]);
    expect(list.map((c) => c.id)).toEqual(["z", "y", "w"]);
    expect(slotted(list, "nav", false).map((c) => c.id)).toEqual(["y", "z"]);
    expect(slotted(list, "nav", true).map((c) => c.id)).toEqual(["z"]);
    expect(homeOf(list, false)?.id).toBe("y");
    expect(homeOf(list, true)).toBeUndefined();
    expect(showsFor(list[2], true)).toBe(true);
    expect(showsFor(list[2], false)).toBe(false);
  });

  it("follows only known clicks and routes", () => {
    expect(knownOn({ navigate: { chat: { topic: "t1" } } })).toEqual({ navigate: { chat: { topic: "t1" } } });
    expect(knownOn({ navigate: { hologram: {} } })).toBeUndefined();
    expect(knownOn({ filter: { team: ["k", 3] } })).toEqual({ filter: { team: ["k"] } });
    expect(knownOn({ dance: true })).toBeUndefined();
  });

  it("applies patches through the kit, keeping untouched nodes, and tells a gap", () => {
    const held = page({ top: { kind: "stack", children: ["a", "b"] }, a: { kind: "text", text: "a" }, b: { kind: "text", text: "b" } });
    const next = applyPatch(held, { rev: 2, set: { a: null, top: { kind: "stack", children: ["b"] } } });
    expect(next.rev).toBe(2);
    expect(Object.keys(next.nodes).sort()).toEqual(["b", "top"]);
    expect(next.nodes.b).toBe(held.nodes.b);
    expect(follows(held, { rev: 2 })).toBe(true);
    expect(follows(held, { rev: 3 })).toBe(false);
  });

  it("hides what the filter leaves out and counts what passes, never the search field's header", () => {
    const held = page({
      top: { kind: "stack", children: ["head", "lane"] },
      head: { kind: "header", title: "T", search: true },
      lane: { kind: "lane", count: "visible", children: ["one", "two"] },
      one: { kind: "agent", facets: { project: ["web"] }, search: ["Fix the login"] },
      two: { kind: "agent", facets: { project: ["api"] }, search: ["Write the docs"] },
    });
    const all = visible(held, { facets: {}, query: "" });
    expect(all.counts.lane).toBe(2);
    const narrowed = visible(held, { facets: { project: ["web"] }, query: "login" });
    expect([...narrowed.hidden]).toEqual(["two"]);
    expect(narrowed.counts.lane).toBe(1);
  });

  it("keeps a filter it can read, and knows when it narrows", () => {
    expect(keptUiFilter({ facets: { project: ["a", 1], team: [] }, query: "q" })).toEqual({ facets: { project: ["a"] }, query: "q" });
    expect(keptUiFilter("nonsense")).toEqual({ facets: {}, query: "" });
    expect(narrows({ facets: { team: [] }, query: " " })).toBe(false);
    expect(narrows({ facets: { team: ["k"] }, query: "" })).toBe(true);
  });

  it("asks for an update only for a required node it cannot draw", () => {
    const nodes = { top: { kind: "stack", children: ["new"] }, new: { kind: "hologram", children: ["x"] }, x: { kind: "text", required: true } };
    expect(needsUpdate(page(nodes))).toBe(false);
    expect(needsUpdate(page({ ...nodes, new: { kind: "hologram", required: true } }))).toBe(true);
    expect(needsUpdate(page({ ...nodes, new: { kind: "button", required: true, on: { navigate: { hologram: {} } } } }))).toBe(true);
  });
});
