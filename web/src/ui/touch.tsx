// Finger gestures on a phone or tablet, as the iOS app has them: swipe actions
// on rows, swipe right to reply, pull to refresh, swipe the calendar's day, and
// drag to reorder. Each answers touch only; a mouse and the keyboard keep the
// menus, buttons, and keys every row already has.
import { ArrowDown, CircleAlert, CircleCheck, CornerUpLeft, RotateCw } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { slop } from "../kit/press";
import {
  ACTION_WIDTH,
  type Edge,
  PULL_MIN_MS,
  PULL_REST,
  PULL_TRIGGER,
  PULL_UP_TRIGGER,
  armed,
  daySwipe,
  moved,
  pullDistance,
  pullUpDistance,
  replies,
  replyOffset,
  settle,
  slotAt,
  swipeOffset,
} from "../kit/touch";
import { Spinner, cx } from "./common";
import "../styles/touch.css";

/** Elements a sideways drag belongs to: they scroll, play, or take text. */
const OWN_DRAG = "input, textarea, select, iframe, video, audio, pre, .md-table, [data-no-swipe]";

/** Whether a drag starting at `target` belongs to something inside `root` that scrolls sideways. */
function scrollsSideways(target: Element, root: Element): boolean {
  for (let el: Element | null = target; el && el !== root; el = el.parentElement) {
    if (el.scrollWidth > el.clientWidth + 1) {
      const overflow = getComputedStyle(el).overflowX;
      if (overflow === "auto" || overflow === "scroll") return true;
    }
  }
  return false;
}

/** The click a drag's release makes, swallowed so it opens nothing. */
function swallowNextClick() {
  const swallow = (event: Event) => {
    event.stopPropagation();
    event.preventDefault();
    stop();
  };
  const stop = () => {
    clearTimeout(timer);
    window.removeEventListener("click", swallow, true);
    window.removeEventListener("pointerdown", stop, true);
  };
  window.addEventListener("click", swallow, true);
  // The next press is the owner's own.
  window.addEventListener("pointerdown", stop, true);
  const timer = setTimeout(stop, 400);
}

/**
 * Follows a touch from `pointerdown` until it is let go or the browser takes
 * it to scroll. It is a sideways drag once it goes farther across than up or
 * down; a vertical one is left to the page.
 */
function followSideways(
  event: React.PointerEvent,
  { start, move, end }: { start?: () => void; move: (dx: number, dy: number, at: number) => void; end: (dx: number, dy: number, at: number, cancelled: boolean) => void },
) {
  const id = event.pointerId;
  const from = { x: event.clientX, y: event.clientY };
  const tolerance = slop("touch");
  let sideways: boolean | undefined;
  const onMove = (e: PointerEvent) => {
    if (e.pointerId !== id) return;
    const dx = e.clientX - from.x;
    const dy = e.clientY - from.y;
    if (sideways === undefined) {
      if (Math.hypot(dx, dy) < tolerance) return;
      sideways = Math.abs(dx) > Math.abs(dy);
      if (!sideways) return done();
      start?.();
    }
    move(dx, dy, e.timeStamp);
  };
  const onUp = (e: PointerEvent) => {
    if (e.pointerId !== id) return;
    done();
    if (sideways) {
      if (e.type === "pointerup") swallowNextClick();
      end(e.clientX - from.x, e.clientY - from.y, e.timeStamp, e.type === "pointercancel");
    }
  };
  const done = () => {
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onUp);
  };
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onUp);
}

// MARK: Swipe actions

export interface SwipeAction {
  label: string;
  icon: ReactNode;
  /** Colour only for meaning: danger destroys, live completes or resumes. */
  tone?: "danger" | "live" | "plain";
  onSelect: () => void;
}

/** The one row whose actions show; another row's swipe or any other press closes it. */
let openRow: { close: () => void; el: HTMLElement } | undefined;

