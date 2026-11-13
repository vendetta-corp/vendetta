// The canvas and terminal screens, as `agents canvas` and `agents screens` return them.

import { createHash } from "node:crypto";
import { type J, minute, now } from "./base";
import { chatless, details, endedPeeks, groups, machineOf, machines, messages, outsideTmux, parents, providers, schedules, topics } from "./world";
import { historyEntries, peekOf } from "./agents";

// MARK: The canvas

/** The Master's project: its frame is the top of the board's tree. */
const MASTER_PROJECT = "hub";
/** Notes are 80 columns by 6 rows. */
const NOTE_H = 6;

/** A note for each schedule that started a window on the board, in that window's project; its windows' parent is its key. */
function scheduleNotes(windows: J[]): J[] {
  const keys = new Set<string>(windows.map((w) => w.parent).filter((key) => typeof key === "string" && key.startsWith("note:")));
  return [...keys].map((key) => {
    const [, id, project] = key.split(":");
    const record = schedules.find((r) => r.schedule.id === id);
    return { key, kind: "schedule", id, title: id, detail: record ? String(record.schedule.prompt).split("\n")[0] : "This schedule was removed.", project, state: "note", note: true, rows: NOTE_H };
  });
}
/** Windows are 80 columns wide and 24 rows tall unless the reading client draws them otherwise; a frame keeps 2 columns each side of its windows, 3 rows above for its header, and 1 below. */
const WIN_W = 80;
const WIN_H = 24;
const PAD = { left: 2, right: 2, top: 3, bottom: 1 };
/** Windows in a frame are 4 columns and 3 rows apart, up to three windows wide to a row. */
const GAP_X = 4;
const GAP_Y = 3;
const ROW_WINDOWS = 3;
/** A frame's children are 16 columns apart, 10 rows below it. */
const FRAME_GAP_X = 16;
const FRAME_GAP_Y = 10;
/** The order projects take colors in: the first that no other live project has, or else the least used. */
const COLOR_ORDER = [0, 6, 3, 9, 1, 7, 4, 10, 2, 8, 5, 11];
/** Each project's color, kept once given, as the worker keeps them. */
export let colors: Record<string, number> = {};
/** Shared projects' colours, by person and project, as the worker keeps them apart from the owner's own. */
let sharedColors: Record<string, { project: string; person: string; color: number }> = {};
/** Gives a project its colour: the owner's own, or with `person` another person's shared one. */
export function setColor(project: string, color: number, person?: string) {
  if (person) sharedColors[`${person}/${project}`] = { project, person, color };
  else colors[project] = color;
}
/** Forgets every project's colour, as a reset does. */
export function clearColors() {
  colors = {};
  sharedColors = {};
}
/** The owner's drags, as offsets from the layout: a project's, which all its windows share, and each window's own. */
let projectOffsets: Record<string, { x: number; y: number }> = {};
let windowOffsets: Record<string, { x: number; y: number }> = {};
/** When each window and project was last dragged: those dragged last move last to clear the others. */
let dragged: Record<string, number> = {};
let drags = 0;
/** Frames keep 4 columns and 2 rows apart. */
const FRAME_CLEAR_X = 4;
const FRAME_CLEAR_Y = 2;

/** The rows the reading client draws windows at: 8 to 400 each, at most 500; the rest are 24. */
function heightsOf(sizes: unknown): Map<string, number> {
  const heights = new Map<string, number>();
  if (!Array.isArray(sizes)) return heights;
  for (const size of sizes.slice(0, 500)) if (typeof size?.key === "string" && Number.isInteger(size.h)) heights.set(size.key, Math.min(400, Math.max(8, size.h)));
  return heights;
}

/**
 * Ended conversations on the board: every one that started a live window, and
 * those that started them, so each chain is whole; with `all`, every one in
 * history too.
 */
