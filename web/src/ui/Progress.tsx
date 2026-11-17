// An agent's Progress: its items with their status marks, links, changes, and
// reply buttons, as the strip opens them and the card shows them; the short
// update line; and the quote of an item the owner replied to.
import { Check, CornerUpLeft, Link2, TriangleAlert } from "lucide-react";
import type { ProgressChange, ProgressChangeKind, ProgressItem, Progress as ProgressPlan, PlanStatus, ProgressItemRef, ProgressUpdate } from "../kit/wire";
import { appLink, store, useApp } from "../model/store";
import { cx } from "./common";

const STATUS_WORD: Record<PlanStatus, string> = { pending: "Pending", active: "In progress", done: "Done", blocked: "Blocked", abandoned: "Abandoned" };

/** An item's status as a small glyph in the state tones: a hollow ring, the running dot, a check, a warning, or a struck dash. */
export function ProgressMark({ status }: { status: PlanStatus }) {
  return (
    <span className={cx("progress-mark", `progress-mark--${status}`)} role="img" aria-label={STATUS_WORD[status]} title={STATUS_WORD[status]}>
      {status === "done" ? <Check size={13} strokeWidth={2.5} aria-hidden /> : status === "blocked" ? <TriangleAlert size={13} aria-hidden /> : <span aria-hidden />}
    </span>
  );
}

/** What the collapsed strip names: the item in progress, else the next one, else the last done. */
export function progressFocus(progress: ProgressPlan): ProgressItem | undefined {
  const s = progress.summary;
  return s.now ?? s.next ?? s.last_done;
}

/** The item a reply in this chat would carry, while its plan is the chat's current one. */
export function replyItem(topic: string, plan: string, item: ProgressItem) {
  store.replyToProgressItem({ topic, plan, item: item.id, text: item.text });
}

/** One item: its mark and text, then its chat or reply, its change, and the reply button. */
function ItemRow({ item, topic, plan, replyable }: { item: ProgressItem; topic: string; plan: string; replyable: boolean }) {
  const link = item.link;
  const change = item.change ? appLink(item.change) : undefined;
  return (
    <li className={cx("progress-item", `is-${item.status}`)}>
      <ProgressMark status={item.status} />
      <span className="progress-item__text">{item.text}</span>
      <span className="progress-item__actions">
        {link && (
          <button type="button" className="icon-button icon-button--sm" onClick={() => store.openReference(link.link, [link])} aria-label={`Open who does ${item.text}`} title={link.anchor ? "Open the reply" : "Open the chat"}>
            <Link2 size={14} aria-hidden />
          </button>
        )}
        {change && (
          <a className="progress-item__change" href={change}>
            Changes
          </a>
        )}
        {replyable && (
          <button type="button" className="icon-button icon-button--sm" onClick={() => replyItem(topic, plan, item)} aria-label={`Reply to ${item.text}`} title="Reply">
            <CornerUpLeft size={14} aria-hidden />
          </button>
        )}
      </span>
    </li>
  );
}

/** The plan by phase. `replyable` says which items take a reply; the strip's all do. */
export function ProgressList({ progress, topic, replyable }: { progress: ProgressPlan; topic: string; replyable: (item: ProgressItem) => boolean }) {
  const named = progress.phases.length > 1;
  return (
    <div className="progress-list">
      {progress.phases.map((phase, p) => (
        <section key={p} aria-label={phase.name || "Progress"}>
          {named && phase.name && <h4 className="progress-list__phase">{phase.name}</h4>}
          <ul>
            {phase.items.map((item) => (
              <ItemRow key={item.id} item={item} topic={topic} plan={progress.id} replyable={replyable(item)} />
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}

function Count({ done, total }: { done: number; total: number }) {
  return (
    <span className="progress-count num" role="img" aria-label={`${done} of ${total} done`}>
      {done}/{total}
    </span>
  );
}

/** The plan as it was when created or replaced, posted once; its items take a reply while they stay in the current plan. */
export function ProgressCard({ progress, topic, highlighted }: { progress: ProgressPlan; topic: string; highlighted?: boolean }) {
  const current = useApp((s) => s.state.progress[topic]);
  const held = new Set(current?.id === progress.id ? current.phases.flatMap((p) => p.items.map((i) => i.id)) : []);
  return (
    <div className={cx("bubble bubble--agent progress-card", highlighted && "is-found")} role="group" aria-label="Progress">
      <div className="progress-card__head">
        <span className="progress-card__title">Progress</span>
        <Count done={progress.summary.done} total={progress.summary.total} />
      </div>
      <ProgressList progress={progress} topic={topic} replyable={(item) => held.has(item.id)} />
    </div>
  );
}

const CHANGE_STATUS: Partial<Record<ProgressChangeKind, PlanStatus>> = { pending: "pending", started: "active", done: "done", blocked: "blocked", abandoned: "abandoned" };
const CHANGE_WORD: Record<ProgressChangeKind, string> = { added: "Added", removed: "Removed", pending: "Pending again", started: "Started", done: "Done", blocked: "Blocked", abandoned: "Abandoned" };

function ChangeChip({ change }: { change: ProgressChange }) {
  const status = CHANGE_STATUS[change.kind];
  return (
    <li className={cx("progress-change", `is-${change.kind}`)} title={`${CHANGE_WORD[change.kind]}: ${change.item.text}`}>
      {status ? (
        <ProgressMark status={status} />
      ) : (
        <span className="progress-change__sign" role="img" aria-label={CHANGE_WORD[change.kind]}>
          {change.kind === "added" ? "+" : "−"}
        </span>
      )}
      <span className="progress-change__text">{change.item.text}</span>
    </li>
  );
}

/** A change of the plan, in one quiet line: the counts after it, then what changed. */
export function ProgressUpdateLine({ update, highlighted }: { update: ProgressUpdate; highlighted?: boolean }) {
  return (
    <div className={cx("progress-update", highlighted && "is-found")} role="group" aria-label="Progress update">
      <span className="progress-update__label">Progress</span>
      <Count done={update.done} total={update.total} />
      {update.changes.length > 0 && (
        <ul className="progress-update__changes">
          {update.changes.map((change, i) => (
            <ChangeChip key={i} change={change} />
          ))}
        </ul>
      )}
    </div>
  );
}

/** The item an owner message replied to, or the composer's, shown as a replied-to message is. */
export function ProgressItemQuote({ item, onClick }: { item: Pick<ProgressItemRef, "text">; onClick?: () => void }) {
  return (
    <button type="button" className="reply-quote reply-quote--progress" onClick={onClick} disabled={!onClick}>
      <span className="reply-quote__who">Progress</span>
      <span className="reply-quote__text">{item.text}</span>
    </button>
  );
}
