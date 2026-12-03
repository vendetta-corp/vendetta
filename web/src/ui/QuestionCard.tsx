// Native cards for the router's question menus, the answers the agent took,
// and plain button rows. Every click sends exactly the router's own button;
// nothing is answered automatically.
import { ChevronDown } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { answerableNote } from "../kit/approval";
import type { Answered, Choice, Message } from "../kit/models";
import { type AskedPage as AskedPageData, type QuestionCard as Card, askedPages, questionCount, questionTitle } from "../kit/question";
import { store } from "../model/store";
import { AnswerableNote } from "./ApprovalCard";
import { Button, cx } from "./common";

/**
 * `onReply` puts the composer in reply to the card: Other / custom and the note are typed there.
 * Without `buttons` (`showsButtons`) its options show but take no answer from here.
 */
export function QuestionCard({ card, message, buttons = true, onReply }: { card: Card; message: Message; buttons?: boolean; onReply?: (m: Message) => void }) {
  const [pending, setPending] = useState<string | null>(null);
  const note = buttons ? undefined : answerableNote(message.question?.answerable);
  // Multi-select ticks the router acknowledges only with a toast; keep the card live.
  const [toggled, setToggled] = useState<Set<string>>(new Set());
  useEffect(() => {
    setPending(null);
    setToggled(new Set());
  }, [message.text, message.buttons]);
  const tap = (button: Choice) => {
    // The router only notes which answer the reply will be; the card stays live.
    if (button.role === "reply") {
      store.press(button, message);
      onReply?.(message);
      return;
    }
    setPending(button.data);
    store.press(button, message);
    // A press the router answers only with a toast must not lock the card.
    setTimeout(() => setPending((current) => (current === button.data ? null : current)), 8000);
  };
  return (
    <section className="question" aria-label={card.review ? "Review answers" : "Question"}>
      <header className="question__head">
        <span className="question__label">
          <span className="state-dot tone-ask" style={{ width: 9, height: 9 }} aria-hidden />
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
                disabled={!buttons || pending !== null}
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
                    {option.recommended && <span className="option__recommended">Recommended</span>}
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
      {buttons && card.actions.length > 0 && (
        <div className="question__actions">
          {card.actions.map((button) => {
            const primary = button.text === "Submit" || button.text === "Done";
            return (
              <Button key={button.data} size="sm" variant={primary ? "primary" : "ghost"} className={primary ? undefined : "question__text-button"} disabled={pending !== null} busy={pending === button.data} onClick={() => tap(button)}>
                {button.text}
              </Button>
            );
          })}
        </div>
      )}
      {!buttons && note && <AnswerableNote note={note} />}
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
            return (
              <Button
                key={button.data}
                variant={button.role === "destructive" ? "danger" : "secondary"}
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

/**
 * A question that takes no more answers, as one quiet line: how it ended and
 * what it asked, and when it ended unanswered from here, how it still can be
 * answered or why not. Opened, it shows each question as last asked, read-only.
 */
export function ResolvedQuestion({ message, highlighted }: { message: Message; highlighted?: boolean }) {
  const [open, setOpen] = useState(false);
  const run = message.questionRun ?? [message];
  const ended = message.resolution ?? "resolved";
  const count = questionCount(run);
  const note = answerableNote(run.at(-1)?.question?.answerable);
  return (
    <section className={cx("asked", open && "is-open", highlighted && "is-found")} aria-label={`Question ${ended}`}>
      <button type="button" className="asked__line" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className="asked__mark" aria-hidden />
        <span className="asked__label">Question · {ended}</span>
        <span className="asked__title">{questionTitle(run)}</span>
        {count > 1 && <span className="asked__count">{count} questions</span>}
        <ChevronDown size={14} className={cx("asked__chevron", open && "is-open")} aria-hidden />
      </button>
      {note && <AnswerableNote note={note} />}
      {open && (
        <div className="asked__pages">
          {askedPages(run).map(({ page, replies }, index) => (
            <AskedPage key={index} page={page}>
              {replies.map((reply) => (
                <p key={reply.id} className="asked__reply">
                  {reply.text}
                </p>
              ))}
            </AskedPage>
          ))}
        </div>
      )}
    </section>
  );
}

/**
 * The answer the agent took: each question, and beneath it what was picked or
 * typed; or, cancelled, what it asked on one line. Standing for the menus it
 * answered, it opens to each question as it was asked, with its options.
 */
export function AnsweredCard({ answered, run, highlighted }: { answered: Answered; run?: Message[]; highlighted?: boolean }) {
  const [open, setOpen] = useState(false);
  const { cancelled, items } = answered;
  const asked = run ? askedPages(run).map(({ page }) => page) : [];
  return (
    <section className={cx("answered", cancelled && "is-cancelled", highlighted && "is-found")} aria-label={cancelled ? "Question cancelled" : "Answered"}>
      <span className="answered__label">{cancelled ? "Question cancelled" : "Answered"}</span>
      {cancelled ? (
        items.length > 0 && <p className="answered__asked">{items.map((item) => item.header ?? item.question).join(" · ")}</p>
      ) : (
        <ol className="answered__items">
          {items.map((item, index) => (
            <li className="answered__item" key={index}>
              {item.header && <span className="answered__header">{item.header}</span>}
              <p className="answered__question">{item.question}</p>
              <div className="answered__answer">
                {item.choices?.map((choice) => (
                  <p key={choice} className="answered__choice">
                    {choice}
                  </p>
                ))}
                {item.custom && (
                  <blockquote className="answered__custom" aria-label="Custom answer">
                    <q>{item.custom}</q>
                  </blockquote>
                )}
                {!item.choices?.length && !item.custom && <p className="answered__none">Nothing picked</p>}
                {item.note && (
                  <p className="answered__note">
                    <span className="answered__note-label">Note</span> {item.note}
                  </p>
                )}
              </div>
            </li>
          ))}
        </ol>
      )}
      {asked.length > 0 && (
        <>
          <button type="button" className="answered__toggle" aria-expanded={open} onClick={() => setOpen(!open)}>
            {open ? "Hide what was asked" : "Show what was asked"}
            <ChevronDown size={14} className={cx("asked__chevron", open && "is-open")} aria-hidden />
          </button>
          {open && (
            <div className="answered__asked-pages">
              {asked.map((page, index) => (
                <AskedPage key={index} page={page} />
              ))}
            </div>
          )}
        </>
      )}
    </section>
  );
}

/** One question as it was last asked, read-only: its step, prompt, options, and notes. */
function AskedPage({ page, children }: { page: AskedPageData["page"]; children?: ReactNode }) {
  return (
    <div className="asked__page">
      {(page.review || (page.steps ?? 1) > 1) && <span className="asked__step">{page.review ? "Review" : `${page.step} of ${page.steps}`}</span>}
      <p className={cx("asked__prompt", page.review && "is-review")}>{page.prompt}</p>
      {page.options.length > 0 && (
        <ol className="asked__options">
          {page.options.map((option) => (
            <li key={option.number}>
              <span className="asked__number">{option.number}</span>
              <span className="asked__option">
                <span>
                  {option.label}
                  {option.recommended && <span className="asked__recommended"> · recommended</span>}
                </span>
                {option.detail && <span className="asked__detail">{option.detail}</span>}
              </span>
            </li>
          ))}
        </ol>
      )}
      {page.extras.map((extra) => (
        <p key={extra} className="asked__extra">
          {extra}
        </p>
      ))}
      {children}
    </div>
  );
}