/**
 * A row's actions beneath it, as iOS's swipe actions: swipe right for the
 * leading ones, left for the trailing ones, the first of each nearest the
 * edge. Swiped most of the way across, a row runs that first action.
 *
 * Spread `props` onto the row (it moves) and put `layer` inside it: the
 * actions sit just outside the row, in the room it leaves. Call the row's own
 * `onPointerDown` too, if it has one.
 */
export function useSwipeActions({
  leading = [],
  trailing = [],
  full = { leading: true, trailing: true },
}: {
  leading?: SwipeAction[];
  trailing?: SwipeAction[];
  full?: { leading: boolean; trailing: boolean };
}) {
  const root = useRef<HTMLElement | null>(null);
  const [offset, setOffset] = useState(0);
  const [dragging, setDragging] = useState(false);
  const rest = useRef(0);
  const latest = useRef({ leading, trailing, full });
  latest.current = { leading, trailing, full };
  const close = useCallback(() => {
    rest.current = 0;
    setOffset(0);
    if (openRow?.el === root.current) openRow = undefined;
  }, []);
  // An open row closes when its actions go away, and on any press elsewhere.
  useEffect(() => {
    if ((rest.current > 0 && !leading.length) || (rest.current < 0 && !trailing.length)) close();
  }, [leading.length, trailing.length, close]);
  useEffect(() => {
    if (offset === 0 || dragging) return;
    const press = (event: PointerEvent) => {
      const target = event.target as Element;
      if (target.closest(".swipe__actions") && root.current?.contains(target)) return;
      // A press on the open row itself only closes it.
      if (root.current?.contains(target)) swallowNextClick();
      close();
    };
    window.addEventListener("pointerdown", press, true);
    return () => window.removeEventListener("pointerdown", press, true);
  }, [offset, dragging, close]);
  useEffect(() => () => void (openRow?.el === root.current && (openRow = undefined)), []);

  const onPointerDown = (event: React.PointerEvent) => {
    if (event.pointerType !== "touch" || !event.isPrimary || !root.current) return;
    const target = event.target as Element;
    if (target.closest(".swipe__actions") || target.closest(OWN_DRAG) || scrollsSideways(target, root.current)) return;
    const { leading: l, trailing: t } = latest.current;
    if (!l.length && !t.length) return;
    const width = root.current.clientWidth;
    let samples: { at: number; x: number }[] = [];
    let shown = rest.current;
    followSideways(event, {
      start: () => {
        if (openRow && openRow.el !== root.current) openRow.close();
        openRow = { close, el: root.current! };
        setDragging(true);
      },
      move: (dx, _dy, at) => {
        const { leading: l, trailing: t, full } = latest.current;
        shown = swipeOffset(rest.current, dx, l.length, t.length, full);
        samples = [...samples.filter((s) => at - s.at < 100), { at, x: dx }];
        setOffset(shown);
      },
      end: (dx, _dy, at, cancelled) => {
        setDragging(false);
        const { leading: l, trailing: t, full } = latest.current;
        const first = samples.find((s) => at - s.at < 100) ?? samples[0];
        const speed = first && at > first.at ? (dx - first.x) / (at - first.at) : 0;
        const outcome = cancelled ? { kind: "close" as const } : settle(shown, speed, width, l.length, t.length, full);
        if (outcome.kind === "run") {
          const action = (outcome.edge === "leading" ? l : t)[0];
          close();
          action?.onSelect();
        } else if (outcome.kind === "open") {
          rest.current = outcome.offset;
          setOffset(outcome.offset);
        } else close();
      },
    });
  };

  const edge: Edge | undefined = offset > 0 ? "leading" : offset < 0 ? "trailing" : undefined;
  const actions = edge === "leading" ? leading : edge === "trailing" ? trailing : [];
  const width = root.current?.clientWidth ?? 0;
  const runs = !!edge && armed(offset, width, actions.length, full[edge]);
  const layer = edge && (
    <div className={cx("swipe__actions", `swipe__actions--${edge}`, runs && "is-full")} style={{ width: Math.abs(offset) }}>
      {actions.map((action, index) => (
        <button
          key={action.label}
          type="button"
          className={cx("swipe__action", `swipe__action--${action.tone ?? "plain"}`, index === 0 && "is-first")}
          style={{ flexBasis: ACTION_WIDTH }}
          onClick={() => {
            close();
            action.onSelect();
          }}
        >
          {action.icon}
          <span>{action.label}</span>
        </button>
      ))}
    </div>
  );
  return {
    /** The row's swipe classes, to add to its own. */
    className: cx("swipe", dragging && "is-dragging", offset !== 0 && "is-open"),
    ref: (el: HTMLElement | null) => void (root.current = el),
    style: offset ? { transform: `translateX(${offset}px)` } : undefined,
    onPointerDown,
    layer,
  };
}

