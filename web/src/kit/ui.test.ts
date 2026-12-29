import { describe, expect, it } from "vitest";
import {
  type UiPage,
  opensPageView,
  pageViewOf,
  saveAsAppDraft,
  keptTrees,
  pathNode,
  teamOf,
  treePath,
  treeWords,
  withTrees,
  applyPatch,
  NO_UI_FILTER,
  layoutOf,
  readOf,
  chatOf,
  filtered,
  follows,
  homeOf,
  isLazy,
  keptPageMarks,
  keptUiFilter,
  markOf,
  markPlace,
  markWhere,
  narrows,
  nodeActions,
  pageLink,
  pageMarksOf,
  pageMarksProblem,
  parseContributions,
  pickerOptions,
  segmentOptions,
  showsFor,
  slotted,
  pickMark,
  readHunks,
  markNote,
  treeEntries,
  treeFiles,
} from "./ui";

const page = (nodes: UiPage["nodes"], root = "top"): UiPage => ({ rev: 1, title: "T", root, nodes });
const URL_MAX = 2000;
const COPY_MAX = 4096;

describe("plugin UI", () => {
  it("reads contributions, skipping what it cannot follow, and slots them by order", () => {
    const list = parseContributions([
      { plugin: "b", id: "z", slot: "nav", label: "Z", order: 1, key: "q", letter: "z", on: { page: "z" } },
      { plugin: "a", id: "y", slot: "nav", label: "Y", home: true, badge: 3, on: { page: "y" } },
      { plugin: "a", id: "x", slot: "nav", label: "X", on: { navigate: { somewhere: {} } } },
      { plugin: "a", id: "w", slot: "chat_menu", label: "W", when: { live: true }, on: { action: "w" } },
      { id: "no plugin", slot: "nav", label: "N", on: { page: "n" } },
    ]);
    expect(list.map((c) => c.id)).toEqual(["z", "y", "w"]);
    // The worker's letter, and the one its plugin asked for.
    expect([list[0].letter, list[0].key]).toEqual(["z", "q"]);
    expect(slotted(list, "nav").map((c) => c.id)).toEqual(["y", "z"]);
    expect(homeOf(list)?.id).toBe("y");
    expect(showsFor(list[2], true)).toBe(true);
    expect(showsFor(list[2], false)).toBe(false);
  });

  it("reads a people contribution drawn inline, and only a true one", () => {
    const [given, rows] = parseContributions([
      { plugin: "vendetta", id: "given", slot: "people", label: "Takes from you", inline: true, on: { page: "people" } },
      { plugin: "toolbox", id: "tools", slot: "people", label: "Tools", inline: "yes", on: { page: "share" } },
    ]);
    expect(given.inline).toBe(true);
    expect(rows.inline).toBe(false);
  });

  it("preserves the away message when a plugin's computer is off", () => {
    const [away, online] = parseContributions([
      { plugin: "forges", id: "forges", slot: "nav", label: "Issues", away: "Issues runs on studio, which is off", on: { page: "forges" } },
      { plugin: "usage", id: "usage", slot: "nav", label: "Usage", away: "", on: { page: "usage" } },
    ]);
    expect(away.away).toBe("Issues runs on studio, which is off");
    expect(online.away).toBeUndefined();
  });

  it("follows only known clicks and routes", () => {
    expect(readOf({ kind: "button", on: { navigate: { chat: { topic: "t1" } } } }).on).toEqual({ navigate: { chat: { topic: "t1" } } });
    expect(readOf({ kind: "button", on: { navigate: { hologram: {} } } }).on).toBeUndefined();
    expect(readOf({ kind: "button", on: { filter: { team: ["k", 3] } } }).on).toEqual({ filter: { team: ["k"] } });
    expect(readOf({ kind: "button", on: { dance: true } }).on).toBeUndefined();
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
    const all = layoutOf(held, { facets: {}, query: "" }, false);
    expect(all.counts.lane).toBe(2);
    const narrowed = layoutOf(held, { facets: { project: ["web"] }, query: "login" }, false);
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
    expect(layoutOf(page(nodes), NO_UI_FILTER, true).needsUpdate).toBe(false);
    expect(layoutOf(page({ ...nodes, new: { kind: "hologram", required: true } }), NO_UI_FILTER, true).needsUpdate).toBe(true);
    expect(layoutOf(page({ ...nodes, new: { kind: "button", required: true, on: { navigate: { hologram: {} } } } }), NO_UI_FILTER, true).needsUpdate).toBe(true);
  });

  it("copies text of 1 byte to 4 KiB, and knows forward", () => {
    expect(readOf({ kind: "button", on: { copy: "https://git.example/me/app/issues/12" } }).on).toEqual({ copy: "https://git.example/me/app/issues/12" });
    expect(readOf({ kind: "button", on: { copy: "two\nlines" } }).on).toEqual({ copy: "two\nlines" });
    expect(readOf({ kind: "button", on: { copy: "" } }).on).toBeUndefined();
    expect(readOf({ kind: "button", on: { copy: 1 } }).on).toBeUndefined();
    expect(readOf({ kind: "button", on: { copy: "x".repeat(COPY_MAX) } }).on).toEqual({ copy: "x".repeat(COPY_MAX) });
    expect(readOf({ kind: "button", on: { copy: "é".repeat(COPY_MAX / 2 + 1) } }).on).toBeUndefined();
    expect(readOf({ kind: "button", on: { navigate: { forward: { draft: "Issue #1 in me/app: Fix\n" } } } }).on).toEqual({ navigate: { forward: { draft: "Issue #1 in me/app: Fix\n" } } });
    expect(readOf({ kind: "button", on: { copy: "x" } }).drawable).toBe(true);
  });

  it("opens only https links of at most 2,000 characters", () => {
    expect(readOf({ kind: "button", on: { url: "https://git.example/u/r/commit/3f2a" } }).on).toEqual({ url: "https://git.example/u/r/commit/3f2a" });
    expect(readOf({ kind: "button", on: { url: "http://git.example/" } }).on).toBeUndefined();
    expect(readOf({ kind: "button", on: { url: "javascript:alert(1)" } }).on).toBeUndefined();
    expect(readOf({ kind: "button", on: { url: "not a link" } }).on).toBeUndefined();
    expect(readOf({ kind: "button", on: { url: `https://a.example/${"x".repeat(URL_MAX)}` } }).on).toBeUndefined();
    expect(readOf({ kind: "button", on: { url: "ftp://a.example" } }).drawable).toBe(false);
    expect(readOf({ kind: "diff_hunk", lines: [] }).drawable).toBe(true);
    expect(readOf({ kind: "thread", items: [] }).drawable).toBe(true);
  });

  it("numbers a hunk's lines from its starts, and a headerless part on from the one before", () => {
    const [first, part] = readHunks([
      { kind: "diff_hunk", header: "@@", old_start: 10, new_start: 20, lines: [[" ", "a"], ["-", "b"], ["+", "c"], ["+", "d"], ["?", "bad"], [" ", "e"]] },
      { kind: "diff_hunk", lines: [["+", "f"]] },
    ]);
    expect(first.lines.map((l) => [l.index, l.op, l.old, l.new])).toEqual([
      [0, " ", 10, 20],
      [1, "-", 11, undefined],
      [2, "+", undefined, 21],
      [3, "+", undefined, 22],
      [5, " ", 12, 23],
    ]);
    expect(part.lines[0].new).toBe(24);
    expect(part.lines[0].old).toBeUndefined();
  });

  it("pairs removals with the additions after them side by side", () => {
    const [{ split }] = readHunks([{ kind: "diff_hunk", old_start: 1, new_start: 1, lines: [[" ", "a"], ["-", "b"], ["-", "c"], ["+", "B"], [" ", "d"], ["+", "e"]] }]);
    expect(split.map((r) => [r.left?.text, r.right?.text])).toEqual([
      ["a", "a"],
      ["b", "B"],
      ["c", undefined],
      ["d", "d"],
      [undefined, "e"],
    ]);
  });

  it("keeps a hunk's read while it and those before it stay", () => {
    const a = { kind: "diff_hunk", old_start: 1, new_start: 1, lines: [[" ", "a"]] };
    const b = { kind: "diff_hunk", lines: [["+", "b"]] };
    const held = { nodes: [a, b], reads: readHunks([a, b]) };
    const c = { kind: "diff_hunk", lines: [["+", "c"]] };
    const next = readHunks([a, c], held);
    expect(next[0]).toBe(held.reads[0]);
    expect(next[1].lines[0]).toMatchObject({ text: "c", new: 2 });
  });

  it("lists a tree's files in the order given, junk left out", () => {
    const files = treeFiles([{ path: "crates/kit/src/ui.rs", status: "modified", add: 3, del: 1, node: "f:0" }, "junk", { path: "README.md", status: "added", add: 40 }]);
    expect(files).toEqual([
      { path: "crates/kit/src/ui.rs", status: "modified", add: 3, del: 1, node: "f:0" },
      { path: "README.md", status: "added", add: 40, del: 0 },
    ]);
  });

  it("words where a mark is, and keeps a range within 50 lines", () => {
    const node = { kind: "diff_hunk", mark: { item: "change c1 r2 · src/a.rs", labels: ["old 3", "new 4", "new 5", ""] } };
    expect(markOf(node)!.item).toBe("change c1 r2 · src/a.rs");
    expect(markWhere(node)).toBeUndefined();
    expect(markWhere(node, 1)).toBe("new 4");
    expect(markWhere(node, 0, 2)).toBe("old 3 to new 5");
    expect(markWhere(node, 3)).toBe("line 4");
    expect(markOf({ kind: "diff_hunk" })).toBeUndefined();
    expect(markPlace(node, "h", { kind: "diff_file", path: "src/a.rs" }, 1)).toBe("src/a.rs · new 4");
    expect(markPlace(node, "h", undefined)).toBe("change c1 r2 · src/a.rs · Whole file");
    expect(pickMark({ node: "h", line: 6 }, [], "h", 2, "extend")).toEqual({ place: { node: "h", line: 2, endLine: 6 } });
    expect(pickMark(undefined, [], "h", 4, "press")).toEqual({ place: { node: "h", line: 4 } });
    expect(pickMark({ node: "h", line: 0 }, [], "h", 90, "drag", 0)).toEqual({ place: { node: "h", line: 0, endLine: 50 } });
    expect(pickMark(undefined, [{ id: "d", node: "h", line: 4, note: "x" }], "h", 4, "press")).toEqual({ edit: "d" });
    expect(markNote("  fix it ")).toBe("fix it");
    expect(markNote(" ")).toBeUndefined();
  });

  it("sends page marks numbered in order, each with a note", () => {
    const drafts = [
      { id: "a", node: "h:1", line: 2, endLine: 4, note: " Read it from the config " },
      { id: "b", node: "f:1", note: "Split this file" },
    ];
    expect(pageMarksOf("p", "change-1", drafts)).toEqual([
      { number: 1, plugin: "p", page: "change-1", node: "h:1", line: 2, end_line: 4, note: "Read it from the config" },
      { number: 2, plugin: "p", page: "change-1", node: "f:1", note: "Split this file" },
    ]);
    expect(pageMarksProblem(drafts)).toBeUndefined();
    expect(pageMarksProblem([])).toBeDefined();
    expect(pageMarksProblem([{ ...drafts[1], note: " " }])).toBe("Write a note for mark 1");
    expect(pageMarksProblem([{ ...drafts[1], note: "x".repeat(1001) }])).toBeDefined();
    expect(keptPageMarks([{ id: "a", node: "n", line: 1, endLine: 3, note: "x" }, { node: "lost" }, "junk"])).toEqual([{ id: "a", node: "n", line: 1, endLine: 3, note: "x" }]);
  });

  it("adds a patch's new nodes to a big page without copying it through the kit", () => {
    const held = page({ top: { kind: "stack", children: ["f"] }, f: { kind: "diff_file", lazy: true, children: [] }, other: { kind: "text", text: "x" } });
    const next = applyPatch(held, { rev: 2, set: { f: { kind: "diff_file", children: ["h:0"] }, "h:0": { kind: "diff_hunk", lines: [["+", "a"]] } } });
    expect(next.nodes.f).toEqual({ kind: "diff_file", children: ["h:0"] });
    expect(next.nodes["h:0"].lines).toEqual([["+", "a"]]);
    expect(next.nodes.other).toBe(held.nodes.other);
    expect(next.nodes.top).toBe(held.nodes.top);
    // What the filter reads keeps only its fields, every key there.
    const thin = filtered(page({ a: { kind: "diff_hunk", lines: [["+", "x"]] }, l: { kind: "lane", count: "visible", children: ["a"], title: "L" }, r: { kind: "row", facets: { p: ["x"] }, search: ["s"], title: "R" } }));
    expect(thin.nodes).toEqual({ a: { kind: "diff_hunk" }, l: { kind: "lane", count: "visible", children: ["a"] }, r: { kind: "row", facets: { p: ["x"] }, search: ["s"] } });
  });

  it("draws a segmented node's selected option and the views it can open", () => {
    expect(readOf({ kind: "segmented" }).drawable).toBe(true);
    const options = segmentOptions({
      kind: "segmented",
      options: [
        { label: "Branch vs main", short: "Branch", selected: true },
        { label: "Commits", short: "Commits", count: 14, on: { page: "commits-c1" } },
        { label: "Later", on: { hologram: true } },
        { label: "Uncommitted", count: -1, on: { page: "work-c1" } },
        { count: 2, on: { page: "x" } },
      ],
    });
    expect(options).toEqual([
      { item: 0, label: "Branch vs main", short: "Branch", selected: true, title: "Branch vs main", narrow_title: "Branch" },
      { item: 1, label: "Commits", short: "Commits", count: 14, selected: false, on: { page: "commits-c1" }, title: "Commits 14", narrow_title: "Commits 14" },
      { item: 3, label: "Uncommitted", selected: false, on: { page: "work-c1" }, title: "Uncommitted", narrow_title: "Uncommitted" },
    ]);
  });

  it("draws a picker's selected option and the others it can open, each with its spans", () => {
    expect(readOf({ kind: "picker" }).drawable).toBe(true);
    const spans = [{ text: "3 commits", faint: true }, { text: "+38 −12", mono: true }, { time: 5, style: "age" }];
    const options = pickerOptions({
      kind: "picker",
      label: "Revision",
      options: [
        { label: "Revision 3 · latest", spans, selected: true, on: { page: "ignored" } },
        { label: "Revision 2", spans: [{ text: "2 commits" }, "junk", null], on: { page: "change-c1-r2" } },
        { label: "Revision 1.5", on: { hologram: true } },
        { label: "", on: { page: "x" } },
        { label: "Revision 1", on: { page: "change-c1-r1" } },
      ],
    });
    expect(options).toEqual([
      { item: 0, label: "Revision 3 · latest", spans, selected: true },
      { item: 1, label: "Revision 2", spans: [{ text: "2 commits" }], selected: false, on: { page: "change-c1-r2" } },
      { item: 4, label: "Revision 1", spans: [], selected: false, on: { page: "change-c1-r1" } },
    ]);
  });

  it("reads a file tree's parts as one list, each part once, in order", () => {
    const held = page({
      tree: { kind: "file_tree", entries: [{ path: "a/one.ts", status: "modified", add: 1, del: 0, node: "f:0" }], parts: ["tree:1", "tree:2", "tree:1", "missing", "other"] },
      "tree:1": { kind: "file_tree", entries: [{ path: "a/two.ts", status: "staged", add: 2, del: 1, node: "f:1" }] },
      "tree:2": { kind: "file_tree", entries: [{ path: "b/three.ts", status: "untracked", add: 3, del: 0, node: "f:2" }] },
      other: { kind: "text", entries: [{ path: "no.ts" }] },
    });
    expect(treeFiles(treeEntries(held, held.nodes.tree)).map((f) => [f.path, f.status])).toEqual([
      ["a/one.ts", "modified"],
      ["a/two.ts", "staged"],
      ["b/three.ts", "untracked"],
    ]);
    expect(treeEntries(held, { kind: "file_tree" })).toEqual([]);
  });

  it("knows a lazy file and the actions it can call, by index", () => {
    const file = { kind: "diff_file", lazy: true, actions: [{ label: "Load diff", on: { action: "load", args: { path: "a" } } }, { label: "Nope", on: { dance: 1 } }, { label: "Open", on: { page: "file-1" } }] };
    expect(isLazy(file)).toBe(true);
    expect(isLazy({ kind: "diff_file" })).toBe(false);
    expect(nodeActions(file)).toEqual([
      { label: "Load diff", on: { action: "load" }, item: 0, pressed: false },
      { label: "Open", on: { page: "file-1" }, item: 2, pressed: false },
    ]);
    expect(nodeActions(undefined)).toEqual([]);
  });

  it("reads a row's actions with their icon and accessible name, keeping their places", () => {
    const row = {
      kind: "row",
      title: "Fix the build",
      actions: [
        { label: "New agent", icon: { symbol: "plus" }, on: { navigate: { new_agent: { draft: "Fix it", project: "app" } } } },
        { label: "", on: { copy: "x" } },
        { label: "Copy link", aria: "Copy the link to PR #4", on: { copy: "https://git.example/me/app/pulls/4" } },
      ],
    };
    const actions = nodeActions(row);
    expect(actions.map((a) => [a.label, a.item])).toEqual([
      ["New agent", 0],
      ["Copy link", 2],
    ]);
    expect(actions[0].icon).toEqual({ symbol: "plus" });
    expect(actions[1].aria).toBe("Copy the link to PR #4");
    expect(actions[1].on).toEqual({ copy: "https://git.example/me/app/pulls/4" });
  });

  it("reads a page's chat and page links", () => {
    expect(chatOf(page({ top: { kind: "stack", chat: "42" } }))).toBe("42");
    expect(chatOf(page({ top: { kind: "stack" } }))).toBeUndefined();
    expect(pageLink("vendetta://page/diff/change%3Ac-7f3a")).toEqual({ plugin: "diff", page: "change:c-7f3a" });
    expect(pageLink("vendetta://page/diff")).toBeUndefined();
    expect(pageLink("vendetta://conversation/abc")).toBeUndefined();
  });
});

