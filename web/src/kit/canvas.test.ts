import { describe, expect, test } from "vitest";
import {
  CELL_H,
  CELL_W,
  LAYOUT_WAIT_MS,
  type Canvas,
  type CanvasFrame,
  type CanvasNote,
  type CanvasWindow,
  MAX_ZOOM,
  MIN_ZOOM,
  NO_MOVES,
  PROJECT_COLORS,
  PROJECT_COLOR_NAMES,
  PROJECT_CONTRAST,
  PROJECT_TONES,
  anchorMoved,
  boardArgs,
  bounds,
  canvasMode,
  cellDelta,
  chatRows,
  chatWindows,
  change,
  dotSpacing,
  edgeRoute,
  edges,
  fit,
  frameAround,
  frameState,
  fromMap,
  glance,
  hslHex,
  laidOut,
  mapScale,
  movable,
  panWith,
  parseCanvas,
  pixels,
  pollOrder,
  projectColor,
  projectHue,
  record,
  redo,
  relaidOut,
  sameSizes,
  sizesToSend,
  toBoard,
  toScreen,
  treeLines,
  treeRoute,
  undo,
  visible,
  withMoves,
  zoomAt,
} from "./canvas";
import type { Message } from "./models";
import { PALETTES, contrast, fontFor, hexColor, mix, paletteColor, parseScreens, runStyle } from "./screen";

const win = (key: string, project: string, x: number, y: number, extra: Partial<CanvasWindow> = {}): CanvasWindow => ({
  key,
  title: key,
  provider: "claude",
  project,
  state: "idle",
  detail: "",
  updated_ms: 0,
  topic: `t-${key}`,
  conversation_key: key,
  x,
  y,
  w: 80,
  h: 24,
  terminal: true,
  kept: false,
  ephemeral: false,
  ...extra,
});

function board(windows: CanvasWindow[], tree: Record<string, { color: number; parent?: string }> = {}): Canvas {
  const projects = [...new Set(windows.map((w) => w.project))];
  return { as_of_ms: 1, windows, frames: projects.map((p) => frameAround(p, windows.filter((w) => w.project === p), tree[p])!) };
}

