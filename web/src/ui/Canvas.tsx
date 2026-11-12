// The canvas, the overview on a desktop: every live agent's terminal as a
// window on a board, one frame per project in the project's color, the frames
// a tree under the Master's, lines from each agent to those it launched, and
// the overview's lists beside it. The owner pans, zooms, drags windows and
// frames (saved on the server), and prompts the selected window.
import { CalendarClock, Check, CircleX, Clock, History, Maximize, MessageSquareText, Minus, MoreHorizontal, PanelRightOpen, Plus, Redo2, RotateCcw, Undo2, WandSparkles } from "lucide-react";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  CELL_H,
  CELL_W,
  type Canvas,
  type CanvasFrame,
  type CanvasMode,
  type CanvasNote,
  type CanvasWindow,
  type MapScale,
  type Moves,
  NO_MOVES,
  PROJECT_COLOR_NAMES,
  type Point,
  type Rect,
  type Size,
  type View,
  LAYOUT_WAIT_MS,
  ZOOM_STEP,
  anchorMoved,
  atMostZoom,
  between,
  cellDelta,
  centreOn,
  change,
  colorTarget,
  contentBounds,
  dotSpacing,
  edgeRoute,
  edges,
  chatRows,
  chatWindows,
  fit,
  fromMap,
  glance,
  laidOut,
  mapScale,
  movable,
  panWith,
  pixels,
  pollOrder,
  positions,
  projectColor,
  reading,
  record,
  redo,
  toBoard,
  toScreen,
  treeLines,
  undo,
  visible,
  windowFrameState,
  withMoves,
  zoomAt,
  zoomedBy,
} from "../kit/canvas";
import { SharedMark } from "./Sharing";
import { type Glide, MIN_SPEED, type Sample, boundedVelocity, glide, glideOffset, glideRoom, glideSpeed, keep, velocity } from "../kit/inertia";
import { type AgentMachine, type Message, type Topic, inFlight, machineDown, stateLabel } from "../kit/models";
import { belowButton, menuKey } from "../kit/press";
import { PALETTES, type Screen, type TermPalette, fontFor, runStyle } from "../kit/screen";
import { type AgentInfo, shortLimit } from "../kit/usage";
import { useScreen, screens } from "../model/screens";
import { readLocal, writeLocal } from "../model/storage";
import { store, useApp } from "../model/store";
import { WorkingBar } from "./Bars";
import { Avatar, Button, type Confirmation, ConfirmDialog, DeletesIn, Empty, KeptMark, MachineMark, Menu, type MenuItem, MutedMark, ProviderIcon, Spinner, TeamTags, cx, mod, useMenu } from "./common";
import { Composer } from "./Composer";
import { DeliveryMark, MessageRow } from "./MessageRow";
import { OverviewPanel, PROVIDERS, Peek } from "./Overview";
import { ListsButton, ListsSheet } from "./ListsSheet";
import { resumeConfirmation, useChatActions } from "./chatActions";
import { press } from "./press";
import { usePinch } from "./touch";
import { Meter, UsageDialog } from "./Usage";

/** The overview: the canvas, with its lists beside it, or in a sheet over it on a phone. */
export function Home({ narrow }: { narrow: boolean }) {
  // A phone's home is the chat list alone: the board waits until it is opened.
  const home = useApp((s) => s.route.kind === "home");
  return narrow && home ? null : <CanvasScreen narrow={narrow} />;
}

/** Rereads the board when any agent changes, and every 10 seconds while it shows. */
function useCanvasReads() {
  const linked = useApp((s) => s.link.kind === "online");
  const topics = useApp((s) => s.state.topics);
  // While the board shows, its reads give the lists their colours too.
  useEffect(() => store.boardShown(), []);
  useEffect(() => {
    if (!linked) return;
    const timer = setTimeout(() => void store.refreshCanvas(), 300);
    return () => clearTimeout(timer);
  }, [linked, topics]);
  useEffect(() => {
    if (!linked) return;
    const timer = setInterval(() => document.visibilityState === "visible" && void store.refreshCanvas(), 10_000);
    return () => clearInterval(timer);
  }, [linked]);
}

/** While the canvas shows, no swipe or overscroll leaves the page: sideways it would go back or forward. */
function useNoSwipeNavigation() {
  useEffect(() => {
    const root = document.documentElement;
    root.classList.add("on-canvas");
    return () => root.classList.remove("on-canvas");
  }, []);
}

function CanvasScreen({ narrow }: { narrow: boolean }) {
  const raw = useApp((s) => s.canvas);
  const held = useApp((s) => s.canvasMoves);
  const error = useApp((s) => s.canvasError);
  const canvas = useMemo(() => raw && withMoves(raw, held), [raw, held]);
  // Open by default where there is room beside the board; each browser remembers its choice.
  const [panel, setPanel] = useState(() => readLocal("canvasPanel", window.innerWidth >= 1500));
  const showPanel = (open: boolean) => {
    setPanel(open);
    writeLocal("canvasPanel", open);
  };
  // On a phone the lists open over the board, as iOS's sheet.
  const [sheet, setSheet] = useState(false);
  const closeSheet = useCallback(() => setSheet(false), []);
  const beside = panel && !narrow;
  useCanvasReads();
  useNoSwipeNavigation();
  return (
    <main className={cx("screen canvas", beside && "has-panel", narrow && "is-narrow")} aria-label="Overview">
      <div className="canvas__stage">
        {canvas ? (
          <Board canvas={canvas} />
        ) : error ? (
          <div className="canvas__state">
            <Empty title="The canvas is unavailable">{error}</Empty>
          </div>
        ) : (
          <CanvasLoading />
        )}
        {narrow ? (
          <div className="canvas__overlay canvas__corner">
            <ListsButton onClick={() => setSheet(true)} />
          </div>
        ) : (
          !panel && (
            <div className="canvas__overlay canvas__corner">
              <Button variant="secondary" size="sm" icon={<PanelRightOpen size={16} />} label="Show the side panel" onClick={() => showPanel(true)} />
            </div>
          )
        )}
      </div>
      {sheet && narrow && <ListsSheet onClose={closeSheet} />}
      {beside && (
        <aside className="canvas__panel" aria-label="Overview panel">
          <OverviewPanel onClose={() => showPanel(false)} />
        </aside>
      )}
    </main>
  );
}

/** The board's quiet loader, while it is read and laid out. */
function CanvasLoading() {
  return (
    <div className="canvas__state" role="status" aria-label="Reading the canvas">
      <Spinner size={20} label="Reading the canvas" />
    </div>
  );
}

// MARK: Pointer and view helpers

/**
 * Whether an event happened inside the element handling it. React passes
 * events up from portals, so a menu or dialog a window opened would otherwise
 * drag or open that window.
 */
const within = (event: React.SyntheticEvent) => event.currentTarget.contains(event.target as Node);

function useSize(ref: React.RefObject<HTMLElement | null>): Size {
  const [size, setSize] = useState<Size>({ w: 0, h: 0 });
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const measure = () => setSize((s) => (s.w === el.clientWidth && s.h === el.clientHeight ? s : { w: el.clientWidth, h: el.clientHeight }));
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref]);
  return size;
}

/** Whether the theme shows dark, following the system unless Settings pick one. */
function useDark(): boolean {
  const appearance = useApp((s) => s.appearance);
  const [system, setSystem] = useState(() => matchMedia("(prefers-color-scheme: dark)").matches);
  useEffect(() => {
    const query = matchMedia("(prefers-color-scheme: dark)");
    const change = () => setSystem(query.matches);
    query.addEventListener("change", change);
    return () => query.removeEventListener("change", change);
  }, []);
  return appearance === "system" ? system : appearance === "dark";
}

/** A monospace character's width per pixel of font size, measured once the font has loaded. */
function useAdvance(): number {
  const [advance, setAdvance] = useState(0.6);
  useEffect(() => {
    let alive = true;
    void document.fonts.load('100px "Geist Mono"').then(() => {
      const context = document.createElement("canvas").getContext("2d");
      if (!context || !alive) return;
      context.font = '100px "Geist Mono", ui-monospace, monospace';
      const width = context.measureText("0".repeat(10)).width / 1000;
      if (width > 0.3 && width < 1) setAdvance(width);
    });
    return () => {
      alive = false;
    };
  }, []);
  return advance;
}

/** The screen's inset in its window's body, in board pixels (as `.term` in app.css). */
const INSET = 8;
/** A screen row is this many times its font size. */
const LINE = 1.22;

// MARK: The board

type Drag = { keys: string[]; dx: number; dy: number };
/** A window's actions menu asked to open at a point on screen, by a right-click, a held press, or the keyboard. */
type MenuRequest = { key: string; at: Point };

/** The ⋯ button of a window that has an actions menu. */
const menuButton = (element: Element | null | undefined) => element?.closest("[data-window]")?.querySelector<HTMLElement>(".canvas-window__more") ?? undefined;

