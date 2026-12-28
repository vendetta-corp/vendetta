// Native cards for the router's question menus, the answers the agent took,
// and plain button rows. Every click sends exactly the router's own button;
// nothing is answered automatically.
import { Check, ChevronRight, CircleHelp, CircleMinus } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { answerableNote } from "../kit/approval";
import type { Answered, Choice, Message } from "../kit/models";
import type { AnswerReceipt, MessageLook } from "../kit/chatState";
import { type AskedPage as AskedPageData, type QuestionCard as Card, askedOf } from "../kit/question";
import { store } from "../model/store";
import { AnswerableNote } from "./ApprovalCard";
import { useAnswerGuard } from "./answerGuard";
import { Button, QuietLine, StateGlyph, cx } from "./common";
import { usePressed } from "./pressed";
import { takeDigits } from "./questionKeys";
import { stepWaiting } from "./shortcuts";
import { covered, isTextField } from "./viewport";

/**
 * `onReply` puts the composer in reply to the card: Other / custom and the note are typed there.
 * Without `buttons` (`showsButtons`) its options show but take no answer from here.
 */
export function QuestionCard({ card: shown, message, buttons = true, onReply, latest = false, look }: { card: Card; message: Message; buttons?: boolean; onReply?: (m: Message) => void; latest?: boolean; look?: MessageLook }) {
  // The kit numbers the options and says which digit key picks each, and whether a pick answers at once.
  const card: Card = look?.options
    ? { ...shown, submitsOnPick: look.submitsOnPick ?? shown.submitsOnPick, options: look.options.map((o) => ({ number: o.number, key: o.key, label: o.label, detail: o.detail, recommended: o.recommended, selected: o.selected, button: { text: String(o.number), data: o.data } })) }
    : shown;
  const [pending, setPending] = useState<string | null>(null);
  const note = buttons ? undefined : answerableNote(message.question?.answerable);
  // Each page of it is a request of its own.
  const [held, answers] = useAnswerGuard(buttons ? `${message.id}/${card.step}/${card.prompt}` : undefined);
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
  const pick = (option: Card["options"][number]) => {
    if (card.multi) {
      setToggled((current) => {
        const next = new Set(current);
        if (next.has(option.button.data)) next.delete(option.button.data);
        else next.add(option.button.data);
        return next;
      });
      store.press(option.button, message);
    } else tap(option.button);
  };
  // The newest waiting question takes 1–9 and Ctrl+Enter: the digit's option answers, Ctrl+Enter the focused,
  // else the recommended, else the first, and the owner goes on to the next chat that needs them.
  const keys = buttons && latest && pending === null && card.options.length > 0;
  const live = useRef({ pick, card, tap, held });
  live.current = { pick, card, tap, held };
  useEffect(() => {
    if (!keys) return;
    return takeDigits((number) => {
      const option = live.current.card.options.find((o) => o.number === number && o.key !== undefined);
      if (!option) return false;
      if (!live.current.held) live.current.pick(option);
      return true;
    });
  }, [keys]);
  useEffect(() => {
    if (!keys) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Enter" || !(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey || event.defaultPrevented || event.isComposing || store.recordingShortcut) return;
      if (covered()) return;
      // Held down, or pressed as the question came, it may be meant for the one before.
      if (event.repeat || live.current.held) return event.preventDefault();
      // From the message box or no field at all: a note, a search or another field keeps its own Ctrl+Enter.
      const at = document.activeElement;
      if (isTextField(at) && !at?.closest(".composer__field")) return;
      // A draft or an attachment waiting in the box is the box's to send, wherever the focus is.
      if (document.querySelector(".chat .composer .composer__field")?.textContent?.trim() || document.querySelector(".chat .composer .tray")) return;
      const { card: now, pick: choose, tap: press } = live.current;
      const focused = at?.closest<HTMLElement>(".question .option")?.dataset.number;
      const option = now.options.find((o) => String(o.number) === focused) ?? now.options.find((o) => o.recommended) ?? now.options[0];
      if (now.multi) {
        const done = now.actions.find((b) => b.text === "Submit" || b.text === "Done");
        if (!done) return;
        press(done);
      } else if (option) {
        choose(option);
        // Another page of the same question comes next: the owner stays to answer it.
        if (!now.submitsOnPick) {
          event.preventDefault();
          return;
        }
      } else return;
      event.preventDefault();
      stepWaiting(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [keys]);
  return (
    <section ref={answers} className={cx("chat-card question", buttons && "is-asking tone-ask")} aria-label={card.review ? "Review answers" : "Question"}>
      <header className="ask-head tone-ask">
        <StateGlyph state="question" />
        <span className="ask-head__words">{card.review ? "Review answers" : "Question"}</span>
        {card.step !== undefined && card.steps !== undefined && card.steps > 1 && (
          <span className="ask-head__end question__step num">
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
                aria-disabled={held || undefined}
                data-number={option.number}
                onClick={() => !held && pick(option)}
              >
                {card.multi && <span className="option__mark" aria-hidden>{ticked && <Check size={12} strokeWidth={3} />}</span>}
                <span className="option__text">
                  <span className="option__label">
                    {option.label}
                    {option.recommended && <span className="option__recommended">Recommended</span>}
                  </span>
                  {option.detail && <span className="option__detail">{option.detail}</span>}
                </span>
                {keys && option.key !== undefined && (
                  <kbd className="kbd option__number" aria-hidden>
                    {option.number}
                  </kbd>
                )}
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
      {((buttons && card.actions.length > 0) || keys) && (
        <div className="question__actions">
          {buttons && card.actions.map((button) => {
            const primary = button.text === "Submit" || button.text === "Done";
            return (
              <Button key={button.data} size="sm" variant={primary ? "primary" : "ghost"} className={primary ? undefined : "question__text-button"} disabled={pending !== null} busy={pending === button.data} held={held} onClick={() => tap(button)}>
                {button.text}
              </Button>
            );
          })}
          {keys && (
            <span className="question__keys">
              <kbd className="kbd">Ctrl+Enter</kbd> answers and opens the next
            </span>
          )}
        </div>
      )}
      {!buttons && note && <AnswerableNote note={note} />}
    </section>
  );
}

/** Native buttons for confirmations and other non-question menus. */
export function ChoiceButtons({ message }: { message: Message }) {
  const [pressed, setPressed] = usePressed(message.buttons);
  const [held, answers] = useAnswerGuard(message.id);
  return (
    <div ref={answers} className="choices">
      {message.buttons.map((row, r) => (
        <div className="choices__row" key={r}>
          {row.map((button) => {
            return (
              <Button
                key={button.data}
                variant={button.role === "destructive" ? "danger" : "secondary"}
                disabled={pressed !== null}
                busy={pressed === button.data}
                held={held}
                onClick={() => {
                  if (store.press(button, message)) setPressed(button.data);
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
  const { asked, titles } = askedOf(message);
  const count = asked.length;
  const note = answerableNote(run.at(-1)?.question?.answerable);
  return (
    <section className={cx("asked", open && "is-open", highlighted && "is-found")} aria-label={`Question ${ended}`}>
      <QuietLine className="asked__line" mark={<CircleHelp size={14} className="quiet-line__mark" aria-hidden />} lead={`Question · ${ended}`} open={open} onToggle={() => setOpen(!open)}>
        <span className="quiet-line__what">{titles.join(" · ")}</span>
        {count > 1 && <span className="asked__count">{count} questions</span>}
      </QuietLine>
      {note && <AnswerableNote note={note} />}
      {open && (
        <div className="chat-card asked__pages">
          {asked.map(({ page, replies }, index) => (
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
 * typed; or, cancelled, what it asked. Standing for the menus it
 * answered, it opens to each question as it was asked, with its options.
 */
export function AnsweredCard({ answered, pages, highlighted, receipt }: { answered: Answered; pages?: AskedPageData[]; highlighted?: boolean; receipt?: AnswerReceipt }) {
  const [open, setOpen] = useState(false);
  const { cancelled, items } = answered;
  const asked = pages?.map(({ page }) => page) ?? [];
  const [askedOpen, setAskedOpen] = useState(false);
  // The kit words the line; without one the card words it from the answer.
  const first = items[0];
  const line = receipt?.items[0];
  const lead = receipt?.lead ?? "You answered";
  const asking = line ? line.question : first?.question;
  const firstAnswer = line ? line.answer ?? "Nothing picked" : first ? [...(first.choices ?? []), ...(first.custom ? [first.custom] : [])].join(", ") || "Nothing picked" : "";
  const count = receipt ? receipt.items.length : items.length;
  return (
    <section className={cx("answered", cancelled && "is-cancelled", !cancelled && "is-receipt", open && "is-open", highlighted && "is-found")} aria-label={cancelled ? "Question cancelled" : "Answered"}>
      {cancelled ? (
        <QuietLine mark={<CircleMinus size={14} className="quiet-line__mark" aria-hidden />} lead="Question cancelled">
          {items.length > 0 && <span className="quiet-line__what">{items.map((item) => item.header ?? item.question).join(" · ")}</span>}
        </QuietLine>
      ) : (
        <>
          {/* One quiet line: what was asked and what was picked; opened, every question with its answer. */}
          <QuietLine className="answered__line" mark={<Check size={14} className="quiet-line__mark" aria-hidden />} lead={lead} open={open} onToggle={() => setOpen(!open)}>
            {asking && <span className="quiet-line__what">{asking}</span>}
            {asking && <span aria-hidden>·</span>}
            <span className="answered__pick">{firstAnswer}</span>
            {count > 1 && <span className="answered__more num">+{count - 1}</span>}
          </QuietLine>
          {open && (
            <ol className="chat-card answered__items">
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
        </>
      )}
      {(open || cancelled) && asked.length > 0 && (
        <>
          <button type="button" className="answered__toggle" aria-expanded={askedOpen} onClick={() => setAskedOpen(!askedOpen)}>
            <ChevronRight size={14} className={cx("quiet-line__chevron", askedOpen && "is-open")} aria-hidden />
            {askedOpen ? "Hide what was asked" : "Show what was asked"}
          </button>
          {askedOpen && (
            <div className="chat-card answered__asked-pages">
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
