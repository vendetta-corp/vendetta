// Design primitives and state glyphs, as iOS's Quiet.swift has them.
import { ChevronRight, Crown } from "lucide-react";
import { type ReactNode } from "react";
import { type AgentState, type Topic, stateLabel, unreachableWorker } from "../../kit/models";
import { type RowLook, reach, rowLook } from "../../kit/rowLook";
import { teamWorks } from "../../kit/teams";
import { useApp } from "../../model/store";
import { cx } from "./controls";

export const stateTone: Record<AgentState, string> = {
  running: "live",
  idle: "ready",
  question: "ask",
  approval: "alarm",
  starting: "quiet",
  team_working: "live",
  limited: "limit",
  unknown: "quiet",
  exited: "quiet",
};

/** Each state's sign on its disc, on a 16-unit square: ? asks, ! needs approval, a clock waits for its limit, a check is ready. */
const SIGN: Partial<Record<AgentState, ReactNode>> = {
  question: (
    <>
      <path className="state-dot__sign" d="M6.1 6.2a1.95 1.95 0 1 1 2.9 1.7c-.6.35-1 .7-1 1.35" />
      <circle className="state-dot__stop" cx={8} cy={11.6} r={0.95} />
    </>
  ),
  approval: (
    <>
      <path className="state-dot__sign" d="M8 4.2v4.4" />
      <circle className="state-dot__stop" cx={8} cy={11.4} r={1} />
    </>
  ),
  limited: <path className="state-dot__sign" d="M8 4.6V8l2.2 1.5" />,
  idle: <path className="state-dot__sign" d="m4.9 8.2 2.1 2.1 4.1-4.4" />,
};

/** An agent's state: one circle, its tone and its sign. At work an arc turns, about a dot while its team
 * works too (`team`, the kit's `RowLook.team`); a starting agent's turns in grey, and one that is gone leaves the circle. */
export function StateGlyph({ state, team = false, size = 14 }: { state: AgentState; team?: boolean; size?: number }) {
  const turning = state === "running" || state === "team_working" || state === "starting";
  const dot = state === "team_working" || (turning && team);
  return (
    <span
      className={cx("state-dot", `tone-${stateTone[state]}`, turning && "is-turning", state === "starting" && "is-starting", dot && "is-team")}
      style={{ width: size, height: size }}
      role="img"
      aria-label={stateLabel[state]}
      title={stateLabel[state]}
    >
      <svg viewBox="0 0 16 16" aria-hidden>
        {SIGN[state] ? (
          <>
            <circle className="state-dot__disc" cx={8} cy={8} r={8} />
            {SIGN[state]}
          </>
        ) : (
          <>
            {state !== "starting" && <circle className="state-dot__track" cx={8} cy={8} r={6.6} />}
            {turning && <path className="state-dot__arc" d="M8 1.4a6.6 6.6 0 0 1 6.6 6.6" />}
            {dot && <circle className="state-dot__core" cx={8} cy={8} r={2.6} />}
          </>
        )}
      </svg>
    </span>
  );
}

/**
 * What a chat shows wherever it is named, as the kit decides it for its row: its state, unknown and dimmed while its
 * host, its sandbox or its share is out of reach. `state`, where the caller knows better than the chat.
 */
export function useShown(topic: Topic | undefined, state: AgentState = topic?.start ? "starting" : (topic?.state ?? "unknown")): Pick<RowLook, "state" | "team" | "dimmed"> {
  const away = useApp((s) => !!unreachableWorker(topic, s.endpoints));
  const team_works = useApp((s) => !!topic && teamWorks(s.state, topic.id));
  return rowLook({ state, ...reach(topic, away), team_works, header: true });
}

/** An agent's state in a list or beside its name; the Master's crown while it is ready. */
export function TopicGlyph({ topic, state, size = 16 }: { topic: Topic; state?: AgentState; size?: number }) {
  const look = useShown(topic, state);
  const shown = state ?? look.state;
  return topic.master && shown === "idle" ? <Crown size={size} className="row__crown" aria-label="Ready" /> : <StateGlyph state={shown} team={look.team} size={size} />;
}

/**
 * What is over in a chat, as one quiet line: its sign, how it ended, then about what. It opens to what it was, its arrow
 * before it as on the agent's work between its words; without `onToggle` it says all there is.
 */
export function QuietLine({ mark, lead, open, onToggle, className, children }: { mark: ReactNode; lead: ReactNode; open?: boolean; onToggle?: () => void; className?: string; children?: ReactNode }) {
  const says = (
    <>
      {mark}
      <span className="quiet-line__lead">{lead}</span>
      {children}
    </>
  );
  if (!onToggle) return <p className="quiet-line">{says}</p>;
  return (
    <button type="button" className={cx("quiet-line", className)} aria-expanded={open} onClick={onToggle}>
      <ChevronRight size={14} className={cx("quiet-line__chevron", open && "is-open")} aria-hidden />
      {says}
    </button>
  );
}

/** A quiet section heading: room above, a small semibold label, and a menu at the end. */
export function SectionLabel({ title, children, className, as: Tag = "h2" }: { title: ReactNode; children?: ReactNode; className?: string; as?: "h2" | "h3" | "div" }) {
  return (
    <div className={cx("q-section", className)}>
      <Tag className="q-section__title">{title}</Tag>
      {children && <span className="q-section__end">{children}</span>}
    </div>
  );
}

/** Key and value rows: the label in muted sans at the left, the value at the right, a hairline beneath; no boxes. */
export function RuledTable({ children, className, label }: { children: ReactNode; className?: string; label?: string }) {
  return (
    <dl className={cx("q-ruled", className)} aria-label={label}>
      {children}
    </dl>
  );
}

/** `mono` sets code or a path in the code font. */
export function RuledRow({ label, children, mono = false, className }: { label: ReactNode; children: ReactNode; mono?: boolean; className?: string }) {
  return (
    <div className={cx("q-ruled__row", className)}>
      <dt className="q-ruled__label">{label}</dt>
      <dd className={cx("q-ruled__value", mono && "mono")}>{children}</dd>
    </div>
  );
}

/** A figure set large and light in tabular numerals. */
export function BigNumerals({ value }: { value: ReactNode }) {
  return <span className="q-numerals">{value}</span>;
}
