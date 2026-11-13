// The canvas: every live agent as a window on a board, one frame per project,
// the frames a tree under the Master's. The server lays it out in terminal
// cells; the client draws it, moves it while the owner drags, and keeps the
// owner's moves to undo.
import { type Message, arr, bool, displayed, groupingImages, isBlank, isStatus, num, obj, parseMachine, str } from "./models";
import { groupingQuestions } from "./question";
import * as kit from "./rust";
import { contrast } from "./screen";
import type * as Wire from "./wire";
import { groupTitle, parseShared } from "./sharing";

export type Canvas = Wire.Canvas;
export type CanvasWindow = Wire.CanvasWindow;
export type CanvasFrame = Wire.CanvasFrame;
export type FrameState = Wire.FrameState;
export type CanvasMove = Wire.CanvasMove;
export type CanvasSize = Wire.CanvasSize;
export type CanvasNote = Wire.CanvasNote;
export type CanvasColor = Wire.CanvasColor;

/** Board pixels per terminal cell: a cell is twice as tall as it is wide. */
export const CELL_W = 8;
export const CELL_H = 16;

/** The room a frame keeps around its windows, in cells: its header above, a margin on the other sides. */
export const FRAME_PAD = { left: 2, right: 2, top: 3, bottom: 1 };

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Point {
  x: number;
  y: number;
}

export interface Size {
  w: number;
  h: number;
}

const STATES: Wire.TopicState[] = ["approval", "question", "running", "idle", "starting", "unknown", "exited"];
const FRAME_STATES: FrameState[] = ["attention", "running", "ready", "unknown"];

function parseWindow(value: unknown): CanvasWindow | undefined {
  const v = obj(value);
  const key = str(v.key);
  const [x, y, w, h] = [num(v.x), num(v.y), num(v.w), num(v.h)];
  if (!key || x === undefined || y === undefined || !w || !h || w < 0 || h < 0) return undefined;
  const state = STATES.includes(v.state as Wire.TopicState) ? (v.state as Wire.TopicState) : "unknown";
  const peek = arr(v.peek).flatMap((m) => {
    const message = obj(m);
    const text = str(message.text);
    return text ? [{ owner: bool(message.owner) === true, response: bool(message.response) === true, text, ts_ms: num(message.ts_ms) ?? 0 }] : [];
  });
  const machine = parseMachine(v.machine);
  const shared = parseShared(v.shared);
  return {
    key,
    title: str(v.title) ?? "",
    provider: str(v.provider) ?? "",
    // A shared agent's project is its sharer's: named with them, so it is its own frame.
    project: groupTitle({ name: str(v.project) ?? "", ...(shared ? { sharedBy: shared.by } : {}) }),
    state,
    detail: str(v.detail) ?? "",
    updated_ms: num(v.updated_ms) ?? 0,
    topic: str(v.topic) || undefined,
    conversation_key: str(v.conversation_key) ?? "",
    parent: str(v.parent) || undefined,
    x,
    y,
    w,
    h,
    terminal: bool(v.terminal) === true,
    ...(bool(v.exited) === true && { exited: true }),
    kept: bool(v.kept) === true,
    ephemeral: bool(v.ephemeral) === true,
    deletes_ms: num(v.deletes_ms),
    ...(machine && { machine }),
    ...(shared && { shared }),
    peek: peek.length ? peek : undefined,
  };
}

function parseFrame(value: unknown): CanvasFrame | undefined {
  const v = obj(value);
  const project = str(v.project);
  const [x, y, w, h] = [num(v.x), num(v.y), num(v.w), num(v.h)];
  if (project === undefined || x === undefined || y === undefined || w === undefined || h === undefined) return undefined;
  const color = num(v.color);
  const parent = str(v.parent);
  const person = str(v.person);
  const sharedBy = str(v.shared_by);
  return {
    // Another person's project is its own frame, named with them as the chat list names it.
    project: person && sharedBy ? groupTitle({ name: project, sharedBy }) : project,
    ...(person && sharedBy ? { person, shared_by: sharedBy } : {}),
    state: FRAME_STATES.includes(v.state as FrameState) ? (v.state as FrameState) : "unknown",
    color: color !== undefined && Number.isInteger(color) ? ((color % PROJECT_COLORS) + PROJECT_COLORS) % PROJECT_COLORS : 0,
    ...(parent !== undefined && { parent }),
    x,
    y,
    w,
    h,
  };
}

