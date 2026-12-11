// An agent's row in the chat lists, with its team's rails, and a starting agent's row.
import { handSet } from "../kit/avatar";
import { Check, ChevronDown, Pin } from "lucide-react";
import { memo, useMemo } from "react";
import * as chat from "../kit/chatState";
import { type AgentPlace, type AgentState, type Topic, sandboxDown, needsAttention, simpleSandbox, topicPlace, unreachableWorker, simpleState, stateLabel, toolText } from "../kit/models";
import { rowWhere } from "../kit/places";
import { isResolvedMenu } from "../kit/question";
import { type TeamFold, count, isManager } from "../kit/teams";
import { store, useApp } from "../model/store";
import { StartStatus } from "./Start";
import { type Confirmation, DeclaredMark, DeletesIn, EphemeralMark, KeptMark, PlaceMark, SandboxMark, WorkerIcon, WorkerMark, ReloadMark, MutedMark, StaleFor, LimitedWords, TeamTags, ManagedByTag, ElsewhereTag, Spinner, StateDot, UnreadBadge, cx, ChatMark, TintedStatus, UnreadDot, age, ManagerMark, colored, colorStyle, useManagerColor } from "./common";
import { useSwipeActions } from "./touch";
import { SharedMark, SharesMark } from "./Sharing";
import { useChatActions, useUpdateLabel } from "./chatActions";

export function highlight(text: string, query: string) {
  const q = query.trim();
  if (q.length < 2) return text;
  const at = text.toLowerCase().indexOf(q.toLowerCase());
  if (at < 0) return text;
  return (
    <>
      {text.slice(0, at)}
      <mark>{text.slice(at, at + q.length)}</mark>
      {text.slice(at + q.length)}
    </>
  );
}

/** What a manager's row shows of its team: as primitives, so rows stay memoized. */
export interface TeamProps {
  /** Members listed beneath the manager; only a manager with some can fold them. */
  team?: number;
  /** Its members are hidden beneath it. */
  folded?: boolean;
  /** The most urgent state among hidden members needing the owner. */
  urgent?: AgentState;
  /** How many hidden members need the owner. */
  attention?: number;
  /** Folding is off while a search shows every match. */
  foldable?: boolean;
}

/** A manager row's team props from its fold; none for other rows. */
export function teamProps(fold: TeamFold | undefined, foldable: boolean): TeamProps {
  return fold ? { team: fold.members, folded: fold.folded, urgent: fold.urgent, attention: fold.attention, foldable } : {};
}

/**
 * A team's rails, in its managers' colours: on a member, one for each manager it is listed
 * beneath, down the gutter its fold sits in; on an open manager, the start of its own.
 */
function TeamRails({ topic, chain, open }: { topic: string; chain: string; open: boolean }) {
  return (
    <>
      {chain
        .split("\n")
        .filter(Boolean)
        .map((manager, level) => (
          <TeamRail key={manager} manager={manager} level={level} />
        ))}
      {open && <TeamRail manager={topic} start />}
    </>
  );
}

function TeamRail({ manager, level = 0, start = false }: { manager: string; level?: number; start?: boolean }) {
  const color = useManagerColor(manager);
  return <span className={cx("team-rail", start && "is-start", ...colored(color))} style={{ ...colorStyle(color), "--level": level } as React.CSSProperties} aria-hidden />;
}

/** A folded team's summary: how many members it hides, and the most urgent of them needing the owner. */
function FoldedTeam({ team, urgent, attention }: { team: number; urgent?: AgentState; attention: number }) {
  const label = `${count(team, "member")} hidden${attention ? `, ${attention} need${attention === 1 ? "s" : ""} you` : ""}`;
  return (
    <span className="row__folded" title={label}>
      {urgent && <StateDot state={urgent} size={7} />}
      <span className="num">{team} hidden</span>
    </span>
  );
}

/**
 * Where its agent works: its folder and branch, `~/projects/vendetta · main`. A narrow row cuts
 * the folder from its start, keeping its last folder; the branch is never cut.
 */