describe("team trees", () => {
  const card = (state: string, team?: string[]) => ({ kind: "agent", agent: { title: state, state }, ...(team ? { team } : {}) });
  const page: UiPage = {
    rev: 1,
    title: "Overview",
    root: "lane",
    nodes: {
      lane: { kind: "lane", children: ["agent:lead", "agent:solo"] },
      "agent:lead": card("team_working", ["team:lead:sub", "team:lead:docs", "gone"]),
      "agent:solo": card("idle"),
      "team:lead:sub": card("team_working", ["team:sub:ex", "team:sub:lead"]),
      "team:lead:docs": card("idle"),
      "team:sub:ex": card("running"),
      // A member that names its manager back: never drawn beneath itself.
      "team:sub:lead": { ...card("idle", ["team:lead:sub"]) },
    },
  };

  it("lists a card's members the page holds, and the kit counts its whole tree", () => {
    expect(teamOf(page, page.nodes["agent:lead"])).toEqual(["team:lead:sub", "team:lead:docs"]);
    const tree = layoutOf(page, { facets: {}, query: "" }, false).trees?.["agent:lead"];
    expect(tree).toEqual({ members: 4, working: 2, shown: true });
    expect(treeWords(tree!)).toBe("4 members · 2 working");
    expect(treeWords({ members: 1, working: 0, shown: true })).toBe("1 member");
  });

  it("walks the open trees depth first, by place", () => {
    const all = () => true;
    expect(withTrees(page, ["agent:lead", "agent:solo"], new Set(), all)).toEqual(["agent:lead", "agent:solo"]);
    const open = withTrees(page, ["agent:lead", "agent:solo"], new Set(["agent:lead", "team:lead:sub"]), all);
    expect(open).toEqual(["agent:lead", treePath("agent:lead", "team:lead:sub"), treePath(treePath("agent:lead", "team:lead:sub"), "team:sub:ex"), treePath(treePath("agent:lead", "team:lead:sub"), "team:sub:lead"), treePath("agent:lead", "team:lead:docs"), "agent:solo"]);
    expect(open.map(pathNode)).toEqual(["agent:lead", "team:lead:sub", "team:sub:ex", "team:sub:lead", "team:lead:docs", "agent:solo"]);
    expect(withTrees(page, ["agent:lead"], new Set(["agent:lead"]), (k) => k !== "team:lead:docs")).toEqual(["agent:lead", treePath("agent:lead", "team:lead:sub")]);
  });

  it("keeps only node keys as open trees", () => {
    expect([...keptTrees(["agent:lead", 3, null])]).toEqual(["agent:lead"]);
    expect(keptTrees("nope").size).toBe(0);
  });

  it("hands the kit each node's only", () => {
    const narrowed = filtered({ ...page, nodes: { x: { kind: "agent", only: { level: ["top"] }, agent: {} } } });
    expect(narrowed.nodes.x).toEqual({ kind: "agent", only: { level: ["top"] }, agent: {} });
  });
});