function parseNote(value: unknown): CanvasNote | undefined {
  const v = obj(value);
  const [key, id] = [str(v.key), str(v.id)];
  const [x, y, w, h] = [num(v.x), num(v.y), num(v.w), num(v.h)];
  if (!key || !id || v.kind !== "schedule" || x === undefined || y === undefined || !w || !h || w < 0 || h < 0) return undefined;
  return { key, kind: "schedule", id, title: str(v.title) || id, detail: str(v.detail) ?? "", project: str(v.project) ?? "", x, y, w, h };
}

/** The `canvas` reply; windows, frames, and notes that cannot be placed are left out. */
export function parseCanvas(value: unknown): Canvas | undefined {
  const v = obj(value);
  if (!Array.isArray(v.windows) || !Array.isArray(v.frames)) return undefined;
  return {
    as_of_ms: num(v.as_of_ms) ?? 0,
    windows: v.windows.flatMap((w) => parseWindow(w) ?? []),
    frames: v.frames.flatMap((f) => parseFrame(f) ?? []),
    notes: arr(v.notes).flatMap((n) => parseNote(n) ?? []),
    colors: arr(v.colors).flatMap((c) => parseKeptColor(c) ?? []),
  };
}

/** A kept project colour: a whole 0 to 11, else none. */
function parseKeptColor(value: unknown): Wire.CanvasColor | undefined {
  const v = obj(value);
  const project = str(v.project);
  const color = num(v.color);
  const person = str(v.person);
  if (project === undefined || color === undefined || !Number.isInteger(color) || color < 0 || color >= PROJECT_COLORS) return undefined;
  return { project, color, ...(person !== undefined && { person }) };
}

/** What can be dragged on the board: its windows and its notes. */
export function movable(canvas: Canvas): (CanvasWindow | CanvasNote)[] {
  return [...canvas.windows, ...(canvas.notes ?? [])];
}

// MARK: Frames

const URGENCY: FrameState[] = ["attention", "running", "ready", "unknown"];

/** What a window adds to its frame's state. */
export function windowFrameState(state: Wire.TopicState): FrameState {
  switch (state) {
    case "approval":
    case "question":
      return "attention";
    case "running":
    case "starting":
      return "running";
    case "idle":
      return "ready";
    default:
      return "unknown";
  }
}

/** The most urgent of its windows' states. */
export function frameState(states: Wire.TopicState[]): FrameState {
  let best = URGENCY.length - 1;
  for (const state of states) best = Math.min(best, URGENCY.indexOf(windowFrameState(state)));
  return URGENCY[best];
}

/** The smallest rectangle holding all of these; nothing for none. */
export function bounds(rects: Rect[]): Rect | undefined {
  if (!rects.length) return undefined;
  let [left, top, right, bottom] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const r of rects) {
    left = Math.min(left, r.x);
    top = Math.min(top, r.y);
    right = Math.max(right, r.x + r.w);
    bottom = Math.max(bottom, r.y + r.h);
  }
  return { x: left, y: top, w: right - left, h: bottom - top };
}

/**
 * A project's frame around its windows and notes, as the server draws it: 2
 * columns each side, 3 rows above, 1 below; its color and place in the tree
 * as `like`'s.
 */
export function frameAround(project: string, windows: CanvasWindow[], like?: Pick<CanvasFrame, "color" | "parent">, notes: Rect[] = []): CanvasFrame | undefined {
  const box = bounds([...windows, ...notes]);
  if (!box) return undefined;
  return {
    project,
    state: frameState(windows.map((w) => w.state)),
    color: like?.color ?? 0,
    ...(like?.parent !== undefined && { parent: like.parent }),
    x: box.x - FRAME_PAD.left,
    y: box.y - FRAME_PAD.top,
    w: box.w + FRAME_PAD.left + FRAME_PAD.right,
    h: box.h + FRAME_PAD.top + FRAME_PAD.bottom,
  };
}

/**
 * The canvas with these windows moved: their frames are drawn again around
 * them, keeping their colors and parents, and every other frame stays as the
 * server sent it.
 */
