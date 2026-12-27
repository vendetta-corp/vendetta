// What a chat read from the message log says beside its messages: the quiet lines between its rows, and the notices above them.
import { CircleHelp, Info, ShieldQuestion, Wrench } from "lucide-react";
import type { ReactNode } from "react";
import type { LogLine, LogNotice } from "../../kit/log";
import { QuietLine, Spinner } from "../common";

const LINE_ICON: Record<LogLine["kind"], ReactNode> = {
  tools: <Wrench size={14} className="quiet-line__mark" aria-hidden />,
  question: <CircleHelp size={14} className="quiet-line__mark" aria-hidden />,
  approval: <ShieldQuestion size={14} className="quiet-line__mark" aria-hidden />,
  note: <Info size={14} className="quiet-line__mark" aria-hidden />,
};

/** The lines by the row they stand under; null for those above all rows. */
export function linesUnder(lines: readonly LogLine[] = []): Map<string | null, LogLine[]> {
  const under = new Map<string | null, LogLine[]>();
  for (const line of lines) {
    const held = under.get(line.after);
    if (held) held.push(line);
    else under.set(line.after, [line]);
  }
  return under;
}

export function LogLines({ lines }: { lines?: readonly LogLine[] }) {
  return lines?.map((line) => (
    <div key={line.id} className="chat__item">
      <QuietLine mark={LINE_ICON[line.kind]} lead={line.lead}>
        {line.what && <span className="quiet-line__what">{line.what}</span>}
      </QuietLine>
    </div>
  ));
}

export function LogNotices({ notices, onAgain }: { notices?: readonly LogNotice[]; onAgain: () => void }) {
  return notices?.map((notice) =>
    notice.again ? (
      <button key={notice.title} type="button" className="banner banner--button" onClick={onAgain}>
        {notice.title}
      </button>
    ) : (
      <div key={notice.title} className="banner" role="status">
        {notice.loading && <Spinner size={14} label={notice.title} />} {notice.title}
      </div>
    ),
  );
}