function endedWindows(live: J[], all: boolean): J[] {
  const entries = historyEntries().filter((e) => e.state === "exited");
  const shown = new Set(live.map((w) => w.key));
  const wanted = new Set<string>();
  let up = live.map((w) => w.parent).filter(Boolean);
  while (up.length) {
    const next: string[] = [];
    for (const key of up) {
      if (shown.has(key) || wanted.has(key) || !entries.some((e) => e.conversation_key === key)) continue;
      wanted.add(key);
      if (parents[key]) next.push(parents[key]);
    }
    up = next;
  }
  if (all) for (const e of entries) wanted.add(e.conversation_key);
  return entries
    .filter((e) => wanted.has(e.conversation_key))
    .map((e) => ({
      key: e.conversation_key,
      title: e.title,
      provider: e.provider,
      project: e.project,
      state: "exited",
      detail: "",
      updated_ms: e.updated_ms,
      ...(e.topic && { topic: e.topic }),
      conversation_key: e.conversation_key,
      terminal: false,
      exited: true,
      ...(endedPeeks[e.conversation_key] && { peek: endedPeeks[e.conversation_key] }),
      ...(parents[e.conversation_key] && { parent: parents[e.conversation_key] }),
    }));
}

export function canvasWindows(exited = false): J[] {
  const entries = historyEntries();
  const live = Object.values(topics).filter((t) => t.state !== "exited" && !t.offBoard);
  const windows = live.map((t) => {
    const entry = entries.find((e) => e.topic === t.id);
    const key = t.master ? "k-master" : (entry?.conversation_key ?? `k-${t.id}`);
    const peek = peekOf({ topic: t.id, state: t.state });
    const window: J = {
      key,
      title: t.master ? "Master" : t.title,
      provider: providers[t.id] ?? entry?.provider ?? "claude",
      project: t.master ? MASTER_PROJECT : (groups.find((g) => g.id === t.group)?.name ?? ""),
      state: t.state,
      detail: details[t.state] ?? "",
      updated_ms: entry?.updated_ms ?? now,
      topic: t.id,
      conversation_key: key,
      // A machine agent has no host pane: its screen shows while its machine runs.
      terminal: machines[t.id] ? machines[t.id].state === "running" : !outsideTmux.has(t.id),
      ...machineOf(t.id),
      peek: peek.length
        ? peek
        : [
            { owner: true, response: false, text: "Export the product photos at 2x for the shop.", ts_ms: now - 490 * minute },
            { owner: false, response: false, text: "Exported five photos at 1800 px and a products.csv with their SKUs.", ts_ms: now - 470 * minute },
          ],
    };
    if (parents[key]) window.parent = parents[key];
    return window;
  });
  const shown = [...windows, ...chatless.map((w) => ({ ...w, parent: parents[w.key] }))];
  return [...shown, ...endedWindows(shown, exited)];
}

function frameOf(project: string, windows: J[]): J {
  const urgency = (s: string) => (s === "question" || s === "approval" ? 0 : s === "running" || s === "starting" ? 1 : s === "idle" ? 2 : 3);
  const best = Math.min(3, ...windows.filter((w) => !w.note).map((w) => urgency(w.state)));
  const left = Math.min(...windows.map((w) => w.x));
  const top = Math.min(...windows.map((w) => w.y));
  const right = Math.max(...windows.map((w) => w.x + w.w));
  const bottom = Math.max(...windows.map((w) => w.y + w.h));
  return { project, state: ["attention", "running", "ready", "unknown"][best], x: left - PAD.left, y: top - PAD.top, w: right - left + PAD.left + PAD.right, h: bottom - top + PAD.top + PAD.bottom };
}

const byName = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
/** Windows by title, the Master first. */
const windowOrder = (a: J, b: J) => Number(b.key === "k-master") - Number(a.key === "k-master") || byName(a.title, b.title);

/** Where windows sit, relative to the top left of what holds them, and how much room they take, in cells. */
type Block = { w: number; h: number; at: Record<string, { x: number; y: number }> };