export function withMoves(canvas: Canvas, moves: ReadonlyMap<string, Point>): Canvas {
  if (!moves.size) return canvas;
  const moved = new Set<string>();
  const place = <T extends CanvasWindow | CanvasNote>(item: T): T => {
    const to = moves.get(item.key);
    if (!to || (to.x === item.x && to.y === item.y)) return item;
    moved.add(item.project);
    return { ...item, x: to.x, y: to.y };
  };
  const windows = canvas.windows.map(place);
  const notes = canvas.notes?.map(place);
  if (!moved.size) return canvas;
  const around = (project: string, like?: CanvasFrame) =>
    frameAround(
      project,
      windows.filter((w) => w.project === project),
      like,
      (notes ?? []).filter((n) => n.project === project),
    );
  const frames = canvas.frames.map((f) => (moved.has(f.project) ? (around(f.project, f) ?? f) : f));
  for (const project of moved) {
    if (frames.some((f) => f.project === project)) continue;
    const frame = around(project);
    if (frame) frames.push(frame);
  }
  return { ...canvas, windows, frames, ...(notes && { notes }) };
}

/** Where these windows and notes are, as `canvas_move` takes it. */
export function positions(items: { key: string; x: number; y: number }[]): CanvasMove[] {
  return items.map((w) => ({ key: w.key, x: w.x, y: w.y }));
}

/** Board pixels from cells. */
export function pixels(rect: Rect): Rect {
  return { x: rect.x * CELL_W, y: rect.y * CELL_H, w: rect.w * CELL_W, h: rect.h * CELL_H };
}

/** Everything on the board, in board pixels. */
export function contentBounds(canvas: Canvas): Rect | undefined {
  const box = bounds([...canvas.frames, ...movable(canvas)]);
  return box && pixels(box);
}

/** A drag of so many screen pixels, in whole cells at this zoom. */
export function cellDelta(dx: number, dy: number, zoom: number): Point {
  return { x: Math.round(dx / zoom / CELL_W), y: Math.round(dy / zoom / CELL_H) };
}

// MARK: The view

/** Where the board is: a board point `p` shows at `p * zoom + (x, y)` on screen. */
export interface View {
  x: number;
  y: number;
  zoom: number;
}

export const MIN_ZOOM = 0.08;
export const MAX_ZOOM = 2;
/** Each zoom button press. */
export const ZOOM_STEP = 1.25;

export function clampZoom(zoom: number): number {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));
}

/** The view that shows all of `content` centred in the viewport, never above `most`. */
export function fit(content: Rect, viewport: Size, padding = 48, most = 1): View {
  return view(kit.cameraFit(flat(content), viewport.w, viewport.h, padding, most));
}

const flat = (rect: Rect) => new Float64Array([rect.x, rect.y, rect.w, rect.h]);
const camera = (view: View) => new Float64Array([view.x, view.y, view.zoom]);
const view = ([x, y, zoom]: Float64Array): View => ({ x, y, zoom });

/** The view at this zoom with a board point in the middle of the viewport. */
export function centreOn(point: Point, viewport: Size, zoom: number): View {
  return { x: viewport.w / 2 - point.x * zoom, y: viewport.h / 2 - point.y * zoom, zoom };
}

/** Zooms keeping the board point under `at` (a viewport point) where it is. */
export function zoomAt(view: View, at: Point, zoom: number): View {
  const next = clampZoom(zoom);
  const ratio = next / view.zoom;
  return { x: at.x - (at.x - view.x) * ratio, y: at.y - (at.y - view.y) * ratio, zoom: next };
}

/** What a window brought close to read keeps clear at the visible area's edges, in pixels (iOS's `readingMargin`). */
export const READING_MARGIN = 16;
/**
 * The most a window brought close to read is enlarged. iOS lays a window's chat
 * at a phone's reading width and allows 1.25× of that; here a window's chat is
 * laid at the window's own width, so its text reads at its own size at 1.
 */
export const READING_MOST = 1;

/**
 * The view that brings `rect` (board pixels) close enough to read in `area`
 * (viewport pixels), as iOS's `CanvasCamera.reading`: as wide as the area less
 * its margins, never above `READING_MOST`; centred across, and down when it
 * fits, else with its top at the top, to read on by panning.
 */
export function reading(rect: Rect, area: Rect): View {
  return view(kit.cameraReading(flat(rect), flat(area), READING_MOST * rect.w));
}