// MARK: Swipe right to reply

/** A message's drag toward a reply: its offset to show and the handler that starts it. */
export function useSwipeToReply(onReply: (() => void) | undefined) {
  const [offset, setOffset] = useState(0);
  const onPointerDown = (event: React.PointerEvent) => {
    if (!onReply || event.pointerType !== "touch" || !event.isPrimary) return;
    const target = event.target as Element;
    const root = event.currentTarget;
    if (target.closest(OWN_DRAG) || scrollsSideways(target, root)) return;
    followSideways(event, {
      move: (dx) => setOffset(replyOffset(dx)),
      end: (dx, dy, _at, cancelled) => {
        setOffset(0);
        if (!cancelled && replies(dx, dy)) onReply();
      },
    });
  };
  return { offset, onPointerDown };
}

/** The arrow beside a message being swiped, filled once letting go replies. */
export function ReplyHint({ offset }: { offset: number }) {
  if (offset <= 0) return null;
  const ready = offset > 60;
  return (
    <span className={cx("reply-hint", ready && "is-ready")} style={{ opacity: Math.min(1, offset / 60) }} aria-hidden>
      <CornerUpLeft size={15} />
    </span>
  );
}

// MARK: Pull to refresh

/**
 * Pulling a list down from its top refreshes it, as iOS's `refreshable`. Give
 * the scrolling element `ref` (or name it with `scroller`, for one always
 * there) and put `indicator` first inside it. The indicator shows at least
 * 0.6 s, longer while `refresh`'s promise runs.
 */
export function usePullToRefresh(refresh: () => unknown, { scroller, label = "Refreshing" }: { scroller?: React.RefObject<HTMLElement | null>; label?: string } = {}) {
  const [el, setEl] = useState<HTMLElement | null>(null);
  const [distance, setDistance] = useState(0);
  const [pulling, setPulling] = useState(false);
  const [running, setRunning] = useState(false);
  const latest = useRef(refresh);
  latest.current = refresh;
  const busy = useRef(false);
  useLayoutEffect(() => {
    if (scroller) setEl(scroller.current);
  });
  useLayoutEffect(() => {
    if (!el) return;
    let from: { x: number; y: number } | undefined;
    let pull: boolean | undefined;
    let shown = 0;
    const start = (event: TouchEvent) => {
      from = undefined;
      pull = undefined;
      if (busy.current || event.touches.length !== 1 || el.scrollTop > 0) return;
      from = { x: event.touches[0].clientX, y: event.touches[0].clientY };
    };
    const move = (event: TouchEvent) => {
      if (!from || event.touches.length !== 1) return;
      const dx = event.touches[0].clientX - from.x;
      const dy = event.touches[0].clientY - from.y;
      if (pull === undefined) {
        if (Math.hypot(dx, dy) < slop("touch")) return;
        pull = dy > 0 && dy > Math.abs(dx) && el.scrollTop <= 0;
        if (!pull) return void (from = undefined);
        setPulling(true);
      }
      if (!pull) return;
      // Back up past where it started, the list scrolls again.
      if (dy <= 0) {
        pull = false;
        from = undefined;
        shown = 0;
        setDistance(0);
        setPulling(false);
        return;
      }
      if (event.cancelable) event.preventDefault();
      shown = pullDistance(dy);
      setDistance(shown);
    };
    const end = () => {
      if (!pull) return;
      pull = undefined;
      from = undefined;
      setPulling(false);
      if (shown < PULL_TRIGGER) {
        shown = 0;
        setDistance(0);
        return;
      }
      shown = 0;
      busy.current = true;
      setRunning(true);
      setDistance(PULL_REST);
      void Promise.all([Promise.resolve().then(() => latest.current()), new Promise((r) => setTimeout(r, PULL_MIN_MS))])
        .catch(() => undefined)
        .finally(() => {
          busy.current = false;
          setRunning(false);
          setDistance(0);
        });
    };
    el.addEventListener("touchstart", start, { passive: true });
    el.addEventListener("touchmove", move, { passive: false });
    el.addEventListener("touchend", end);
    el.addEventListener("touchcancel", end);
    return () => {
      el.removeEventListener("touchstart", start);
      el.removeEventListener("touchmove", move);
      el.removeEventListener("touchend", end);
      el.removeEventListener("touchcancel", end);
    };
  }, [el]);
  const armedNow = distance >= PULL_TRIGGER;
  const indicator = (
    <div className={cx("pull", pulling && "is-pulling", !distance && !running && "is-idle")} style={{ height: distance }} aria-hidden={!running}>
      {running ? (
        <Spinner size={16} label={label} />
      ) : (
        distance > 0 && <ArrowDown size={16} className={cx("pull__arrow", armedNow && "is-armed")} style={{ opacity: Math.min(1, distance / PULL_TRIGGER) }} aria-hidden />
      )}
    </div>
  );
  return { ref: setEl, indicator };
}

