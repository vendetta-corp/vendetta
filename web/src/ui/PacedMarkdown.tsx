// Smoothly paces a reply being written onto the screen, using the shared kit's
// grapheme-safe pace (`paceAdvance`). Only this component re-renders on each
// animation frame — never the store, the chat list, or earlier rows.
import { useEffect, useRef, useState } from "react";
import type { Message } from "../kit/models";
import { paceAdvance, paceFenceState } from "../kit/rust";
import { type LinkHandler, Markdown } from "./Markdown";

/** Cap rAF steps near 60 Hz so 120 Hz screens don't double-parse Markdown. */
const MIN_FRAME_MS = 14;
/** Clamp a single hitched/throttled frame's dt (~1 frame at 60 Hz) so it never dumps a large jump at once. */
const MAX_FRAME_MS = 20;

function reducedMotion(): boolean {
  return typeof window !== "undefined" && !!window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
}

function isHidden(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "hidden";
}

function commonPrefix(a: string, b: string, limit: number): number {
  const n = Math.min(a.length, b.length, limit);
  let i = 0;
  while (i < n && a.charCodeAt(i) === b.charCodeAt(i)) i++;
  return i;
}

/**
 * Returns the prefix of `message.text` to draw right now.
 * - History, already-whole replies, and the initial block when opening mid-reply (`writingSettled`)
 *   appear at once, never typed out.
 * - New text appended while `writing` flows in smoothly via `requestAnimationFrame`.
 * - When the reply finishes (`writingDone` or `writing` flips false under the same ID), any
 *   unshown tail runs in quickly without jumping.
 * - `prefers-reduced-motion: reduce` shows pieces immediately; hidden tabs run no timer and
 *   catch up immediately on return.
 */
export function usePacedText(message: Message, textOverride?: string): { text: string; streaming: boolean } {
  const full = textOverride ?? message.text;
  const writing = !!message.writing;
  const finishing = !writing || !!message.writingDone;

  // Whether this row was ever seen in `writing` state while mounted.
  const activeRef = useRef(writing);
  if (writing) activeRef.current = true;

  const [shown, setShown] = useState(() => {
    if (!writing || reducedMotion() || isHidden()) return full.length;
    return Math.min(message.writingSettled ?? 0, full.length);
  });

  const prevFullRef = useRef(full);
  const shownRef = useRef(shown);
  const heldRef = useRef(full);
  const finishingRef = useRef(finishing);
  const fenceRef = useRef<number>(shown > 0 ? paceFenceState(full.slice(0, full.lastIndexOf("\n", shown - 1) + 1)) : 0);
  const lastAdvanceRef = useRef(0);

  // Clamp synchronously during render if the held text was shortened or rewritten before `shown`,
  // or if this row was never `writing` (history / already-whole reply).
  let effectiveShown = shown;
  if (!activeRef.current || reducedMotion()) {
    effectiveShown = full.length;
  } else if (full !== prevFullRef.current) {
    const prev = prevFullRef.current;
    if (effectiveShown > full.length || !full.startsWith(prev.slice(0, effectiveShown))) {
      effectiveShown = commonPrefix(prev, full, effectiveShown);
      const lineStart = effectiveShown > 0 ? full.lastIndexOf("\n", effectiveShown - 1) + 1 : 0;
      fenceRef.current = lineStart > 0 ? paceFenceState(full.slice(0, lineStart)) : 0;
    }
    if (isHidden()) effectiveShown = full.length;
  }

  prevFullRef.current = full;
  heldRef.current = full;
  finishingRef.current = finishing;
  shownRef.current = effectiveShown;

  // Once a finished row has caught up completely, stop treating it as active.
  if (!writing && effectiveShown >= full.length) {
    activeRef.current = false;
  }

  // Sync clamped state if render adjusted `effectiveShown` downward or snapped it.
  useEffect(() => {
    if (effectiveShown !== shown) setShown(effectiveShown);
  }, [effectiveShown, shown]);

  const behind = activeRef.current && effectiveShown < full.length;

  useEffect(() => {
    if (!behind) {
      lastAdvanceRef.current = 0;
      return;
    }

    let raf = 0;
    let alive = true;

    const snap = () => {
      if (!alive) return;
      if (raf) {
        cancelAnimationFrame(raf);
        raf = 0;
      }
      lastAdvanceRef.current = 0;
      const target = heldRef.current.length;
      if (shownRef.current !== target) {
        shownRef.current = target;
        setShown(target);
      }
    };

    const tick = (now: number) => {
      raf = 0;
      if (!alive) return;
      if (reducedMotion()) {
        snap();
        return;
      }
      if (isHidden()) {
        lastAdvanceRef.current = 0;
        return;
      }
      const held = heldRef.current;
      const cur = shownRef.current;
      if (cur >= held.length) {
        lastAdvanceRef.current = 0;
        return;
      }
      const dt = lastAdvanceRef.current ? now - lastAdvanceRef.current : 16.67;
      if (lastAdvanceRef.current && dt < MIN_FRAME_MS) {
        raf = requestAnimationFrame(tick);
        return;
      }
      const lineStart = cur > 0 ? held.lastIndexOf("\n", cur - 1) + 1 : 0;
      const [delta, nextFence] = paceAdvance(
        held.slice(lineStart, cur),
        held.slice(cur),
        fenceRef.current,
        Math.min(dt, MAX_FRAME_MS),
        finishingRef.current,
      );
      if (delta > 0) {
        const next = Math.min(held.length, cur + delta);
        shownRef.current = next;
        fenceRef.current = nextFence;
        lastAdvanceRef.current = now;
        setShown(next);
        if (next < held.length) raf = requestAnimationFrame(tick);
        else lastAdvanceRef.current = 0;
      } else {
        raf = requestAnimationFrame(tick);
      }
    };

    const onVisibility = () => {
      if (isHidden()) {
        if (raf) {
          cancelAnimationFrame(raf);
          raf = 0;
        }
        lastAdvanceRef.current = 0;
      } else {
        // Up to date at once when the tab returns.
        snap();
      }
    };

    const media = typeof window !== "undefined" ? window.matchMedia?.("(prefers-reduced-motion: reduce)") : undefined;
    const onMotion = () => {
      if (media?.matches) snap();
    };

    document.addEventListener("visibilitychange", onVisibility);
    media?.addEventListener?.("change", onMotion);

    if (reducedMotion()) {
      snap();
    } else if (!isHidden()) {
      raf = requestAnimationFrame(tick);
    }

    return () => {
      alive = false;
      if (raf) cancelAnimationFrame(raf);
      document.removeEventListener("visibilitychange", onVisibility);
      media?.removeEventListener?.("change", onMotion);
    };
  }, [behind]);

  const streaming = writing || effectiveShown < full.length;
  return { text: effectiveShown >= full.length ? full : full.slice(0, effectiveShown), streaming };
}

export function PacedMarkdown({
  message,
  text: textOverride,
  dimQuotes,
  cut,
  collapsed,
  onToggle,
  onLink,
}: {
  message: Message;
  text?: string;
  dimQuotes?: boolean;
  cut?: "start" | "end" | null;
  collapsed?: boolean;
  onToggle?: () => void;
  onLink?: LinkHandler;
}) {
  const { text, streaming } = usePacedText(message, textOverride);
  return <Markdown text={text} dimQuotes={dimQuotes} cut={cut} collapsed={collapsed} onToggle={onToggle} onLink={onLink} streaming={streaming} />;
}