describe("frames", () => {
  test("a frame is its windows' bounds with 2 columns each side, 3 rows above, and 1 below", () => {
    const frame = frameAround("muxscope", [win("a", "muxscope", 10, 20), win("b", "muxscope", 94, 20)]);
    expect(frame).toEqual({ project: "muxscope", state: "ready", color: 0, x: 8, y: 17, w: 168, h: 28 });
    expect(frameAround("muxscope", [win("a", "muxscope", 10, 20)], { color: 7, parent: "hub" })).toMatchObject({ color: 7, parent: "hub" });
  });

  test("takes its most urgent window's state", () => {
    expect(frameState(["idle", "running", "question"])).toBe("attention");
    expect(frameState(["idle", "approval"])).toBe("attention");
    expect(frameState(["idle", "starting"])).toBe("running");
    expect(frameState(["idle", "unknown"])).toBe("ready");
    expect(frameState(["unknown", "exited"])).toBe("unknown");
    expect(frameState([])).toBe("unknown");
  });

  test("moving a window grows its frame and leaves other projects' frames alone", () => {
    const canvas = board([win("a", "muxscope", 2, 3), win("b", "muxscope", 86, 3), win("c", "shop", 200, 3)]);
    const moved = withMoves(canvas, new Map([["b", { x: 86, y: 40 }]]));
    expect(moved.windows.find((w) => w.key === "b")).toMatchObject({ x: 86, y: 40 });
    expect(moved.frames.find((f) => f.project === "muxscope")).toMatchObject({ x: 0, y: 0, w: 168, h: 65 });
    expect(moved.frames.find((f) => f.project === "shop")).toBe(canvas.frames.find((f) => f.project === "shop"));
    // The original is untouched, and no move is no change.
    expect(canvas.windows.find((w) => w.key === "b")).toMatchObject({ y: 3 });
    expect(withMoves(canvas, new Map())).toBe(canvas);
    expect(withMoves(canvas, new Map([["b", { x: 86, y: 3 }]]))).toBe(canvas);
  });

  test("moving a whole frame moves it by the same amount, in its color and under its parent", () => {
    const canvas = board([win("a", "muxscope", 2, 3), win("b", "muxscope", 86, 3)], { muxscope: { color: 9, parent: "hub" } });
    const moved = withMoves(canvas, new Map(canvas.windows.map((w) => [w.key, { x: w.x + 10, y: w.y + 5 }])));
    expect(moved.frames[0]).toEqual({ project: "muxscope", state: "ready", color: 9, parent: "hub", x: 10, y: 5, w: canvas.frames[0].w, h: canvas.frames[0].h });
  });

  test("reads a canvas, leaving out windows it cannot place", () => {
    const canvas = parseCanvas({
      as_of_ms: 5,
      windows: [
        { key: "k1", title: "One", provider: "codex", project: "p", state: "question", detail: "", updated_ms: 1, conversation_key: "k1", x: 0, y: 3, w: 80, h: 24, terminal: false, peek: [{ owner: true, response: false, text: "hi", ts_ms: 1 }] },
        { key: "k2", x: "no", y: 0, w: 80, h: 24 },
        { title: "no key", x: 0, y: 0, w: 80, h: 24 },
        { key: "k3", title: "Ended", provider: "claude", project: "p", state: "exited", detail: "", updated_ms: 1, conversation_key: "k3", x: 0, y: 40, w: 80, h: 24, terminal: false, exited: true },
      ],
      frames: [
        { project: "p", state: "attention", color: 4, parent: "hub", x: -2, y: 0, w: 84, h: 28 },
        { project: "hub", state: "ready", color: 0, x: 0, y: -40, w: 84, h: 28 },
        { project: "odd", state: "ready", color: 13, x: 0, y: 40, w: 84, h: 28 },
        { project: "none", state: "ready", color: "red", x: 0, y: 80, w: 84, h: 28 },
      ],
    });
    expect(canvas?.windows.map((w) => w.key)).toEqual(["k1", "k3"]);
    expect(canvas?.windows[1]).toMatchObject({ exited: true, state: "exited" });
    expect(canvas?.windows[0]).toMatchObject({ terminal: false, topic: undefined, parent: undefined, peek: [{ owner: true, text: "hi" }] });
    expect(canvas?.windows[0]).not.toHaveProperty("exited");
    expect(canvas?.frames[0]).toEqual({ project: "p", state: "attention", color: 4, parent: "hub", x: -2, y: 0, w: 84, h: 28 });
    // The Master's frame has no parent; a color outside 0 to 11 wraps, and one that is not a whole number is the first.
    expect(canvas?.frames[1]).not.toHaveProperty("parent");
    expect(canvas?.frames.slice(2).map((f) => f.color)).toEqual([1, 0]);
    expect(parseCanvas({ windows: [] })).toBeUndefined();
  });
});

describe("notes", () => {
  const note = (key: string, project: string, x: number, y: number): CanvasNote => ({ key, kind: "schedule", id: key.split(":")[1], title: key.split(":")[1], detail: "Check the cluster.", project, x, y, w: 80, h: 6 });

  test("reads a schedule's note, leaving out those it cannot place or does not know", () => {
    const canvas = parseCanvas({
      windows: [],
      frames: [],
      notes: [
        { key: "note:daily:p", kind: "schedule", id: "daily", title: "daily", detail: "Check the cluster.", project: "p", x: 2, y: 3, w: 80, h: 6 },
        { key: "note:x:p", kind: "reminder", id: "x", project: "p", x: 0, y: 0, w: 80, h: 6 },
        { key: "note:y:p", kind: "schedule", id: "y", project: "p", x: "no", y: 0, w: 80, h: 6 },
        { key: "note:z:p", kind: "schedule", project: "p", x: 0, y: 0, w: 80, h: 6 },
      ],
    });
    expect(canvas?.notes).toEqual([{ key: "note:daily:p", kind: "schedule", id: "daily", title: "daily", detail: "Check the cluster.", project: "p", x: 2, y: 3, w: 80, h: 6 }]);
    expect(parseCanvas({ windows: [], frames: [] })?.notes).toEqual([]);
  });

  test("a note is in its frame, joined to the windows it started, and moves like a window", () => {
    const started = win("a", "p", 2, 12, { parent: "note:daily:p" });
    const schedule = note("note:daily:p", "p", 2, 3);
    expect(frameAround("p", [started], { color: 1 }, [schedule])).toMatchObject({ x: 0, y: 0, w: 84, h: 12 + 24 + 1 });
    expect(edges([started], [schedule])).toEqual([{ parent: "note:daily:p", child: "a" }]);
    expect(edges([started])).toEqual([]);
    const canvas: Canvas = { as_of_ms: 1, windows: [started], notes: [schedule], frames: [frameAround("p", [started], { color: 1 }, [schedule])!] };
    expect(movable(canvas).map((item) => item.key)).toEqual(["a", "note:daily:p"]);
    const moved = withMoves(canvas, new Map([["note:daily:p", { x: 2, y: -20 }]]));
    expect(moved.notes?.[0]).toMatchObject({ x: 2, y: -20 });
    expect(moved.windows[0]).toBe(started);
    expect(moved.frames[0]).toMatchObject({ y: -23, h: 36 + 23 + 1 });
  });
});