// MARK: Pull up to refresh

type PullUpPhase = { kind: "idle" } | { kind: "refreshing" } | { kind: "done"; ok: boolean };

/**
 * Pulling a chat up past its newest message refreshes it, as iOS's chat does:
 * a ring fills under the last message, and once full it refreshes while the
 * finger is still down; a pill says "Refreshing", then "Up to date" or
 * "Couldn't reach Muxscope" for 1.4 s. `trigger` refreshes as if pulled, for
 * the menu's Refresh. `shift` is how far the chat's content shows lifted.
 */
export function usePullUpToRefresh(refresh: () => Promise<boolean>, scroller: React.RefObject<HTMLElement | null>) {
  const [pull, setPull] = useState(0);
  const [pulling, setPulling] = useState(false);
  const [phase, setPhase] = useState<PullUpPhase>({ kind: "idle" });
  const latest = useRef(refresh);
  latest.current = refresh;
  const busy = useRef(false);
  const trigger = useCallback(() => {
    if (busy.current) return;
    busy.current = true;
    setPhase({ kind: "refreshing" });
    void latest
      .current()
      .catch(() => false)
      .then((ok) => {
        setPhase({ kind: "done", ok });
        setTimeout(() => {
          busy.current = false;
          setPhase({ kind: "idle" });
        }, 1400);
      });
  }, []);
  // The scroller may mount after this hook first runs (a chat still loading): follow it.
  const [el, setEl] = useState<HTMLElement | null>(null);
  useLayoutEffect(() => {
    if (scroller.current !== el) setEl(scroller.current);
  });
  useLayoutEffect(() => {
    if (!el) return;
    let from: { x: number; y: number } | undefined;
    let up: boolean | undefined;
    let fired = false;
    const atEnd = () => el.scrollHeight - el.scrollTop - el.clientHeight <= 1;
    const reset = () => {
      from = undefined;
      up = undefined;
      setPull(0);
      setPulling(false);
    };
    const start = (event: TouchEvent) => {
      from = undefined;
      up = undefined;
      fired = false;
      if (event.touches.length !== 1 || !atEnd()) return;
      from = { x: event.touches[0].clientX, y: event.touches[0].clientY };
    };
    const move = (event: TouchEvent) => {
      if (!from || event.touches.length !== 1) return;
      const dx = event.touches[0].clientX - from.x;
      const dy = from.y - event.touches[0].clientY;
      if (up === undefined) {
        if (Math.hypot(dx, dy) < slop("touch")) return;
        up = dy > 0 && dy > Math.abs(dx) && atEnd();
        if (!up) return void (from = undefined);
        setPulling(true);
      }
      if (!up) return;
      if (dy <= 0) return reset();
      if (event.cancelable) event.preventDefault();
      const shown = pullUpDistance(dy);
      setPull(shown);
      // Full, it refreshes at once, as iOS starts while the finger is still down.
      if (!fired && shown >= PULL_UP_TRIGGER) {
        fired = true;
        trigger();
      }
    };
    const end = () => {
      if (up) reset();
      from = undefined;
    };
    el.addEventListener("touchstart", start, { passive: true });
    el.addEventListener("touchmove", move, { passive: false });
    el.addEventListener("touchend", end);
    el.addEventListener("touchcancel", end);
    return () => {
      el.removeEventListener("touchstart", start);
      el.removeEventListener("touchmove", move);
      el.removeEventListener("touchend", end);
      el.removeEventListener("touchcancel", end);
    };
  }, [el, trigger]);
  const progress = Math.min(pull / PULL_UP_TRIGGER, 1);
  const ring = 2 * Math.PI * 12;
  const indicator =
    phase.kind === "refreshing" ? (
      <div className="pull-up pull-up--pill" role="status">
        <RotateCw size={15} className="pull-up__spin" aria-hidden /> Refreshing
      </div>
    ) : phase.kind === "done" ? (
      <div className={cx("pull-up pull-up--pill", phase.ok ? "is-ok" : "is-failed")} role="status">
        {phase.ok ? <CircleCheck size={15} aria-hidden /> : <CircleAlert size={15} aria-hidden />}
        {phase.ok ? "Up to date" : "Couldn’t reach Muxscope"}
      </div>
    ) : pull > 6 ? (
      <div className={cx("pull-up pull-up--ring", progress >= 1 && "is-full")} style={{ opacity: progress, bottom: `calc(100% + ${Math.max(6, (pull - 30) / 2)}px)`, scale: String(0.6 + 0.4 * progress) }} aria-hidden>
        <svg width="30" height="30" viewBox="0 0 30 30">
          <circle cx="15" cy="15" r="12" className="pull-up__track" />
          <circle cx="15" cy="15" r="12" className="pull-up__fill" strokeDasharray={ring} strokeDashoffset={ring * (1 - progress)} />
        </svg>
        <RotateCw size={12} className="pull-up__arrow" style={{ rotate: `${progress * 270}deg` }} />
      </div>
    ) : null;
  return { indicator, trigger, shift: pull, pulling };
}