/** A window over the windows its agent launched in its project, centered over them, and theirs under them in turn. */
function branch(window: J, children: Map<string, J[]>, heights: Map<string, number>): Block {
  const tall = window.rows ?? heights.get(window.key) ?? WIN_H;
  const kids = (children.get(window.key) ?? []).map((child) => branch(child, children, heights));
  if (!kids.length) return { w: WIN_W, h: tall, at: { [window.key]: { x: 0, y: 0 } } };
  const width = kids.reduce((n, k) => n + k.w, 0) + GAP_X * (kids.length - 1);
  const at: Block["at"] = { [window.key]: { x: (width - WIN_W) / 2, y: 0 } };
  let x = 0;
  for (const kid of kids) {
    for (const [key, p] of Object.entries(kid.at)) at[key] = { x: x + p.x, y: tall + GAP_Y + p.y };
    x += kid.w + GAP_X;
  }
  return { w: width, h: tall + GAP_Y + Math.max(...kids.map((k) => k.h)), at };
}

/** A project's windows: its agents' branches side by side, by title with the Master first, up to three windows wide to a row. */
function frameBlock(members: J[], heights: Map<string, number>): Block {
  const keys = new Set(members.map((w) => w.key));
  const children = new Map<string, J[]>();
  const roots: J[] = [];
  for (const w of [...members].sort(windowOrder)) {
    if (w.parent && w.parent !== w.key && keys.has(w.parent)) children.set(w.parent, [...(children.get(w.parent) ?? []), w]);
    else roots.push(w);
  }
  const at: Block["at"] = {};
  let [x, y, row, used, width] = [0, 0, 0, 0, 0];
  for (const root of roots) {
    const b = branch(root, children, heights);
    const wide = (b.w + GAP_X) / (WIN_W + GAP_X);
    if (used && used + wide > ROW_WINDOWS) {
      [x, y, row, used] = [0, y + row + GAP_Y, 0, 0];
    }
    for (const [key, p] of Object.entries(b.at)) at[key] = { x: x + p.x, y: y + p.y };
    x += b.w + GAP_X;
    used += wide;
    row = Math.max(row, b.h);
    width = Math.max(width, x - GAP_X);
  }
  return { w: width, h: y + row, at };
}

/**
 * The board as a tree: the Master's project on top, every other project in
 * one row under it by name, 16 columns apart and 10 rows down, the row
 * centered under it. Where windows are before the owner's drags.
 */
function layout(windows: J[], heights: Map<string, number>): Record<string, { x: number; y: number }> {
  const projects = [...new Set(windows.map((w) => w.project))];
  const blocks = new Map(projects.map((p) => [p, frameBlock(windows.filter((w) => w.project === p), heights)]));
  const size = (p: string) => ({ w: blocks.get(p)!.w + PAD.left + PAD.right, h: blocks.get(p)!.h + PAD.top + PAD.bottom });
  const top = blocks.has(MASTER_PROJECT) ? size(MASTER_PROJECT) : { w: 0, h: -FRAME_GAP_Y };
  const row = projects.filter((p) => p !== MASTER_PROJECT).sort(byName);
  const rowWidth = row.reduce((n, p) => n + size(p).w, 0) + FRAME_GAP_X * Math.max(0, row.length - 1);
  const middle = Math.max(top.w, rowWidth) / 2;
  const frames: Record<string, { x: number; y: number }> = {};
  if (blocks.has(MASTER_PROJECT)) frames[MASTER_PROJECT] = { x: middle - top.w / 2, y: 0 };
  let x = middle - rowWidth / 2;
  for (const p of row) {
    frames[p] = { x, y: top.h + FRAME_GAP_Y };
    x += size(p).w + FRAME_GAP_X;
  }
  const placed: Record<string, { x: number; y: number }> = {};
  for (const [p, block] of blocks) for (const [key, at] of Object.entries(block.at)) placed[key] = { x: frames[p].x + PAD.left + at.x, y: frames[p].y + PAD.top + at.y };
  return placed;
}

type Box = { x: number; y: number; w: number; h: number };

