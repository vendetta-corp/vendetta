import { CircleCheck, CircleMinus, CircleX, Info } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import type { ApprovalCard as Card } from "../kit/approval";
import type { Choice, Message } from "../kit/models";
import { store } from "../model/store";
import { useAnswerGuard } from "./answerGuard";
import { ApprovalCall, CallMaker, PartialNote } from "./ApprovalCall";
import { Button, ConfirmDialog, QuietLine, StateGlyph, cx } from "./common";
import { ToolIcon } from "./Markdown";

/** The first line of a card that waits for the owner's word: the approval's sign, and what is of note at its end. */
export function ApprovalHead({ children }: { children?: ReactNode }) {
  return (
    <header className="ask-head tone-alarm">
      <StateGlyph state="approval" />
      <span className="ask-head__words">Needs your approval</span>
      <span className="ask-head__end">{children}</span>
    </header>
  );
}

/**
 * A provider's permission dialog as a card: what the call is for and its tool,
 * the call itself, why the provider asks, and the dialog's own buttons; one
 * that can't show all of its call says so, and allowing it asks first. Once answered it is one quiet line saying how it
 * ended, which opens on a click; one that can no longer be answered from here
 * says how it still can be, or why not.
 * `buttons`: whether its buttons show (`showsButtons`); in another person's chat they stay the sharer's.
 */
export function ApprovalCard({ card, message, buttons: shown }: { card: Card; message: Message; buttons: boolean }) {
  const [opened, setOpened] = useState(false);
  const [pressed, setPressed] = useState<string | null>(null);
  useEffect(() => setPressed(null), [message.buttons]);
  const full = card.open || opened;
  const answerable = card.open && shown;
  const [held, answers] = useAnswerGuard(answerable ? message.id : undefined);
  const buttons = message.buttons.flat();
  const primary = buttons.find((b) => b.role !== "cancel");
  /** What was pressed on a card that can't show all of its call: it goes once the owner says so again. */
  const [asked, setAsked] = useState<Choice>();
  const press = (button: Choice) => {
    setPressed(button.data);
    store.press(button, message);
  };
  return (
    <section className={cx("approval-card", card.open ? "chat-card" : "is-settled", full && "is-full", answerable && buttons.length > 0 && "is-asking tone-alarm")} data-testid={card.open ? "approval-card" : "approval-settled"} aria-label={`${card.open ? "Approval needed" : card.outcome}: ${[card.agent && `subagent ${card.agent}`, card.tool, card.title !== card.tool && card.title].filter(Boolean).join(", ")}`}>
      {card.open ? (
        <ApprovalHead>
          <ToolIcon name={card.tool} />
          {card.tool}
        </ApprovalHead>
      ) : (
        <QuietLine className="approval-card__line" mark={<Outcome outcome={card.outcome} />} lead={card.outcome} open={opened} onToggle={() => setOpened((o) => !o)}>
          <span className="quiet-line__what">{(opened ? [card.tool] : [card.tool, card.title !== card.tool && card.title, card.agent]).filter(Boolean).join(" · ")}</span>
        </QuietLine>
      )}
      {full && (
        <div className={cx("approval-card__body", !card.open && "chat-card")}>
          <CallMaker call={card} />
          <h3 className="approval-card__title">{card.title}</h3>
          <ApprovalCall call={card} under={card.title} />
          {card.open && <PartialNote call={card} />}
          {answerable && buttons.length > 0 && (
            <div ref={answers} className="chat-card__actions">
              {buttons.map((button) => (
                <Button
                  key={button.data}
                  variant={button === primary ? (button.role === "destructive" ? "danger" : "primary") : "secondary"}
                  disabled={pressed !== null}
                  busy={pressed === button.data}
                  held={held}
                  onClick={() => (card.partial && button.role !== "cancel" ? setAsked(button) : press(button))}
                >
                  {button.text}
                </Button>
              ))}
            </div>
          )}
        </div>
      )}
      {card.note && <AnswerableNote note={card.note} />}
      {asked && answerable && card.partial && (
        <ConfirmDialog
          confirmation={{ title: card.partial.confirm, message: card.partial.note, confirm: asked.text, request: message.id, onConfirm: () => press(asked) }}
          onClose={() => setAsked(undefined)}
        />
      )}
    </section>
  );
}

/** How a card that lost its buttons can still be answered, or why not. */
export function AnswerableNote({ note }: { note: string }) {
  return (
    <p className="answerable-note" data-testid="answerable-note">
      <Info size={13} aria-hidden />
      <span>{note}</span>
    </p>
  );
}

function Outcome({ outcome }: { outcome: string | null }) {
  if (outcome?.startsWith("Allowed")) return <CircleCheck size={14} className="quiet-line__mark is-allowed" aria-hidden />;
  if (outcome === "Denied") return <CircleX size={14} className="quiet-line__mark is-denied" aria-hidden />;
  return <CircleMinus size={14} className="quiet-line__mark" aria-hidden />;
}