describe("page_preview", () => {
  it("names a page and its box, a phone's by default, and is drawn", () => {
    expect(readOf({ kind: "page_preview", page: "preview-vendetta-gym-log", aspect: 4 / 3 }).preview).toEqual({ page: "preview-vendetta-gym-log", aspect: 4 / 3 });
    expect(readOf({ kind: "page_preview", page: "p" }).preview?.aspect).toBeCloseTo(390 / 844);
    expect(readOf({ kind: "page_preview", page: "../x" }).preview).toBeUndefined();
    expect(readOf({ kind: "row", page: "p" }).preview).toBeUndefined();
    expect(readOf(undefined).preview).toBeUndefined();
    expect(readOf({ kind: "page_preview", page: "p" }).drawable).toBe(true);
  });
});

describe("page_view", () => {
  it("is a route the client follows, by a page's name", () => {
    expect(readOf({ kind: "button", on: { navigate: { page_view: { page: "gym-log-3f9a1c" } } } }).on).toEqual({ navigate: { page_view: { page: "gym-log-3f9a1c" } } });
    expect(pageViewOf({ page_view: { page: "gym-log-preview", preview: true } })).toEqual({ page: "gym-log-preview", preview: true });
    expect(pageViewOf({ page_view: { page: "../x" } })).toBeUndefined();
  });

  it("names an app's instance where a held page opens it, from a node or a row's action", () => {
    const held: UiPage = {
      rev: 1,
      title: "Apps",
      root: "r",
      nodes: {
        a: { kind: "row", on: { navigate: { page_view: { page: "gym-log-3f9a1c" } } } },
        b: { kind: "row", actions: [{ label: "Open", on: { navigate: { page_view: { page: "checklist-1" } } } }] },
      },
    };
    expect(opensPageView(held, "gym-log-3f9a1c")).toBe(true);
    expect(opensPageView(held, "checklist-1")).toBe(true);
    expect(opensPageView(held, "2026-10-31-training-log")).toBe(false);
  });

  it("words Save as app's draft", () => {
    expect(saveAsAppDraft("Training log", "2026-10-31-training-log")).toBe(
      'Save the page "Training log" (2026-10-31-training-log) as an app in my marketplace: run "vendetta apps add --from-page 2026-10-31-training-log", fill its agent notes, and check it.',
    );
  });
});
