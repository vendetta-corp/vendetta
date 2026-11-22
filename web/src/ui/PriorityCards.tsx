// Command mode's priority cards: every open question and approval the feed
// covers, pinned atop the Master's column until answered.
import { ChevronRight, X } from "lucide-react";
import { useMemo } from "react";
import * as chat from "../kit/chatState";
import { type PriorityCard, priorityCards } from "../model/priority";
import { store, useApp } from "../model/store";
import { Button, StateGlyph, cx } from "./common";
import { ToolIcon } from "./Markdown";

/** The cards, newest first. */
export function usePriorityCards(): PriorityCard[] {
  const state = useApp((s) => s.state);
  return useMemo(() => priorityCards(state), [state]);
}

export function PriorityCards() {
  const cards = usePriorityCards();
  const approvals = cards.filter((c) => c.kind === "approval").length;
  if (!cards.length) return null;
  return (
    <section className="priority" aria-label="Needs you">
      <h2 className="priority__head">
        {cards.length} need{cards.length === 1 ? "s" : ""} you
      </h2>
      {cards.map((card) => (
        <Card key={card.message} card={card} keys={approvals === 1 && card.kind === "approval"} />
      ))}
    </section>
  );
}

function Card({ card, keys }: { card: PriorityCard; keys: boolean }) {
  const pending = useApp((s) => (s.commandLine?.pending?.card.message === card.message ? s.commandLine.pending : undefined));
  const open = useApp((s) => s.command?.lookingAt?.topic === card.topic);
  const title = useApp((s) => chat.displayName(s.state, card.topic));
  const approval = card.kind === "approval";
  const message = () => chat.find(store.state, card.topic, card.message);
  const look = () => store.lookAt(open ? undefined : { topic: card.topic, hash: store.hashOfTopic(card.topic) });
  return (
    <article className={cx("priority-card", approval ? "is-approval" : "is-question", pending && "is-pending")} data-testid="priority-card" aria-label={`${title} ${approval ? "needs approval" : "asks"}`}>
      <header className="priority-card__head">
        <StateGlyph state={approval ? "approval" : "question"} size={9} />
        <span className="priority-card__title">{title}</span>
        <span className="priority-card__kind">{approval ? "wants to run" : "asks"}</span>
        <button type="button" className={cx("priority-card__open", open && "is-open")} aria-pressed={open} onClick={look}>
          {open ? "Close" : "Open"} <ChevronRight size={13} aria-hidden />
        </button>
      </header>
      {approval ? (
        <div className="priority-card__call">
          <ToolIcon name={card.tool ?? ""} className="priority-card__tool-icon" />
          <span className="priority-card__tool">{card.tool}</span>
          {card.code ? <code className="priority-card__code">{card.code}</code> : <span className="priority-card__text">{card.text}</span>}
        </div>
      ) : (
        <p className="priority-card__text">{card.text}</p>
      )}
      {pending ? (
        <div className="priority-card__pending" role="status">
          <span className="priority-card__countdown">
            {pending.allow ? "Allowing" : "Denying"}
            {pending.reading ? "…" : ` in ${Math.ceil(pending.left / 1000)} s`}
          </span>
          <span className="priority-card__bar" aria-hidden>
            <span style={{ transform: `scaleX(${pending.reading ? 1 : pending.left / Math.max(1, pending.total)})` }} />
          </span>
          <Button size="sm" variant="secondary" icon={<X size={13} />} onClick={() => store.commandLine?.cancel()}>
            Cancel
          </Button>
        </div>
      ) : (
        <div className="priority-card__actions">
          {approval ? (
            <>
              {card.allow && (
                <Button size="sm" variant="primary" onClick={() => store.commandLine?.answer(card, true)}>
                  {card.allow.text} {keys && <kbd className="key-hint">A</kbd>}
                </Button>
              )}
              {card.deny && (
                <Button size="sm" variant="secondary" onClick={() => store.commandLine?.answer(card, false)}>
                  {card.deny.text} {keys && <kbd className="key-hint">D</kbd>}
                </Button>
              )}
              <span className="priority-card__hint">or say allow or deny</span>
            </>
          ) : (
            <>
              {card.options.map((option) => (
                <Button
                  key={option.data}
                  size="sm"
                  variant="secondary"
                  onClick={() => {
                    const m = message();
                    if (m) store.press(option, m);
                  }}
                >
                  {option.text}
                </Button>
              ))}
              <span className="priority-card__hint">or say what to tell it</span>
            </>
          )}
        </div>
      )}
    </article>
  );
}