/** Room kept at the board's bottom for its toolbar when fitting or bringing a window close (iOS's 64 pt). */
const TOOLBAR_ROOM = 64;
/** What Fit All keeps clear around the windows (iOS's 16 pt). */
const FIT_PADDING = 16;
/** How long an animated camera move takes. */
const FLIGHT_MS = 300;
/** A second tap within this long, and 30 px, is a double tap (iOS's 0.4 s). */
const DOUBLE_TAP_MS = 400;
/** Two fingers down and up within this long, barely moving, are a tap. */
const TWO_FINGER_TAP_MS = 300;
/** How long a mouse click waits for a second click before it brings its window close. */
const DOUBLE_CLICK_MS = 250;
/** Whether the board kept everything in view when it was left, for coming back from a chat. */
let boardFitting = true;

function Board({ canvas }: { canvas: Canvas }) {
  const viewport = useRef<HTMLDivElement>(null);
  const board = useRef<HTMLDivElement>(null);
  const size = useSize(viewport);
  const dark = useDark();
  const palette = dark ? PALETTES.dark : PALETTES.light;
  const advance = useAdvance();
  const mode = useApp((s) => s.canvasMode);
  const exited = useApp((s) => s.canvasExited);
  // Back from a chat, the board is as it was; otherwise a view the owner made is kept for this browser, or everything shows.
  const [view, setViewState] = useState<View | undefined>(() => store.canvasView ?? readLocal<View | undefined>("canvasView", undefined));
  /**
   * Until the owner moves the board, it keeps everything in view, as on iOS:
   * it fits again when its content or width changes. A view the owner made
   * (kept for this browser) is theirs until Fit All.
   */
  const fitting = useRef(store.canvasView ? boardFitting : !view);
  /** A selection a menu, a drag, or coming back from a chat made: the board does not move for it. */
  const still = useRef(!!store.canvasSelected);
  useEffect(() => () => void (boardFitting = fitting.current), []);
  const [selected, setSelected] = useState<string | undefined>(() => store.canvasSelected);
  useEffect(() => {
    store.canvasView = view;
  }, [view]);
  useEffect(() => {
    store.canvasSelected = selected;
  }, [selected]);
  const [drag, setDrag] = useState<Drag>();
  const [moves, setMoves] = useState<Moves>(NO_MOVES);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [menu, setMenu] = useState<MenuRequest>();
  const [tidying, setTidying] = useState(false);
  /** Whether the board shows: not until it is laid out with its chats' heights, and from then on. */
  const [shows, setShows] = useState(false);
  const latest = useRef({ canvas, view, size, selected, moves, mode, shows });
  latest.current = { canvas, view, size, selected, moves, mode, shows };

  // The rows each Chat view window needs, sent with every read once they settle; Terminal view windows are 24.
  const rows = useRef(new Map(store.canvasSizes));
  const rowsTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  /**
   * Opening, the board stays hidden until it is laid out once with every
   * chat's height and the fonts they are measured in, so it never resizes as
   * it appears; a slow or failed read shows it anyway, `LAYOUT_WAIT_MS` after
   * the first. Nothing hides it again.
   */
  const showWhenLaidOut = useCallback(() => {
    const { canvas, mode, shows } = latest.current;
    if (shows || document.fonts.status !== "loaded") return;
    const chats = chatWindows(canvas.windows, mode, (topic) => !!store.view.topics[topic]);
    if (laidOut(chats, rows.current, store.canvasSizes, store.canvasReadWith)) setShows(true);
  }, []);
  const settleRows = useCallback(() => {
    clearTimeout(rowsTimer.current);
    rowsTimer.current = setTimeout(() => {
      rowsTimer.current = undefined;
      store.setCanvasSizes(new Map(rows.current));
      // Rows that came back to those sent start no read, and may leave it laid out already.
      showWhenLaidOut();
    }, 300);
  }, [showWhenLaidOut]);
  const reportRows = useCallback(
    (key: string, count: number) => {
      if (rows.current.get(key) === count) return;
      rows.current.set(key, count);
      settleRows();
    },
    [settleRows],
  );
  // Before the board can show: rows of windows no longer showing a chat go.
  useLayoutEffect(() => {
    const keep = new Set(chatWindows(canvas.windows, mode, (topic) => !!store.view.topics[topic]));
    let changed = false;
    for (const key of rows.current.keys()) if (!keep.has(key)) changed = rows.current.delete(key) || changed;
    if (changed) settleRows();
  }, [canvas, mode, settleRows]);
  // Its chats have measured themselves by now; after every read, it may be laid out.
  useLayoutEffect(() => {
    if (!shows) showWhenLaidOut();
  });
  useEffect(() => {
    if (shows) return;
    // Fonts that load change the chats' heights, which then settle again before it can show.
    document.fonts.addEventListener("loadingdone", settleRows);
    const timer = setTimeout(() => setShows(true), LAYOUT_WAIT_MS);
    return () => {
      document.fonts.removeEventListener("loadingdone", settleRows);
      clearTimeout(timer);
    };
  }, [shows, settleRows]);
  // Leaving the board sends what was still settling.
  useEffect(
    () => () => {
      if (rowsTimer.current === undefined) return;
      clearTimeout(rowsTimer.current);
      rowsTimer.current = undefined;
      store.setCanvasSizes(new Map(rows.current));
    },
    [],
  );

  const settle = useRef<ReturnType<typeof setTimeout>>(undefined);
  /** Keeps the view for this browser once it stops moving, and draws the board sharp again. */
  const keepView = useCallback(() => {
    clearTimeout(settle.current);
    settle.current = setTimeout(() => {
      board.current?.removeAttribute("data-moving");
      writeLocal("canvasView", latest.current.view);
    }, 250);
  }, []);
  /** Moves the view; while it keeps moving the board is one layer, and drawn sharp again once it stops. */
  const moveView = useCallback(
    (next: View | ((view: View) => View), keep = true) => {
      setViewState((current) => {
        const value = typeof next === "function" ? (current ? next(current) : current) : next;
        if (keep && value) {
          board.current?.setAttribute("data-moving", "");
          keepView();
        }
        return value;
      });
    },
    [keepView],
  );

  // A finger's flick glides on, slowing as on iOS, until it ends or anything else moves the view.
  const gliding = useRef<{ frame: number; glide: Glide; start: number }>(undefined);
  /** Stops the glide, if one is going; whether it was still visibly moving, so the press that stopped it only caught it. */
  const stopGlide = useCallback(() => {
    const current = gliding.current;
    if (!current) return false;
    cancelAnimationFrame(current.frame);
    gliding.current = undefined;
    return glideSpeed(current.glide, performance.now() - current.start) >= MIN_SPEED;
  }, []);
  const startGlide = useCallback(
    (at: Point) => {
      // It stops before the board's content leaves the view, as on iOS.
      const { canvas, view, size } = latest.current;
      const content = contentBounds(canvas);
      const g = glide(content && view ? boundedVelocity(at, glideRoom(toScreen(view, content), size)) : at);
      if (!g || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
      const start = performance.now();
      let gone: Point = { x: 0, y: 0 };
      const step = (now: number) => {
        const d = glideOffset(g, now - start);
        const by = { x: d.x - gone.x, y: d.y - gone.y };
        gone = d;
        if (by.x || by.y) moveView((v) => ({ ...v, x: v.x + by.x, y: v.y + by.y }));
        gliding.current = now - start < g.duration ? { frame: requestAnimationFrame(step), glide: g, start } : undefined;
      };
      gliding.current = { frame: requestAnimationFrame(step), glide: g, start };
    },
    [moveView],
  );
  // Animated moves: a tap bringing a window close, a double tap, two fingers' tap, as iOS flies its camera.
  const flight = useRef<{ frame: number; target: View }>(undefined);
  const stopFlight = useCallback(() => {
    if (!flight.current) return;
    cancelAnimationFrame(flight.current.frame);
    flight.current = undefined;
  }, []);
  /**
   * Moves the view to `target` over 0.3 s, easing out, keeping the board point
   * under `anchor` on a straight course; a gesture or a button stops it where it is.
   */
  const fly = useCallback(
    (target: View, anchor: Point) => {
      stopFlight();
      stopGlide();
      const from = latest.current.view;
      if (!from || matchMedia("(prefers-reduced-motion: reduce)").matches) return moveView(target, false);
      const start = performance.now();
      const step = (now: number) => {
        const t = Math.min(1, (now - start) / FLIGHT_MS);
        moveView(between(from, target, anchor, 1 - (1 - t) ** 3), false);
        flight.current = t < 1 ? { frame: requestAnimationFrame(step), target } : undefined;
      };
      flight.current = { frame: requestAnimationFrame(step), target };
    },
    [moveView, stopFlight, stopGlide],
  );
  /** Moves the view as the owner asks, which stops a glide or a flight, and ends keeping everything in view. */
  const setView = useCallback(
    (next: View | ((view: View) => View), keep = true) => {
      stopGlide();
      stopFlight();
      if (keep) fitting.current = false;
      moveView(next, keep);
    },
    [stopGlide, stopFlight, moveView],
  );
  // Two fingers zoom around the point between them and pan with it, as on iOS.
  const pinching = usePinch(viewport, ({ scale, at, by }) => {
    if (!latest.current.shows) return;
    setView((v) => {
      const z = zoomAt(v, at, v.zoom * scale);
      return { ...z, x: z.x + by.x, y: z.y + by.y };
    });
  });
  /** Whether the press going down caught a glide, which is all it does unless it pans or is held. */
  const caught = useRef(false);
  useEffect(() => {
    const el = viewport.current;
    if (!el) return;
    let before = false;
    const down = (event: PointerEvent) => {
      // A second press stops a click's zoom still waiting for a double click.
      clearTimeout(clickZoom.current);
      clickZoom.current = undefined;
      before = caught.current;
      // The toolbar, the minimap, and the prompt act as ever; only the board's own presses just catch it.
      caught.current = stopGlide() && !(event.target as Element).closest(".canvas__overlay");
    };
    // Its click presses nothing, and a double click it begins or ends opens nothing; the keyboard's clicks are the owner's.
    const swallow = (event: MouseEvent) => {
      // A finger's double tap zooms; it never opens a chat or a project.
      if (event.detail && (caught.current || (event.type === "dblclick" && (before || touching.current)))) {
        event.stopPropagation();
        event.preventDefault();
      }
    };
    el.addEventListener("pointerdown", down, true);
    el.addEventListener("click", swallow, true);
    el.addEventListener("dblclick", swallow, true);
    return () => {
      el.removeEventListener("pointerdown", down, true);
      el.removeEventListener("click", swallow, true);
      el.removeEventListener("dblclick", swallow, true);
      stopGlide();
    };
  }, [stopGlide]);

  /** The view that shows every window, above the toolbar. */
  const fitView = useCallback((): View | undefined => {
    const { canvas, size } = latest.current;
    if (!size.w || size.h <= TOOLBAR_ROOM) return undefined;
    const room = { w: size.w, h: size.h - TOOLBAR_ROOM };
    const content = contentBounds(canvas);
    return content ? fit(content, room, FIT_PADDING) : centreOn({ x: 0, y: 0 }, room, 1);
  }, []);
  /** Shows every window and keeps them in view until the owner moves the board; the view kept for this browser goes. */
  const fitAll = useCallback(() => {
    const next = fitView();
    if (!next) return;
    stopGlide();
    stopFlight();
    fitting.current = true;
    writeLocal("canvasView", undefined);
    moveView(next, false);
  }, [fitView, stopGlide, stopFlight, moveView]);
  // Fitted as it shows, laid out, before it is drawn; and again whenever its content or width changes while it keeps everything in view.
  const bounds = contentBounds(canvas);
  const boundsKey = bounds ? `${bounds.x} ${bounds.y} ${bounds.w} ${bounds.h}` : "";
  const sized = useRef(size);
  useLayoutEffect(() => {
    const before = sized.current;
    sized.current = size;
    if (!shows || !size.w || !size.h) return;
    if (focusing.current) return focusOn(focusing.current);
    if (!view || (fitting.current && (size.w !== before.w || !latest.current.selected))) return fitAll();
    // Shorter, as when the prompt box docks: the selected window moves up into view.
    if (size.h < before.h) reveal();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shows, size.w, size.h]);
  useLayoutEffect(() => {
    if (shows && view && fitting.current && !flight.current) fitAll();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [boundsKey]);

  /** The window being brought close once the prompt box has made room. */
  const focusing = useRef<string>(undefined);
  /** Brings a window close enough to read, above the toolbar: as wide as the area, its top in view (iOS's `CanvasCamera.reading`). */
  const focusOn = useCallback(
    (key: string) => {
      focusing.current = undefined;
      const { canvas, size } = latest.current;
      const w = canvas.windows.find((x) => x.key === key);
      if (!w || !size.w || size.h <= TOOLBAR_ROOM) return;
      const area = { x: 0, y: 0, w: size.w, h: size.h - TOOLBAR_ROOM };
      fly(reading(pixels(w), area), { x: area.w / 2, y: area.h / 2 });
    },
    [fly],
  );
  /**
   * Selects a tapped or clicked window and brings it close to read. With the
   * prompt box already up, at once; else once it has docked and made the board
   * shorter, or after a moment if the board's size never changes.
   */
  /** A mouse click's zoom, held back for a double click's second press, which opens the chat or the menu instead. */
  const clickZoom = useRef<ReturnType<typeof setTimeout>>(undefined);
  const select = useCallback(
    (key: string, mouse = false) => {
      still.current = false;
      const promptShows = !!latest.current.selected;
      setSelected(key);
      fitting.current = false;
      const bring = () => {
        if (promptShows || latest.current.selected !== key) return focusOn(key);
        focusing.current = key;
        setTimeout(() => {
          if (focusing.current === key) focusOn(key);
        }, 350);
      };
      clearTimeout(clickZoom.current);
      if (!mouse) return bring();
      // The prompt box docks at once; the window comes close unless a second press follows.
      clickZoom.current = setTimeout(() => {
        clickZoom.current = undefined;
        if (latest.current.selected === key) focusOn(key);
      }, DOUBLE_CLICK_MS);
    },
    [focusOn],
  );

  const deselect = useCallback(() => {
    focusing.current = undefined;
    setSelected(undefined);
  }, []);
  /** Pans the selected window up into view when the docked prompt box covers it, keeping its title bar on screen. */
  const reveal = useCallback(() => {
    if (still.current) return;
    const { canvas, view, size, selected } = latest.current;
    const w = selected ? canvas.windows.find((x) => x.key === selected) : undefined;
    if (!view || !w || flight.current) return;
    const rect = toScreen(view, pixels(w));
    const bottom = size.h - TOOLBAR_ROOM;
    if (rect.y + rect.h <= bottom) return;
    const lift = Math.min(rect.y + rect.h - bottom, Math.max(0, rect.y - 8));
    if (lift > 0) moveView((v) => ({ ...v, y: v.y - lift }), false);
  }, [moveView]);
  /** Twice as close where the finger is, from where a move under way lands; at the closest, back to everything. */
  const zoomIn = useCallback(
    (at: Point) => {
      const current = latest.current.view;
      if (!current) return;
      focusing.current = undefined;
      const base = flight.current?.target ?? current;
      if (atMostZoom(base)) {
        const all = fitView();
        if (!all) return;
        fitting.current = true;
        writeLocal("canvasView", undefined);
        return fly(all, { x: latest.current.size.w / 2, y: latest.current.size.h / 2 });
      }
      fitting.current = false;
      fly(zoomedBy(base, 2, toBoard(current, at), at), at);
    },
    [fitView, fly],
  );
  /** Half as close around two fingers' midpoint. */
  const zoomOut = useCallback(
    (at: Point) => {
      const current = latest.current.view;
      if (!current) return;
      focusing.current = undefined;
      fitting.current = false;
      fly(zoomedBy(flight.current?.target ?? current, 0.5, toBoard(current, at), at), at);
    },
    [fly],
  );
  // Two fingers tapped together, not pinched, zoom out, as on iOS.
  useEffect(() => {
    const el = viewport.current;
    if (!el) return;
    let tap: { t: number; points: Point[]; moved: number } | undefined;
    const points = (event: TouchEvent) => [...event.touches].map((t) => ({ x: t.clientX, y: t.clientY }));
    const start = (event: TouchEvent) => {
      if (event.touches.length === 2 && !tap) tap = { t: event.timeStamp, points: points(event), moved: 0 };
      else if (event.touches.length > 2) tap = undefined;
    };
    const move = (event: TouchEvent) => {
      if (!tap || event.touches.length !== 2) return;
      const now = points(event);
      tap.moved = Math.max(tap.moved, ...now.map((p, i) => Math.hypot(p.x - tap!.points[i].x, p.y - tap!.points[i].y)));
    };
    const end = (event: TouchEvent) => {
      if (!tap || event.touches.length) return;
      const done = tap;
      tap = undefined;
      if (event.timeStamp - done.t > TWO_FINGER_TAP_MS || done.moved > 12 || !latest.current.shows) return;
      const rect = el.getBoundingClientRect();
      zoomOut({ x: (done.points[0].x + done.points[1].x) / 2 - rect.left, y: (done.points[0].y + done.points[1].y) / 2 - rect.top });
    };
    el.addEventListener("touchstart", start, { passive: true });
    el.addEventListener("touchmove", move, { passive: true });
    el.addEventListener("touchend", end);
    el.addEventListener("touchcancel", () => void (tap = undefined));
    return () => {
      el.removeEventListener("touchstart", start);
      el.removeEventListener("touchmove", move);
      el.removeEventListener("touchend", end);
    };
  }, [zoomOut]);
  /** The last finger tap on the board, for a double tap. */
  const lastTap = useRef<{ t: number; x: number; y: number }>(undefined);
  /** Whether the last press was a finger's: its double tap zooms, and opens nothing. */
  const touching = useRef(false);

  /** How far, in board pixels, the view has panned with the board laid out anew, so a minimap drag carries on from there. */
  const [panned, setPanned] = useState<Point>({ x: 0, y: 0 });
  const laidOutAs = useRef(canvas);
  // Laid out anew once it shows, as when a growing reply makes its window taller, the board keeps what the
  // owner is looking at where it is on screen, before it is drawn. Pans, glides, and the wheel move the view
  // by steps from wherever it is, so they carry on from there, as a minimap drag does; a view the owner made
  // stays kept.
  useLayoutEffect(() => {
    const before = laidOutAs.current;
    laidOutAs.current = canvas;
    const { view, size, selected, shows } = latest.current;
    // While it keeps everything in view, it fits again instead.
    if (fitting.current) return;
    const by = view && shows ? anchorMoved(view, before, canvas, size, selected) : undefined;
    if (!by) return;
    moveView((v) => panWith(v, by), false);
    setPanned((p) => ({ x: p.x + by.x, y: p.y + by.y }));
    if (readLocal<View | undefined>("canvasView", undefined)) keepView();
  }, [canvas, moveView, keepView]);

  const shown = useMemo(() => {
    if (!drag || (!drag.dx && !drag.dy)) return canvas;
    const keys = new Set(drag.keys);
    return withMoves(canvas, new Map(movable(canvas).filter((w) => keys.has(w.key)).map((w) => [w.key, { x: w.x + drag.dx, y: w.y + drag.dy }])));
  }, [canvas, drag]);

  // An ended window offers Resume from history, so history is read once one shows.
  const ended = canvas.windows.some((w) => w.exited);
  useEffect(() => {
    if (ended && !store.history && !store.historyLoading) void store.refreshHistory();
  }, [ended]);

  // A selected window that left the board is no longer selected, nor is its menu still asked for.
  useEffect(() => {
    if (selected && !canvas.windows.some((w) => w.key === selected)) setSelected(undefined);
    if (menu && !canvas.windows.some((w) => w.key === menu.key)) setMenu(undefined);
  }, [canvas, selected, menu]);

  const live = useMemo(() => new Set(canvas.windows.map((w) => w.key)), [canvas]);
  const commit = useCallback((before: { key: string; x: number; y: number }[], dx: number, dy: number) => {
    const after = before.map((m) => ({ key: m.key, x: m.x + dx, y: m.y + dy }));
    setMoves((m) => record(m, { before, after }));
    void store.moveWindows(after);
  }, []);
  const undoMove = useCallback(() => {
    const { moves, canvas } = latest.current;
    const step = undo(moves, new Set(canvas.windows.map((w) => w.key)));
    if (!step) return;
    setMoves(step.moves);
    void store.moveWindows(step.send);
  }, []);
  const redoMove = useCallback(() => {
    const { moves, canvas } = latest.current;
    const step = redo(moves, new Set(canvas.windows.map((w) => w.key)));
    if (!step) return;
    setMoves(step.moves);
    void store.moveWindows(step.send);
  }, []);
  const tidy = async () => {
    const before = positions(movable(latest.current.canvas));
    setTidying(true);
    const done = await store.tidyCanvas();
    setTidying(false);
    const now = store.canvas;
    const moved = done && now && change(before, movable(now));
    if (moved) setMoves((m) => record(m, moved));
    if (done) fitAll();
  };

  /** Selects a window and opens its actions menu at a point on screen, as its ⋯ button would. */
  const openMenu = useCallback((key: string, at: Point) => {
    // The menu opens where it was asked: the board stays still beneath it, even as the prompt box docks.
    still.current = true;
    setSelected(key);
    setMenu({ key, at });
  }, []);
  const menuOpened = useCallback(() => setMenu(undefined), []);
  /**
   * Drags windows by their title bar, a frame by its header, or a note:
   * whole cells, saved on the drop. A press let go where it was selects its
   * window, or does `click`; held still, it opens the window's menu, or does
   * `held`.
   */
  const grab = useCallback(
    (event: React.PointerEvent, keys: string[], { selecting, held, click }: { selecting?: string; held?: (at: Point) => void; click?: () => void } = {}) => {
      if (event.button !== 0 || !within(event) || (event.target as HTMLElement).closest("button")) return;
      event.stopPropagation();
      const zoom = latest.current.view?.zoom ?? 1;
      const stopped = caught.current;
      // Held still on a window's title bar, the press opens its menu instead of moving it.
      const menuFor = selecting && menuButton(event.currentTarget) ? selecting : undefined;
      press(event, {
        move: (dx, dy) => {
          const d = cellDelta(dx, dy, zoom);
          setDrag((current) => (current && current.dx === d.x && current.dy === d.y ? current : { keys, dx: d.x, dy: d.y }));
        },
        end: (dx, dy, moved) => {
          setDrag(undefined);
          if (!moved && stopped) return;
          if (!moved) click?.();
          if (selecting) {
            // A window dragged is selected where it was dropped: the view stays as the owner left it.
            if (moved) {
              still.current = true;
              setSelected(selecting);
            }
            else if (!tapTwice(event)) select(selecting, event.pointerType === "mouse");
          }
          const d = cellDelta(dx, dy, zoom);
          if (!moved || (!d.x && !d.y)) return;
          const set = new Set(keys);
          commit(positions(movable(latest.current.canvas).filter((w) => set.has(w.key))), d.x, d.y);
        },
        hold: menuFor ? (at) => openMenu(menuFor, at) : held,
      });
    },
    [commit, openMenu, select],
  );
  const grabWindow = useCallback((event: React.PointerEvent, key: string) => grab(event, [key], { selecting: key }), [grab]);
  /** A frame's colors, chosen from its header: a right-click or a held press opens them. */
  const [colors, setColors] = useState<{ project: string; at: Point }>();
  const openColors = useCallback((project: string, at: Point) => setColors({ project, at }), []);
  const closeColors = useCallback(() => setColors(undefined), []);
  const grabFrame = useCallback(
    (event: React.PointerEvent, project: string) =>
      grab(
        event,
        movable(latest.current.canvas)
          .filter((w) => w.project === project)
          .map((w) => w.key),
        { held: (at) => openColors(project, at) },
      ),
    [grab, openColors],
  );
  /** A schedule's note: a click opens the schedule, a right-click or a held press offers to, and a drag moves it. */
  const [noteMenu, setNoteMenu] = useState<{ id: string; at: Point }>();
  const openNoteMenu = useCallback((id: string, at: Point) => setNoteMenu({ id, at }), []);
  const closeNoteMenu = useCallback(() => setNoteMenu(undefined), []);
  const grabNote = useCallback(
    (event: React.PointerEvent, note: CanvasNote) => grab(event, [note.key], { click: () => openSchedule(note.id), held: (at) => openNoteMenu(note.id, at) }),
    [grab, openNoteMenu],
  );
  const open = useCallback((w: CanvasWindow) => {
    if (w.topic) store.show({ kind: "topic", topic: w.topic });
  }, []);

  /**
   * Pans by dragging the board, a frame, or a window's screen, its chat or its
   * terminal; a finger's or a pen's pan glides on once let go. A click there
   * selects that window or none, and a press held anywhere on a window opens
   * its menu.
   */
  /**
   * A finger's second tap within 0.4 s and 30 px of its first zooms in 2× there,
   * as on iOS; whether this press was that second tap.
   */
  const tapTwice = (event: React.PointerEvent): boolean => {
    if (event.pointerType !== "touch") return false;
    const rect = viewport.current!.getBoundingClientRect();
    const at = { x: event.clientX - rect.left, y: event.clientY - rect.top };
    const last = lastTap.current;
    if (last && event.timeStamp - last.t < DOUBLE_TAP_MS && Math.hypot(at.x - last.x, at.y - last.y) < 30) {
      lastTap.current = undefined;
      zoomIn(at);
      return true;
    }
    lastTap.current = { t: event.timeStamp, ...at };
    return false;
  };
  const onPointerDown = (event: React.PointerEvent) => {
    touching.current = event.pointerType === "touch";
    // A second finger pinches; the first one's press stops panning meanwhile.
    if (event.button !== 0 || !event.isPrimary || !view || !shows || !within(event)) return;
    const target = event.target as HTMLElement;
    if (target.closest(".canvas__overlay, [data-handle], button, a, textarea, input")) return;
    let pinched = false;
    const key = target.closest<HTMLElement>("[data-window]")?.dataset.window;
    const stopped = caught.current;
    // A mouse's pan stops where it is let go; a trackpad's wheel brings its own glide.
    const glides = event.pointerType !== "mouse";
    let samples: Sample[] = [{ t: event.timeStamp, x: 0, y: 0 }];
    let gone: Point = { x: 0, y: 0 };
    press(event, {
      move: (dx, dy, e) => {
        const by = { x: dx - gone.x, y: dy - gone.y };
        gone = { x: dx, y: dy };
        if (pinching.current) pinched = true;
        if (pinched) return;
        setView((v) => ({ ...v, x: v.x + by.x, y: v.y + by.y }));
        if (glides) samples = keep(samples, { t: e.timeStamp, x: dx, y: dy });
      },
      end: (dx, dy, moved, e) => {
        if (pinched || pinching.current) return;
        if (moved) {
          if (glides && e.type === "pointerup") startGlide(velocity(keep(samples, { t: e.timeStamp, x: dx, y: dy })));
        } else if (!stopped && !tapTwice(event)) {
          if (key) select(key, event.pointerType === "mouse");
          else deselect();
        }
      },
      hold: key && menuButton(target) ? (at) => openMenu(key, at) : undefined,
    });
  };

  // The wheel or a trackpad pans; with Ctrl (or a pinch) it zooms around the pointer.
  // A sideways swipe is never the browser's, which would take it as going back or forward.
  useEffect(() => {
    const el = viewport.current;
    if (!el) return;
    const wheel = (event: WheelEvent) => {
      stopGlide();
      if ((event.target as HTMLElement).closest(".canvas__overlay")) {
        if (Math.abs(event.deltaX) > Math.abs(event.deltaY)) event.preventDefault();
        return;
      }
      event.preventDefault();
      if (!latest.current.shows) return;
      const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1;
      if (event.ctrlKey || event.metaKey) {
        const rect = el.getBoundingClientRect();
        const at = { x: event.clientX - rect.left, y: event.clientY - rect.top };
        const delta = Math.max(-60, Math.min(60, event.deltaY * unit));
        setView((v) => zoomAt(v, at, v.zoom * Math.exp(-delta * 0.01)));
      } else setView((v) => ({ ...v, x: v.x - event.deltaX * unit, y: v.y - event.deltaY * unit }));
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, [setView, stopGlide]);

  // Undo and redo the owner's moves; the menu key or Shift+F10 opens the selected window's menu; Escape lets go of it.
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement;
      if (event.defaultPrevented || !latest.current.shows || target.closest("input, textarea, select, [contenteditable]") || document.querySelector("dialog[open], .menu-layer")) return;
      const command = event.ctrlKey || event.metaKey;
      if (command && event.key.toLowerCase() === "z" && !event.altKey) {
        event.preventDefault();
        if (event.shiftKey) redoMove();
        else undoMove();
      } else if (command && event.key.toLowerCase() === "y") {
        event.preventDefault();
        redoMove();
      } else if (menuKey(event) && latest.current.selected) {
        const selected = latest.current.selected;
        const button = menuButton(viewport.current?.querySelector(`[data-window="${CSS.escape(selected)}"]`));
        if (!button) return;
        event.preventDefault();
        openMenu(selected, belowButton(button.getBoundingClientRect()));
      } else if (event.key === "Escape" && latest.current.selected) deselect();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [undoMove, redoMove, openMenu, deselect]);

  // The screens of the windows in view, about once a second, while windows show their terminals.
  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    const tick = async () => {
      const { canvas, view, size, selected, mode } = latest.current;
      if (mode === "terminal" && view && size.w && document.visibilityState === "visible" && store.isOnline) {
        const topics = pollOrder(canvas.windows, view, size, selected);
        if (topics.length) await screens.read(topics);
      }
      if (alive) timer = setTimeout(tick, 1000);
    };
    timer = setTimeout(tick, 100);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, []);

  const zoomBy = (factor: number) => setView((v) => zoomAt(v, { x: size.w / 2, y: size.h / 2 }, v.zoom * factor));
  const selectedWindow = shown.windows.find((w) => w.key === selected);
  const masterTopic = useApp((s) => s.masterTopic);
  const dots = view ? dotSpacing(view.zoom) : 24;
  const style = {
    "--term-bg": palette.bg,
    "--term-fg": palette.fg,
    backgroundSize: `${dots}px ${dots}px`,
    backgroundPosition: view ? `${view.x}px ${view.y}px` : undefined,
  } as React.CSSProperties;

  return (
    <div className="canvas__area">
    <div className="canvas__viewport" ref={viewport} style={style} data-loading={shows ? undefined : ""} onPointerDown={onPointerDown}>
      <div className="canvas__board" ref={board} style={view ? ({ transform: `translate(${view.x}px, ${view.y}px) scale(${view.zoom})`, "--px": 1 / view.zoom } as React.CSSProperties) : { visibility: "hidden" }}>
        <Frames frames={shown.frames} dark={dark} />
        <Tree frames={shown.frames} dark={dark} />
        <Edges windows={shown.windows} notes={shown.notes} selected={selected} />
        <Notes notes={shown.notes} frames={shown.frames} dark={dark} onGrab={grabNote} onMenu={openNoteMenu} />
        {shown.windows.map((w) => (
          <WindowView
            key={w.key}
            window={w}
            selected={w.key === selected}
            ring={w.key === selected && view ? 2 / view.zoom : undefined}
            palette={palette}
            advance={advance}
            mode={mode}
            menu={menu?.key === w.key ? menu : undefined}
            onGrab={grabWindow}
            onOpen={open}
            onMenu={openMenu}
            onMenuOpened={menuOpened}
            onRows={reportRows}
            onConfirm={setConfirm}
          />
        ))}
        <Labels frames={shown.frames} zoom={view?.zoom ?? 1} dark={dark} onGrab={grabFrame} onColors={openColors} />
      </div>
      {!shows ? (
        <CanvasLoading />
      ) : (
        !canvas.windows.length && (
          <div className="canvas__state">
            <Empty title="No agents are running">Start one with New agent; each shows here in its project’s frame.</Empty>
          </div>
        )
      )}
      {view && shows && (
        <>
          <Toolbar mode={mode} onMode={(next) => store.setCanvasMode(next)} exited={exited} onExited={(on) => store.setCanvasExited(on)} zoom={view.zoom} onZoom={zoomBy} onReset={() => setView((v) => zoomAt(v, { x: size.w / 2, y: size.h / 2 }, 1))} onFit={fitAll} onTidy={() => setConfirm({ title: "Tidy the board?", message: "Lays every window out again in its project’s frame, for every app. Undo puts them back.", confirm: "Tidy", onConfirm: () => void tidy() })} tidying={tidying} onUndo={undoMove} onRedo={redoMove} canUndo={moves.done.length > 0} canRedo={moves.undone.length > 0} empty={!live.size} />
          <Minimap canvas={shown} view={view} size={size} dark={dark} panned={panned} onCentre={(point) => setView((v) => centreOn(point, size, v.zoom))} />
        </>
      )}
      {shows && <UsageMeter topic={selectedWindow?.topic ?? masterTopic} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
      {noteMenu && <Menu items={[{ label: "Open schedule", icon: <CalendarClock size={15} />, onSelect: () => openSchedule(noteMenu.id) }]} at={noteMenu.at} onClose={closeNoteMenu} />}
      {colors && <ColorMenu frame={canvas.frames.find((f) => f.project === colors.project)} at={colors.at} dark={dark} onClose={closeColors} />}
    </div>
    {/* Docked under the board, as on iOS: the board gets shorter and the selected window moves up into view. */}
    {selectedWindow && view && shows && <Prompt key={selectedWindow.key} window={selectedWindow} onConfirm={setConfirm} onClose={deselect} onOpen={open} />}
    </div>
  );
}

// MARK: Frames and edges

const frameLabel: Record<CanvasFrame["state"], string> = { attention: "Needs you", running: "Working", ready: "Ready", unknown: "Unknown" };

/** A project's color for CSS, in this theme. */
const projectStyle = (color: number, dark: boolean) => ({ "--project": projectColor(color, dark) }) as React.CSSProperties;

/** Each project's frame, in its own color. */
const Frames = memo(function Frames({ frames, dark }: { frames: CanvasFrame[]; dark: boolean }) {
  return (
    <div className="canvas__frames" aria-hidden>
      {frames.map((f) => {
        const r = pixels(f);
        return <div key={f.project} className="canvas-frame" data-project={f.project} style={{ left: r.x, top: r.y, width: r.w, height: r.h, ...projectStyle(f.color, dark) }} />;
      })}
    </div>
  );
});

/** The board's tree: a line from each frame to the frame above it, in that one's color, beneath the windows. */
const Tree = memo(function Tree({ frames, dark }: { frames: CanvasFrame[]; dark: boolean }) {
  const lines = treeLines(frames);
  if (!lines.length) return null;
  return (
    <svg className="canvas__lines canvas__tree" aria-hidden>
      {lines.map((line) => (
        <path key={`${line.parent}>${line.child}`} className="canvas-tree" data-tree={`${line.parent}>${line.child}`} d={line.d} style={projectStyle(line.color, dark)} />
      ))}
    </svg>
  );
});

/** Each frame's header: its project in its color and its state as a dot, readable at any zoom; dragging it moves the whole frame, and a right-click or a held press offers its colors. */
const Labels = memo(function Labels({
  frames,
  zoom,
  dark,
  onGrab,
  onColors,
}: {
  frames: CanvasFrame[];
  zoom: number;
  dark: boolean;
  onGrab: (event: React.PointerEvent, project: string) => void;
  onColors: (project: string, at: Point) => void;
}) {
  return (
    <div className="canvas__labels" style={{ "--label-scale": Math.max(1, 0.8 / zoom) } as React.CSSProperties}>
      {frames.map((f) => {
        const r = pixels(f);
        return (
          <div key={f.project} className="canvas-label" style={{ left: r.x + 2 * CELL_W, top: r.y + 3 * CELL_H, ...projectStyle(f.color, dark) }}>
            <div
              className="canvas-label__pill"
              data-handle
              data-frame={f.project}
              role="group"
              aria-label={`${f.project || "No project"}: ${frameLabel[f.state]}`}
              title="Drag to move the frame; double-click to open the project; right-click for its color"
              onPointerDown={(event) => onGrab(event, f.project)}
              onContextMenu={(event) => {
                event.preventDefault();
                onColors(f.project, { x: event.clientX, y: event.clientY });
              }}
              onDoubleClick={() => f.project && store.show({ kind: "project", project: f.project })}
            >
              <span className="canvas-label__glyph" />
              {f.project || "No project"}
              <span className={cx("canvas-label__dot", `is-${f.state}`)} />
            </div>
          </div>
        );
      })}
    </div>
  );
});

const Edges = memo(function Edges({ windows, notes, selected }: { windows: CanvasWindow[]; notes?: CanvasNote[]; selected?: string }) {
  const byKey = new Map<string, Rect>([...windows, ...(notes ?? [])].map((w) => [w.key, w]));
  const lines = edges(windows, notes);
  if (!lines.length) return null;
  return (
    <svg className="canvas__lines canvas__edges" aria-hidden>
      {lines.map((e) => {
        const route = edgeRoute(pixels(byKey.get(e.parent)!), pixels(byKey.get(e.child)!));
        const lit = !!selected && (e.parent === selected || e.child === selected);
        return (
          <g key={`${e.parent}>${e.child}`} className={cx("canvas-edge", lit && "is-selected")} data-edge={`${e.parent}>${e.child}`}>
            <path d={route.d} />
            <circle cx={route.from.x} cy={route.from.y} r={4} />
            <circle cx={route.to.x} cy={route.to.y} r={4} />
          </g>
        );
      })}
    </svg>
  );
});

/** Opens a schedule in its own screen; back from it, the board is as it was. */
const openSchedule = (id: string) => store.show({ kind: "schedule", id });

/** What started agents besides the owner and other agents: each schedule's note, in its frame's color, above the agents it started. */
const Notes = memo(function Notes({
  notes,
  frames,
  dark,
  onGrab,
  onMenu,
}: {
  notes?: CanvasNote[];
  frames: CanvasFrame[];
  dark: boolean;
  onGrab: (event: React.PointerEvent, note: CanvasNote) => void;
  onMenu: (id: string, at: Point) => void;
}) {
  if (!notes?.length) return null;
  const colors = new Map(frames.map((f) => [f.project, f.color]));
  return (
    <>
      {notes.map((note) => {
        const r = pixels(note);
        return (
          <div
            key={note.key}
            className="canvas-note"
            data-note={note.key}
            data-handle
            role="button"
            tabIndex={0}
            aria-label={`Schedule ${note.title}: ${note.detail}`}
            title={`Started by the schedule ${note.title}. Click to open it; drag to move it.`}
            style={{ left: r.x, top: r.y, width: r.w, height: r.h, "--project": projectColor(colors.get(note.project) ?? 0, dark) } as React.CSSProperties}
            onPointerDown={(event) => onGrab(event, note)}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                openSchedule(note.id);
              }
            }}
            onContextMenu={(event) => {
              event.preventDefault();
              onMenu(note.id, { x: event.clientX, y: event.clientY });
            }}
          >
            <Clock className="canvas-note__icon" aria-hidden />
            <span className="canvas-note__text">
              <span className="canvas-note__title">{note.title}</span>
              <span className="canvas-note__detail">{note.detail}</span>
            </span>
          </div>
        );
      })}
    </>
  );
});

