import { ChevronDown, ChevronUp, CircleCheck, CircleMinus, CircleX, File, Info } from "lucide-react";
import { useEffect, useState } from "react";
import type { ApprovalCard as Card, DiffLine, GroupPlace } from "../kit/approval";
import type { Message } from "../kit/models";
import { store } from "../model/store";
import { Button, cx } from "./common";
import { ToolIcon } from "./Markdown";

/**
 * A provider's permission dialog as a card: the tool and what the call is for,
 * its command or edit folded to a few lines, why the provider asks, and the
 * dialog's own buttons. Once answered it folds to one quiet line saying how it
 * ended, which opens on a click; one that can no longer be answered from here
 * says how it still can be, or why not. Approvals in a row share one panel.
 * `buttons`: whether its buttons show (`showsButtons`); in another person's chat they stay the sharer's.
 */
export function ApprovalCard({ card, message, place, buttons: shown }: { card: Card; message: Message; place: GroupPlace; buttons: boolean }) {
  const [opened, setOpened] = useState(false);
  const [pressed, setPressed] = useState<string | null>(null);
  useEffect(() => setPressed(null), [message.buttons]);
  const full = card.open || opened;
  const buttons = message.buttons.flat();
  const primary = buttons.find((b) => b.role !== "cancel");
  return (
    <section className={cx("approval-card", `approval-card--${place === "none" ? "alone" : place}`, !card.open && "is-settled", full && "is-full")} data-testid={card.open ? "approval-card" : "approval-settled"} aria-label={card.open ? `Approval needed: ${card.tool}` : `${card.outcome}: ${card.tool}`}>
      {card.open ? (
        <div className="approval-card__head">
          <ToolIcon name={card.tool} className="approval-card__icon" />
          <span className="approval-card__tool">{card.tool}</span>
          <span className="approval-card__dot" aria-hidden>·</span>
          <span className="approval-card__ask">Needs approval</span>
        </div>
      ) : (
        <button type="button" className="approval-card__line" aria-expanded={opened} onClick={() => setOpened((o) => !o)}>
          <Outcome outcome={card.outcome} />
          <span className="approval-card__outcome">{card.outcome}</span>
          <ToolIcon name={card.tool} className="approval-card__line-icon" />
          <span className="approval-card__summary">{opened ? card.tool : `${card.tool} · ${card.title}`}</span>
          {opened ? <ChevronUp size={14} aria-hidden className="approval-card__chevron" /> : <ChevronDown size={14} aria-hidden className="approval-card__chevron" />}
        </button>
      )}
      {full && (
        <div className="approval-card__body">
          <h3 className="approval-card__title">{card.title}</h3>
          {card.path && card.path !== card.title && (
            <div className="approval-card__path" title={card.path}>
              <File size={12} aria-hidden />
              <span>{card.path}</span>
            </div>
          )}
          {card.code && <Code code={card.code} folded={card.code_folded} />}
          {card.diff.length > 0 && <Diff lines={card.diff} folded={card.diff_folded} />}
          {card.reason && <p className="approval-card__reason">{card.reason}</p>}
          {card.open && shown && buttons.length > 0 && (
            <div className="approval-card__actions">
              {buttons.map((button) => (
                <Button
                  key={button.data}
                  variant={button === primary ? (button.role === "destructive" ? "danger" : "primary") : "secondary"}
                  disabled={pressed !== null}
                  busy={pressed === button.data}
                  onClick={() => {
                    setPressed(button.data);
                    store.press(button, message);
                  }}
                >
                  {button.text}
                </Button>
              ))}
            </div>
          )}
        </div>
      )}
      {card.note && <AnswerableNote note={card.note} />}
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
  if (outcome?.startsWith("Allowed")) return <CircleCheck size={15} className="approval-card__mark is-allowed" aria-hidden />;
  if (outcome === "Denied") return <CircleX size={15} className="approval-card__mark is-denied" aria-hidden />;
  return <CircleMinus size={15} className="approval-card__mark" aria-hidden />;
}

function lineCount(text: string) {
  return text.split("\n").length;
}

function Fold({ open, lines, onToggle }: { open: boolean; lines: number; onToggle: () => void }) {
  return (
    <button type="button" className="approval-card__fold" aria-expanded={open} onClick={onToggle}>
      {open ? <ChevronUp size={13} aria-hidden /> : <ChevronDown size={13} aria-hidden />}
      {open ? "Show less" : `Show all ${lines} lines`}
    </button>
  );
}

function Code({ code, folded }: { code: string; folded: string | null }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="approval-card__code">
      <pre data-testid="approval-code">{open || folded === null ? code : folded}</pre>
      {folded !== null && <Fold open={open} lines={lineCount(code)} onToggle={() => setOpen((o) => !o)} />}
    </div>
  );
}

function Diff({ lines, folded }: { lines: DiffLine[]; folded: number }) {
  const [open, setOpen] = useState(false);
  const shown = open ? lines : lines.slice(0, folded);
  return (
    <div className="approval-card__code approval-card__diff" data-testid="approval-diff">
      <pre>
        {shown.map((line, i) => (
          <span key={i} className={cx("approval-card__diff-line", line.sign === "+" ? "is-added" : line.sign === "-" ? "is-removed" : "is-kept")}>
            <span className="approval-card__sign" aria-label={line.sign === "+" ? "added" : line.sign === "-" ? "removed" : undefined}>
              {line.sign}
            </span>
            {line.text || " "}
            {"\n"}
          </span>
        ))}
      </pre>
      {lines.length > folded && <Fold open={open} lines={lines.length} onToggle={() => setOpen((o) => !o)} />}
    </div>
  );
}
