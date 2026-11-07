// The overview's lists over the board on a phone, as the iOS app's sheet: a
// button in the board's corner opens them half way up; dragging the sheet's
// top raises it, lowers it, or puts it away.
import { List } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { store, useApp } from "../model/store";
import { Button, cx } from "./common";
import { OverviewPanel, useOverview } from "./Overview";
import { usePullToRefresh } from "./touch";
import "../styles/touch.css";

/** The board's button for the lists: named, with how many agents need the owner. */
export function ListsButton({ onClick }: { onClick: () => void }) {
  const attention = useApp((s) => s.overview?.attention.length ?? 0);
  // The count stays current while the sheet is closed, as the lists do beside the board.
  useOverview();
  return (
    <button type="button" className="btn btn--secondary btn--sm lists-button" onClick={onClick} aria-haspopup="dialog" title="What needs you, what comes up, today's tasks, and what ended">
      <List size={16} aria-hidden />
      Lists
      {attention > 0 && (
        <span className="lists-button__count num" aria-label={`${attention} need${attention === 1 ? "s" : ""} you`}>
          {attention}
        </span>
      )}
    </button>
  );
}

/** How far the sheet's top is dragged before letting go moves it to the next height. */
const DETENT_DRAG = 64;

export function ListsSheet({ onClose }: { onClose: () => void }) {
  const [tall, setTall] = useState(false);
  const [drag, setDrag] = useState(0);
  const pull = usePullToRefresh(() => store.refreshOverview());
  const sheet = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented && !document.querySelector("dialog[open], .menu-layer")) onClose();
    };
    window.addEventListener("keydown", key);
    sheet.current?.focus();
    return () => window.removeEventListener("keydown", key);
  }, [onClose]);
  const onPointerDown = (event: React.PointerEvent) => {
    if (event.button !== 0 || (event.target as Element).closest("button")) return;
    const id = event.pointerId;
    const from = event.clientY;
    let dy = 0;
    const move = (e: PointerEvent) => {
      if (e.pointerId !== id) return;
      dy = e.clientY - from;
      setDrag(dy);
    };
    const up = (e: PointerEvent) => {
      if (e.pointerId !== id) return;
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      setDrag(0);
      if (dy < -DETENT_DRAG) setTall(true);
      else if (dy > DETENT_DRAG) {
        if (tall) setTall(false);
        else onClose();
      } else if (Math.abs(dy) < 4) setTall((t) => !t);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };
  return (
    <div className="lists-sheet">
      <div className="lists-sheet__scrim" onClick={onClose} aria-hidden />
      <div
        ref={sheet}
        className={cx("lists-sheet__panel", tall && "is-tall", drag !== 0 && "is-dragging")}
        style={drag ? { transform: `translateY(${Math.max(drag, tall ? 0 : -120)}px)` } : undefined}
        role="dialog"
        aria-modal="true"
        aria-label="Overview lists"
        tabIndex={-1}
      >
        <div className="lists-sheet__head" onPointerDown={onPointerDown}>
          <span className="lists-sheet__grabber" aria-hidden />
          <h2>Overview</h2>
          <Button size="sm" onClick={onClose}>
            Done
          </Button>
        </div>
        <div className="lists-sheet__body" ref={pull.ref}>
          {pull.indicator}
          <OverviewPanel full />
        </div>
      </div>
    </div>
  );
}