/** The 12 project colors as swatches, the project's own chosen; picking one gives it that color. */
function ColorMenu({ frame, at, dark, onClose }: { frame?: CanvasFrame; at: Point; dark: boolean; onClose: () => void }) {
  const color = frame?.color;
  const items: MenuItem[] = PROJECT_COLOR_NAMES.map((name, index) => ({
    label: name,
    icon: (
      <span className="swatch-dot" style={{ "--swatch": projectColor(index, dark) } as React.CSSProperties} aria-hidden>
        {index === color && <Check size={11} strokeWidth={3} />}
      </span>
    ),
    selected: index === color,
    onSelect: () => {
      if (!frame || index === color) return;
      // A shared project's frame is named with its person; the worker takes its own name and the person.
      const target = colorTarget(frame);
      void store.setProjectColor(target.project, index, target.person);
    },
  }));
  return <Menu items={items} at={at} onClose={onClose} />;
}

// MARK: Windows

type WindowProps = {
  window: CanvasWindow;
  selected: boolean;
  /** The selection outline's width in board pixels, so it stays 2 pixels on screen. */
  ring?: number;
  palette: TermPalette;
  advance: number;
  /** Whether it shows its chat or its terminal. */
  mode: CanvasMode;
  /** Its actions menu, asked to open. */
  menu?: MenuRequest;
  onGrab: (event: React.PointerEvent, key: string) => void;
  onOpen: (window: CanvasWindow) => void;
  onMenu: (key: string, at: Point) => void;
  onMenuOpened: () => void;
  /** The rows its chat needs, in Chat view. */
  onRows: (key: string, rows: number) => void;
  onConfirm: (confirmation: Confirmation) => void;
};

