import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { barShares, meterOf, sparkOf, sparkPaths, tableOf } from "./figures";
import { type UiNode, knownOn, parseContributions } from "./ui";
import { targetOf } from "../model/slices/ui";

const page = JSON.parse(readFileSync(new URL("../../../tests/fixtures/resources-page.json", import.meta.url), "utf8")) as { nodes: Record<string, UiNode> };
const nav = JSON.parse(readFileSync(new URL("../../../tests/fixtures/resources-nav.json", import.meta.url), "utf8"));

describe("figures", () => {
  it("reads a meter, its value kept to 0 to 1", () => {
    expect(meterOf({ kind: "meter", title: "CPU", value: 1.4, text: "140%", tone: "ask", style: "compact" })).toEqual({ title: "CPU", value: 1, text: "140%", caption: "", tone: "ask", compact: true });
    expect(meterOf({ kind: "meter", title: "Swap", value: "x" }).value).toBe(0);
    for (const node of Object.values(page.nodes).filter((n) => n.kind === "meter")) expect(meterOf(node).title).not.toBe("");
  });

  it("scales a sparkline to its max, else its largest point, and leaves gaps for null", () => {
    const s = sparkOf({ kind: "sparkline", points: [0, 5, null, null, 10, "x"] });
    expect(s.max).toBe(10);
    expect(s.points).toEqual([0, 5, null, null, 10, null]);
    const { lines, fills } = sparkPaths({ points: [0, 50, null, 100, 100], max: 100 }, 40, 10);
    expect(lines).toEqual(["M0 10 L10 5", "M30 0 L40 0"]);
    expect(fills[0]).toBe("M0 10 L10 5 L10 10 L0 10 Z");
    // A lone reading between gaps is a short level stroke across its step.
    expect(sparkPaths({ points: [null, 50, null], max: 100 }, 20, 10).lines).toEqual(["M5 5 L15 5"]);
    expect(sparkOf({ kind: "sparkline", points: [0, 0] }).max).toBe(1);
    expect(sparkOf({ kind: "sparkline", points: Array(300).fill(1) }).points).toHaveLength(240);
    expect(barShares({ points: [50, null, 150], max: 100 })).toEqual([0.5, null, 1]);
  });

  it("hides narrow: false columns when narrow, and fits each row's cells to the columns", () => {
    const node: UiNode = { kind: "table", columns: [{ label: "Agent" }, { label: "Project", narrow: false }, { label: "CPU", align: "end" }], rows: [{ cells: ["a", { text: "p", faint: true }, "3%"], tone: "muted" }, { cells: ["b"] }], empty: "None" };
    const wide = tableOf(node, false);
    expect(wide.columns.map((c) => c.label)).toEqual(["Agent", "Project", "CPU"]);
    expect(wide.rows[0].cells[1]).toEqual({ text: "p", mono: false, faint: true, tone: undefined });
    expect(wide.rows[0].tone).toBe("muted");
    const narrow = tableOf(node, true);
    expect(narrow.columns).toEqual([{ label: "Agent", end: false }, { label: "CPU", end: true }]);
    expect(narrow.rows.map((r) => r.cells.map((c) => c.text))).toEqual([["a", "3%"], ["b", ""]]);
    expect(tableOf(page.nodes["agents:edge"], false).empty).not.toBe("");
  });
});

describe("the resources contribution and route", () => {
  it("reads a nav entry's status and key", () => {
    const [c] = parseContributions([{ plugin: "resources", ...nav }]);
    expect(c.key).toBe("f");
    expect(c.status?.text).toBe(nav.status.text);
    expect(c.status?.tone).toBe("ask");
    const [bad] = parseContributions([{ plugin: "p", id: "x", slot: "nav", label: "X", key: "F1", status: { text: "a much too long status" }, on: { page: "x" } }]);
    expect(bad.key).toBeUndefined();
    expect(bad.status).toBeUndefined();
  });

  it("opens another plugin's page from plugin_page", () => {
    const on = knownOn({ navigate: { plugin_page: { plugin: "resources", page: "resources" } } });
    expect(on).toBeDefined();
    expect(targetOf("dashboard", on!)).toEqual({ kind: "route", route: { kind: "plugin", plugin: "resources", page: "resources" } });
    expect(targetOf("dashboard", { navigate: { plugin_page: { plugin: "resources" } } })).toBeUndefined();
  });
});