// MARK: Calendar day swipe

/** Swiping across `ref`'s element left or right calls `step` with 1 or -1, as the iOS calendar changes its day. */
export function useDaySwipe(ref: React.RefObject<HTMLElement | null>, step: (by: 1 | -1) => void) {
  const latest = useRef(step);
  latest.current = step;
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    let from: { x: number; y: number } | undefined;
    const start = (event: TouchEvent) => {
      const target = event.target as Element;
      from = event.touches.length === 1 && !target.closest("input, textarea, select") && !scrollsSideways(target, el) ? { x: event.touches[0].clientX, y: event.touches[0].clientY } : undefined;
    };
    const end = (event: TouchEvent) => {
      if (!from || event.touches.length) return;
      const touch = event.changedTouches[0];
      const by = daySwipe(touch.clientX - from.x, touch.clientY - from.y);
      from = undefined;
      if (by) {
        swallowNextClick();
        latest.current(by);
      }
    };
    const cancel = () => void (from = undefined);
    el.addEventListener("touchstart", start, { passive: true });
    el.addEventListener("touchend", end);
    el.addEventListener("touchcancel", cancel);
    return () => {
      el.removeEventListener("touchstart", start);
      el.removeEventListener("touchend", end);
      el.removeEventListener("touchcancel", cancel);
    };
  }, [ref]);
}

// MARK: Drag to reorder

/**
 * Rows reordered by dragging their grip, as iOS's edit mode does. `grip(index)`
 * goes on each row's handle; `style(index)` on each row, which moves the
 * dragged one with the finger and the others out of its way.
 */