const WindowView = memo(function WindowView(props: WindowProps) {
  const topic = useApp((s) => (props.window.topic ? s.view.topics[props.window.topic] : undefined));
  if (props.window.exited) return <EndedWindow {...props} topic={topic} />;
  return topic ? <ChatWindow {...props} topic={topic} /> : <WindowFrame {...props} />;
});

/** Opens a window's menu where the board asked, once. */
function useMenuRequest(request: MenuRequest | undefined, openAt: (at: Point) => void, opened: () => void) {
  useEffect(() => {
    if (!request) return;
    openAt(request.at);
    opened();
  }, [request, openAt, opened]);
}

/**
 * A window whose agent has a chat: its menu, opened from its ⋯ button or
 * where the board asks, has the chat and a voice note to it first.
 */
function ChatWindow(props: WindowProps & { topic: Topic }) {
  const { topic, window: w, menu, onMenuOpened, onConfirm, onOpen } = props;
  const actions = useChatActions(topic, topic.master ? "Master" : w.title, onConfirm, { interrupt: true, open: () => onOpen(w) });
  useMenuRequest(menu, actions.openAt, onMenuOpened);
  return (
    <WindowFrame
      {...props}
      more={
        <>
          {actions.more("canvas-window__more")}
          {actions.layers}
        </>
      }
    />
  );
}