describe("the view", () => {
  test("fit centres everything and never zooms past its limit", () => {
    const content = { x: 100, y: 50, w: 2000, h: 1000 };
    const view = fit(content, { w: 1096, h: 596 }, 48);
    expect(view.zoom).toBeCloseTo(0.5);
    const shown = toScreen(view, content);
    expect(shown.x).toBeCloseTo(48);
    expect(shown.y + shown.h / 2).toBeCloseTo(298);
    // A small board shows at full size, not blown up.
    expect(fit({ x: 0, y: 0, w: 100, h: 100 }, { w: 1000, h: 1000 }).zoom).toBe(1);
    expect(fit({ x: 0, y: 0, w: 1e7, h: 1e7 }, { w: 1000, h: 1000 }).zoom).toBe(MIN_ZOOM);
  });

  test("zooming keeps the point under the cursor where it is", () => {
    const view = { x: 120, y: -40, zoom: 0.5 };
    const at = { x: 300, y: 200 };
    const under = toBoard(view, at);
    const zoomed = zoomAt(view, at, 0.8);
    expect(zoomed.zoom).toBe(0.8);
    const still = toBoard(zoomed, at);
    expect(still.x).toBeCloseTo(under.x);
    expect(still.y).toBeCloseTo(under.y);
    expect(zoomAt(view, at, 50).zoom).toBe(MAX_ZOOM);
  });

  test("the visible part of the board and a drag in cells follow the zoom", () => {
    expect(visible({ x: -200, y: 100, zoom: 0.5 }, { w: 800, h: 600 })).toEqual({ x: 400, y: -200, w: 1600, h: 1200 });
    expect(cellDelta(CELL_W * 5 * 0.5, CELL_H * -2 * 0.5, 0.5)).toEqual({ x: 5, y: -2 });
    expect(cellDelta(2, 2, 1)).toEqual({ x: 0, y: 0 });
  });

  test("dots never crowd closer than 14 pixels", () => {
    expect(dotSpacing(1)).toBe(24);
    expect(dotSpacing(0.1)).toBeGreaterThanOrEqual(14);
    expect(dotSpacing(0.1)).toBeLessThan(28);
  });

  test("the minimap maps clicks back to the board", () => {
    const area = { x: -100, y: 0, w: 2000, h: 1000 };
    const map = mapScale(area, { w: 216, h: 116 }, 8);
    expect(map.scale).toBeCloseTo(0.1);
    const middle = fromMap(map, { x: 108, y: 58 });
    expect(middle.x).toBeCloseTo(900);
    expect(middle.y).toBeCloseTo(500);
  });
});

