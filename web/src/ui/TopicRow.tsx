// An agent's row in the chat lists, with its team's fold button, and a starting agent's row.
import { Check, ChevronDown, Trash2, TriangleAlert } from "lucide-react";
import { memo, useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import { type Topic, unreachableWorker } from "../kit/models";
import { reach, rowLook } from "../kit/rowLook";
import { type TeamFold, teamWorks } from "../kit/teams";
import { store, useApp } from "../model/store";
import { ChatMarks, ChatPicture, type Confirmation, PlaceLine, Spinner, UnreadBadge, cx, usePlace, TopicGlyph } from "./common";
import { rowRight } from "../kit/lists";
import { usePhone } from "./viewport";
import { useMinute } from "./minute";
import { useRowWords } from "./rowWords";
import { groupTitle } from "../kit/sharing";
import { useSwipeActions } from "./touch";
import { useChatActions } from "./chatActions";
import { StartIcon } from "./Start";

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
  /** Folding is off while a search shows every match. */
  foldable?: boolean;
}

/** The chats a drag may move `list[at]` among, itself included: its siblings in its group (docs/protocol.md, List order). */
export function siblingsOf(list: readonly chat.TreeRow[], at: number): string[] | undefined {
  return at < 0 ? undefined : chat.siblings(list, at).map((i) => list[i].topic.id);
}

/** A manager row's team props from its fold; none for other rows. */
export function teamProps(fold: TeamFold | undefined, foldable: boolean): TeamProps {
  return fold ? { team: fold.members, folded: fold.folded, foldable } : {};
}

/** A manager's fold button, beneath its state: its members are listed under it, or hidden. */
export function TeamFoldButton({ topic, count, folded, foldable }: { topic: string; count: number; folded: boolean; foldable: boolean }) {
  const label = `${folded ? "Show" : "Hide"} ${count} ${count === 1 ? "agent" : "agents"}`;
  return (
    <button type="button" className={cx("team-fold", folded && "is-collapsed")} aria-expanded={!folded} aria-label={label} title={foldable ? label : "A search shows every match"} disabled={!foldable} onClick={() => store.toggleTeam(topic)}>
      <ChevronDown size={14} className={cx("team-fold__chevron", folded && "is-folded")} aria-hidden />
    </button>
  );
}

/** Where a drop on a row puts the dragged one: before it on its top half, after it on its bottom. */
type DropSide = "before" | "after";

function dropSide(event: React.DragEvent<HTMLElement>): DropSide {
  const box = event.currentTarget.getBoundingClientRect();
  return event.clientY < box.top + box.height / 2 ? "before" : "after";
}

/** The order `siblings` take once `dragged` lands beside `target`; none when it would not move. */
export function droppedOrder(siblings: readonly string[], dragged: string, target: string, side: DropSide): string[] | undefined {
  if (dragged === target || !siblings.includes(dragged) || !siblings.includes(target)) return undefined;
  const next = siblings.filter((id) => id !== dragged);
  next.splice(next.indexOf(target) + (side === "after" ? 1 : 0), 0, dragged);
  return next.every((id, i) => id === siblings[i]) ? undefined : next;
}

/** Parts of a row's line said elsewhere: its manager at the line's end, its project by the heading above it. */
const ELSEWHERE = ["manager"] as const;
const UNDER_HEADING = ["manager", "project"] as const;