/**
 * An ended conversation's window, dimmed: its menu opens its chat, when it
 * has one, and resumes its conversation, when history has it.
 */
function EndedWindow(props: WindowProps & { topic?: Topic }) {
  const { topic, window: w, menu, onMenuOpened, onConfirm, onOpen } = props;
  const entry = useApp((s) => s.history?.find((e) => e.exited && e.conversationKey === w.conversation_key));
  const actions = useMenu();
  useMenuRequest(menu, actions.openAt, onMenuOpened);
  const choices = [
    ...(topic ? [{ label: "Open chat", icon: MessageSquareText, run: () => onOpen(w) }] : []),
    ...(entry ? [{ label: "Resume", icon: RotateCcw, run: () => onConfirm(resumeConfirmation(entry)) }] : []),
  ];
  const items: MenuItem[] = choices.map(({ label, icon: Icon, run }) => ({ label, icon: <Icon size={15} />, onSelect: run }));
  return (
    <WindowFrame
      {...props}
      more={
        choices.length ? (
          <>
            <button type="button" className="canvas-window__more icon-button" onClick={actions.fromButton} aria-label={`Actions for ${w.title}`} aria-haspopup="menu">
              <MoreHorizontal size={16} />
            </button>
            {actions.at && <Menu items={items} at={actions.at} onClose={actions.close} />}
          </>
        ) : undefined
      }
    />
  );
}