/** This view's zoom times `factor`, clamped, with the board point `kept` at the viewport point `at`: as a double tap zooms where the finger is. */
export function zoomedBy(from: View, factor: number, kept: Point, at: Point): View {
  return view(kit.cameraZoomedBy(camera(from), factor, kept.x, kept.y, at.x, at.y));
}

/** Whether it is as close as the board goes. */
export function atMostZoom(view: View): boolean {
  return view.zoom >= MAX_ZOOM - 1e-9;
}

/**
 * The view `progress` (0 to 1) of the way from one to another, as an animation
 * shows it (iOS's `CanvasCamera.between`): the zoom changes evenly in scale,
 * and the board point under `anchor` goes straight from where it was to where
 * it lands, so a zoom about a point keeps that point still.
 */
export function between(from: View, to: View, anchor: Point, progress: number): View {
  return progress >= 1 ? to : view(kit.cameraBetween(camera(from), camera(to), anchor.x, anchor.y, progress));
}

/** Whether two views differ by less than a pixel and a hair of zoom. */
export function sameView(a: View | undefined, b: View | undefined): boolean {
  return !!a && !!b && Math.abs(a.x - b.x) < 0.5 && Math.abs(a.y - b.y) < 0.5 && Math.abs(a.zoom - b.zoom) < 1e-6;
}

/** The board point under a viewport point. */
export function toBoard(view: View, at: Point): Point {
  return { x: (at.x - view.x) / view.zoom, y: (at.y - view.y) / view.zoom };
}

/** A board rectangle in viewport pixels. */
export function toScreen(view: View, rect: Rect): Rect {
  return { x: rect.x * view.zoom + view.x, y: rect.y * view.zoom + view.y, w: rect.w * view.zoom, h: rect.h * view.zoom };
}

/** The part of the board the viewport shows, in board pixels. */
export function visible(view: View, viewport: Size): Rect {
  const corner = toBoard(view, { x: 0, y: 0 });
  return { x: corner.x, y: corner.y, w: viewport.w / view.zoom, h: viewport.h / view.zoom };
}

export function intersects(a: Rect, b: Rect): boolean {
  return a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
}

/** How far apart the board's dots are on screen: a cell multiple that never gets too dense. */
export function dotSpacing(zoom: number): number {
  return kit.dotSpacing(zoom);
}

// MARK: Keeping the view

/** Whether a board read anew is laid out anew: windows came or went, or one is a different height. Moves alone are not. */
export function relaidOut(before: Canvas, after: Canvas): boolean {
  if (before.windows.length !== after.windows.length) return true;
  const heights = new Map(before.windows.map((w) => [w.key, w.h]));
  return after.windows.some((w) => heights.get(w.key) !== w.h);
}

/**
 * How far, in board pixels, the window the owner is looking at moved when the
 * board was laid out anew, so the view can pan with it (`panWith`), as a
 * browser keeps a page's text in place when something above it grows: the
 * selected window while any of it shows, else the one under the view's
 * centre, else the nearest to it of those that show, chosen where they were
 * before, among those still on the board. Nothing when the board only moved
 * (the owner's moves), no such window shows, or it stayed.
 */
export function anchorMoved(from: View, before: Canvas, after: Canvas, viewport: Size, selected?: string): Point | undefined {
  if (!relaidOut(before, after)) return undefined;
  const cells = (windows: CanvasWindow[]) => new Float64Array(windows.flatMap((w) => [w.x, w.y, w.w, w.h]));
  const keys = (windows: CanvasWindow[]) => windows.map((w) => w.key);
  const [x, y] = kit.canvasMovement(keys(before.windows), cells(before.windows), keys(after.windows), cells(after.windows), camera(from), viewport.w, viewport.h, selected);
  return x === undefined ? undefined : { x, y };
}

/** The view panned with what moved `by` board pixels, so it shows where it did, at the same zoom. */
export function panWith(view: View, by: Point): View {
  return { ...view, x: view.x - by.x * view.zoom, y: view.y - by.y * view.zoom };
}

// MARK: The chat view

/** What every window shows: its agent's chat, or its terminal screen. */
export type CanvasMode = "chat" | "terminal";

/** A saved mode; the chat for anything else, as when nothing was saved. */
export function canvasMode(value: unknown): CanvasMode {
  return value === "terminal" ? "terminal" : "chat";
}