/** The least move that keeps `box` this far clear of `other`, or none when it already is. */
function clearOf(box: Box, other: Box, gapX: number, gapY: number): { x: number; y: number } | undefined {
  if (box.x >= other.x + other.w + gapX || other.x >= box.x + box.w + gapX || box.y >= other.y + other.h + gapY || other.y >= box.y + box.h + gapY) return undefined;
  const options = [
    { x: other.x + other.w + gapX - box.x, y: 0 },
    { x: other.x - gapX - box.w - box.x, y: 0 },
    { x: 0, y: other.y + other.h + gapY - box.y },
    { x: 0, y: other.y - gapY - box.h - box.y },
  ];
  return options.reduce((a, b) => (Math.abs(b.x) + Math.abs(b.y) < Math.abs(a.x) + Math.abs(a.y) ? b : a));
}

/** Each box in turn moves the least it can to clear those before it; how far each moved. */
function settle(boxes: Box[], gapX: number, gapY: number): { x: number; y: number }[] {
  const placed: Box[] = [];
  return boxes.map((box) => {
    let at = { ...box };
    for (let tries = 0; tries < 100; tries++) {
      const away = placed.map((other) => clearOf(at, other, gapX, gapY)).find(Boolean);
      if (!away) break;
      at = { ...at, x: at.x + away.x, y: at.y + away.y };
    }
    // Still among others: below them all.
    if (placed.some((other) => clearOf(at, other, gapX, gapY))) at = { ...at, y: Math.max(...placed.map((other) => other.y + other.h)) + gapY };
    placed.push(at);
    return { x: at.x - box.x, y: at.y - box.y };
  });
}

/** Never dragged first, in place; then by when they were last dragged. */
const byDrag = (a: string, b: string) => (dragged[a] ?? 0) - (dragged[b] ?? 0);

/**
 * Every window where it shows: its place in the layout at the client's
 * heights, moved by the owner's drags, and moved the least it can so no two
 * windows of a project and no two frames ever overlap.
 */
function board(windows: J[], heights: Map<string, number>): J[] {
  const base = layout(windows, heights);
  const shown = windows.map((w) => ({ ...w, ...placedAt(w, base), h: w.rows ?? heights.get(w.key) ?? WIN_H }));
  const projects = [...new Set(shown.map((w) => w.project))].sort((a, b) => Number(b === MASTER_PROJECT) - Number(a === MASTER_PROJECT) || byName(a, b));
  for (const project of projects) {
    const members = shown.filter((w) => w.project === project).sort((a, b) => byDrag(a.key, b.key));
    settle(members, GAP_X, GAP_Y).forEach((d, i) => {
      members[i].x += d.x;
      members[i].y += d.y;
    });
  }
  const order = [...projects].sort((a, b) => byDrag(`project:${a}`, `project:${b}`));
  settle(
    order.map((p) => frameOf(p, shown.filter((w) => w.project === p))),
    FRAME_CLEAR_X,
    FRAME_CLEAR_Y,
  ).forEach((d, i) => {
    for (const w of shown) if (w.project === order[i]) Object.assign(w, { x: w.x + d.x, y: w.y + d.y });
  });
  return shown;
}

/** Gives each new project the first color in the order that no other live project has, or else the least used. */
function colorProjects(projects: string[]) {
  for (const p of projects) {
    if (colors[p] !== undefined) continue;
    const used = projects.filter((o) => o !== p && colors[o] !== undefined).map((o) => colors[o]);
    const count = (c: number) => used.filter((u) => u === c).length;
    colors[p] = COLOR_ORDER.find((c) => !count(c)) ?? COLOR_ORDER.reduce((a, b) => (count(b) < count(a) ? b : a));
  }
}

/** Where a window is: its place in the layout, moved by its project's and its own drags. */
function placedAt(w: J, base: Record<string, { x: number; y: number }>) {
  const project = projectOffsets[w.project] ?? { x: 0, y: 0 };
  const own = windowOffsets[w.key] ?? { x: 0, y: 0 };
  return { x: base[w.key].x + project.x + own.x, y: base[w.key].y + project.y + own.y, w: WIN_W };
}

/**
 * As the worker, on the board the client saw with these sizes: a move of every
 * window of a project by the same amount is the project's; others are each
 * window's own.
 */
