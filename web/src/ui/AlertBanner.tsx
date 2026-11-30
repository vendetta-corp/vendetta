// An agent's alert, or a message for another chat while the tab is in front, over a screen
// that hides its chat: an alert tinted by its sound, with the chat's name (in the root chat,
// what sounded it) and the text. A tap opens the chat; a swipe up dismisses it.
import { BellRing, MessageSquare } from "lucide-react";
import { useEffect, useRef } from "react";
import { store, useApp } from "../model/store";

/** How far up a swipe goes before it dismisses, after it starts moving. */
const SWIPE_START = 12;
const SWIPE_DISMISS = 16;

export function AlertBanner() {
  const notice = useApp((s) => s.alertNotice);
  const ref = useRef<HTMLButtonElement>(null);
  const drag = useRef<{ x: number; y: number; moved: boolean } | null>(null);
  /** The click that ends a swipe is not a tap. */
  const swiped = useRef(false);
  // In the top layer, over any dialog open beneath it.
  useEffect(() => {
    const el = ref.current;
    if (!el || !notice) return;
    try {
      if (!el.matches(":popover-open")) el.showPopover();
    } catch {}
  }, [notice]);
  if (!notice) return null;
  const text = notice.text ?? (notice.message.text || "Alert");
  const kind = notice.sound ? "Alert" : "Message";
  return (
    <button
      ref={ref}
      key={notice.id}
      type="button"
      popover="manual"
      className={`alert-banner alert-banner--${notice.sound ?? "message"}`}
      aria-label={`${notice.source ? `${kind}, ${notice.chat}` : `${kind} from ${notice.chat}`}: ${text}`}
      title="Opens the chat"
      onPointerDown={(event) => {
        drag.current = { x: event.clientX, y: event.clientY, moved: false };
        swiped.current = false;
      }}
      onPointerMove={(event) => {
        const start = drag.current;
        if (!start) return;
        const dy = event.clientY - start.y;
        if (!start.moved && Math.hypot(event.clientX - start.x, dy) >= SWIPE_START) {
          start.moved = true;
          event.currentTarget.setPointerCapture?.(event.pointerId);
        }
        if (start.moved) event.currentTarget.style.translate = `0 ${Math.min(0, dy)}px`;
      }}
      onPointerUp={(event) => {
        const start = drag.current;
        drag.current = null;
        if (!start?.moved) return;
        swiped.current = true;
        event.currentTarget.style.translate = "";
        if (event.clientY - start.y < -SWIPE_DISMISS) store.dismissAlertNotice(notice.id);
      }}
      onPointerCancel={(event) => {
        drag.current = null;
        event.currentTarget.style.translate = "";
      }}
      onClick={() => {
        if (swiped.current) {
          swiped.current = false;
          return;
        }
        store.openAlertNotice();
      }}
    >
      <span className="alert-banner__icon" aria-hidden>
        {notice.sound ? <BellRing size={19} /> : <MessageSquare size={19} />}
      </span>
      <span className="alert-banner__text">
        <span className="alert-banner__chat">{notice.chat}</span>
        <span className="alert-banner__body">{text}</span>
      </span>
    </button>
  );
}