function RowWhere({ checkout, place }: { checkout: Topic["checkout"]; place?: AgentPlace }) {
  const where = rowWhere(checkout);
  if (!where) return null;
  const cwd = where.head + where.last;
  return (
    <span className="row__where" title={[place?.full, cwd, where.branch].filter(Boolean).join(" · ")}>
      {/* Where it runs leads, whole: the folder gives way first. */}
      {place && (
        <>
          <PlaceMark place={place} symbol={place.sandbox} className="row__where-place" />
          <span className="row__where-dot"> · </span>
        </>
      )}
      {where.head && (
        <span className="row__where-head">
          <bdi>{where.head}</bdi>
        </span>
      )}
      {where.last && <span className="row__where-last">{where.last}</span>}
      {cwd && where.branch && <span className="row__where-dot"> · </span>}
      {where.branch && <span className="row__where-branch">{where.branch}</span>}
    </span>
  );
}

/**
 * What a chat that needs the owner is waiting on, when this client already has
 * it: an open question's prompt, or the tool call an approval holds.
 */
function useAsking(topic: Topic): string | undefined {
  return useApp((s) => {
    if (topic.state === "question") {
      const list = s.state.messages[topic.id] ?? [];
      for (let i = list.length - 1; i >= Math.max(0, list.length - 8); i--) {
        const m = list[i];
        if (m.question && !isResolvedMenu(m)) return m.question.prompt.trim() || undefined;
      }
      return undefined;
    }
    if (topic.state !== "approval") return undefined;
    const call = (topic.tools ?? []).filter((t) => !t.done).at(-1);
    return call ? toolText(call) : undefined;
  });
}

