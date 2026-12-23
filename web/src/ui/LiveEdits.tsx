// Live code-change cards shown inside a running turn's chat messages,
// reusing the diff viewer's `.ui-file`, `.ui-stats`, `.ui-hunk`, and `.ui-line` styles.
import { AlertCircle, ArrowUpRight, Check, ChevronRight } from "lucide-react";
import { useState } from "react";
import type * as Wire from "../kit/wire";
import { appLink } from "../model/store";
import { CodeLine, FilePath, cx } from "./common";

/** One file's bounded live diff: collapsed to its path, status, and +N −M until clicked. */
function LiveEditCard({ editKey, status, file }: { editKey: string; status: Wire.EditStatus; file: Wire.EditFile }) {
  const [open, setOpen] = useState(false);
  return (
    <section className={cx("ui-file live-edit", !open && "is-collapsed", `is-${status}`)} data-edit={editKey} data-status={status} aria-label={file.path}>
      <header className="ui-file__head">
        <button type="button" className="ui-file__toggle live-edit__toggle" aria-expanded={open} onClick={() => setOpen((was) => !was)} aria-label={`${open ? "Collapse" : "Expand"} ${file.path}`}>
          <ChevronRight size={14} className={cx("live-edit__chevron", open && "is-open")} aria-hidden />
          <FilePath path={file.path} />
        </button>
        {file.new_file && <span className="ui-reason">New</span>}
        {status === "pending" && (
          <span className="live-edit__status is-pending" title="Edit pending">
            Pending
          </span>
        )}
        {status === "applied" && (
          <span className="live-edit__status is-applied" title="Edit applied" aria-label="Applied">
            <Check size={12} aria-hidden />
          </span>
        )}
        {status === "failed" && (
          <span className="live-edit__status is-failed" title="Edit failed">
            <AlertCircle size={12} aria-hidden />
            Failed
          </span>
        )}
        <span className="ui-stats num" aria-label={`${file.added} added, ${file.removed} removed`}>
          <span className="is-add">+{file.added}</span>
          <span className="is-del">−{file.removed}</span>
        </span>
      </header>
      {open && (
        <div className="ui-file__body live-edit__body">
          {file.lines.length > 0 ? (
            <div className="ui-hunk mono is-unified live-edit__hunk">
              {file.lines.map((raw, i) => {
                const kind = raw[0];
                const rest = raw.slice(1);
                if (kind === "@") {
                  const heading = rest.trim();
                  if (heading) return <div key={i} className="ui-hunk__head num">{heading}</div>;
                  return i > 0 ? <div key={i} className="live-edit__sep" aria-hidden /> : null;
                }
                const tone = kind === "+" ? "is-add" : kind === "-" ? "is-del" : "is-ctx";
                const text = kind === "+" || kind === "-" || kind === " " ? rest : raw;
                return (
                  <div key={i} className={cx("ui-line", tone)}>
                    <CodeLine className="ui-line__code" op={kind} text={text} />
                  </div>
                );
              })}
            </div>
          ) : (
            <p className="ui-file__none">No lines to show here.</p>
          )}
          {file.truncated && <div className="live-edit__truncated">Diff truncated</div>}
        </div>
      )}
    </section>
  );
}

/** Link to the turn's full uncommitted diff page. */
export function UncommittedDiffLink({ link }: { link?: string }) {
  const href = link ? appLink(link) : undefined;
  if (!href) return null;
  return (
    <a className="live-edits__link" href={href}>
      Uncommitted diff
      <ArrowUpRight size={13} aria-hidden />
    </a>
  );
}

/** A message or folded run's live file edits, with a link to the full Uncommitted diff page when present. */
export function LiveEdits({ edits, link, className }: { edits: Wire.LiveEdit[]; link?: string; className?: string }) {
  const cards: { key: string; editKey: string; status: Wire.EditStatus; file: Wire.EditFile }[] = [];
  for (const edit of edits) {
    for (let i = 0; i < (edit.files?.length ?? 0); i++) {
      const file = edit.files![i];
      cards.push({ key: `${edit.key}:${i}:${file.path}`, editKey: edit.key, status: edit.status, file });
    }
  }
  if (!cards.length) return null;
  return (
    <div className={cx("live-edits", className)}>
      {cards.map((card) => (
        <LiveEditCard key={card.key} editKey={card.editKey} status={card.status} file={card.file} />
      ))}
      <UncommittedDiffLink link={link} />
    </div>
  );
}
