import { CircleCheck, CircleMinus, CircleX, Info } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import type { AlwaysWords, ApprovalCard as Card } from "../kit/approval";
import type { Choice, Message } from "../kit/models";
import { store } from "../model/store";
import { useAnswerGuard } from "./answerGuard";
import { ApprovalCall, CallMaker, PartialNote } from "./ApprovalCall";
import { Button, ConfirmDialog, QuietLine, StateGlyph, cx } from "./common";
import { Markdown, ToolIcon } from "./Markdown";
import { usePressed } from "./pressed";

/** As many characters as Vendetta takes with a plan's rejection (docs/app-protocol.md). */
const MAX_WORDS = 4000;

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
 * that can't show all of its call says so, and allowing it asks first. A plan shows whole, and its Reject takes the
 * owner's words on what to change. Once answered it is one quiet line saying how it
 * ended, which opens on a click; one that can no longer be answered from here
 * says how it still can be, or why not.
 * `buttons`: whether its buttons show (`showsButtons`); in another person's chat they stay the sharer's.
 */
export function ApprovalCard({ card, message, buttons: shown }: { card: Card; message: Message; buttons: boolean }) {
  const [opened, setOpened] = useState(false);
  const [pressed, setPressed] = usePressed(message.buttons);
  const full = card.open || opened;
  const answerable = card.open && shown;
  const [held, answers] = useAnswerGuard(answerable ? message.id : undefined);
  const buttons = message.buttons.flat();
  const primary = buttons.find((b) => b.role !== "cancel");
  /** What was pressed on a card that can't show all of its call: it goes once the owner says so again. */
  const [asked, setAsked] = useState<Choice>();
  /** Always allow as shown when pressed: dropped if the card's offer changes. */
  const [confirmAlways, setConfirmAlways] = useState<AlwaysWords>();
  /** Deny (or a plan's Reject) while the owner may say why; the words go when its card does. */
  const [rejecting, setRejecting] = useState<Choice>();
  useEffect(() => {
    setAsked(undefined);
    setConfirmAlways(undefined);
    setRejecting(undefined);
  }, [message.buttons, card.always?.data, card.always?.says, card.partial?.note, answerable]);
  const press = (button: Choice, words?: string) => {
    if (store.press(button, message, undefined, undefined, words?.trim() || undefined)) setPressed(button.data);
  };
  const choose = (button: Choice) => {
    if (card.partial && button.role !== "cancel") setAsked(button);
    else if (card.deny_words && button.role === "cancel") setRejecting(button);
    else press(button);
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
          {card.plan === null ? (
            <h3 className="approval-card__title">{card.title}</h3>
          ) : (
            <div className="approval-card__plan" data-testid="approval-plan">
              <Markdown text={card.plan} />
            </div>
          )}
          <ApprovalCall call={card} under={card.title} />
          {card.open && <PartialNote call={card} />}
          {answerable && rejecting && (
            <RejectPlan
              choice={rejecting}
              plan={card.plan !== null}
              busy={pressed !== null}
              onReject={(words) => press(rejecting, words)}
              onBack={() => setRejecting(undefined)}
            />
          )}
          {answerable && !rejecting && buttons.length > 0 && (
            <div ref={answers} className="chat-card__actions">
              {buttons.map((button) => (
                <Button
                  key={button.data}
                  variant={button === primary ? (button.role === "destructive" ? "danger" : "primary") : "secondary"}
                  disabled={pressed !== null}
                  busy={pressed === button.data}
                  held={held}
                  onClick={() => choose(button)}
                >
                  {button.text}
                </Button>
              ))}
              {card.always && (
                <Button
                  variant="ghost"
                  disabled={pressed !== null}
                  busy={pressed === card.always.data}
                  held={held}
                  onClick={() => setConfirmAlways(card.always!)}
                >
                  {card.always.label}
                </Button>
              )}
            </div>
          )}
        </div>
      )}
      {card.note && <AnswerableNote note={card.note} />}
      {asked && answerable && card.partial && (
        <ConfirmDialog
          confirmation={{
            title: card.partial.confirm,
            message: card.partial.note,
            confirm: asked.text,
            request: `${message.id}:${asked.data}`,
            onConfirm: () => {
              if (buttons.some((b) => b.data === asked.data)) press(asked);
            },
          }}
          onClose={() => setAsked(undefined)}
        />
      )}
      {confirmAlways && answerable && card.always?.data === confirmAlways.data && card.always.says === confirmAlways.says && (
        <ConfirmDialog
          confirmation={{
            title: confirmAlways.confirm,
            items: card.partial ? [card.partial.note] : undefined,
            message: confirmAlways.says,
            confirm: confirmAlways.label,
            request: `${message.id}:${confirmAlways.data}`,
            onConfirm: () => {
              if (card.always?.data === confirmAlways.data && card.always.says === confirmAlways.says) {
                press({ text: confirmAlways.label, data: confirmAlways.data });
              }
            },
          }}
          onClose={() => setConfirmAlways(undefined)}
        />
      )}
    </section>
  );
}

/** What the owner writes with a plan's Reject or an approval's Deny: optional, and with that button alone. */
function RejectPlan({ choice, plan, busy, onReject, onBack }: { choice: Choice; plan: boolean; busy: boolean; onReject: (words: string) => void; onBack: () => void }) {
  const [words, setWords] = useState("");
  return (
    <form
      className="approval-card__reject"
      onSubmit={(event) => {
        event.preventDefault();
        onReject(words);
      }}
    >
      <label className="field">
        <span className="field__label">{plan ? "What should change? Optional." : "Why? Optional."}</span>
        <textarea rows={3} maxLength={MAX_WORDS} value={words} onChange={(e) => setWords(e.target.value)} autoFocus disabled={busy} />
      </label>
      <div className="chat-card__actions">
        <Button type="submit" variant="primary" busy={busy} disabled={busy}>
          {choice.text}
        </Button>
        <Button type="button" variant="secondary" disabled={busy} onClick={onBack}>
          Back
        </Button>
      </div>
    </form>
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
  if (outcome?.startsWith("Allowed") || outcome === "Approved") return <CircleCheck size={14} className="quiet-line__mark is-allowed" aria-hidden />;
  if (outcome === "Denied" || outcome === "Rejected") return <CircleX size={14} className="quiet-line__mark is-denied" aria-hidden />;
  return <CircleMinus size={14} className="quiet-line__mark" aria-hidden />;
}