/** Rows a window has unless a client draws it taller or shorter. */
export const DEFAULT_ROWS = 24;
/** The rows a window's title bar takes (30 pixels). */
export const TITLE_ROWS = 2;
/** The heights the board takes, in rows, and how many. */
export const MIN_ROWS = 8;
export const MAX_ROWS = 400;
export const MAX_SIZES = 500;

/**
 * A Chat view window's rows: its title bar over its whole latest exchange,
 * so nothing in it is cut off, at least 8 and at most 400.
 */
export function chatRows(contentPx: number): number {
  return Math.min(MAX_ROWS, Math.max(MIN_ROWS, TITLE_ROWS + Math.ceil(Math.max(0, contentPx) / CELL_H)));
}

/** What every read, move, and tidy of the board says about how it is drawn: the heights that are not 24 rows, and whether ended conversations show. */
export function boardArgs(rows: ReadonlyMap<string, number>, exited: boolean): { sizes?: CanvasSize[]; exited?: true } | undefined {
  const sizes = sizesToSend(rows);
  if (!sizes.length && !exited) return undefined;
  return { ...(sizes.length && { sizes }), ...(exited && { exited: true as const }) };
}

/** The `sizes` a read sends: the windows drawn taller or shorter than 24 rows, at most 500. */
export function sizesToSend(rows: ReadonlyMap<string, number>): CanvasSize[] {
  return [...rows]
    .filter(([, h]) => h !== DEFAULT_ROWS)
    .slice(0, MAX_SIZES)
    .map(([key, h]) => ({ key, h }));
}

/** Whether two sets of heights would lay the board out the same. */
export function sameSizes(a: ReadonlyMap<string, number>, b: ReadonlyMap<string, number>): boolean {
  const left = sizesToSend(a);
  const right = sizesToSend(b);
  return left.length === right.length && left.every((size) => b.get(size.key) === size.h);
}

/** The windows that show their chats, each measuring the rows it needs: in Chat view, those whose agents have a chat here. */
export function chatWindows(windows: readonly CanvasWindow[], mode: CanvasMode, hasChat: (topic: string) => boolean): string[] {
  return mode === "chat" ? windows.filter((w) => w.topic && hasChat(w.topic)).map((w) => w.key) : [];
}

/** The longest a board just opened stays hidden waiting to be laid out, once its first read is in. */
export const LAYOUT_WAIT_MS = 3000;

/**
 * Whether a board just opened is laid out for good, so it shows without
 * resizing: every window showing its chat (`chats`) has measured its rows,
 * the rows measured are those sent, and the board in hand was read with them
 * (`read`, nothing before its first read).
 */
export function laidOut(chats: readonly string[], measured: ReadonlyMap<string, number>, sent: ReadonlyMap<string, number>, read: ReadonlyMap<string, number> | undefined): boolean {
  return !!read && chats.every((key) => measured.has(key)) && sameSizes(measured, sent) && sameSizes(sent, read);
}

/** What a window shows of its chat. */
export interface Glance {
  /** The owner's newest message. */
  owner?: Message;
  /** The newest thing the agent showed since: a response, thinking, a question, or the final reply. */
  agent?: Message;
  /** While it runs, the turn's status and plan, for its working line. */
  status?: Message;
}

/**
 * A chat at a glance, as its own view shows the messages: the owner's newest
 * message, the newest the agent showed after it (each response of a running
 * turn on its own, thinking only while it shows), and while running the
 * turn's status.
 */
export function glance(messages: readonly Message[], showThinking: boolean, running: boolean, showToolCalls = true): Glance {
  const expanded = messages.flatMap((m) => displayed(m, showThinking, showToolCalls));
  // A resolved question is one message, with the owner's typed replies to it inside.
  const shown = groupingQuestions(groupingImages(expanded.filter((m) => !isStatus(m))));
  const ownerAt = shown.findLastIndex((m) => m.from === "owner");
  return {
    owner: ownerAt >= 0 ? shown[ownerAt] : undefined,
    agent: shown.slice(ownerAt + 1).findLast((m) => m.from === "agent" && !isBlank(m)),
    status: running ? expanded.findLast(isStatus) : undefined,
  };
}

// MARK: Screens

/** At most this many screens per `screens` request. */
export const SCREENS_PER_POLL = 24;

