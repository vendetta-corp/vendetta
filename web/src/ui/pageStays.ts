// The chat, or what else a page's frame is shown in, stays where it is when the page's own code scrolls it.
import { useCallback, useEffect, useRef } from "react";
import { endGlide, glideOf, movedOurselves, scrollOurselves } from "./answerGuard";

/** A page's word that it may scroll, and what that scrolled, either first, come at most this far apart, in ms. */
const NEAR = 100;
/** The owner's scrolling goes on this long after its last sign, in ms. */
const HANDS = 250;
/** A key's glide lasts at most this long, in ms. */
const KEY_GLIDE = 1_000;
/** What the owner's press on a page brings into sight glides there at most this long, in ms. */
const OPEN_GLIDE = 1_500;
/** A held mouse button moved further than this, in px, selects or drags. */
const DRAG = 4;
/** Each lasts this many drawn frames at least: a busy app hears of both late, but draws none meanwhile. */
const FRAMES = 6;

/** Whether something was so just now: `ms` ago at most, or `FRAMES` frames. */
function lately(ms: number) {
  let left = 0;
  let at = 0;
  let frame = 0;
  const next = () => {
    left -= 1;
    frame = left > 0 || performance.now() - at < ms ? requestAnimationFrame(next) : 0;
  };
  return {
    mark() {
      left = FRAMES;
      at = performance.now();
      frame ||= requestAnimationFrame(next);
    },
    holds: () => frame !== 0,
    stop() {
      cancelAnimationFrame(frame);
      frame = 0;
    },
  };
}

/** Which way a key scrolls: 1 is down, 0 either. */
function keyWay({ key, shiftKey }: KeyboardEvent): number {
  if (/Up$|^Home/.test(key) || (key === " " && shiftKey)) return -1;
  return /Down$|^End| /.test(key) ? 1 : 0;
}

/** The nearest ancestor that scrolls, else the window (null). */
export function scroller(element: HTMLElement): HTMLElement | null {
  for (let at = element.parentElement; at; at = at.parentElement) {
    const overflow = getComputedStyle(at).overflowY;
    if (overflow === "auto" || overflow === "scroll") return at;
  }
  return null;
}

type Word = "moves" | "held" | "swiped" | "pressed" | "opens";

/** One scrolled box and every page in it. */
interface Watch {
  hear(word: Word): void;
  stop(): void;
  pages: number;
}
const watched = new WeakMap<HTMLElement, Watch>();

/**
 * Puts `box` back when it moved near a page's `moves` and neither the app nor the owner's wheel, finger, key, scrollbar,
 * selection or press on a page was moving it. A box that stood at its end is at its end again if it grew meanwhile, and one the app was
 * gliding is where that went.
 */
