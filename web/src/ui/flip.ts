// Rows that change places glide there, as the iOS list's do: each element marked
// `data-flip` is measured whenever the list's DOM changes, and one that moved
// starts where it was and slides to where it is now (FLIP), transform only. New
// ones fade in, whatever the motion setting, as the owner asked; rows far off screen just jump.
import { type RefObject, useEffect } from "react";

/** About iOS's list animation: quick, settling softly. */
export const FLIP_MS = 300;
const EASING = "cubic-bezier(0.2, 0.8, 0.2, 1)";
/** Filled backwards: a glide may begin a moment after the frame that first draws it, which would show the row at its new place. */
const GLIDE: KeyframeAnimationOptions = { duration: FLIP_MS, easing: EASING, fill: "backwards" };
/** How far past the visible part of the list a row still glides. */
const MARGIN = 400;

/** How far an element is shown off its place by the glide it is making now. */
function shift(el: HTMLElement): number {
  return new DOMMatrixReadOnly(getComputedStyle(el).transform).m42;
}

/** The marked element above `el` in the list, whose move carries it already. */
function carrier(el: HTMLElement, root: HTMLElement): HTMLElement | undefined {
  const up = el.parentElement?.closest<HTMLElement>("[data-flip]");
  return up && root.contains(up) ? up : undefined;
}

/** Animates the marked rows of the scrolling list `ref` as they change places. */
export function useFlip(ref: RefObject<HTMLElement | null>) {
  useEffect(() => {
    const root = ref.current;
    if (!root || typeof MutationObserver === "undefined") return;
    /** Where each marked element was, in the list's own coordinates. */
    let places = new Map<string, number>();
    let first = true;

    const measure = () => {
      const origin = root.getBoundingClientRect().top - root.scrollTop;
      const els = Array.from(root.querySelectorAll<HTMLElement>("[data-flip]"));
      // Every place first, before any glide starts: each without its own glide or its sections'.
      const shown = new Map<HTMLElement, number>(els.map((el) => [el, shift(el)]));
      const layout = new Map<HTMLElement, number>();
      for (const el of els) {
        let off = 0;
        for (let at: HTMLElement | undefined = el; at; at = carrier(at, root)) off += shown.get(at) ?? 0;
        layout.set(el, el.getBoundingClientRect().top - origin - off);
      }
      const next = new Map<string, number>();
      /** How far each element is shown away from its new place by its own and its carriers' moves. */
      const carried = new Map<HTMLElement, number>();
      const view = { top: root.scrollTop - MARGIN, bottom: root.scrollTop + root.clientHeight + MARGIN };
      for (const el of els) {
        const key = el.dataset.flip!;
        if (next.has(key)) continue;
        const top = layout.get(el)!;
        next.set(key, top);
        const up = carrier(el, root);
        const above = up ? (carried.get(up) ?? 0) : 0;
        carried.set(el, above);
        if (first) continue;
        const was = places.get(key);
        if (was === undefined) {
          // Newly listed: it fades in where it is.
          if (top > view.top && top < view.bottom) el.animate([{ opacity: 0, transform: "translateY(-6px)" }, { opacity: 1, transform: "none" }], GLIDE);
          continue;
        }
        // Its own move, beyond what its section's move already shows; none, and a glide it is making goes on.
        const own = was - top - above;
        if (Math.abs(own) < 0.5) continue;
        const seen = (top > view.top && top < view.bottom) || (was > view.top && was < view.bottom);
        if (!seen) continue;
        // Mid-glide, it goes on from where it shows now.
        const from = own + (shown.get(el) ?? 0);
        // A cancelled glide rejects its `finished`, which nothing waits on.
        for (const running of el.getAnimations()) {
          running.finished.catch(() => {});
          running.cancel();
        }
        el.animate([{ transform: `translateY(${from}px)` }, { transform: "none" }], GLIDE);
        carried.set(el, above + own);
      }
      places = next;
      first = false;
    };

    measure();
    const observer = new MutationObserver(measure);
    observer.observe(root, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, [ref]);
}
