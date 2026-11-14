// What plugin pages move with: a clock for ages and times, counts that roll,
// and FLIP for keyed cards moving within or between columns (a page's
// `animate: "move"` layouts): each card goes from where it was to where it
// is, across columns over the page; new ones fade in, gone ones fade out.
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { cx } from "../common";
import * as kit from "../../kit/rust";

/** Cards moving within or between lanes: the iOS spring's feel. */
const MOVE = { duration: 380, easing: "cubic-bezier(0.2, 0.9, 0.25, 1)" };
const ENTER_MS = 250;
const EXIT_MS = 200;

// MARK: Time

const clock = { now: Date.now(), listeners: new Set<() => void>(), timer: 0 };

function subscribeClock(listener: () => void) {
  clock.listeners.add(listener);
  if (!clock.timer) {
    clock.timer = window.setInterval(() => {
      clock.now = Date.now();
      for (const l of clock.listeners) l();
    }, 30_000);
  }
  return () => {
    clock.listeners.delete(listener);
    if (!clock.listeners.size) {
      clearInterval(clock.timer);
      clock.timer = 0;
    }
  };
}

/** The time, every half minute: what ages and coming runs are counted from. */
export function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => subscribeClock(() => setNow(clock.now)), []);
  return now;
}

export function Age({ ms, className = "dash-card__age" }: { ms: number; className?: string }) {
  const now = useNow();
  return <span className={cx(className, "num")}>{kit.wordsAgo(ms, now)}</span>;
}

// MARK: Counts

/** A count whose digits roll up or down when it changes. */
export function Count({ value, className }: { value: number; className?: string }) {
  const [roll, setRoll] = useState<{ value: number; old?: number }>({ value });
  useEffect(() => {
    if (value === roll.value) return;
    setRoll({ value, old: roll.value });
    const timer = setTimeout(() => setRoll((r) => (r.value === value ? { value } : r)), 200);
    return () => clearTimeout(timer);
  }, [value, roll.value]);
  const up = roll.old !== undefined && roll.value > roll.old;
  return (
    <span className={cx("dash-count num", className)}>
      {roll.old !== undefined && (
        <span key={`old-${roll.old}`} className={cx("dash-count__out", up ? "is-up" : "is-down")} aria-hidden>
          {roll.old}
        </span>
      )}
      <span key={`now-${roll.value}`} className={cx("dash-count__in", roll.old !== undefined && (up ? "is-up" : "is-down"))}>
        {roll.value}
      </span>
    </span>
  );
}

// MARK: FLIP

type Snapshot = Map<string, { rect: DOMRect; lane: string; el: HTMLElement }>;

const inView = (r: DOMRect) => r.width > 0 && r.height > 0 && r.bottom > 0 && r.right > 0 && r.top < window.innerHeight && r.left < window.innerWidth;

/** Where each card in view is now, by key. */
function measure(root: HTMLElement): Snapshot {
  const snap: Snapshot = new Map();
  for (const el of root.querySelectorAll<HTMLElement>("[data-card]")) {
    if (el.dataset.collapsing) continue;
    const rect = el.getBoundingClientRect();
    if (inView(rect)) snap.set(el.dataset.card!, { rect, lane: el.dataset.lane!, el });
  }
  return snap;
}

/** A copy of a card drawn over the page at `rect`, for a card on its way somewhere the lanes would clip it. */
function ghostOf(layer: HTMLElement, source: HTMLElement, rect: DOMRect): HTMLElement {
  const ghost = source.cloneNode(true) as HTMLElement;
  ghost.removeAttribute("data-card");
  ghost.removeAttribute("tabindex");
  ghost.classList.add("is-ghost");
  Object.assign(ghost.style, { position: "fixed", left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px`, height: `${rect.height}px`, margin: "0", visibility: "visible", transform: "" });
  layer.appendChild(ghost);
  return ghost;
}

function play(root: HTMLElement, layer: HTMLElement, before: Snapshot) {
  const now = new Map<string, HTMLElement>();
  for (const el of root.querySelectorAll<HTMLElement>("[data-card]")) now.set(el.dataset.card!, el);
  for (const [key, el] of now) {
    if (el.dataset.collapsing) continue;
    for (const running of el.getAnimations()) running.cancel();
    const rect = el.getBoundingClientRect();
    const was = before.get(key);
    const visible = inView(rect);
    if (!was) {
      if (visible) el.animate([{ opacity: 0, transform: "translateY(-8px)" }, { opacity: 1, transform: "none" }], { duration: ENTER_MS, easing: "ease-out" });
      continue;
    }
    if (!visible) {
      leave(layer, was.el, was.rect);
      continue;
    }
    const dx = was.rect.left - rect.left;
    const dy = was.rect.top - rect.top;
    if (Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5) continue;
    const from = { transform: `translate(${dx}px, ${dy}px)` };
    if (was.lane === el.dataset.lane) {
      el.animate([from, { transform: "none" }], MOVE);
      continue;
    }
    const ghost = ghostOf(layer, el, rect);
    el.style.visibility = "hidden";
    const travel = ghost.animate([from, { transform: "none" }], MOVE);
    const done = () => {
      ghost.remove();
      el.style.visibility = "";
    };
    travel.onfinish = done;
    travel.oncancel = done;
  }
  for (const [key, was] of before) if (!now.has(key)) leave(layer, was.el, was.rect);
}

/** A card gone from the page fades out where it was, beneath the cards that stay. */
function leave(layer: HTMLElement, el: HTMLElement, rect: DOMRect) {
  const ghost = ghostOf(layer.nextElementSibling instanceof HTMLElement ? layer.nextElementSibling : layer, el, rect);
  const out = ghost.animate([{ opacity: 1, transform: "scale(1)" }, { opacity: 0, transform: "scale(0.97)" }], { duration: EXIT_MS, easing: "ease-out" });
  out.onfinish = () => ghost.remove();
  out.oncancel = () => ghost.remove();
}

/**
 * Animates the cards whenever the columns' order changes; the positions are read
 * before React changes the page. `layer` is the ghosts' layer over the page, the
 * one after it the layer beneath the columns.
 */
export function useFlip(root: React.RefObject<HTMLElement | null>, layer: React.RefObject<HTMLElement | null>, order: string) {
  const last = useRef<string | undefined>(undefined);
  const snap = useRef<Snapshot | undefined>(undefined);
  if (last.current !== order) {
    // Ghosts still travelling land first, so each card is read where it lies. The first columns shown arrive still.
    if (last.current && root.current) {
      for (const ghost of root.current.querySelectorAll<HTMLElement>(".dash-ghosts .is-ghost")) for (const a of ghost.getAnimations()) a.finish();
      snap.current = measure(root.current);
    }
    last.current = order;
  }
  useLayoutEffect(() => {
    const before = snap.current;
    snap.current = undefined;
    if (before && root.current && layer.current) play(root.current, layer.current, before);
  }, [order, root, layer]);
}
