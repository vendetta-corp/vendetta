// The pages pinned to a chat, in a strip beneath its header as Telegram pins
// messages: one opens at a click, several list for picking.
import { AppWindow, ChevronDown, PinOff } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Pin } from "../kit/models";
import { newestFirst } from "../kit/pages";
import { store } from "../model/store";
import { Button, cx } from "./common";
import { HomePinButton } from "./Pages";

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
    <div className="page-pins" ref={ref} role="region" aria-label="Pinned pages">
      <div className="page-pins__bar">
        <button
          type="button"
          className="page-pins__main"
          aria-expanded={several ? open : undefined}
          aria-label={several ? `${pins.length} pinned pages, newest ${newest.title}` : `Open ${newest.title}`}
          onClick={() => (several ? setOpen(!open) : onOpen(newest))}
        >
          <span className="page-pins__marks" aria-hidden>
            {pins.slice(-4).map((pin) => (
              <span key={pin.page} />
            ))}
          </span>
          <span className="page-pins__text">
            <span className="page-pins__label">{several ? `${pins.length} pinned pages` : "Pinned page"}</span>
            <span className="page-pins__title">{newest.title}</span>
          </span>
          {several && <ChevronDown size={16} className={cx("page-pins__chevron", open && "is-open")} aria-hidden />}
        </button>
        {!several && <HomePinButton name={newest.page} title={newest.title} size={15} />}
        {!several && <Button variant="ghost" size="sm" label={`Unpin ${newest.title}`} icon={<PinOff size={15} />} onClick={() => void store.unpinPage(topic, newest.page)} />}
      </div>
      {open && several && (
        <ul className="page-pins__list">
          {newestFirst(pins).map((pin) => (
            <li key={pin.page} className="page-pins__item">
              <button
                type="button"
                className="page-pins__entry"
                onClick={() => {
                  setOpen(false);
                  onOpen(pin);
                }}
              >
                <AppWindow size={15} aria-hidden />
                <span>{pin.title}</span>
              </button>
              <HomePinButton name={pin.page} title={pin.title} size={15} />
              <Button variant="ghost" size="sm" label={`Unpin ${pin.title}`} icon={<PinOff size={15} />} onClick={() => void store.unpinPage(topic, pin.page)} />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