export function move(moves: { key: string; x: number; y: number }[], args: J) {
  const onBoard = canvasWindows(args?.exited === true);
  const windows = [...onBoard, ...scheduleNotes(onBoard)];
  const shown = new Map(board(windows, heightsOf(args?.sizes)).map((w) => [w.key, w]));
  const live = moves.filter((m) => shown.has(m.key));
  const projects = new Set(live.map((m) => shown.get(m.key)!.project));
  for (const project of projects) {
    const members = windows.filter((w) => w.project === project);
    const mine = live.filter((m) => shown.get(m.key)!.project === project);
    const deltas = mine.map((m) => ({ x: m.x - shown.get(m.key)!.x, y: m.y - shown.get(m.key)!.y }));
    if (mine.length === members.length && new Set(mine.map((m) => m.key)).size === members.length && deltas.every((d) => d.x === deltas[0].x && d.y === deltas[0].y)) {
      const was = projectOffsets[project] ?? { x: 0, y: 0 };
      projectOffsets[project] = { x: was.x + deltas[0].x, y: was.y + deltas[0].y };
      dragged[`project:${project}`] = ++drags;
      continue;
    }
    mine.forEach((m, i) => {
      const own = windowOffsets[m.key] ?? { x: 0, y: 0 };
      windowOffsets[m.key] = { x: own.x + deltas[i].x, y: own.y + deltas[i].y };
      dragged[m.key] = ++drags;
    });
  }
}

/** As the worker's tidy: the board is its tree again. */
export function tidy() {
  projectOffsets = {};
  windowOffsets = {};
  dragged = {};
}

export function canvas(args?: J): J {
  const live = canvasWindows(args?.exited === true);
  const items = board([...live, ...scheduleNotes(live)], heightsOf(args?.sizes));
  const shown = items.filter((w) => !w.note);
  const projects = [...new Set(shown.map((w) => w.project))].sort((a, b) => Number(b === MASTER_PROJECT) - Number(a === MASTER_PROJECT) || byName(a, b));
  colorProjects(projects);
  return {
    as_of_ms: Date.now(),
    windows: shown,
    // A frame holds its notes too.
    frames: projects.map((p) => ({ ...frameOf(p, items.filter((w) => w.project === p)), color: colors[p], ...(p !== MASTER_PROJECT && { parent: MASTER_PROJECT }) })),
    notes: items.filter((w) => w.note).map(({ key, kind, id, title, detail, project, x, y, w, h }) => ({ key, kind, id, title, detail, project, x, y, w, h })),
    // Every kept colour, live or not.
    colors: [...Object.entries(colors).map(([project, color]) => ({ project, color })), ...Object.values(sharedColors)],
  };
}

// MARK: Terminal screens

/** A run: text with its style. */
type Run = { t: string; fg?: string; bg?: string; b?: boolean; d?: boolean; i?: boolean; u?: boolean; v?: boolean };
const run = (t: string, style: Omit<Run, "t"> = {}): Run => ({ t, ...style });
/** Lines a test added to a chat's screen, newest last. */
export const screenExtra: Record<string, string[]> = {};
const screenSince = Date.now();
const CLAUDE = "#d77757";
const SPINNER = ["·", "✢", "✳", "✶", "✻", "✽"];
const STEPS = [
  ["Read", "web/src/kit/canvas.ts"],
  ["Edit", "web/src/ui/Canvas.tsx"],
  ["Bash", "bun run test"],
  ["Grep", "useChatActions in web/src"],
  ["Read", "docs/app-protocol.md"],
  ["Edit", "web/src/styles/app.css"],
];

function wrap(text: string, width: number): string[] {
  const out: string[] = [];
  for (const paragraph of text.split("\n")) {
    let line = "";
    for (const word of paragraph.split(/\s+/)) {
      if (line && line.length + 1 + word.length > width) {
        out.push(line);
        line = word;
      } else line = line ? `${line} ${word}` : word;
    }
    out.push(line);
  }
  return out;
}

