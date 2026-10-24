// Native cards for the router's question menus and plain button rows. Every
// click sends exactly the router's own button; nothing is answered automatically.
import { CircleHelp } from "lucide-react";
import { useEffect, useState } from "react";
import type { Choice, Message } from "../kit/models";
import { type QuestionCard as Card, choiceRole } from "../kit/question";
import { store } from "../model/store";
import { Button, cx } from "./common";

export function QuestionCard({ card, message }: { card: Card; message: Message }) {
  const [pending, setPending] = useState<string | null>(null);
  // Multi-select ticks the router acknowledges only with a toast; keep the card live.
  const [toggled, setToggled] = useState<Set<string>>(new Set());
  useEffect(() => {
    setPending(null);
    setToggled(new Set());
  }, [message.text, message.buttons]);
  const tap = (button: Choice) => {
    setPending(button.data);
    store.press(button, message);
    // A press the router answers only with a toast must not lock the card.
    setTimeout(() => setPending((current) => (current === button.data ? null : current)), 8000);
  };
  return (
    <section className="question" aria-label={card.review ? "Review answers" : "Question"}>
      <header className="question__head">
        <span className="question__label">
          <CircleHelp size={15} aria-hidden />
          {card.review ? "Review answers" : "Question"}
        </span>
        {card.step !== undefined && card.steps !== undefined && card.steps > 1 && (
          <span className="question__step num">
            {card.step} of {card.steps}
          </span>
        )}
      </header>
      {card.prompt && <p className={cx("question__prompt", card.review && "is-review")}>{card.prompt}</p>}
      {card.multi && <p className="question__hint">Choose any, then Done.</p>}
      {card.options.length > 0 && (
        <div className="question__options" role={card.multi ? "group" : "radiogroup"}>
          {card.options.map((option) => {
            const ticked = option.selected !== toggled.has(option.button.data);
            return (
              <button
                type="button"
                key={option.number}
                role={card.multi ? "checkbox" : "radio"}
                aria-checked={ticked}
                className={cx("option", ticked && "is-on")}
                disabled={pending !== null}
                onClick={() => {
                  if (card.multi) {
                    setToggled((current) => {
                      const next = new Set(current);
                      if (next.has(option.button.data)) next.delete(option.button.data);
                      else next.add(option.button.data);
                      return next;
                    });
                    store.press(option.button, message);
                  } else tap(option.button);
                }}
              >
                <span className={cx("option__mark", card.multi ? "is-box" : "is-round")} aria-hidden />
                <span className="option__text">
                  <span className="option__label">
                    {option.label}
                    {option.recommended && <span className="tag tag--good">recommended</span>}
                  </span>
                  {option.detail && <span className="option__detail">{option.detail}</span>}
                </span>
              </button>
            );
          })}
        </div>
      )}
      {card.extras.map((extra) => (
        <p key={extra} className="question__extra">
          {extra}
        </p>
      ))}
      {card.actions.length > 0 && (
        <div className="question__actions">
          {card.actions.map((button) => {
            const primary = button.text === "Submit" || button.text === "Done";
            return (
              <Button key={button.data} size="sm" variant={primary ? "primary" : "secondary"} disabled={pending !== null} busy={pending === button.data} onClick={() => tap(button)}>
                {button.text}
              </Button>
            );
          })}
        </div>
      )}
    </section>
  );
}

/** Native buttons for confirmations and other non-question menus. */
export function ChoiceButtons({ message }: { message: Message }) {
  const [pressed, setPressed] = useState<string | null>(null);
  useEffect(() => setPressed(null), [message.buttons]);
  return (
    <div className="choices">
      {message.buttons.map((row, r) => (
        <div className="choices__row" key={r}>
          {row.map((button) => {
            const role = choiceRole(button);
            return (
              <Button
                key={button.data}
                variant={role === "destructive" ? "danger" : "secondary"}
                disabled={pressed !== null}
                busy={pressed === button.data}
                onClick={() => {
                  setPressed(button.data);
                  store.press(button, message);
                }}
              >
                {button.text}
              </Button>
            );
          })}
        </div>
      ))}
    </div>
  );
}
