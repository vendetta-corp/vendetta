// An agent's Progress, as iOS's ProgressViews show it: items on a step
// timeline with who does them, their change, and a reply button, as the strip
// opens them and the card shows them; the update lines; and the quote of an
// item the owner replied to.
import { Check, CircleSlash, CornerUpLeft, Diff, MessageCircle, Minus, Play, Plus, Circle, TriangleAlert } from "lucide-react";
import type { ReactNode } from "react";
import * as chat from "../kit/chatState";
import type { PlanStatus, Progress as ProgressPlan, ProgressChangeKind, ProgressItem, ProgressUpdate, Ref } from "../kit/wire";
import { appLink, store, useApp } from "../model/store";
import { cx } from "./common";

const STATUS_WORD: Record<PlanStatus, string> = { pending: "Pending", active: "In progress", done: "Done", blocked: "Blocked", abandoned: "Abandoned" };
const STATUS_MARK: Record<PlanStatus, string> = { done: "✓", active: "", pending: "", blocked: "!", abandoned: "–" };

/** An item's status as the step timeline marks it: a check disc, the turning arc, a hollow ring, a red !, a struck ring. */
export function ProgressMark({ status }: { status: PlanStatus }) {
  return (
    <span className={cx("progress-mark", `is-${status}`)} role="img" aria-label={STATUS_WORD[status]}>
      {STATUS_MARK[status]}
    </span>
  );
}

/** What the collapsed strip names: the item in progress, else the next one, else the last done. */
export function progressFocus(progress: ProgressPlan): ProgressItem | undefined {
  const s = progress.summary;
  return s.now ?? s.next ?? s.last_done;
}

/** The chat doing an item, by its name here; a reply in it says so. */
function linkLabel(state: chat.ChatState, link: Ref): string {
  const name = link.topic && state.topics[link.topic] ? chat.displayName(state, link.topic) : "Agent";
  return link.anchor ? `Reply in ${name}` : name;
}

/** One item: its mark on the timeline, its text, under it who does it and its change; the reply button on the right. */
function ItemRow({ item, topic, plan, replyable }: { item: ProgressItem; topic: string; plan: string; replyable: boolean }) {
  const link = item.link;
  const label = useApp((s) => (link ? linkLabel(s.state, link) : undefined));
  const change = item.change ? appLink(item.change) : undefined;
  return (
    <li className={cx("progress-item", `is-${item.status}`)}>
      <ProgressMark status={item.status} />
      <div className="progress-item__body">
        <span className="progress-item__text">{item.text}</span>
        {(link || change) && (
          <span className="progress-item__links">
            {link && (
              <button type="button" className="progress-link" onClick={() => store.openReference(link.link, [link])} aria-label={`Open ${label}`}>
                {link.anchor ? <CornerUpLeft size={12} aria-hidden /> : <MessageCircle size={12} aria-hidden />}
                {label}
              </button>
            )}
            {change && (
              <a className="progress-link" href={change}>
                <Diff size={12} aria-hidden />
                Changes
              </a>
            )}
          </span>
        )}
      </div>
      {replyable && (
        <button type="button" className="icon-button icon-button--sm progress-item__reply" onClick={() => store.replyToProgressItem({ topic, plan, item: item.id, text: item.text })} aria-label={`Reply to ${item.text}`} title="Reply">
          <CornerUpLeft size={14} aria-hidden />
        </button>
      )}
    </li>
  );
}

/** The plan by phase, a phase named only when there are several. `replyable` says which items take a reply; the strip's all do. */
export function ProgressList({ progress, topic, replyable }: { progress: ProgressPlan; topic: string; replyable: (item: ProgressItem) => boolean }) {
  const named = progress.phases.length > 1;
  return (
    <div className="progress-list">
      {progress.phases.map((phase, p) => (
        <section key={p} aria-label={phase.name || "Progress"}>
          {named && phase.name && <h4 className="progress-list__phase">{phase.name}</h4>}
          <ol className="progress-list__items">
            {phase.items.map((item) => (
              <ItemRow key={item.id} item={item} topic={topic} plan={progress.id} replyable={replyable(item)} />
            ))}
          </ol>
        </section>
      ))}
    </div>
  );
}

/** `Progress 3/7`: the word in sans, the figures in mono. */
function Heading({ done, total }: { done: number; total: number }) {
  return (
    <span className="progress-heading" role="img" aria-label={`Progress ${done} of ${total}`}>
      <span>Progress</span>
      <span className="progress-count num">
        {done}/{total}
      </span>
    </span>
  );
}

/** The plan as it was made, posted once: items still in the current plan take a reply. */
export function ProgressCard({ progress, topic, highlighted }: { progress: ProgressPlan; topic: string; highlighted?: boolean }) {
  const current = useApp((s) => s.state.progress[topic]);
  const held = new Set(current?.id === progress.id ? current.phases.flatMap((p) => p.items.map((i) => i.id)) : []);
  return (
    <div className={cx("progress-card", highlighted && "is-found")} role="group" aria-label="Progress">
      <Heading done={progress.summary.done} total={progress.summary.total} />
      <ProgressList progress={progress} topic={topic} replyable={(item) => held.has(item.id)} />
    </div>
  );
}

const CHANGE_WORD: Record<ProgressChangeKind, string> = { added: "Added", removed: "Removed", pending: "Back to pending", started: "Started", done: "Done", blocked: "Blocked", abandoned: "Abandoned" };
const CHANGE_MARK: Record<ProgressChangeKind, ReactNode> = {
  added: <Plus size={13} strokeWidth={2.5} />,
  removed: <Minus size={13} strokeWidth={2.5} />,
  done: <Check size={13} strokeWidth={2.5} />,
  started: <Play size={11} fill="currentColor" />,
  pending: <Circle size={11} strokeWidth={2.5} />,
  blocked: <TriangleAlert size={13} strokeWidth={2.25} />,
  abandoned: <CircleSlash size={12} strokeWidth={2.25} />,
};

/** One change of the plan: the counts after it, then each item it changed, one line each with its mark. */
export function ProgressUpdateLine({ update, highlighted }: { update: ProgressUpdate; highlighted?: boolean }) {
  return (
    <div className={cx("progress-update", highlighted && "is-found")} role="group" aria-label="Progress update">
      <Heading done={update.done} total={update.total} />
      {update.changes.length > 0 && (
        <ul className="progress-update__changes">
          {update.changes.map((change, i) => (
            <li key={i} className={cx("progress-change", `is-${change.kind}`)}>
              <span className="progress-change__mark" role="img" aria-label={CHANGE_WORD[change.kind]}>
                {CHANGE_MARK[change.kind]}
              </span>
              <span className="progress-change__text">{change.item.text}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** The item an owner message or the composer replies to, quoted as a replied-to message is. */
export function ProgressItemQuote({ item }: { item: { text: string } }) {
  return (
    <span className="reply-quote reply-quote--progress">
      <span className="reply-quote__who">Progress</span>
      <span className="reply-quote__text">{item.text}</span>
    </span>
  );
}