function WindowFrame({
  window: w,
  selected,
  ring,
  palette,
  advance,
  mode,
  topic,
  more,
  onGrab,
  onOpen,
  onMenu,
  onRows,
}: WindowProps & { topic?: Topic; more?: React.ReactNode }) {
  const busy = useApp((s) => !!w.topic && (s.stopping.has(w.topic) || s.interrupting.has(w.topic)));
  // Keeping comes from its chat, else from history once read.
  const entry = useApp((s) => (topic || !w.conversation_key ? undefined : s.history?.find((e) => e.conversationKey === w.conversation_key)));
  const kept = topic ? topic.kept : !!entry?.kept;
  const deletesMs = topic ? topic.deletesMs : entry?.deletesMs;
  // The chat's topic events are newer than the canvas read.
  const machine = topic ? topic.machine : w.machine;
  const rows = useCallback((count: number) => onRows(w.key, count), [onRows, w.key]);
  const ended = !!w.exited;
  const state = topic && topic.state !== "exited" && !ended ? topic.state : w.state;
  const r = pixels(w);
  const title = topic?.master ? "Master" : w.title;
  // A window without a chat shows its terminal, or what it last said, either way; an ended one has no terminal.
  const chat = !!topic && mode === "chat";
  return (
    <div
      className={cx("canvas-window", `is-${windowFrameState(state)}`, ended && "is-ended", selected && "is-selected")}
      data-window={w.key}
      role="group"
      aria-label={title}
      aria-current={selected || undefined}
      style={{ left: r.x, top: r.y, width: r.w, height: r.h, ...(ring ? { "--ring": `${ring}px` } : {}) } as React.CSSProperties}
      onDoubleClick={(event) => {
        if (within(event) && !(event.target as HTMLElement).closest("button")) onOpen(w);
      }}
      onContextMenu={(event) => {
        // Anywhere on the window, its title bar, its chat, or its terminal: its menu at the pointer, as its ⋯ button has it.
        if (!more || !within(event)) return;
        event.preventDefault();
        onMenu(w.key, { x: event.clientX, y: event.clientY });
      }}
    >
      <div className="canvas-window__bar" data-handle onPointerDown={(event) => onGrab(event, w.key)} title={`${title} · ${ended ? "Ended" : stateLabel[state]}. Drag to move; double-click to open the chat.`}>
        <Avatar name={title} state={state} master={topic?.master} avatar={topic?.avatar} size={20} dim={machineDown(machine)} />
        <span className="canvas-window__title">{title}</span>
        <TeamTags topic={w.topic} className="canvas-window__tag" />
        <MachineMark machine={machine} className="canvas-window__machine" />
        <SharedMark shared={w.shared} className="canvas-window__machine" />
        {topic?.muted && <MutedMark className="canvas-window__muted" />}
        {kept && <KeptMark className="canvas-window__kept" />}
        {ended && <span className="canvas-window__ended">Ended</span>}
        {(ended || state === "exited") && <DeletesIn deletesMs={deletesMs} className="canvas-window__deletes" />}
        {busy && <Spinner size={12} label={w.topic && store.stopping.has(w.topic) ? "Stopping" : "Interrupting"} />}
        <ProviderIcon provider={w.provider} className="canvas-window__provider" />
        {more && <span className="canvas-window__actions">{more}</span>}
      </div>
      <div className={cx("canvas-window__body", chat && "is-chat")}>
        {chat ? <ChatGlance topic={topic!} onRows={rows} /> : !ended && w.terminal && !machineDown(machine) && w.topic ? <TerminalBody topic={w.topic} peek={w.peek} palette={palette} advance={advance} cols={w.w} /> : <PeekBody window={w} machine={machine} />}
      </div>
    </div>
  );
}