export function useReorder<T>(items: readonly T[], reorder: (next: T[]) => void) {
  const rows = useRef<(HTMLElement | null)[]>([]);
  const [drag, setDrag] = useState<{ from: number; dy: number; to: number; height: number }>();
  const grip = (index: number) => ({
    onPointerDown: (event: React.PointerEvent) => {
      if (event.pointerType !== "touch" || !event.isPrimary) return;
      event.preventDefault();
      const boxes = rows.current.slice(0, items.length).map((el) => el?.getBoundingClientRect());
      if (boxes.some((b) => !b)) return;
      const middles = boxes.map((b) => b!.top + b!.height / 2);
      const height = boxes[index]!.height;
      const id = event.pointerId;
      const from = event.clientY;
      let to = index;
      setDrag({ from: index, dy: 0, to, height });
      const onMove = (e: PointerEvent) => {
        if (e.pointerId !== id) return;
        const dy = e.clientY - from;
        to = slotAt(middles[index] + dy, middles, index);
        setDrag({ from: index, dy, to, height });
      };
      const onUp = (e: PointerEvent) => {
        if (e.pointerId !== id) return;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        setDrag(undefined);
        if (e.type === "pointerup" && to !== index) reorder(moved(items, index, to));
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
    },
  });
  const ref = (index: number) => (el: HTMLElement | null) => void (rows.current[index] = el);
  const style = (index: number): React.CSSProperties | undefined => {
    if (!drag) return undefined;
    if (index === drag.from) return { transform: `translateY(${drag.dy}px)`, position: "relative", zIndex: 1 };
    const shift = drag.from < drag.to ? (index > drag.from && index <= drag.to ? -drag.height : 0) : index >= drag.to && index < drag.from ? drag.height : 0;
    return shift ? { transform: `translateY(${shift}px)` } : undefined;
  };
  return { grip, ref, style, dragging: drag?.from };
}

// MARK: Pinch

/**
 * Two fingers on `ref`'s element pinch: each step says how much they spread
 * (`scale`), around which point of the element (`at`), and how far that point
 * moved (`by`). The returned ref is true while two fingers are down.
 */
export function usePinch(ref: React.RefObject<HTMLElement | null>, onPinch: (step: { scale: number; at: { x: number; y: number }; by: { x: number; y: number } }) => void) {
  const pinching = useRef(false);
  const latest = useRef(onPinch);
  latest.current = onPinch;
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    let last: { d: number; x: number; y: number } | undefined;
    const read = (event: TouchEvent) => {
      const [a, b] = [event.touches[0], event.touches[1]];
      const rect = el.getBoundingClientRect();
      return { d: Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY), x: (a.clientX + b.clientX) / 2 - rect.left, y: (a.clientY + b.clientY) / 2 - rect.top };
    };
    const start = (event: TouchEvent) => {
      if (event.touches.length !== 2) return;
      pinching.current = true;
      last = read(event);
    };
    const move = (event: TouchEvent) => {
      if (event.touches.length !== 2 || !last) return;
      if (event.cancelable) event.preventDefault();
      const now = read(event);
      if (last.d > 0 && now.d > 0) latest.current({ scale: now.d / last.d, at: { x: now.x, y: now.y }, by: { x: now.x - last.x, y: now.y - last.y } });
      last = now;
    };
    const end = (event: TouchEvent) => {
      if (event.touches.length >= 2) return void (last = read(event));
      last = undefined;
      if (!event.touches.length) pinching.current = false;
    };
    el.addEventListener("touchstart", start, { passive: true });
    el.addEventListener("touchmove", move, { passive: false });
    el.addEventListener("touchend", end);
    el.addEventListener("touchcancel", end);
    return () => {
      el.removeEventListener("touchstart", start);
      el.removeEventListener("touchmove", move);
      el.removeEventListener("touchend", end);
      el.removeEventListener("touchcancel", end);
    };
  }, [ref]);
  return pinching;
}