/**
 * The chats whose screens to read: live windows in view with a terminal and
 * a chat, the selected one first and then the most central, at most `limit`.
 */
export function pollOrder(windows: CanvasWindow[], from: View, viewport: Size, selected?: string, limit = SCREENS_PER_POLL): string[] {
  const flags = new Uint8Array(windows.map((w) => (w.terminal ? 1 : 0) | (w.exited ? 2 : 0)));
  const cells = new Float64Array(windows.flatMap((w) => [w.x, w.y, w.w, w.h]));
  return kit.pollOrder(windows.map((w) => w.key), windows.map((w) => w.topic ?? ""), flags, cells, camera(from), viewport.w, viewport.h, selected, limit);
}

// MARK: Project colors

/** Projects' colors run 0 to 11. */
export const PROJECT_COLORS = 12;

/** A project's hue in degrees: 45 + 30 × its color. */
export function projectHue(color: number): number {
  return (((45 + 30 * color) % 360) + 360) % 360;
}

/** `#rrggbb` for a hue in degrees, saturation and lightness 0 to 1. */
export function hslHex(h: number, s: number, l: number): string {
  const hue = ((h % 360) + 360) % 360;
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((hue / 60) % 2) - 1));
  const m = l - c / 2;
  const sector = Math.floor(hue / 60);
  const [r, g, b] = [
    [c, x, 0],
    [x, c, 0],
    [0, c, x],
    [0, x, c],
    [x, 0, c],
    [c, 0, x],
  ][sector];
  return "#" + [r, g, b].map((v) => Math.round((v + m) * 255).toString(16).padStart(2, "0")).join("");
}

/** What each project color is called, by its number: its hue from amber round to vermilion. */
export const PROJECT_COLOR_NAMES = ["Amber", "Lime", "Green", "Emerald", "Teal", "Sky", "Blue", "Indigo", "Purple", "Magenta", "Rose", "Vermilion"] as const;

/** Borders and labels in a project's color read at least this well on the board. */
export const PROJECT_CONTRAST = 4.5;

/**
 * Each theme's project colors: the saturation and lightness they start from,
 * the ground they must read on (the theme's raised paper), and which way the
 * lightness moves until they do.
 */
export const PROJECT_TONES = {
  light: { s: 0.65, l: 0.42, ground: "#f4f5f6", step: -0.01 },
  dark: { s: 0.7, l: 0.62, ground: "#141518", step: 0.01 },
} as const;

const projectColors = new Map<string, string>();

/**
 * A project's color in this theme, `#rrggbb`: its hue at the theme's
 * saturation and lightness, darker on a light board (or lighter on a dark one)
 * where that hue would not read there, as yellows and greens on a light one.
 */
export function projectColor(color: number, dark: boolean): string {
  const hue = projectHue(color);
  const id = `${hue}:${dark}`;
  let shown = projectColors.get(id);
  if (!shown) {
    const tone = dark ? PROJECT_TONES.dark : PROJECT_TONES.light;
    let l = tone.l;
    shown = hslHex(hue, tone.s, l);
    while (contrast(shown, tone.ground) < PROJECT_CONTRAST && l > 0.05 && l < 0.95) {
      l += tone.step;
      shown = hslHex(hue, tone.s, l);
    }
    projectColors.set(id, shown);
  }
  return shown;
}

// MARK: The tree

export interface TreeLine {
  /** The parent frame's project. */
  parent: string;
  child: string;
  /** The parent's color, which the line is drawn in. */
  color: number;
  /** An SVG path, in board pixels. */
  d: string;
  from: Point;
  to: Point;
}

/**
 * An elbow from the middle of the parent's bottom edge down halfway to the
 * child's top, across, and down into the middle of the child's top edge
 * (board pixels). A child above its parent is joined the same way, so the
 * line runs up instead.
 */
export function treeRoute(parent: Rect, child: Rect): Pick<TreeLine, "d" | "from" | "to"> {
  const [fx, fy, , middle, , , tx, ty] = kit.treeRoute(flat(parent), flat(child));
  return { d: `M ${fx} ${fy} V ${middle} H ${tx} V ${ty}`, from: { x: fx, y: fy }, to: { x: tx, y: ty } };
}

