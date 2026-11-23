// An agent's timer: its text, a live countdown in big numerals, and a round Cancel
// whose ring empties while it runs; then when it rang, or that it was cancelled.
import { BellRing, X } from "lucide-react";
import { useEffect, useState } from "react";
import { alertLabel } from "../kit/alerts";
import { type Message, sourceLabel } from "../kit/models";
import { type Timer, countdown, elapsed, secondsLeft } from "../kit/timers";
import { formatTime } from "../kit/time";
import { store } from "../model/store";
import { BigNumerals, Spinner, cx } from "./common";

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

const RADIUS = 21;
const CIRCLE = 2 * Math.PI * RADIUS;

/** What is left of the countdown, as a ring around the card's one round control. */
function Ring({ left }: { left: number }) {
  return (
    <svg className="timer-card__ring" width="46" height="46" viewBox="0 0 46 46" aria-hidden>
      <circle cx="23" cy="23" r={RADIUS} className="timer-card__track" />
      <circle cx="23" cy="23" r={RADIUS} className="timer-card__left" strokeDasharray={CIRCLE} strokeDashoffset={CIRCLE * (1 - left)} transform="rotate(-90 23 23)" />
    </svg>
  );
}

/** An agent's timer as the Clock app draws one: big light numerals, its text beneath, and one round control. Ink weight shows the state. */
export function TimerCard({ message, timer, highlighted }: { message: Message; timer: Timer; highlighted?: boolean }) {
  const running = timer.state === "running";
  const now = useNow(running);
  const [cancelling, setCancelling] = useState(false);
  const left = running ? 1 - elapsed(timer, message.ts, now) : timer.state === "done" ? 0 : 1;
  const seconds = secondsLeft(timer, now);
  const readout = running ? countdown(seconds) : timer.state === "done" ? "Done" : "Cancelled";
  const source = sourceLabel(message);
  return (
    <div className={cx("bubble bubble--agent timer-card", `is-${timer.state}`, highlighted && "is-found")} role="group" aria-label="Timer">
      <div className="timer-card__body">
        <BigNumerals
          finished={!running}
          value={
            <span className="timer-card__readout" role="timer" aria-live="off" aria-label={running ? `${countdown(seconds)} left` : readout}>
              {readout}
            </span>
          }
          label={message.text ? <span className="timer-card__text">{message.text}</span> : undefined}
        />
        <span className="timer-card__meta num">
          {running ? `Rings at ${formatTime(new Date(timer.endsMs))}` : timer.state === "done" ? `Rang at ${formatTime(new Date(timer.endsMs))}` : `Was due at ${formatTime(new Date(timer.endsMs))}`}
        </span>
        {source && <span className="alert-source">{source}</span>}
      </div>
      {running ? (
        <span className="timer-card__control">
          <Ring left={left} />
          <button
            type="button"
            className="timer-card__action"
            aria-label="Cancel"
            title="Cancel"
            disabled={cancelling}
            onClick={async () => {
              setCancelling(true);
              await store.cancelTimer(timer.id);
              setCancelling(false);
            }}
          >
            {cancelling ? <Spinner size={14} /> : <X size={18} aria-hidden />}
          </button>
        </span>
      ) : (
        timer.state === "done" &&
        message.alert && (
          <span className="timer-card__control">
            <button type="button" className="timer-card__action" onClick={() => message.alert && store.alerts.play(message.alert)} aria-label={`Play the ${alertLabel(message.alert).toLowerCase()} again`} title={`${alertLabel(message.alert)}: play again`}>
              <BellRing size={17} aria-hidden />
            </button>
          </span>
        )
      )}
    </div>
  );
}