describe("keeping the view", () => {
  const viewport = { w: 800, h: 600 };
  // At half size the board's 0 to 1600 by 0 to 1200 shows, its centre at 800, 600: inside c.
  const view = { x: 0, y: 0, zoom: 0.5 };
  const before = board([win("a", "p", 0, 0), win("b", "p", 0, 30), win("c", "p", 96, 30), win("out", "p", 0, 200)]);
  // a grows by 16 rows, and the windows below it move down as far.
  const grown = board([win("a", "p", 0, 0, { h: 40 }), win("b", "p", 0, 46), win("c", "p", 96, 46), win("out", "p", 0, 216)]);
  const down = (rows: number) => ({ x: 0, y: rows * CELL_H });

  test("the window under the view's centre stays where it is on screen, at the same zoom", () => {
    const by = anchorMoved(view, before, grown, viewport);
    expect(by).toEqual(down(16));
    const next = panWith(view, by!);
    expect(next).toEqual({ x: 0, y: -16 * CELL_H * 0.5, zoom: 0.5 });
    const c = (canvas: Canvas) => pixels(canvas.windows.find((w) => w.key === "c")!);
    expect(toScreen(next, c(grown))).toEqual(toScreen(view, c(before)));
  });

  test("the selected window wins while any of it shows", () => {
    // a did not move, so nothing does.
    expect(anchorMoved(view, before, grown, viewport, "a")).toBeUndefined();
    // Out of view, it does not count.
    expect(anchorMoved(view, before, grown, viewport, "out")).toEqual(down(16));
  });

  test("with nothing under the centre, the nearest window in view, never one out of view or gone", () => {
    const full = { x: 0, y: 0, zoom: 1 };
    // Around the centre at 400, 300: corner, in view, 363 pixels away; below, under the view, 308; gone, 242.
    const was = board([win("corner", "p", 0, 0, { w: 10, h: 8 }), win("below", "p", 45, 38, { w: 10, h: 8 }), win("gone", "p", 20, 3, { w: 4, h: 8 })]);
    const now = board([win("corner", "p", 2, 0, { w: 10, h: 8 }), win("below", "p", 50, 38, { w: 10, h: 8 })]);
    expect(anchorMoved(full, was, now, viewport)).toEqual({ x: 2 * CELL_W, y: 0 });
  });

  test("nothing in view, nothing moves", () => {
    expect(anchorMoved({ x: -100_000, y: 0, zoom: 0.5 }, before, grown, viewport)).toBeUndefined();
  });

  test("windows that only moved, as the owner moves them, move nothing", () => {
    const moved = board([win("a", "p", 10, 0), win("b", "p", 0, 46), win("c", "p", 96, 46), win("out", "p", 0, 216)]);
    expect(relaidOut(before, moved)).toBe(false);
    expect(anchorMoved(view, before, moved, viewport)).toBeUndefined();
  });

  test("windows that come or go lay it out anew, and one that went is never the anchor", () => {
    const added = board([...grown.windows.map((w) => (w.key === "a" ? { ...w, h: 24 } : w)), win("new", "p", 0, 0, { h: 8 })]);
    expect(relaidOut(before, added)).toBe(true);
    expect(anchorMoved(view, before, added, viewport)).toEqual(down(16));
    // c, under the centre, left; b, the nearest that stays, moved 4 rows.
    const left = board([win("a", "p", 0, 0), win("b", "p", 0, 34), win("out", "p", 0, 204)]);
    expect(relaidOut(before, left)).toBe(true);
    expect(anchorMoved(view, before, left, viewport)).toEqual(down(4));
  });
});

describe("screens to read", () => {
  const view = { x: 0, y: 0, zoom: 1 };
  const viewport = { w: 1600, h: 900 };
  test("only windows in view with a terminal and a chat, the selected first and then the most central", () => {
    const windows = [
      win("corner", "p", 0, 0),
      win("middle", "p", 60, 16),
      win("far", "p", 1000, 1000),
      win("peek", "p", 100, 0, { terminal: false }),
      win("chatless", "p", 100, 30, { topic: undefined }),
      win("picked", "p", 100, 0),
    ];
    expect(pollOrder(windows, view, viewport)).toEqual(["t-middle", "t-picked", "t-corner"]);
    expect(pollOrder(windows, view, viewport, "corner")).toEqual(["t-corner", "t-middle", "t-picked"]);
  });

  test("at most the limit", () => {
    const many = Array.from({ length: 40 }, (_, i) => win(`w${i}`, "p", (i % 8) * 20, Math.floor(i / 8) * 10));
    expect(pollOrder(many, { x: 0, y: 0, zoom: 0.5 }, viewport)).toHaveLength(24);
  });
});