const NO_BLOBS: never[] = [];

/**
 * A window's chat at a glance, drawn as its chat draws it: the owner's newest
 * message, the newest thing the agent showed after it, and what it is doing
 * now, all of it whole. It reports the rows it needs, and the board makes the
 * window that tall. Nothing in it can be pressed or scrolled; questions are
 * answered in the chat.
 */
const ChatGlance = memo(function ChatGlance({ topic, onRows }: { topic: Topic; onRows: (rows: number) => void }) {
  const messages = useApp((s) => s.state.messages[topic.id]);
  const showThinking = useApp((s) => s.showThinking);
  const showCurrentTools = useApp((s) => s.showCurrentTools);
  const running = topic.state === "running";
  const { owner, agent, status } = useMemo(() => glance(messages ?? [], showThinking, running), [messages, showThinking, running]);
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    // Its height as laid out, which the board's zoom does not change.
    const measure = () => onRows(chatRows(el.scrollHeight));
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [onRows]);
  return (
    <div className="glance" ref={ref} inert>
      {owner && <MessageRow message={owner} latest={false} running={false} firstInRun lastInRun gallery={NO_BLOBS} preview />}
      {agent && <MessageRow message={agent} latest running={running} firstInRun lastInRun gallery={NO_BLOBS} preview />}
      {running && <WorkingBar status={status} tools={showCurrentTools ? inFlight(topic) : undefined} />}
      {!owner && !agent && !running && <p className="canvas-window__note">{topic.state === "starting" ? stateLabel.starting : "No messages yet."}</p>}
    </div>
  );
});

function TerminalBody({ topic, peek, palette, advance, cols }: { topic: string; peek?: CanvasWindow["peek"]; palette: TermPalette; advance: number; cols: number }) {
  const screen = useScreen(topic);
  if (screen?.lines) return <ScreenView screen={screen} palette={palette} advance={advance} width={cols * CELL_W - 2 * INSET} />;
  if (screen?.unavailable) return peek?.length ? <PeekList peek={peek} note="No terminal screen · latest messages" /> : <p className="canvas-window__note">No terminal screen.</p>;
  return (
    <p className="canvas-window__note" role="status">
      Reading the terminal…
    </p>
  );
}

/** A terminal screen, as text: scaled so all its columns fit, the bottom rows showing. */
const ScreenView = memo(function ScreenView({ screen, palette, advance, width }: { screen: Screen; palette: TermPalette; advance: number; width: number }) {
  const lines = screen.lines ?? [];
  const cols = screen.cols ?? Math.max(1, ...lines.map((line) => line.reduce((n, run) => n + run.t.length, 0)));
  const size = fontFor(cols, width, advance);
  return (
    <pre className="term" style={{ fontSize: size, lineHeight: `${size * LINE}px` }} aria-label="Terminal screen">
      {lines.map((line, i) => (
        <div key={i}>
          {line.length
            ? line.map((run, j) => {
                const style = runStyle(run, palette);
                return Object.keys(style).length ? (
                  <span key={j} style={style}>
                    {run.t}
                  </span>
                ) : (
                  run.t
                );
              })
            : " "}
        </div>
      ))}
    </pre>
  );
});

function PeekList({ peek, note }: { peek: NonNullable<CanvasWindow["peek"]>; note: string }) {
  return (
    <div className="canvas-window__peek">
      <span className="canvas-window__note">{note}</span>
      <Peek messages={peek} />
    </div>
  );
}

/** An agent without a terminal screen: what it last said, or why nothing shows. */
function PeekBody({ window: w, machine }: { window: CanvasWindow; machine?: AgentMachine }) {
  if (w.exited) return w.peek?.length ? <PeekList peek={w.peek} note="Ended · latest messages" /> : <p className="canvas-window__note">This conversation has ended.</p>;
  // A machine's agent has no host terminal; its screen shows while its machine runs.
  const down = machineDown(machine) ? `Machine ${machine!.state}` : undefined;
  const where = down ?? (w.terminal ? "No chat yet" : "Outside tmux");
  if (w.peek?.length) return <PeekList peek={w.peek} note={`${where} · latest messages`} />;
  return <p className="canvas-window__note">{down ? `${down}, with nothing said yet.` : w.terminal ? "This agent has no chat yet, so its screen can’t be read." : "Outside tmux, with nothing said yet."}</p>;
}

// MARK: The prompt

/**
 * The selected window's prompt box, docked under the board as on iOS: its
 * picture, name and marks, its state and project with its team tags, how its
 * last message from here went, Open, its actions, and ✕; then the composer,
 * which sends the way the chat does.
 */
function Prompt({ window: w, onConfirm, onClose, onOpen }: { window: CanvasWindow; onConfirm: (confirmation: Confirmation) => void; onClose: () => void; onOpen: (w: CanvasWindow) => void }) {
  const topic = useApp((s) => (w.topic ? s.view.topics[w.topic] : undefined));
  // An ended conversation resumes from here, when history has it, as from its window's menu.
  const entry = useApp((s) => (w.exited ? s.history?.find((e) => e.exited && e.conversationKey === w.conversation_key) : undefined));
  const opened = useRef(Date.now());
  // What was last sent from here, so its delivery shows.
  const sent = useApp((s) => (w.topic ? lastSent(s.state.messages[w.topic], opened.current) : undefined));
  const noReply = useCallback(() => {}, []);
  const clearPending = useCallback(() => {}, []);
  const name = topic?.master ? "Master" : topic?.title ?? w.title;
  const state = topic && topic.state !== "exited" && !w.exited ? topic.state : w.state;
  const kept = topic ? topic.kept : !!w.kept;
  const machine = topic ? topic.machine : w.machine;
  return (
    <div className="canvas-prompt" role="group" aria-label={`Prompt ${name}`}>
      <div className="canvas-prompt__head">
        <Avatar name={name} state={state} master={topic?.master} avatar={topic?.avatar} size={30} dim={machineDown(machine)} />
        <div className="canvas-prompt__who">
          <span className="canvas-prompt__name">
            <strong>{name}</strong>
            {topic?.muted && <MutedMark />}
            {kept && <KeptMark />}
            <MachineMark machine={machine} named={false} />
          </span>
          <span className="canvas-prompt__meta small muted">
            <TeamTags topic={w.topic} part="manager" className="canvas-prompt__tag" />
            <span>{[w.exited ? "Ended" : stateLabel[state], w.project].filter(Boolean).join(" · ")}</span>
            <TeamTags topic={w.topic} part="member" className="canvas-prompt__tag" />
            {sent && (
              <>
                <span aria-hidden>·</span>
                <DeliveryMark message={sent} />
              </>
            )}
          </span>
        </div>
        {topic && (
          <>
            <Button size="sm" variant="secondary" onClick={() => onOpen(w)} label="Open chat">
              Open
            </Button>
            <PromptActions topic={topic} title={name} onConfirm={onConfirm} onOpen={() => onOpen(w)} />
          </>
        )}
        <Button size="sm" variant="ghost" label="Deselect" icon={<CircleX size={18} />} onClick={onClose} />
      </div>
      {w.exited ? (
        <div className="canvas-prompt__ended">
          <p className="canvas-prompt__none muted small">This conversation has ended.</p>
          {entry && (
            <Button size="sm" icon={<RotateCcw size={14} aria-hidden />} onClick={() => onConfirm(resumeConfirmation(entry))}>
              Resume
            </Button>
          )}
        </div>
      ) : topic && topic.state !== "exited" ? (
        <Composer topic={topic.id} setReplyTo={noReply} running={topic.state === "running"} pending={NO_FILES} clearPending={clearPending} />
      ) : (
        <p className="canvas-prompt__none muted small">{w.topic ? "This agent has exited." : "This agent has no chat yet, so it can’t take a prompt from here."}</p>
      )}
    </div>
  );
}

