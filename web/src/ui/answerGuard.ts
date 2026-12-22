// A request's answers hold still a moment from when they come to stand where they do, so a press on its way was meant for
// them and not for what stood there before.
import { useCallback, useLayoutEffect, useState } from "react";
import { KIT } from "../kit/constants";

/** The answers drawn now, by the element that holds them: the request they are of, and whether they take a press now. */
const drawn = new Map<Element, { request: string; free: () => boolean }>();

/** The answers that can be pressed inside `root`, from its top down. */
export function answersIn(root: Element): { box: Element; request: string }[] {
  return [...drawn]
    .filter(([box]) => root.contains(box))
    .map(([box, { request }]) => ({ box, request }))
    .sort((a, b) => (a.box.compareDocumentPosition(b.box) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1));
}

/** Whether all of `el` can be seen: scrolled to, and nothing but a toast over its ends. */
export function inSight(el: Element): boolean {
  if (document.visibilityState === "hidden") return false;
  const { left, top, right, bottom } = el.getBoundingClientRect();
  const stands = (x: number, y: number) => el.contains(document.elementsFromPoint(x, y).find((hit) => !hit.closest(".toast")) ?? null);
  return stands(left + 1, top + 1) && stands(right - 1, bottom - 1);
}

/** The requests a word or a key may answer: their answers can be seen, and take a press now. */
export const requestsInSight = (): string[] => [...drawn].filter(([box, { free }]) => free() && inSight(box)).map(([, { request }]) => request);

/** Brings `el` to the screen as the app's own move, from its top where there is no room for all of it. */
export function bring(el: Element) {
  const above: Element[] = [];
  for (let up = el.parentElement; up; up = up.parentElement) above.push(up);
  const from = above.map((up) => up.scrollTop);
  const scroller = above.find((up) => up.scrollHeight > up.clientHeight && /auto|scroll/.test(getComputedStyle(up).overflowY));
  el.scrollIntoView({ block: scroller && el.clientHeight > scroller.clientHeight ? "start" : "nearest", inline: "nearest" });
  above.forEach((up, i) => scrolledItself(up, up.scrollTop - from[i]));
}

/** How far each scroller has moved without the reader, and those the app is gliding now, with what takes them there. */
const moves = new WeakMap<Element, number>();
const gliding = new WeakMap<Element, { run: Glide; end: () => void }>();
type Glide = (behavior: ScrollBehavior) => void;
const TAKES_OVER = ["wheel", "touchmove"];

/** `el` was scrolled `by` so much, and not by the reader: the answers it moved hold still. */
export function scrolledItself(el: Element, by: number) {
  moves.set(el, (moves.get(el) ?? 0) + by);
}

/** How far `el` has moved so far without the reader. */
export const movedOurselves = (el: Element): number => moves.get(el) ?? 0;

/** What takes `el` where the app is gliding it now. */
export const glideOf = (el: Element): Glide | undefined => gliding.get(el)?.run;

/** The reader takes `el` over from the app's glide, as by a key or the scrollbar. */
export const endGlide = (el: Element) => gliding.get(el)?.end();

/** Scrolls `el` by `run`, as the app's own move and not the reader's. */
export function scrollOurselves(el: Element, run: () => void) {
  const before = el.scrollTop;
  run();
  scrolledItself(el, el.scrollTop - before);
}

/** Glides `el` to where `run` takes it, as the app's own move. */
export function glideOurselves(el: Element, run: Glide) {
  const from = el.scrollTop;
  run("instant");
  // It stands there already: no glide begins, so none ends.
  if (Math.abs(el.scrollTop - from) < 1) return;
  el.scrollTo({ top: from, behavior: "instant" });
  run("smooth");
  scrolledItself(el, el.scrollTop - from);
  const going = gliding.get(el);
  if (going) {
    going.run = run;
    return;
  }
  // It ends as it stands still, or as the reader takes over.
  const end = () => {
    gliding.delete(el);
    el.removeEventListener("scrollend", ended);
    for (const type of TAKES_OVER) el.removeEventListener(type, end);
  };
  // A scroll before the glide may say its own end only now: the glide's own is where nothing moves any more.
  const ended = () => still(el, () => gliding.get(el)?.end === end && end());
  gliding.set(el, { run, end });
  el.addEventListener("scrollend", ended, { passive: true });
  for (const type of TAKES_OVER) el.addEventListener(type, end, { passive: true });
}

/** Calls `then` if `el` does not scroll for a few frames. */
function still(el: Element, then: () => void, frames = 3, from = el.scrollTop) {
  requestAnimationFrame(() => {
    if (el.scrollTop !== from) return;
    if (frames > 1) still(el, then, frames - 1, from);
    else then();
  });
}

/** Where an element stands on the screen, and how far what it is in is scrolled: by whom, and how much further it goes. */
interface Stand {
  rect: DOMRect;
  scrolls: { left: number; top: number; room: number; ours: number }[];
}