/** A line from each frame to its parent frame, where that is on the board. */
export function treeLines(frames: CanvasFrame[]): TreeLine[] {
  const byProject = new Map(frames.map((f) => [f.project, f]));
  return frames.flatMap((f) => {
    const parent = f.parent !== undefined && f.parent !== f.project ? byProject.get(f.parent) : undefined;
    return parent ? [{ parent: parent.project, child: f.project, color: parent.color, ...treeRoute(pixels(parent), pixels(f)) }] : [];
  });
}

// MARK: Edges

export interface Edge {
  parent: string;
  child: string;
}

/** A line from each window, or note, to every window it started that is on the board. */
export function edges(windows: CanvasWindow[], notes: CanvasNote[] = []): Edge[] {
  const keys = new Set([...windows, ...notes].map((w) => w.key));
  return windows.filter((w) => w.parent && w.parent !== w.key && keys.has(w.parent)).map((w) => ({ parent: w.parent!, child: w.key }));
}

export interface EdgeRoute {
  /** An SVG path. */
  d: string;
  from: Point;
  to: Point;
}

/**
 * A smooth curve from the middle of the parent's bottom edge to the middle of
 * the child's top (board pixels). A child that is not below its parent, as one
 * beside it in a row of frames, is joined side to side instead, so the line
 * never doubles back over either window.
 */
export function edgeRoute(parent: Rect, child: Rect): EdgeRoute {
  const [fx, fy, ax, ay, bx, by, tx, ty] = kit.edgeRoute(flat(parent), flat(child), 48);
  return { d: `M ${fx} ${fy} C ${ax} ${ay} ${bx} ${by} ${tx} ${ty}`, from: { x: fx, y: fy }, to: { x: tx, y: ty } };
}

// MARK: Undo

/** One of the owner's changes: where its windows were, and where they went. */
export interface Change {
  before: CanvasMove[];
  after: CanvasMove[];
}

export interface Moves {
  done: Change[];
  undone: Change[];
}

export const NO_MOVES: Moves = { done: [], undone: [] };
const KEPT = 100;

/** The change from where windows were to where these windows are now; nothing if none moved. */
export function change(before: CanvasMove[], now: { key: string; x: number; y: number }[]): Change | undefined {
  const was = new Map(before.map((m) => [m.key, m]));
  const moved = now.filter((w) => {
    const old = was.get(w.key);
    return old && (old.x !== w.x || old.y !== w.y);
  });
  if (!moved.length) return undefined;
  return { before: moved.map((w) => was.get(w.key)!), after: positions(moved) };
}

export function record(moves: Moves, change: Change): Moves {
  return { done: [...moves.done, change].slice(-KEPT), undone: [] };
}

/** Undoing the latest change: the moves that put its windows back that are still on the board. */
export function undo(moves: Moves, live: ReadonlySet<string>): { moves: Moves; send: CanvasMove[] } | undefined {
  const last = moves.done.at(-1);
  if (!last) return undefined;
  return { moves: { done: moves.done.slice(0, -1), undone: [...moves.undone, last] }, send: last.before.filter((m) => live.has(m.key)) };
}

export function redo(moves: Moves, live: ReadonlySet<string>): { moves: Moves; send: CanvasMove[] } | undefined {
  const next = moves.undone.at(-1);
  if (!next) return undefined;
  return { moves: { done: [...moves.done, next], undone: moves.undone.slice(0, -1) }, send: next.after.filter((m) => live.has(m.key)) };
}

// MARK: The minimap

/** How the minimap draws the board: `board * scale + (x, y)`, fitting `area` with a margin. */
export interface MapScale {
  scale: number;
  x: number;
  y: number;
}

export function mapScale(area: Rect, size: Size, margin = 8): MapScale {
  const [x, y, scale] = kit.mapScale(flat(area), size.w, size.h, margin);
  return { scale, x, y };
}

/** The board point under a minimap point. */
export function fromMap(map: MapScale, at: Point): Point {
  return { x: (at.x - map.x) / map.scale, y: (at.y - map.y) / map.scale };
}

/** What `canvas_color` names for a frame: its project, and for a shared one its person. */
export function colorTarget(frame: CanvasFrame): { project: string; person?: string } {
  if (!frame.person || !frame.shared_by) return { project: frame.project };
  const suffix = ` · ${frame.shared_by}`;
  return { project: frame.project.endsWith(suffix) ? frame.project.slice(0, -suffix.length) : frame.project, person: frame.person };
}
