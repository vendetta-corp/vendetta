// An agent's timer: its text, a live countdown with a ring that empties, and
// Cancel while it runs; then when it rang, or that it was cancelled.
import { BellRing } from "lucide-react";
import { useEffect, useState } from "react";
import { alertLabel } from "../kit/alerts";
import type { Message } from "../kit/models";
import { type Timer, countdown, elapsed, secondsLeft } from "../kit/timers";
import { formatTime } from "../kit/time";
import { store } from "../model/store";
import { Button, cx } from "./common";

/** The time now, a few times a second while `active`. */
function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(timer);
  }, [active]);
  return now;
}

const RADIUS = 17;
const CIRCLE = 2 * Math.PI * RADIUS;

/** What is left of the countdown, as a ring that empties. */
function Ring({ left }: { left: number }) {
  return (
    <svg className="timer-card__ring" width="44" height="44" viewBox="0 0 44 44" aria-hidden>
      <circle cx="22" cy="22" r={RADIUS} className="timer-card__track" />
      <circle cx="22" cy="22" r={RADIUS} className="timer-card__left" strokeDasharray={CIRCLE} strokeDashoffset={CIRCLE * (1 - left)} transform="rotate(-90 22 22)" />
    </svg>
  );
}

export function TimerCard({ message, timer, highlighted }: { message: Message; timer: Timer; highlighted?: boolean }) {
  const running = timer.state === "running";
  const now = useNow(running);
  const [cancelling, setCancelling] = useState(false);
  const left = running ? 1 - elapsed(timer, message.ts, now) : timer.state === "done" ? 0 : 1;
  const seconds = secondsLeft(timer, now);
  const readout = running ? countdown(seconds) : timer.state === "done" ? "Done" : "Cancelled";
  return (
    <div className={cx("bubble bubble--agent timer-card", `is-${timer.state}`, highlighted && "is-found")} role="group" aria-label="Timer">
      <Ring left={left} />
      <div className="timer-card__body">
        <span className="timer-card__readout num" role="timer" aria-live="off" aria-label={running ? `${countdown(seconds)} left` : readout}>
          {readout}
        </span>
        {message.text && <span className="timer-card__text">{message.text}</span>}
        <span className="timer-card__meta num">
          {running ? `Rings at ${formatTime(new Date(timer.endsMs))}` : timer.state === "done" ? `Rang at ${formatTime(new Date(timer.endsMs))}` : `Was due at ${formatTime(new Date(timer.endsMs))}`}
        </span>
      </div>
      {running ? (
        <Button
          size="sm"
          className="timer-card__action"
          busy={cancelling}
          onClick={async () => {
            setCancelling(true);
            await store.cancelTimer(timer.id);
            setCancelling(false);
          }}
        >
          Cancel
        </Button>
      ) : (
        timer.state === "done" &&
        message.alert && (
          <button type="button" className="alert-bubble__bell timer-card__action" onClick={() => message.alert && store.alerts.play(message.alert)} aria-label={`Play the ${alertLabel[message.alert].toLowerCase()} again`} title={`${alertLabel[message.alert]}: play again`}>
            <BellRing size={17} aria-hidden />
          </button>
        )
      )}
    </div>
  );
}