describe("the chat view", () => {
  let next = 0;
  const msg = (from: "owner" | "agent", text: string, extra: Partial<Message> = {}): Message => ({
    id: String(++next),
    from,
    ts: next * 1000,
    kind: "text",
    text,
    format: from === "owner" ? "plain" : "markdown",
    bold: [],
    buttons: [],
    replyPrompt: false,
    blobs: [],
    ...extra,
  });

  test("is the default, and a saved terminal choice is kept", () => {
    expect(canvasMode(undefined)).toBe("chat");
    expect(canvasMode("chat")).toBe("chat");
    expect(canvasMode("terminal")).toBe("terminal");
    expect(canvasMode("TERMINAL")).toBe("chat");
    expect(canvasMode(3)).toBe("chat");
  });

  test("shows the owner's newest message and the agent's newest after it", () => {
    const first = msg("owner", "Fix the HUD");
    const voice = msg("owner", "", { kind: "voice", transcript: "Make it shorter", blobs: [{ id: "b1", mime: "audio/wav", size: 9 }] });
    const reply = msg("agent", "Done: it is shorter.");
    const picked = glance([first, msg("agent", "On it."), voice, msg("agent", "Shortening it."), reply], true, false);
    expect(picked.owner).toBe(voice);
    expect(picked.agent).toBe(reply);
    expect(picked.status).toBeUndefined();
  });

  test("shows nothing of the agent's from before the owner's newest message", () => {
    const sent = msg("owner", "And the tabs?");
    const picked = glance([msg("owner", "Fix the HUD"), msg("agent", "Fixed."), sent], true, true);
    expect(picked).toEqual({ owner: sent, agent: undefined, status: undefined });
  });

  test("a running turn's newest response, its thinking only while thinking shows, and its status", () => {
    const plan = { title: "Todo", done: 1, total: 2, phases: [{ name: "Plan", items: [] }] };
    const turn = msg("agent", "", { format: "progress", responses: ["Reading the code.", "The anchor is computed twice."], thinking: [1], plan });
    const messages = [msg("owner", "Fix the HUD"), turn];
    const thinking = glance(messages, true, true);
    expect(thinking.agent).toMatchObject({ text: "The anchor is computed twice.", thought: true, step: true });
    expect(thinking.status).toMatchObject({ format: "progress", text: "", plan });
    const hidden = glance(messages, false, true);
    expect(hidden.agent).toMatchObject({ text: "Reading the code.", step: true });
    expect(hidden.agent?.thought).toBeUndefined();
    // Once the turn ends, there is no working line.
    expect(glance(messages, true, false).status).toBeUndefined();
  });

  test("a question, a reply newer than any response, and an agent the owner never wrote to", () => {
    const question = msg("agent", "Which corner?", { format: "question", buttons: [[{ text: "1", data: "q:1" }]] });
    expect(glance([msg("owner", "Fix the HUD"), msg("agent", "", { format: "progress", responses: ["Looking."] }), question], true, false).agent).toBe(question);
    const alone = msg("agent", "I started on my own.");
    expect(glance([alone], true, false)).toEqual({ owner: undefined, agent: alone, status: undefined });
    expect(glance([], true, true)).toEqual({ owner: undefined, agent: undefined, status: undefined });
  });

  test("a window is as tall as its whole exchange in rows, under its title bar, from 8 to 400", () => {
    expect(chatRows(16 * 22)).toBe(24);
    expect(chatRows(16 * 22 + 1)).toBe(25);
    expect(chatRows(1000)).toBe(2 + 63);
    expect(chatRows(0)).toBe(8);
    expect(chatRows(-5)).toBe(8);
    expect(chatRows(16 * 1000)).toBe(400);
  });

  test("sends the heights that are not 24 rows, at most 500, and tells when they change", () => {
    const rows = new Map([
      ["a", 24],
      ["b", 40],
      ["c", 8],
    ]);
    expect(sizesToSend(rows)).toEqual([
      { key: "b", h: 40 },
      { key: "c", h: 8 },
    ]);
    expect(sizesToSend(new Map(Array.from({ length: 600 }, (_, i) => [`k${i}`, 30])))).toHaveLength(500);
    expect(sameSizes(rows, new Map([["b", 40], ["c", 8]]))).toBe(true);
    expect(sameSizes(rows, new Map([["b", 41], ["c", 8]]))).toBe(false);
    expect(sameSizes(rows, new Map([["b", 40]]))).toBe(false);
    expect(sameSizes(new Map(), new Map([["a", 24]]))).toBe(true);
  });

  test("every read, move, and tidy says the heights that are not 24 and whether ended ones show", () => {
    expect(boardArgs(new Map(), false)).toBeUndefined();
    expect(boardArgs(new Map([["a", 24]]), false)).toBeUndefined();
    expect(boardArgs(new Map([["a", 30]]), false)).toEqual({ sizes: [{ key: "a", h: 30 }] });
    expect(boardArgs(new Map(), true)).toEqual({ exited: true });
    expect(boardArgs(new Map([["a", 30]]), true)).toEqual({ sizes: [{ key: "a", h: 30 }], exited: true });
  });

  test("the windows that measure their chats are those with chats here, in Chat view only", () => {
    const windows = [win("a", "p", 0, 0), win("b", "p", 0, 30, { topic: undefined }), win("c", "p", 0, 60), win("d", "p", 0, 90, { exited: true })];
    const here = (topic: string) => topic !== "t-c";
    expect(chatWindows(windows, "chat", here)).toEqual(["a", "d"]);
    expect(chatWindows(windows, "terminal", here)).toEqual([]);
  });

  test("a board just opened is laid out once every chat measured, the rows went with a read, and that read is in", () => {
    const measured = new Map([
      ["a", 40],
      ["b", 24],
    ]);
    const sent = new Map([["a", 40]]);
    // Nothing read yet.
    expect(laidOut(["a", "b"], measured, sent, undefined)).toBe(false);
    // The first read, before any rows were measured.
    expect(laidOut(["a", "b"], measured, sent, new Map())).toBe(false);
    // Read with these rows: it shows, a 24-row window sending nothing.
    expect(laidOut(["a", "b"], measured, sent, new Map([["a", 40]]))).toBe(true);
    // A chat that has not measured yet, such as a window the read just brought.
    expect(laidOut(["a", "b", "c"], measured, sent, new Map([["a", 40]]))).toBe(false);
    // Rows measured but not sent yet.
    expect(laidOut(["a", "b"], new Map([...measured, ["a", 52]]), sent, new Map([["a", 40]]))).toBe(false);
    // Sent, the read with them still out.
    expect(laidOut(["a", "b"], new Map([["a", 52]]), new Map([["a", 52]]), new Map([["a", 40]]))).toBe(false);
    // Terminal view: nothing to measure, so the first read is it, unless rows from Chat view are still to be dropped.
    expect(laidOut([], new Map(), new Map(), new Map())).toBe(true);
    expect(laidOut([], new Map(), new Map([["a", 40]]), new Map([["a", 40]]))).toBe(false);
    expect(LAYOUT_WAIT_MS).toBe(3000);
  });

  test("photos sent one after another show as one album, as in the chat", () => {
    const photo = (id: string) => msg("agent", "", { kind: "image", format: "plain", blobs: [{ id, mime: "image/png", size: 1 }] });
    const picked = glance([msg("owner", "Show me"), photo("p1"), photo("p2")], true, false);
    expect(picked.agent).toMatchObject({ kind: "album" });
    expect(picked.agent?.blobs.map((b) => b.id)).toEqual(["p1", "p2"]);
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
    expect([PROJECT_COLOR_NAMES[0], PROJECT_COLOR_NAMES[6], PROJECT_COLOR_NAMES[11]]).toEqual(["Amber", "Blue", "Vermilion"]);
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

  test("hues that would not read are darkened on a light board and lightened on a dark one", () => {
    // Amber at 42% is too light for a light board, so it goes darker with its hue and saturation kept.
    const amber = projectColor(0, false);
    expect(amber).not.toBe(hslHex(45, 0.65, 0.42));
    expect(contrast(amber, PROJECT_TONES.light.ground)).toBeGreaterThanOrEqual(PROJECT_CONTRAST);
    expect([0.31, 0.32, 0.33].map((l) => hslHex(45, 0.65, l))).toContain(amber);
    // Violet at 62% is too dark for a dark board.
    const violet = projectColor(7, true);
    expect(contrast(hslHex(255, 0.7, 0.62), PROJECT_TONES.dark.ground)).toBeLessThan(PROJECT_CONTRAST);
    expect(contrast(violet, PROJECT_TONES.dark.ground)).toBeGreaterThanOrEqual(PROJECT_CONTRAST);
  });

  test("every color reads on its theme's board, and each is its own", () => {
    for (const dark of [true, false]) {
      const shown = Array.from({ length: PROJECT_COLORS }, (_, color) => projectColor(color, dark));
      for (const color of shown) expect(contrast(color, (dark ? PROJECT_TONES.dark : PROJECT_TONES.light).ground)).toBeGreaterThanOrEqual(PROJECT_CONTRAST);
      expect(new Set(shown).size).toBe(PROJECT_COLORS);
    }
    expect(projectColor(12, true)).toBe(projectColor(0, true));
  });
});

describe("the tree", () => {
  const frame = (project: string, x: number, y: number, extra: Partial<CanvasFrame> = {}): CanvasFrame => ({ project, state: "ready", color: 0, x, y, w: 84, h: 28, ...extra });

  test("an elbow down from the parent's bottom middle, halfway, across, and down into the child's top middle", () => {
    const route = treeRoute(pixels({ x: 0, y: 0, w: 84, h: 28 }), pixels({ x: -50, y: 38, w: 84, h: 28 }));
    expect(route).toEqual({ d: "M 336 448 V 528 H -64 V 608", from: { x: 336, y: 448 }, to: { x: -64, y: 608 } });
    // Straight down when the child is right under it.
    expect(treeRoute(pixels({ x: 0, y: 0, w: 84, h: 28 }), pixels({ x: 0, y: 38, w: 84, h: 28 })).d).toBe("M 336 448 V 528 H 336 V 608");
  });

  test("a child dragged above its parent is still joined halfway between them", () => {
    const route = treeRoute(pixels({ x: 0, y: 100, w: 84, h: 28 }), pixels({ x: 200, y: 0, w: 84, h: 28 }));
    expect(route).toEqual({ d: "M 336 2048 V 1024 H 1936 V 0", from: { x: 336, y: 2048 }, to: { x: 1936, y: 0 } });
  });

  test("a line from each frame to its parent on the board, in the parent's color", () => {
    const frames = [
      frame("hub", 100, 0, { color: 3 }),
      frame("shop", 0, 38, { color: 6, parent: "hub" }),
      frame("dot", 200, 38, { color: 9, parent: "hub" }),
      frame("gone", 300, 38, { parent: "elsewhere" }),
      frame("self", 400, 38, { parent: "self" }),
      frame("", 500, 38, { parent: "hub" }),
      frame("under", 0, 76, { color: 1, parent: "" }),
    ];
    const lines = treeLines(frames);
    expect(lines.map((l) => [l.parent, l.child, l.color])).toEqual([
      ["hub", "shop", 3],
      ["hub", "dot", 3],
      ["hub", "", 3],
      ["", "under", 0],
    ]);
    expect(lines[0]).toMatchObject(treeRoute(pixels(frames[0]), pixels(frames[1])));
  });

  test("follows a frame while it is dragged", () => {
    const canvas = board([win("m", "hub", 102, 3), win("a", "shop", 2, 41), win("b", "shop", 86, 41)], { hub: { color: 0 }, shop: { color: 6, parent: "hub" } });
    const [before] = treeLines(canvas.frames);
    const moved = withMoves(canvas, new Map([["a", { x: 2, y: 61 }], ["b", { x: 86, y: 61 }]]));
    const [after] = treeLines(moved.frames);
    expect(after).toMatchObject({ parent: "hub", child: "shop", color: 0, from: before.from, to: { x: before.to.x, y: before.to.y + 20 * CELL_H } });
  });
});

describe("edges", () => {
  test("from each parent on the board to its children", () => {
    const windows = [win("m", "dot", 0, 0), win("a", "p", 0, 40, { parent: "m" }), win("b", "q", 90, 40, { parent: "gone" }), win("c", "q", 0, 80, { parent: "c" })];
    expect(edges(windows)).toEqual([{ parent: "m", child: "a" }]);
  });

  test("curve from the parent's bottom middle to the child's top middle", () => {
    const route = edgeRoute(pixels({ x: 0, y: 0, w: 80, h: 24 }), pixels({ x: 100, y: 40, w: 80, h: 24 }));
    expect(route).toEqual({ d: "M 320 384 C 320 512 1120 512 1120 640", from: { x: 320, y: 384 }, to: { x: 1120, y: 640 } });
  });

  test("a child beside its parent is joined side to side, toward it", () => {
    const parent = pixels({ x: 0, y: 3, w: 80, h: 24 });
    expect(edgeRoute(parent, pixels({ x: 92, y: 3, w: 80, h: 24 }))).toEqual({ d: "M 640 240 C 688 240 688 240 736 240", from: { x: 640, y: 240 }, to: { x: 736, y: 240 } });
    expect(edgeRoute(parent, pixels({ x: -200, y: 10, w: 80, h: 24 })).from).toEqual({ x: 0, y: 240 });
    expect(edgeRoute(parent, pixels({ x: -200, y: 10, w: 80, h: 24 })).to).toEqual({ x: -960, y: 352 });
  });
});

describe("undo", () => {
  test("records what moved, undoes and redoes it, and skips windows that left", () => {
    const before = [
      { key: "a", x: 0, y: 0 },
      { key: "b", x: 90, y: 0 },
    ];
    const moved = change(before, [win("a", "p", 0, 0), win("b", "p", 90, 30)])!;
    expect(moved).toEqual({ before: [{ key: "b", x: 90, y: 0 }], after: [{ key: "b", x: 90, y: 30 }] });
    expect(change(before, [win("a", "p", 0, 0)])).toBeUndefined();
    let moves = record(NO_MOVES, moved);
    const undone = undo(moves, new Set(["a", "b"]))!;
    expect(undone.send).toEqual([{ key: "b", x: 90, y: 0 }]);
    moves = undone.moves;
    expect(undo(moves, new Set())).toBeUndefined();
    const redone = redo(moves, new Set(["a", "b"]))!;
    expect(redone.send).toEqual([{ key: "b", x: 90, y: 30 }]);
    expect(redo(redone.moves, new Set())).toBeUndefined();
    expect(undo(redone.moves, new Set(["a"]))!.send).toEqual([]);
    // A new change drops what was undone.
    expect(record(undone.moves, moved).undone).toEqual([]);
  });
});

describe("bounds", () => {
  test("spans every rectangle", () => {
    expect(bounds([])).toBeUndefined();
    expect(bounds([{ x: -5, y: 2, w: 10, h: 1 }, { x: 0, y: -1, w: 1, h: 1 }])).toEqual({ x: -5, y: -1, w: 10, h: 4 });
  });
});

describe("screen runs", () => {
  const dark = PALETTES.dark;
  const light = PALETTES.light;

  test("palette numbers come from the theme's palette, hex as sent, anything else is ignored", () => {
    expect(paletteColor("1", dark)).toBe(dark.ansi[1]);
    expect(paletteColor("15", light)).toBe(light.ansi[15]);
    expect(paletteColor("16", dark)).toBeUndefined();
    expect(paletteColor("#A0B1C2", dark)).toBe("#a0b1c2");
    expect(paletteColor("red", dark)).toBeUndefined();
    expect(paletteColor("#fff; background:url(x)", dark)).toBeUndefined();
    expect(hexColor("#12345")).toBeUndefined();
  });

  test("styles bold, italic, underline, and leaves defaults unset", () => {
    expect(runStyle({ t: "plain" }, dark)).toEqual({});
    expect(runStyle({ t: "x", fg: "2", b: true, i: true, u: true }, dark)).toEqual({ color: dark.ansi[2], fontWeight: 700, fontStyle: "italic", textDecoration: "underline" });
    expect(runStyle({ t: "x", fg: "#ff0000", bg: "#00ff00" }, dark)).toEqual({ color: "#ff0000", backgroundColor: "#00ff00" });
  });

  test("inverse swaps the colors, with the defaults for missing ones", () => {
    expect(runStyle({ t: "x", v: true }, dark)).toEqual({ color: dark.bg, backgroundColor: dark.fg });
    expect(runStyle({ t: "x", fg: "4", v: true }, light)).toEqual({ color: light.bg, backgroundColor: light.ansi[4] });
  });

  test("dim fades the text toward its ground", () => {
    expect(runStyle({ t: "x", d: true }, dark)).toEqual({ color: mix(dark.fg, dark.bg, 0.45) });
  });

  test("keeps text readable on the theme's ground", () => {
    // White text meant for a dark terminal darkens on the light one, and the reverse.
    const onLight = runStyle({ t: "x", fg: "#ffffff" }, light).color!;
    expect(contrast(onLight, light.bg)).toBeGreaterThanOrEqual(3);
    const onDark = runStyle({ t: "x", fg: "#000000" }, dark).color!;
    expect(contrast(onDark, dark.bg)).toBeGreaterThanOrEqual(3);
    // A dark highlight keeps its default text readable.
    const diff = runStyle({ t: "x", bg: "#1f3d2a" }, light);
    expect(diff).toEqual({ color: light.bg, backgroundColor: "#1f3d2a" });
    // Every palette color reads on its own ground.
    for (const palette of [dark, light]) for (const color of palette.ansi.slice(1, 7)) expect(contrast(color, palette.bg)).toBeGreaterThanOrEqual(3);
  });

  test("reads a screens reply, with and without lines", () => {
    const screens = parseScreens({
      screens: [
        { topic: "t1", hash: "h1", cols: 120, rows: 40, lines: [[{ t: "$ ", fg: "2", b: true }, { t: "ls", z: 1 }], []] },
        { topic: "t2", hash: "h2" },
        { topic: "t3", unavailable: "no_terminal" },
        { hash: "nothing" },
      ],
    });
    expect(screens).toEqual([
      { topic: "t1", hash: "h1", cols: 120, rows: 40, lines: [[{ t: "$ ", fg: "2", b: true }, { t: "ls" }], []] },
      { topic: "t2", hash: "h2" },
      { topic: "t3", unavailable: "no_terminal" },
    ]);
    expect(parseScreens({})).toBeUndefined();
  });

  test("a screen's font fits its columns to the window", () => {
    expect(fontFor(80, 640, 0.6)).toBeCloseTo(13.333);
    expect(fontFor(200, 640, 0.6)).toBeCloseTo(5.333);
  });
});