export const TopicRow = memo(function TopicRow({
  topic: given,
  title,
  pinned,
  selected,
  onConfirm,
  query,
  depth = 0,
  onPick,
  team,
  folded = false,
  urgent,
  attention = 0,
  foldable = true,
  onOpen,
  above = "",
  managedBy,
  elsewhere = false,
}: TeamProps & {
  /** At the top of its own project, a member none of whose managers run there: its oldest manager's chat, named in place of the member tag. */
  managedBy?: string;
  /** Beneath a manager in another project: its own project leads the second line. */
  elsewhere?: boolean;
  /** The managers it is listed beneath, outermost first, one per line: the last is this row's. */
  above?: string;
  /** What a tap does instead of opening the chat. */
  onOpen?: () => void;
  topic: Topic;
  title: string;
  pinned: boolean;
  selected: boolean;
  onConfirm: (c: Confirmation) => void;
  query: string;
  /** How many managers above it it is listed beneath: 0 at the top level. */
  depth?: number;
  /** Chooses the row while the list selects agents; without it, the row is never chosen. */
  onPick?: (topic: string, event: React.MouseEvent) => void;
}) {
  // Simple never tells a ready agent from one that is not running.
  const simpleMode = useApp((s) => s.simple);
  const topic = useMemo(() => (simpleMode ? { ...given, state: simpleState(given.state), sandbox: simpleSandbox(given.sandbox) } : given), [simpleMode, given]);
  const latest = useApp((s) => chat.latest(s.state, topic.id));
  // Another worker's, out of reach: its last state is no longer known, and it is read-only.
  const awayOn = useApp((s) => unreachableWorker(topic, s.endpoints));
  const away = !!awayOn;
  // Where it runs (#381): before its folder, else beside its name; out of reach, its worker says so instead.
  const place = useMemo(() => (away ? undefined : topicPlace(topic)), [away, topic]);
  const hasWhere = !!rowWhere(topic.checkout);
  const unreadCount = useApp((s) => chat.unread(s.state, topic.id));
  // A draft of only attachments says what they are.
  const draft = useApp((s) => s.drafts[topic.id] ?? s.draftMedia[topic.id]);
  // Its agent runs an older build of its harness: quiet words beside its status.
  const update = useUpdateLabel(topic);
  const busy = useApp((s) => (s.deleting.has(topic.id) ? "Deleting" : s.stopping.has(topic.id) || s.forceStopping.has(topic.id) || topic.stoppingMs !== undefined ? "Stopping" : s.restarting.has(topic.id) ? "Restarting" : s.renaming.has(topic.id) ? "Renaming" : undefined));
  const selecting = useApp((s) => !!s.selection) && !!onPick && !topic.master;
  const checked = useApp((s) => !!s.selection?.includes(topic.id));
  const under = depth > 0 ? above.split("\n").filter(Boolean).at(-1) : undefined;
  const actions = useChatActions(topic, title, onConfirm, { under });
  const swipe = useSwipeActions(selecting ? {} : actions.swipes);
  // Simple mode: no teams, keeping, pins, or declared agents' marks.
  const simple = useApp((s) => s.simple);
  const preview = useApp((s) => chat.rowPreview(s.state, topic.id, topic.state));
  // A manager whose team works says so over its last words: it has not finished.
  // At its usage limit, the row says so and when it resets, over its last words.
  const limited = !away && topic.state === "limited";
  const subtitle = (!away && needsAttention(topic.state)) || limited || draft ? undefined : away ? preview : topic.state === "team_working" ? stateLabel.team_working : (preview ?? stateLabel[topic.state]);
  // The second line is the state itself, not the agent's words: it takes the state's tone.
  const stateWords = !away && (topic.state === "running" || topic.state === "idle" || topic.state === "team_working") && subtitle === stateLabel[topic.state];
  const asking = useAsking(topic);
  const body = (
    <>
      {selecting && (
        <span className={cx("check", checked && "is-on")} aria-hidden>
          {checked && <Check size={12} strokeWidth={2.5} />}
        </span>
      )}
      {isManager(topic) && !handSet(topic.avatar) && !simple ? (
        <ManagerMark topic={topic.id} state={topic.state} dim={away || sandboxDown(topic.sandbox) || (!!topic.shared && topic.shared.state !== "linked")} />
      ) : (
        <ChatMark state={topic.state} master={topic.master} avatar={topic.avatar} dim={away || sandboxDown(topic.sandbox) || (!!topic.shared && topic.shared.state !== "linked")} />
      )}
      <span className="row__body">
        <span className="row__top">
          {unreadCount > 0 && <UnreadDot muted={topic.muted} />}
          <span className="row__title">{highlight(title, query)}</span>
          {/* The title keeps its room first: these give way, to icons and then out of sight, before it does. */}
          <span className="row__marks">
            {/* The place names the sandbox: its mark shows only while down, unnamed. */}
            {sandboxDown(topic.sandbox) && <SandboxMark sandbox={topic.sandbox} named={false} className="row__sandbox" />}
            {/* Its worker at a glance, before its place; hovering names it. */}
            {topic.worker && <WorkerIcon worker={topic.worker} />}
            {awayOn && <WorkerMark names={[awayOn.name]} unreachable symbol={false} className="row__sandbox" />}
            {place && !hasWhere && <PlaceMark place={place} symbol={place.sandbox} className="row__sandbox" />}
            <SharedMark shared={topic.shared} className="row__shared" />
            <SharesMark shares={topic.shares} className="row__shared" />
            {topic.muted && <MutedMark className="row__muted" />}
            {topic.kept && !simple && <KeptMark className="row__kept" />}
            {topic.ephemeral && <EphemeralMark className="row__kept" />}
            {topic.reloadPending && !simple && <ReloadMark className="row__reload" />}
            {!simple && <DeclaredMark declared={topic.declared} />}
            {busy && <Spinner size={12} label={busy} className="row__busy" />}
          </span>
          <span className="row__end">
            {pinned && !simple && <Pin size={12} className="row__pin" aria-label="Pinned" />}
            <UnreadBadge count={unreadCount} muted={topic.muted} />
          </span>
        </span>
        <span className="row__bottom">
          {/* The name keeps the first line: its project when away from it, then its team tag, lead the second. */}
          {elsewhere && !simple && <ElsewhereTag topic={topic.id} className="line-tag" />}
          {!simple &&
            (managedBy ? (
              <>
                <TeamTags topic={topic.id} part="manager" className="line-tag" />
                <ManagedByTag manager={managedBy} className="line-tag" />
              </>
            ) : (
              <TeamTags topic={topic.id} under={under} opens className="line-tag" />
            ))}
          {topic.start ? (
            // A new agent's start, as its chat says it; the first message waits under it.
            <StartStatus start={topic.start} className="row__status" />
          ) : !away && needsAttention(topic.state) ? (
            // The mark's corner carries the glyph; the words take the colour.
            <TintedStatus state={topic.state} glyph={false} className="row__status">
              {stateLabel[topic.state]}
            </TintedStatus>
          ) : limited ? (
            <TintedStatus state="limited" glyph={false} className="row__status">
              <LimitedWords resetsMs={topic.limitResetsMs} />
            </TintedStatus>
          ) : draft ? (
            <span className="row__subtitle">
              <span className="row__draft">Draft:</span> {draft}
            </span>
          ) : stateWords ? (
            <TintedStatus state={topic.state} glyph={false} className="row__status">
              {subtitle}
            </TintedStatus>
          ) : (
            <span className="row__subtitle">{subtitle}</span>
          )}
          {folded && team !== undefined && <FoldedTeam team={team} urgent={urgent} attention={attention} />}
          {!topic.start && <DeletesIn deletesMs={topic.deletesMs} className="row__deletes" />}
          <StaleFor staleMs={topic.staleMs} className="row__stale" />
          {update && <span className="stale-for row__update">{update}</span>}
          {/* Simple says it in words, where the countdown would be. */}
          {topic.reloadPending && simple && <ReloadMark words className="row__reload" />}
          {latest && <span className="row__time num">{age(latest.ts)}</span>}
        </span>
        <RowWhere checkout={topic.checkout} place={place} />
        {asking && <span className={cx("row__ask", "q-inset", topic.state === "approval" && "is-call")}>{asking}</span>}
      </span>
    </>
  );
  return (
    <div
      // While choosing, only the chosen rows stand out.
      className={cx("row", selected && !selecting && "is-selected", unreadCount > 0 && "is-unread", topic.master && "row--master", depth > 0 && "row--member", team !== undefined && "row--team", checked && selecting && "is-checked", swipe.className)}
      ref={swipe.ref}
      style={depth > 0 ? { ...swipe.style, "--depth": depth } as React.CSSProperties : swipe.style}
      data-depth={depth || undefined}
      data-flip={[...above.split("\n").filter(Boolean), topic.id].join("/")}
      onContextMenu={selecting ? undefined : actions.onContextMenu}
      onPointerDown={(event) => {
        swipe.onPointerDown(event);
        if (!selecting) actions.onPointerDown(event);
      }}
    >
      {swipe.layer}
      {(depth > 0 || (team !== undefined && !folded)) && <TeamRails topic={topic.id} chain={above} open={team !== undefined && !folded} />}
      {team !== undefined && (
        <button
          type="button"
          className="icon-button row__fold"
          aria-expanded={!folded}
          aria-label={folded ? `Show ${title}’s team` : `Hide ${title}’s team`}
          title={foldable ? (folded ? `Show ${count(team, "member")}` : `Hide ${count(team, "member")}`) : "A search shows every match"}
          disabled={!foldable}
          onClick={() => store.toggleTeam(topic.id)}
        >
          <ChevronDown size={14} className={cx("fold-chevron", folded && "is-folded")} aria-hidden />
        </button>
      )}
      {selecting ? (
        <button
          type="button"
          className="row__link"
          role="checkbox"
          aria-checked={checked}
          aria-label={`Select ${title}`}
          // Shift chooses a range, never the text between.
          onMouseDown={(e) => e.shiftKey && e.preventDefault()}
          onClick={(e) => onPick?.(topic.id, e)}
        >
          {body}
        </button>
      ) : (
        <a
          className="row__link"
          href={`#/topic/${encodeURIComponent(topic.id)}`}
          aria-current={selected ? "page" : undefined}
          onClick={
            onOpen &&
            ((event) => {
              event.preventDefault();
              onOpen();
            })
          }
        >
          {body}
        </a>
      )}
      {!selecting && actions.voice("row__voice")}
      {!selecting && actions.more("row__more")}
      {actions.layers}
    </div>
  );
});
