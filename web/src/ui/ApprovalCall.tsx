// The call an approval asks about, drawn the same wherever it is answered: its chat, Home and command mode. Nothing in it
// is cut: long lines wrap, and a part of many lines folds, saying how many it hides.
import { ChevronDown, ChevronUp, File, Info } from "lucide-react";
import { type CSSProperties, useState } from "react";
import type { ApprovalCard as Card, DiffLine } from "../kit/approval";
import { CodeLine, cx } from "./common";

/** The subagent that makes the call, by its task, where the main conversation doesn't: over the call, wherever it is answered. */
export function CallMaker({ call }: { call: Card }) {
  return call.agent && <p className="approval-card__agent" data-testid="approval-agent">Subagent: {call.agent}</p>;
}

/** Its file, command, changed lines and other arguments, each a part of its own, then why the provider asks. `under`: the title over them, which a path doesn't repeat. */
export function ApprovalCall({ call, under }: { call: Card; under?: string }) {
  return (
    <>
      {call.path && call.path !== under && (
        <div className="approval-card__path mono" data-testid="approval-path">
          <File size={12} aria-hidden />
          <span>{call.path}</span>
        </div>
      )}
      {call.code && <Text text={call.code} folded={call.code_folded} testid="approval-code" />}
      {call.diff.length > 0 && <Diff lines={call.diff} folded={call.diff_folded} />}
      {call.args && <Text text={call.args} folded={call.args_folded} testid="approval-args" named />}
      {call.reason && <p className="approval-card__reason">{call.reason}</p>}
    </>
  );
}

/** Says that some of the call is not here, over its answers. */
export function PartialNote({ call }: { call: Card }) {
  if (!call.partial) return null;
  return (
    <p className="answerable-note is-ask" data-testid="approval-partial">
      <Info size={13} aria-hidden />
      <span>{call.partial.note}</span>
    </p>
  );
}

function lineCount(text: string) {
  return text.split("\n").length;
}

/** Shows what a long command or edit keeps folded, saying how much that is. */
function Fold({ open, hidden, onToggle }: { open: boolean; hidden: number; onToggle: () => void }) {
  return (
    <button type="button" className="approval-card__fold" aria-expanded={open} onClick={onToggle}>
      {open ? <ChevronUp size={13} aria-hidden /> : <ChevronDown size={13} aria-hidden />}
      {open ? "Show less" : `Show ${hidden} more lines`}
    </button>
  );
}

/**
 * Lines that each stay their own: the rest of a long one is set in under it. Several are numbered, so none reads as the
 * rest of the one above, unless each begins with its own name (`named`). `of`: how many there are, where not all show.
 */
export function CodeLines({ text, of = lineCount(text), named, className, testid }: { text: string; of?: number; named?: boolean; className?: string; testid: string }) {
  const numbered = !named && of > 1;
  return (
    <pre className={cx("code-lines", named && "is-named", numbered && "is-numbered", className)} style={numbered ? ({ "--digits": String(of).length } as CSSProperties) : undefined} dir={className && "auto"} data-testid={testid}>
      {text.split("\n").map((line, i, all) => (
        <CodeLine key={i} text={line} end={i < all.length - 1} />
      ))}
    </pre>
  );
}

function Text({ text, folded, testid, named }: { text: string; folded: string | null; testid: string; named?: boolean }) {
  const [open, setOpen] = useState(false);
  const shown = open || folded === null ? text : folded;
  return (
    <div className="approval-card__code">
      <CodeLines text={shown} of={lineCount(text)} named={named} testid={testid} />
      {folded !== null && <Fold open={open} hidden={lineCount(text) - lineCount(folded)} onToggle={() => setOpen((o) => !o)} />}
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
          <CodeLine key={i} className={cx("approval-card__diff-line", line.sign === "+" ? "is-added" : line.sign === "-" ? "is-removed" : "is-kept")} op={line.sign} text={line.text} end />
        ))}
      </pre>
      {lines.length > folded && <Fold open={open} hidden={lines.length - folded} onToggle={() => setOpen((o) => !o)} />}
    </div>
  );
}