export const TopicRow = memo(function TopicRow({
  topic,
  title,
  selected,
  onConfirm,
  query,
  depth = 0,
  onPick,
  team,
  folded = false,
  foldable = true,
  onOpen,
  above = "",
  siblings,
  heading,
}: TeamProps & {
  /** The project named above it: its own line then leaves that out. */
  heading?: string;
  /** Sibling topic IDs at this level (project top-level or inside a team), enabling drag reorder. */
  siblings?: string[];
  /** The managers it is listed beneath, outermost first, one per line: the last is this row's. */
  above?: string;
  /** What a tap does instead of opening the chat. */
  onOpen?: () => void;
  topic: Topic;
  title: string;
  selected: boolean;
  onConfirm: (c: Confirmation) => void;
  query: string;
  /** How many managers above it it is listed beneath: 0 at the top level. */
  depth?: number;
  /** Chooses the row while the list selects agents; without it, the row is never chosen. */
  onPick?: (topic: string, event: React.MouseEvent) => void;
}) {
  // Another worker's, out of reach: its last state is no longer known, and it is read-only.
  const away = useApp((s) => !!unreachableWorker(topic, s.endpoints));
  const historyProvider = useApp((s) => (!topic.provider ? s.history?.find((e) => e.topic === topic.id)?.provider : undefined));
  const provider = topic.provider ?? historyProvider;
  const unreadCount = useApp((s) => chat.unread(s.state, topic.id));
  // What it shows, as the kit decides it from the chat and what is on its way to it.
  const deleting = useApp((s) => s.deleting.has(topic.id));
  const stopping = useApp((s) => s.stopping.has(topic.id)) || topic.stoppingMs !== undefined;
  const force_stopping = useApp((s) => s.forceStopping.has(topic.id));
  const interrupting = useApp((s) => s.interrupting.has(topic.id));
  const restarting = useApp((s) => s.restarting.has(topic.id));
  const renaming = useApp((s) => s.renaming.has(topic.id));
  const muting = useApp((s) => s.muting.has(topic.id));
  const keeping = useApp((s) => s.keeping.has(topic.id));
  const team_updating = useApp((s) => s.teamUpdating.has(topic.id));
  const team_works = useApp((s) => teamWorks(s.state, topic.id));
  const look = rowLook({
    state: topic.state,
    ...reach(topic, away),
    muted: !!topic.muted,
    kept: !!topic.kept,
    unread: unreadCount,
    starting: !!topic.start,
    team_works,
    ...(topic.declared?.failed ? { failed: topic.declared.failed } : {}),
    ...(topic.deletion ? { deletion: topic.deletion } : {}),
    busy: { deleting, stopping, force_stopping, restarting, interrupting, renaming, muting, keeping, team_updating },
  });
  const selecting = useApp((s) => !!s.selection) && !!onPick && !topic.master;
  const checked = useApp((s) => !!s.selection?.includes(topic.id));
  const under = depth > 0 ? above.split("\n").filter(Boolean).at(-1) : undefined;
  const actions = useChatActions(topic, title, onConfirm, { under });
  const swipe = useSwipeActions(selecting ? {} : actions.swipes);
  const [dragOver, setDragOver] = useState<DropSide>();
  const dragged = useApp((s) => s.dragging === topic.id);
  const canDrag = !selecting && !topic.master && !!siblings && siblings.length > 1;
  // A drop lands only among the dragged row's own siblings: a manager never among its members.
  const takes = () => !!store.dragging && store.dragging !== topic.id && !!siblings?.includes(store.dragging);
  const waited = useApp((s) => chat.activity(s.state, topic));
  // How long it has waited; its changes or pull request.
  const minute = useMinute();
  const right = useMemo(() => rowRight(waited, Date.now(), topic.git), [waited, topic.git, minute]);
  const project = useApp((s) => (topic.group && s.state.groups[topic.group] ? groupTitle(s.state.groups[topic.group]) : undefined));
  const place = usePlace(topic, heading !== undefined && heading === project ? UNDER_HEADING : ELSEWHERE);
  const words = useRowWords(topic, look.state, look.unread);
  const says = words.ask ?? words.last;
  const manager = useApp((s) => (depth === 0 && !topic.master ? s.managerNameOf(topic.id) : undefined));
  const over = !!words.rests && !query.trim();
  // Put away or over, its title is enough, but where a search found it, or it folds its team on its second line.
  const brief = over && team === undefined;
  const second = !brief && !topic.master;
  // On a phone what stays true of it goes under the name, where the row has that line.
  const below = usePhone() && second;
  const body = (
    <>
      {selecting && (
        <span className={cx("check", checked && "is-on")} aria-hidden>
          {checked && <Check size={12} strokeWidth={2.5} />}
        </span>
      )}
      <span className="row__glyph"><TopicGlyph topic={topic} state={look.state} /></span>
      <span className="row__body">
        <span className="row__top">
          <ChatPicture avatar={topic.avatar} />
          <span className="row__title" dir="auto" title={title}>
            {highlight(title, query)}
          </span>
          <ChatMarks topic={topic} only={below ? "muted" : undefined} />
          {look.mark?.kind === "start" && topic.start ? (
            <StartIcon start={topic.start} className="row__busy" />
          ) : look.mark?.kind === "failed" ? (
            <TriangleAlert size={14} className="row__busy tone-alarm-text" aria-label={look.mark.label} />
          ) : look.mark?.kind === "deletes" ? (
            <span className="row__busy tone-quiet-text" role="img" aria-label={look.mark.label} title={look.mark.label}>
              <Trash2 size={13} aria-hidden />
            </span>
          ) : (
            look.mark?.kind === "busy" && <Spinner size={13} label={look.mark.label} className="row__busy" />
          )}
          <span className="row__end">
            <UnreadBadge count={unreadCount} muted={topic.muted} />
            {!topic.start && right.waited && <span className="row__time num">{right.waited}</span>}
          </span>
        </span>
        {says && !brief && <span className={cx("row__says", words.ask && "is-ask")}>{says}</span>}
        {second && (
          <span className="row__bottom">
            <span className="place-marks">
              <PlaceLine parts={place} provider={provider} className="row__place" />
              {below && <ChatMarks topic={topic} only="stays" />}
            </span>
            <span className="row__facts">
              {words.team ? (
                <span className={cx("row__team", `tone-${words.team.tone}`)}>{words.team.text}</span>
              ) : words.subagents ? (
                <span className="row__team">{words.subagents}</span>
              ) : (
                manager && <span className="row__under">under {manager}</span>
              )}
              {right.git && <span className="row__git num">{right.git}</span>}
            </span>
          </span>
        )}
      </span>
    </>
  );
  return (
    <div
      // While choosing, only the chosen rows stand out.
      className={cx("row", "row--chat", selected && !selecting && "is-selected", look.unread && "is-unread", words.ask && "is-asking", over && "is-over", topic.muted && "is-muted", topic.master && "row--master", depth > 0 && "row--member", team !== undefined && "row--team", checked && selecting && "is-checked", dragOver && `is-drop-${dragOver}`, dragged && "is-dragged", swipe.className)}
      ref={swipe.ref}
      style={depth > 0 ? { ...swipe.style, "--depth": depth } as React.CSSProperties : swipe.style}
      data-depth={depth || undefined}
      data-flip={[...above.split("\n").filter(Boolean), topic.id].join("/")}
      draggable={canDrag || undefined}
      onDragStart={canDrag ? (event) => {
        event.dataTransfer.effectAllowed = "move";
        event.dataTransfer.setData("text/x-vendetta-topic", topic.id);
        store.setDragging(topic.id);
      } : undefined}
      onDragOver={canDrag ? (event) => {
        if (!takes()) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = "move";
        setDragOver(dropSide(event));
      } : undefined}
      onDragLeave={canDrag ? () => setDragOver(undefined) : undefined}
      onDrop={canDrag ? (event) => {
        setDragOver(undefined);
        const dragged = store.dragging ?? event.dataTransfer.getData("text/x-vendetta-topic");
        const next = siblings && dragged ? droppedOrder(siblings, dragged, topic.id, dropSide(event)) : undefined;
        store.setDragging(undefined);
        if (!next) return;
        event.preventDefault();
        void store.reorderAgents(next);
      } : undefined}
      onDragEnd={canDrag ? () => { setDragOver(undefined); store.setDragging(undefined); } : undefined}
      onContextMenu={selecting ? undefined : actions.onContextMenu}
      onPointerDown={(event) => {
        swipe.onPointerDown(event);
        if (!selecting) actions.onPointerDown(event);
      }}
    >
      {swipe.layer}
      {selecting ? (
        <button
          type="button"
          className="row__link"
          role="checkbox"
          aria-checked={checked}
          aria-label={`Select ${title}`}
          aria-description={look.spoken}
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
          aria-description={look.spoken}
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
      {team !== undefined && <TeamFoldButton topic={topic.id} count={team} folded={folded} foldable={foldable} />}
      {!selecting && actions.voice("row__voice")}
      {!selecting && actions.more("row__more")}
      {actions.layers}
    </div>
  );
});
