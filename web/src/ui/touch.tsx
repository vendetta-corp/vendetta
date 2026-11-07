// Finger gestures on a phone or tablet, as the iOS app has them: swipe actions
// on rows, swipe right to reply, pull to refresh, swipe the calendar's day, and
// drag to reorder. Each answers touch only; a mouse and the keyboard keep the
// menus, buttons, and keys every row already has.
import { ArrowDown, CornerUpLeft } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { slop } from "../kit/press";
import {
  ACTION_WIDTH,
  type Edge,
  PULL_MIN_MS,
  PULL_REST,
  PULL_TRIGGER,
  armed,
  daySwipe,
  moved,
  pullDistance,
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
  };
  window.addEventListener("click", swallow, true);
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
 * A row with actions beneath it, as iOS's swipe actions: swipe right for the
 * leading ones, left for the trailing ones, the first of each nearest the
 * edge. Swiped most of the way across, a row runs that first action.
 */
export function SwipeRow({
  leading = [],
  trailing = [],
  full = { leading: true, trailing: true },
  className,
  children,
}: {
  leading?: SwipeAction[];
  trailing?: SwipeAction[];
  full?: { leading: boolean; trailing: boolean };
  className?: string;
  children: ReactNode;
}) {
  const root = useRef<HTMLDivElement>(null);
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
      if (root.current?.querySelector(".swipe__actions")?.contains(target)) return;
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
  return (
    <div ref={root} className={cx("swipe", dragging && "is-dragging", offset !== 0 && "is-open", className)}>
      {edge && (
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
      )}
      <div className="swipe__content" style={offset ? { transform: `translateX(${offset}px)` } : undefined} onPointerDown={onPointerDown}>
        {children}
      </div>
    </div>
  );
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
 * Pulling a list down from its top refreshes it, as iOS's `refreshable`. Put
 * the returned indicator first inside the scrolling element `ref` names. The
 * indicator shows at least 0.6 s, longer while `refresh`'s promise runs.
 */
export function usePullToRefresh(ref: React.RefObject<HTMLElement | null>, refresh: () => unknown, label = "Refreshing") {
  const [distance, setDistance] = useState(0);
  const [pulling, setPulling] = useState(false);
  const [running, setRunning] = useState(false);
  const latest = useRef(refresh);
  latest.current = refresh;
  const busy = useRef(false);
  useLayoutEffect(() => {
    const el = ref.current;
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
  }, [ref]);
  const armedNow = distance >= PULL_TRIGGER;
  return (
    <div className={cx("pull", pulling && "is-pulling")} style={{ height: distance }} aria-hidden={!running}>
      {running ? (
        <Spinner size={16} label={label} />
      ) : (
        distance > 0 && <ArrowDown size={16} className={cx("pull__arrow", armedNow && "is-armed")} style={{ opacity: Math.min(1, distance / PULL_TRIGGER) }} aria-hidden />
      )}
    </div>
  );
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