/** The chat's last prompt and reply as plain lines. */
function lastExchange(topic: string): { prompt: string; reply: string } {
  const said = messages.filter((m) => m.topic === topic && m.kind !== "status");
  const prompt = [...said].reverse().find((m) => m.from === "owner");
  const reply = [...said].reverse().find((m) => m.from === "agent" && (m.text || m.responses));
  const plain = (m?: J) => (m ? String(m.responses?.at(-1) ?? m.transcript ?? m.text ?? "").replace(/[*`#>|]/g, "").replace(/\n+/g, " ").trim() : "");
  return { prompt: plain(prompt).slice(0, 140) || "Have a look at the open issues.", reply: plain(reply).slice(0, 220) || "Ready when you are." };
}

function claudeScreen(t: J, cols: number, rows: number, tick: number): Run[][] {
  const { prompt, reply } = lastExchange(t.id);
  const lines: Run[][] = [];
  lines.push([run("> ", { fg: "8", b: true }), run(prompt.slice(0, cols - 4), { fg: "8" })], []);
  wrap(reply, cols - 4).slice(0, 4).forEach((text, i) => lines.push([run(i ? "  " : "⏺ "), run(text)]));
  lines.push([]);
  lines.push([run("⏺ ", { fg: "2" }), run("Bash", { b: true }), run("(bun run test)")], [run("  ⎿  ", { d: true }), run("170 passed", { fg: "2" }), run(", 0 failed", { d: true })], []);
  lines.push([run("⏺ ", { fg: "2" }), run("Update", { b: true }), run("(web/src/ui/Canvas.tsx)")]);
  lines.push([run("  ⎿  Updated web/src/ui/Canvas.tsx with 2 additions and 1 removal", { d: true })]);
  lines.push([run("      41 ", { d: true }), run("-  const zoom = 1;".padEnd(cols - 12), { bg: "#5a1f27" })]);
  lines.push([run("      41 ", { d: true }), run("+  const zoom = fit(bounds, viewport).zoom;".padEnd(cols - 12), { bg: "#1d4a2c" })]);
  lines.push([run("      42 ", { d: true }), run("+  const view = useView(zoom);".padEnd(cols - 12), { bg: "#1d4a2c" })]);
  if (t.state === "running") {
    const steps = Math.floor(tick / 4);
    for (let i = Math.max(0, steps - 3); i < steps; i++) {
      const [name, arg] = STEPS[i % STEPS.length];
      lines.push([], [run("⏺ ", { fg: "2" }), run(name, { b: true }), run(`(${arg})`)]);
    }
  }
  for (const extra of screenExtra[t.id] ?? []) lines.push([], [run("⏺ "), run(extra)]);
  lines.push([]);
  if (t.state === "running" || t.state === "starting") {
    lines.push([run(`${SPINNER[tick % SPINNER.length]} `, { fg: CLAUDE }), run(t.state === "starting" ? "Starting… " : "Pondering… ", { fg: CLAUDE, b: true }), run(`(${tick}s · ↑ ${(1.2 + tick / 10).toFixed(1)}k tokens · esc to interrupt)`, { d: true })], []);
  }
  const inner = cols - 2;
  lines.push([run(`╭${"─".repeat(inner)}╮`, { fg: "8" })]);
  lines.push([run("│ ", { fg: "8" }), run(">", { b: true }), run(" ".repeat(inner - 2)), run("│", { fg: "8" })]);
  lines.push([run(`╰${"─".repeat(inner)}╯`, { fg: "8" })]);
  lines.push([run("  ⏵⏵ accept edits on", { fg: "13" }), run(" (shift+tab to cycle)", { d: true })]);
  return lines;
}

function codexScreen(t: J, cols: number, _rows: number, tick: number): Run[][] {
  const { prompt, reply } = lastExchange(t.id);
  const lines: Run[][] = [];
  lines.push([run("› ", { fg: "6", b: true }), run(prompt.slice(0, cols - 4), { b: true })], []);
  wrap(reply, cols - 4).slice(0, 3).forEach((text, i) => lines.push([run(i ? "  " : "• ", { d: true }), run(text)]));
  lines.push([], [run("• ", { fg: "2" }), run("Ran", { b: true }), run(" git diff --stat")]);
  lines.push([run("  └ ", { d: true }), run("3 files changed, "), run("41 insertions(+)", { fg: "2" }), run(", "), run("12 deletions(-)", { fg: "1" })]);
  for (const extra of screenExtra[t.id] ?? []) lines.push([], [run("• "), run(extra)]);
  lines.push([]);
  if (t.state === "question") {
    lines.push([run("  Question 1 of 1", { fg: "6", b: true })]);
    lines.push([run("  Where should the HUD anchor?", { b: true })]);
    lines.push([run("  › 1. Top right ", { fg: "6", b: true }), run("(recommended)", { fg: "6", i: true })]);
    lines.push([run("    2. Bottom right")], [run("    3. Follow the focused pane")]);
    lines.push([run("  Press enter to confirm or esc to cancel", { d: true })], []);
  } else if (t.state === "running") {
    lines.push([run(`${["◦", "•"][tick % 2]} `), run("Working", { b: true }), run(` (${tick}s • esc to interrupt)`, { d: true })], []);
  }
  lines.push([run("› ", { b: true }), run("Ask Codex to do anything", { d: true })], []);
  lines.push([run("  gpt-5.5-codex high · 68% context left · ~/projects/muxscope", { d: true })]);
  return lines;
}

function ompScreen(t: J, cols: number, _rows: number, tick: number): Run[][] {
  const { prompt, reply } = lastExchange(t.id);
  const lines: Run[][] = [];
  lines.push([run(" omp ", { fg: "5", v: true, b: true }), run(` ${t.title} · Sonnet 5`, { fg: "5" })], []);
  lines.push([run("you ", { fg: "4", b: true }), run(prompt.slice(0, cols - 6))], []);
  wrap(reply, cols - 2).slice(0, 4).forEach((text) => lines.push([run(text)]));
  for (const extra of screenExtra[t.id] ?? []) lines.push([], [run(extra)]);
  lines.push([]);
  if (t.state === "approval") {
    lines.push([run(" ⚠ Approval required ", { fg: "3", b: true })]);
    lines.push([run("   bash: ", { d: true }), run("git push origin main", { fg: "#e8a87c" })], []);
    lines.push([run("   "), run(" Allow once ", { v: true }), run("  Always  ", { d: true }), run("  Deny  ", { fg: "1" })]);
  } else if (t.state === "starting") {
    lines.push([run(`${SPINNER[tick % SPINNER.length]} Restoring the conversation…`, { fg: "5", i: true })]);
  }
  lines.push([], [run("─".repeat(cols), { d: true })], [run("❯ ", { fg: "5", b: true })]);
  lines.push([run(` ${t.state} `, { v: true, fg: t.state === "approval" ? "3" : "8" }), run(" ctx 18% · $1.23 ".padStart(cols - t.state.length - 2), { d: true })]);
  return lines;
}

/** The screen a fixture agent's terminal shows now: running agents tick each second and add a step every few. */
function screenOf(t: J): { cols: number; rows: number; lines: Run[][] } {
  const provider = providers[t.id] ?? "claude";
  const cols = t.master ? 100 : t.id === "t1" ? 132 : 80;
  const rows = t.id === "t1" ? 40 : t.master ? 30 : 24;
  const tick = Math.floor((Date.now() - screenSince) / 1000);
  const draw = provider === "codex" ? codexScreen : provider === "omp" ? ompScreen : claudeScreen;
  const lines = draw(t, cols, rows, tick).slice(-rows);
  while (lines.length < rows) lines.unshift([]);
  return { cols, rows, lines };
}

/** `screens`: each chat's screen, without lines while its hash is unchanged. */
export function screens(list: J[]): J {
  return {
    screens: list.slice(0, 24).map(({ topic, hash }) => {
      const t = topics[topic];
      if (!t || t.state === "exited") return { topic, unavailable: "not_live" };
      if (outsideTmux.has(topic)) return { topic, unavailable: "no_terminal" };
      const screen = screenOf(t);
      const now = createHash("sha256").update(JSON.stringify(screen)).digest("hex").slice(0, 16);
      return now === hash ? { topic, hash: now } : { topic, hash: now, ...screen };
    }),
  };
}