function watch(box: HTMLElement): Watch {
  const look = () => ({ top: box.scrollTop, room: box.scrollHeight - box.clientHeight, ours: movedOurselves(box) });
  let stood = look();
  const told = lately(NEAR);
  const hands = lately(HANDS);
  const jumped = lately(NEAR);
  let moved: { by: number; end: boolean } | undefined;
  /** The app's glide, until a moment after its last step: a jump ends it where it has not arrived. */
  let glide: ReturnType<typeof glideOf>;
  const glided = lately(NEAR);
  /** What the owner scrolls with, when it began, and their last step. */
  let by: "wheel" | "finger" | "key" = "wheel";
  let began = 0;
  let step = 0;
  /** Which way their key goes: 1 is down, 0 either. */
  let way = 0;
  /** When they last took over from the app's glide, which may take one more step. */
  let left = 0;
  /**
   * Their press on a page scrolls: since when, and its last step; and that of the press before, which may glide on a
   * moment. `fresh` until the page says that it opens something.
   */
  const opened = lately(NEAR);
  let opening = { at: 0, step: 0, before: 0, fresh: false };
  /** The mouse button is held in the box from here: on its scrollbar, or in what may be a selection. */
  let press: { bar: boolean; x: number; y: number; dragged: boolean; scrolled: boolean } | undefined;

  /** The owner takes over from the app's glide. */
  const leaves = () => {
    if (glideOf(box)) left = performance.now();
    glide = undefined;
    endGlide(box);
  };
  const takes = (tool: typeof by, to = 0) => {
    way = to;
    leaves();
    if (tool !== by || !hands.holds()) step = 0;
    by = tool;
    began = performance.now();
    hands.mark();
  };
  /** Whether a step of `go` px is the owner's. */
  const owners = (go: number): boolean => {
    if (press && (press.bar || press.dragged)) return (press.scrolled = true);
    // One leap, or a glide.
    const along = (step: number) => step * go > 0 && Math.abs(go) <= box.clientHeight / 2;
    if (opened.holds()) {
      const age = performance.now() - opening.at;
      const before = along(opening.before) && (opening.fresh || age < NEAR);
      if (before || (!opening.fresh && (!opening.step || along(opening.step)))) {
        if (!before) opening.step = go;
        if (age < OPEN_GLIDE) opened.mark();
        return true;
      }
    }
    if (!hands.holds()) return false;
    const last = performance.now() - left < NEAR && Math.abs(go) <= box.clientHeight / 2;
    left = 0;
    if (last && way * go < 0) return true;
    // A key goes as far as it likes, for as long as its glide lasts.
    if (by === "key") {
      if (way * go < 0) return false;
      if (performance.now() - began < KEY_GLIDE && step * go >= 0) hands.mark();
      step = go;
      return true;
    }
    // A leap in the middle of a turn of the wheel or a swipe is no part of it.
    if (Math.abs(go) > box.clientHeight / 2) return false;
    // A swipe let go runs on, ever slower.
    if (by === "finger" && step * go > 0 && Math.abs(go) <= Math.abs(step) + 2) hands.mark();
    step = go;
    return true;
  };
  /** Has the app's glide arrive at once, and says whether there was one. */
  const land = (): boolean => {
    const run = glideOf(box) ?? (glided.holds() ? glide : undefined);
    if (!run) return false;
    moved = undefined;
    scrollOurselves(box, () => run("instant"));
    stood = look();
    return true;
  };
  const undo = (jump: { by: number; end: boolean }) => {
    moved = undefined;
    scrollOurselves(box, () => box.scrollTo({ top: jump.end ? box.scrollHeight : box.scrollTop - jump.by, behavior: "instant" }));
    stood = look();
  };
  const scrolled = (event: Event) => {
    if (event.target !== box) return;
    const was = stood;
    stood = look();
    const gliding = glideOf(box);
    if (gliding) {
      glide = gliding;
      glided.mark();
      if (told.holds()) land();
      return;
    }
    const go = stood.top - was.top - (stood.ours - was.ours);
    // Shorter than where it stood, the browser puts it at its end.
    const cut = go < 0 && stood.room < was.room && stood.top >= stood.room - 1;
    if (Math.abs(go) < 1 || cut || owners(go)) return;
    const jump = { by: go, end: was.room - was.top < 1 && stood.room > was.room && stood.ours === was.ours };
    if (!told.holds()) {
      moved = jump;
      return jumped.mark();
    }
    // Nothing else hears of it.
    event.stopImmediatePropagation();
    if (!land()) undo(jump);
  };
  const keyed = (event: KeyboardEvent) => {
    // What the app took, or what goes to something else on the screen, scrolls nothing here. Tab may come in.
    const here = event.target === document.body || (event.target instanceof Node && box.contains(event.target));
    if (event.defaultPrevented || (!here && event.key !== "Tab")) return;
    const typing = event.target instanceof Element && event.target.closest("input, textarea, [contenteditable]");
    // In a field the others move the caret.
    if ((typing ? /^(Tab$|Page)/ : /^(Tab$| |Page|Home|End|Arrow)/).test(event.key)) takes("key", keyWay(event));
  };
  const down = (event: PointerEvent) => {
    if (event.pointerType !== "mouse") return;
    const bar = event.target === box && event.offsetX >= box.clientWidth;
    if (bar) leaves();
    press = { bar, x: event.clientX, y: event.clientY, dragged: false, scrolled: bar };
  };
  /** A scrollbar let go may say so only with the next move. */
  const release = (event: PointerEvent) => {
    if (!press) return;
    if (event.type === "pointermove" && event.buttons) {
      if (press.dragged || Math.hypot(event.clientX - press.x, event.clientY - press.y) <= DRAG) return;
      press.dragged = true;
      return leaves();
    }
    const { scrolled } = press;
    press = undefined;
    if (scrolled) takes("key");
  };
  const wheel = () => takes("wheel");
  const swipe = () => takes("finger");
  box.addEventListener("scroll", scrolled, { capture: true, passive: true });
  box.addEventListener("wheel", wheel, { passive: true });
  box.addEventListener("touchmove", swipe, { passive: true });
  box.addEventListener("pointerdown", down, { passive: true });
  for (const kind of ["pointerup", "pointercancel", "pointermove"] as const) window.addEventListener(kind, release, true);
  window.addEventListener("keydown", keyed);
  return {
    pages: 0,
    hear(word) {
      if (word === "pressed") {
        opening = { at: opening.at, step: 0, before: opening.step || opening.before, fresh: true };
        return told.stop();
      }
      if (word === "opens") {
        if (!opened.holds()) opening = { at: performance.now(), step: 0, before: 0, fresh: false };
        else if (opening.fresh) opening = { ...opening, at: performance.now(), fresh: false };
        if (jumped.holds()) moved = undefined;
        return opened.mark();
      }
      if (word !== "moves") return takes(word === "held" ? "wheel" : "finger");
      told.mark();
      if (!land() && moved && jumped.holds()) undo(moved);
    },
    stop() {
      for (const mark of [told, hands, jumped, glided, opened]) mark.stop();
      box.removeEventListener("scroll", scrolled, { capture: true });
      box.removeEventListener("wheel", wheel);
      box.removeEventListener("touchmove", swipe);
      box.removeEventListener("pointerdown", down);
      for (const kind of ["pointerup", "pointercancel", "pointermove"] as const) window.removeEventListener(kind, release, true);
      window.removeEventListener("keydown", keyed);
    },
  };
}

/** Takes the words of the page in `frame` (`kit/pageScroll.ts`), and keeps the box around it where it is. */
export function usePageStays(frame: React.RefObject<HTMLElement | null>): (word: Word) => void {
  const hear = useRef<(word: Word) => void>(() => undefined);
  useEffect(() => {
    const box = frame.current && scroller(frame.current);
    if (!box) return;
    const at = watched.get(box) ?? watch(box);
    watched.set(box, at);
    at.pages += 1;
    hear.current = at.hear;
    return () => {
      hear.current = () => undefined;
      at.pages -= 1;
      if (at.pages) return;
      at.stop();
      watched.delete(box);
    };
  }, [frame]);
  return useCallback((word) => hear.current(word), []);
}