function standOf(box: Element): Stand {
  const scrolls: Stand["scrolls"] = [];
  for (let el = box.parentElement; el; el = el.parentElement) scrolls.push({ left: el.scrollLeft, top: el.scrollTop, room: el.scrollHeight - el.clientHeight, ours: moves.get(el) ?? 0 });
  return { rect: box.getBoundingClientRect(), scrolls };
}

/** How far it moved between two looks but for the reader's scrolling: across, down, and in its size. */
function shifted(box: Element, was: Stand, now: Stand): number[] {
  let [across, down] = [now.rect.left - was.rect.left, now.rect.top - was.rect.top];
  let el = box.parentElement;
  for (const [i, at] of now.scrolls.entries()) {
    const from = was.scrolls[i];
    if (!el || !from) break;
    across += at.left - from.left;
    // What is scrolled gets shorter than where it stood, and the browser puts it at the end.
    const cut = at.top < from.top && at.room < from.room && at.top >= at.room - 1;
    if (!cut && !gliding.has(el)) down += at.top - from.top - (at.ours - from.ours);
    el = el.parentElement;
  }
  return [across, down, now.rect.width - was.rect.width, now.rect.height - was.rect.height];
}

/**
 * Whether the answers to `request` hold still now, and the ref of the element holding them. They look the same meanwhile,
 * and take no press for `KIT.answerGuardMs` from when they are drawn, their request changes, or anything but the reader's
 * own scrolling moves them on the screen. Without the ref they go by the request alone; none, and nothing holds.
 */
export function useAnswerGuard(request: string | undefined): [held: boolean, answers: (el: HTMLElement | null) => void] {
  const [box, setBox] = useState<HTMLElement | null>(null);
  const [free, setFree] = useState<string>();
  useLayoutEffect(() => {
    if (!request) return;
    if (box) drawn.set(box, { request, free: () => !KIT.answerGuardMs || (!look() && !holding) });
    let timer: ReturnType<typeof setTimeout> | undefined;
    let holding = false;
    const hold = () => {
      holding = true;
      setFree(undefined);
      clearTimeout(timer);
      timer = setTimeout(() => {
        // Moved unseen meanwhile, they hold from now.
        if (look()) return;
        holding = false;
        setFree(request);
      }, KIT.answerGuardMs);
    };
    let last = box && standOf(box);
    // A slow slide adds up.
    let off = [0, 0, 0, 0];
    /** Holds the answers if they moved since they last did, and says whether so. */
    const look = (): boolean => {
      if (!box || !last) return false;
      const now = standOf(box);
      const by = shifted(box, last, now);
      last = now;
      off = off.map((n, i) => n + by[i]);
      if (!off.some((n) => Math.abs(n) >= 1)) return false;
      off = [0, 0, 0, 0];
      hold();
      return true;
    };
    if (KIT.answerGuardMs) hold();
    const stop = box && KIT.answerGuardMs ? watch(box, look, () => holding) : undefined;
    return () => {
      stop?.();
      clearTimeout(timer);
      setFree(undefined);
      if (box) drawn.delete(box);
    };
  }, [request, box]);
  return [!!request && KIT.answerGuardMs > 0 && free !== request, setBox];
}

/** The ref of what stands in the place of `request`'s answers once one is on its way: it holds nothing. */
export function useAnswered(request: string) {
  return useCallback(
    (el: HTMLElement | null) => {
      if (!el) return;
      drawn.set(el, { request, free: () => true });
      return () => void drawn.delete(el);
    },
    [request],
  );
}

/** Calls `look` whenever `box` may have moved, and refuses a press on answers that did or still hold. */
function watch(box: HTMLElement, look: () => boolean, holding: () => boolean): () => void {
  const awaited = new WeakSet<Animation>();
  let live = true;
  const seen = () => {
    look();
    // Where a glide ends, no size or scroll says.
    for (const glide of document.getAnimations?.() ?? []) {
      const target = glide.effect instanceof KeyframeEffect ? glide.effect.target : null;
      if (!target?.contains(box) || awaited.has(glide) || glide.effect?.getComputedTiming().iterations === Infinity) continue;
      awaited.add(glide);
      const ended = () => live && look();
      glide.finished.then(ended, ended);
    }
  };
  const sizes = new ResizeObserver(seen);
  for (let el: Element | null = box; el; el = el.parentElement) sizes.observe(el);
  const onScroll = (event: Event) => {
    if (event.target instanceof Node && event.target.contains(box)) look();
  };
  // Whatever moved them unseen shows here, before the button hears of it. A key's press goes by the request.
  const onClick = (event: MouseEvent) => {
    if (event.detail === 0 || (!look() && !holding())) return;
    event.preventDefault();
    event.stopPropagation();
  };
  document.addEventListener("scroll", onScroll, { capture: true, passive: true });
  window.addEventListener("resize", look);
  box.addEventListener("click", onClick, true);
  return () => {
    live = false;
    sizes.disconnect();
    document.removeEventListener("scroll", onScroll, true);
    window.removeEventListener("resize", look);
    box.removeEventListener("click", onClick, true);
  };
}
