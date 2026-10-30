// The pages pinned to a chat, in a strip beneath its header as Telegram pins
// messages: one opens at a click, several list for picking.
import { AppWindow, ChevronDown, Pin as PinIcon, PinOff } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Pin } from "../kit/models";
import { newestFirst } from "../kit/pages";
import { store } from "../model/store";
import { Button, cx } from "./common";

export function PinnedStrip({ topic, pins, onOpen }: { topic: string; pins: Pin[]; onOpen: (pin: Pin) => void }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const newest = pins[pins.length - 1];
  const several = pins.length > 1;
  useEffect(() => {
    if (!several) setOpen(false);
  }, [several]);
  useEffect(() => {
    if (!open) return;
    const away = (event: Event) => {
      if (ref.current && !ref.current.contains(event.target as Node)) setOpen(false);
    };
    const key = (event: KeyboardEvent) => event.key === "Escape" && setOpen(false);
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("keydown", key);
    };
  }, [open]);
  if (!newest) return null;
  return (
    <div className="pins" ref={ref} role="region" aria-label="Pinned pages">
      <div className="pins__bar">
        <button
          type="button"
          className="pins__main"
          aria-expanded={several ? open : undefined}
          aria-label={several ? `${pins.length} pinned pages, newest ${newest.title}` : `Open ${newest.title}`}
          onClick={() => (several ? setOpen(!open) : onOpen(newest))}
        >
          <span className="pins__marks" aria-hidden>
            {pins.slice(-4).map((pin) => (
              <span key={pin.page} />
            ))}
          </span>
          <span className="pins__text">
            <span className="pins__label">{several ? `${pins.length} pinned pages` : "Pinned page"}</span>
            <span className="pins__title">{newest.title}</span>
          </span>
          {several ? <ChevronDown size={16} className={cx("pins__chevron", open && "is-open")} aria-hidden /> : <PinIcon size={15} className="pins__glyph" aria-hidden />}
        </button>
        {!several && <Button variant="ghost" size="sm" label={`Unpin ${newest.title}`} icon={<PinOff size={15} />} onClick={() => void store.unpinPage(topic, newest.page)} />}
      </div>
      {open && several && (
        <ul className="pins__list">
          {newestFirst(pins).map((pin) => (
            <li key={pin.page} className="pins__item">
              <button
                type="button"
                className="pins__entry"
                onClick={() => {
                  setOpen(false);
                  onOpen(pin);
                }}
              >
                <AppWindow size={15} aria-hidden />
                <span>{pin.title}</span>
              </button>
              <Button variant="ghost" size="sm" label={`Unpin ${pin.title}`} icon={<PinOff size={15} />} onClick={() => void store.unpinPage(topic, pin.page)} />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
