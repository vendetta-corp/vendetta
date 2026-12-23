// Command mode's priority cards: every open question and approval the feed
// covers that can be answered from here, pinned atop the Master's column until answered.
import { ChevronRight, X } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef } from "react";
import * as chat from "../kit/chatState";
import type { PendingAnswer } from "../model/commandLine";
import { type PriorityCard, awayHosts, priorityCards } from "../model/priority";
import { store, useApp } from "../model/store";
import { bring, requestsInSight, useAnswerGuard, useAnswered } from "./answerGuard";
import { AskCard } from "./AskCard";
import { Button, SectionLabel } from "./common";

/** The cards, newest first. */
export function usePriorityCards(): PriorityCard[] {
  const state = useApp((s) => s.state);
  const away = useApp((s) => awayHosts(s.state, s.endpoints));
  return useMemo(() => priorityCards(state, away), [state, away]);
}

/** `under`: an agent's sheet stands over them. */
export function PriorityCards({ under }: { under: boolean }) {
  const cards = usePriorityCards();
  const approvals = cards.filter((c) => c.kind === "approval").length;
  const line = useApp((s) => s.commandLine);
  useEffect(() => {
    if (line) line.inSight = requestsInSight;
  }, [line]);
  const called = useApp((s) => s.commandLine?.called);
  // One called to the screen comes from under the sheet.
  useEffect(() => {
    if (called && under) store.lookAt(undefined);
  }, [called]);
  // Set aside for the call, as iOS's Back to call: they show again when a new one comes.
  const aside = useApp((s) => !!s.commandLine && s.commandLine.shownCard === undefined);
  if (!cards.length || aside) return null;
  return (
    <section className="priority" aria-label="Needs you">
      <SectionLabel
        title={
          <>
            Needs you <span className="num">{cards.length}</span>
          </>
        }
      >
        {line && (
          <Button size="sm" variant="ghost" onClick={() => store.commandLine?.setAside()}>
            Back to call
          </Button>
        )}
      </SectionLabel>
      {cards.map((card) => (
        <Card key={card.message} card={card} only={approvals === 1} />
      ))}
    </section>
  );
}

/** An answer by voice on its way, in words. */
export const goingWords = (answer: PendingAnswer) => `${answer.allow ? "Allowing" : "Denying"}${answer.reading ? "…" : ` in ${Math.ceil(answer.left / 1000)} s`}`;

/** `only`: no other approval waits. */
function Card({ card, only }: { card: PriorityCard; only: boolean }) {
  const [held, answers] = useAnswerGuard(card.message);
  const pending = useApp((s) => (s.commandLine?.pending?.card.message === card.message ? s.commandLine.pending : undefined));
  const open = useApp((s) => s.command?.lookingAt === card.topic);
  const called = useApp((s) => (s.commandLine?.called?.message === card.message ? s.commandLine.called : undefined));
  const stands = useRef<HTMLElement>(null);
  const answered = useAnswered(card.message);
  const going = !!pending;
  // Called to the screen, it is brought once, now or as it mounts, and read from its top; its countdown always shows, with its Cancel.
  useLayoutEffect(() => {
    if (!called || !stands.current) return;
    bring(stands.current);
    store.commandLine?.brought(called);
  }, [called]);
  useLayoutEffect(() => {
    const countdown = going && stands.current?.querySelector(".priority-card__pending");
    if (countdown) bring(countdown);
  }, [going]);
  const approval = card.kind === "approval";
  /** "allow", "deny", A and D mean this one, with no name said. */
  const meant = approval && !card.beside && (only || open);
  const named = meant ? "" : " with its name";
  /** What can be said to it: nothing where another of its chat waits, which no word tells apart. */
  const say = card.beside ? "" : card.allow ? `or say ${card.deny ? "allow or deny" : "allow"}${named}` : card.deny ? `Say deny${named}, or open its chat.` : "";
  /** It can't be allowed here: Open stands where Allow would. */
  const opens = approval && !card.allow;
  const message = () => chat.find(store.state, card.topic, card.message);
  const look = () => store.lookAt(open ? undefined : card.topic);
  return (
    <AskCard
      ref={stands}
      topic={card.topic}
      state={approval ? "approval" : "question"}
      says={card.text}
      call={card.call}
      data-testid="priority-card"
      end={
        (open || !opens) && (
          <Button size="sm" variant="ghost" pressed={open} onClick={look}>
            {open ? "Close" : "Open"} <ChevronRight size={14} aria-hidden />
          </Button>
        )
      }
    >
      {pending ? (
        <div ref={answered} className="priority-card__pending" role="status">
          <span className="priority-card__countdown">{goingWords(pending)}</span>
          <span className="priority-card__bar" aria-hidden>
            <span style={{ transform: `scaleX(${pending.reading ? 1 : pending.left / Math.max(1, pending.total)})` }} />
          </span>
          <Button size="sm" variant="secondary" icon={<X size={13} />} onClick={() => store.commandLine?.cancel()}>
            Cancel
          </Button>
        </div>
      ) : (
        <div ref={answers} className="card__actions">
          {approval ? (
            <>
              {card.allow && (
                <Button size="sm" variant="primary" held={held} onClick={() => store.commandLine?.answer(card, true)}>
                  {card.allow.text} {meant && <kbd className="key-hint">A</kbd>}
                </Button>
              )}
              {opens && !open && (
                <Button size="sm" variant="secondary" onClick={look}>
                  Open
                </Button>
              )}
              {card.deny && (
                <Button size="sm" variant="secondary" held={held} onClick={() => store.commandLine?.answer(card, false)}>
                  {card.deny.text} {meant && <kbd className="key-hint">D</kbd>}
                </Button>
              )}
              <span className="priority-card__hint">{say}</span>
            </>
          ) : (
            <>
              {card.options.map((option) => (
                <Button
                  key={option.data}
                  size="sm"
                  variant="secondary"
                  held={held}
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
    </AskCard>
  );
}