/** The prompt box's ⋯: the selected chat's actions, as its window's menu has them. */
function PromptActions({ topic, title, onConfirm, onOpen }: { topic: Topic; title: string; onConfirm: (c: Confirmation) => void; onOpen: () => void }) {
  const actions = useChatActions(topic, title, onConfirm, { interrupt: true, open: onOpen });
  return (
    <>
      {actions.more("canvas-prompt__more")}
      {actions.layers}
    </>
  );
}

const NO_FILES: never[] = [];

/** The newest message the owner sent to this chat since `since`. */
function lastSent(messages: Message[] | undefined, since: number): Message | undefined {
  for (let i = (messages?.length ?? 0) - 1; i >= 0; i--) {
    const m = messages![i];
    if (m.ts < since) return undefined;
    if (m.from === "owner" && m.clientId) return m;
  }
  return undefined;
}

// MARK: Controls

function Toolbar(props: {
  mode: CanvasMode;
  onMode: (mode: CanvasMode) => void;
  exited: boolean;
  onExited: (on: boolean) => void;
  zoom: number;
  onZoom: (factor: number) => void;
  onReset: () => void;
  onFit: () => void;
  onTidy: () => void;
  tidying: boolean;
  onUndo: () => void;
  onRedo: () => void;
  canUndo: boolean;
  canRedo: boolean;
  empty: boolean;
}) {
  const percent = Math.round(props.zoom * 100);
  return (
    <div className="canvas__overlay canvas__toolbar" role="toolbar" aria-label="Canvas">
      <div className="canvas__modes" role="radiogroup" aria-label="Windows show">
        {(
          [
            ["chat", "Chat", "Every window shows its chat"],
            ["terminal", "Terminal", "Every window shows its terminal"],
          ] as const
        ).map(([mode, label, title]) => (
          <button key={mode} type="button" role="radio" aria-checked={props.mode === mode} className={cx("canvas__mode", props.mode === mode && "is-on")} title={title} onClick={() => props.onMode(mode)}>
            {label}
          </button>
        ))}
      </div>
      <Button variant="ghost" size="sm" icon={<History size={16} />} label="Show ended agents" title={props.exited ? "Showing every recent ended agent" : "Show every recent ended agent"} pressed={props.exited} onClick={() => props.onExited(!props.exited)} />
      <span className="canvas__toolbar-rule" />
      <Button variant="ghost" size="sm" icon={<Undo2 size={16} />} label="Undo move" title={`Undo move (${mod} Z)`} onClick={props.onUndo} disabled={!props.canUndo} />
      <Button variant="ghost" size="sm" icon={<Redo2 size={16} />} label="Redo move" title={`Redo move (${mod} Shift Z)`} onClick={props.onRedo} disabled={!props.canRedo} />
      <span className="canvas__toolbar-rule" />
      <Button variant="ghost" size="sm" icon={<WandSparkles size={16} />} label="Tidy" title="Lay every window out again" onClick={props.onTidy} busy={props.tidying} disabled={props.empty} />
      <Button variant="ghost" size="sm" icon={<Maximize size={16} />} label="Fit all" title="Show every window" onClick={props.onFit} />
      <span className="canvas__toolbar-rule" />
      <Button variant="ghost" size="sm" icon={<Minus size={16} />} label="Zoom out" onClick={() => props.onZoom(1 / ZOOM_STEP)} />
      <button type="button" className="canvas__zoom num" onClick={props.onReset} title="Zoom to 100%" aria-label={`Zoom ${percent}%, reset to 100%`}>
        {percent}%
      </button>
      <Button variant="ghost" size="sm" icon={<Plus size={16} />} label="Zoom in" onClick={() => props.onZoom(ZOOM_STEP)} />
    </div>
  );
}

const MAP: Size = { w: 216, h: 136 };

/**
 * The whole board small, its frames in their projects' colors, with the part in view; a click or drag there moves the view.
 * While a drag holds it still, the view panning with the board laid out anew (`panned`) pans the map with it.
 */
function Minimap({ canvas, view, size, dark, panned, onCentre }: { canvas: Canvas; view: View; size: Size; dark: boolean; panned: Point; onCentre: (point: Point) => void }) {
  const content = contentBounds(canvas);
  const shown = visible(view, size);
  const [held, setHeld] = useState<{ scale: MapScale; panned: Point }>();
  // The board's windows fill it; the part in view is drawn over them, cut off at its edges.
  const map = held
    ? { ...held.scale, x: held.scale.x - (panned.x - held.panned.x) * held.scale.scale, y: held.scale.y - (panned.y - held.panned.y) * held.scale.scale }
    : mapScale(content ?? shown, MAP, 12);
  const drawn = useRef(map);
  drawn.current = map;
  const centre = (event: { clientX: number; clientY: number }, element: Element, scale: MapScale) => {
    const rect = element.getBoundingClientRect();
    onCentre(fromMap(scale, { x: event.clientX - rect.left, y: event.clientY - rect.top }));
  };
  const box = (r: Rect) => ({ x: r.x * map.scale + map.x, y: r.y * map.scale + map.y, width: Math.max(1, r.w * map.scale), height: Math.max(1, r.h * map.scale) });
  return (
    <div className="canvas__overlay canvas__minimap" role="group" aria-label="Minimap">
      <svg
        width={MAP.w}
        height={MAP.h}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          const element = event.currentTarget;
          setHeld({ scale: map, panned });
          centre(event, element, map);
          press(event, {
            move: (dx, dy) => centre({ clientX: event.clientX + dx, clientY: event.clientY + dy }, element, drawn.current),
            end: () => setHeld(undefined),
          });
        }}
      >
        {canvas.frames.map((f) => (
          <rect key={f.project} className="canvas-map__frame" data-project={f.project} rx={2} style={projectStyle(f.color, dark)} {...box(pixels(f))} />
        ))}
        {movable(canvas).map((w) => (
          <rect key={w.key} className="canvas-map__window" {...box(pixels(w))} />
        ))}
        <rect className="canvas-map__view" rx={2} {...box(shown)} />
      </svg>
    </div>
  );
}

/** The plan's limits for the selected agent, or Master's: how much of each window is used. */
function UsageMeter({ topic }: { topic?: string }) {
  const [info, setInfo] = useState<{ topic: string; info: AgentInfo }>();
  const [open, setOpen] = useState(false);
  const name = useApp((s) => (info ? (s.state.topics[info.topic]?.master ? "Master" : s.state.topics[info.topic]?.title) : undefined));
  useEffect(() => {
    if (!topic) return;
    let alive = true;
    const load = async () => {
      const result = await store.agentInfo(topic, true);
      if (alive && "info" in result) setInfo({ topic, info: result.info });
    };
    void load();
    const timer = setInterval(load, 120_000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [topic]);
  const closeUsage = useCallback(() => setOpen(false), []);
  if (!info) return null;
  const limits = info.info.limits.slice(0, 2);
  const provider = PROVIDERS[info.info.provider] ?? info.info.provider;
  return (
    <div className="canvas__overlay canvas__usage">
      <button type="button" className="canvas-usage" onClick={() => setOpen(true)} title={`${name ?? provider}: usage and context`} aria-label={`Usage of ${name ?? provider}`}>
        <span className="canvas-usage__who">{provider}</span>
        {limits.length ? (
          limits.map((limit, index) => {
            const percent = Math.round(limit.usedPercent);
            return (
              <span key={`${limit.name}-${index}`} className="canvas-usage__limit">
                <Meter percent={percent} label={limit.name} text={`${percent}% used`} />
                <span className="num">{percent}%</span>
                <span className="muted">{shortLimit(limit)}</span>
              </span>
            );
          })
        ) : (
          <span className="muted">{info.info.supported ? "No limits recorded" : "Usage not readable"}</span>
        )}
      </button>
      {open && <UsageDialog topic={info.topic} onClose={closeUsage} />}
    </div>
  );
}
