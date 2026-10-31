import { describe, expect, test } from "vitest";
import {
  CELL_H,
  CELL_W,
  type Canvas,
  type CanvasWindow,
  MAX_ZOOM,
  MIN_ZOOM,
  NO_MOVES,
  bounds,
  cellDelta,
  change,
  dotSpacing,
  edgeRoute,
  edges,
  fit,
  frameAround,
  frameState,
  fromMap,
  mapScale,
  parseCanvas,
  pixels,
  pollOrder,
  record,
  redo,
  toBoard,
  toScreen,
  undo,
  visible,
  withMoves,
  zoomAt,
} from "./canvas";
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
  ...extra,
});

function board(windows: CanvasWindow[]): Canvas {
  const projects = [...new Set(windows.map((w) => w.project))];
  return { as_of_ms: 1, windows, frames: projects.map((p) => frameAround(p, windows.filter((w) => w.project === p))!) };
}

describe("frames", () => {
  test("a frame is its windows' bounds with 2 columns each side, 3 rows above, and 1 below", () => {
    const frame = frameAround("muxscope", [win("a", "muxscope", 10, 20), win("b", "muxscope", 94, 20)]);
    expect(frame).toEqual({ project: "muxscope", state: "ready", x: 8, y: 17, w: 168, h: 28 });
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

  test("moving a whole frame moves it by the same amount", () => {
    const canvas = board([win("a", "muxscope", 2, 3), win("b", "muxscope", 86, 3)]);
    const moved = withMoves(canvas, new Map(canvas.windows.map((w) => [w.key, { x: w.x + 10, y: w.y + 5 }])));
    expect(moved.frames[0]).toMatchObject({ x: 10, y: 5, w: canvas.frames[0].w, h: canvas.frames[0].h });
  });

  test("reads a canvas, leaving out windows it cannot place", () => {
    const canvas = parseCanvas({
      as_of_ms: 5,
      windows: [
        { key: "k1", title: "One", provider: "codex", project: "p", state: "question", detail: "", updated_ms: 1, conversation_key: "k1", x: 0, y: 3, w: 80, h: 24, terminal: false, peek: [{ owner: true, response: false, text: "hi", ts_ms: 1 }] },
        { key: "k2", x: "no", y: 0, w: 80, h: 24 },
        { title: "no key", x: 0, y: 0, w: 80, h: 24 },
      ],
      frames: [{ project: "p", state: "attention", x: -2, y: 0, w: 84, h: 28 }],
    });
    expect(canvas?.windows.map((w) => w.key)).toEqual(["k1"]);
    expect(canvas?.windows[0]).toMatchObject({ terminal: false, topic: undefined, parent: undefined, peek: [{ owner: true, text: "hi" }] });
    expect(canvas?.frames[0].state).toBe("attention");
    expect(parseCanvas({ windows: [] })).toBeUndefined();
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
