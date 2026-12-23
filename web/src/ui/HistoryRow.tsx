// An exited or live conversation in History, and the History list.
import { Bookmark, BookmarkOff, MessageSquareText, MoreHorizontal, Play, Flame, Infinity as Lasting, Trash2 } from "lucide-react";
import { Fragment, useEffect, useLayoutEffect } from "react";
import { type ChatState, activity } from "../kit/chatState";
import { stateLabel } from "../kit/models";
import { allows } from "../kit/sharing";
import { type HistoryEntry, historyMatches, historySections, shownEntry } from "../kit/support";
import { memberTags } from "../kit/teams";
import { busyWords } from "../kit/rowLook";
import { store, useApp } from "../model/store";
import { ChatPicture, type Confirmation, DeletesIn, Empty, EphemeralMark, KeptMark, Menu, type MenuItem, MutedMark, PlaceLine, SkeletonRows, Spinner, StateGlyph, cx, entryPlace, separator, useMenu, usePlace, useShown } from "./common";
import { ago } from "../kit/words";
import { listsChats } from "./shortcuts";
import { useSwipeActions } from "./touch";
import { highlight } from "./TopicRow";
import { deleteConfirmation, withManagerItems } from "./chatActions";

const MANAGER_APART = ["manager"] as const;
const PROJECT_APART = ["manager", "project"] as const;

/** When it last did something: its chat's time, as the list counts it; without a chat, the one history gives. */
function lastActive(state: ChatState, entry: HistoryEntry): number {
  const topic = entry.topic ? state.topics[entry.topic] : undefined;
  return (topic && activity(state, topic)) || entry.updatedMs;
}

/** `inProject`: on its project's own page, which names it. */
export function HistoryRow({ entry, onResume, onConfirm, query, inProject }: { entry: HistoryEntry; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void; query: string; inProject?: boolean }) {
  const topicObj = useApp((s) => (entry.topic ? s.state.topics[entry.topic] : undefined));
  const live = !!topicObj;
  const active = useApp((s) => lastActive(s.state, entry));
  const at = usePlace(topicObj, inProject ? PROJECT_APART : MANAGER_APART);
  const place = topicObj ? at : entryPlace(entry).filter((part) => !inProject || part.kind !== "project");
  const shown = useShown(topicObj, entry.state);
  const manager = useApp((s) => (topicObj && !topicObj.master ? s.managerNameOf(topicObj.id) : undefined));
  // Its chat's picture, newer than the history read; without a chat, the one history gives.
  const avatar = topicObj ? topicObj.avatar : entry.avatar;
  // A chat keeps and deletes by its chat; an entry without one by its conversation key.
  const chat = live ? entry.topic : undefined;
  // Another person's conversation is theirs to keep and delete (the kit's `sharing::allows`).
  const shared = topicObj?.shared ?? entry.shared;
  // The Master's is never kept, and without a key there is no conversation to keep.
  const keepable = !!(entry.conversationKey || chat) && !topicObj?.master;
  const canKeep = keepable && allows(shared, "keep");
  const canEphemeral = keepable && allows(shared, "ephemeral");
  const canDelete = entry.exited && allows(shared, "delete");
  const deleting = useApp((s) => s.deleting.has(chat ?? entry.conversationKey));
  const keeping = useApp((s) => s.keeping.has(chat ?? entry.conversationKey));
  const menu = useMenu();
  const open = () => {
    if (entry.exited) onResume(entry);
    else if (entry.topic && live) store.show({ kind: "topic", topic: entry.topic });
  };
  /** Asked here, once; then deleted by its chat, or without one by its conversation key. */
  const remove = () => onConfirm(deleteConfirmation([{ ...(chat ? { topic: chat } : { conversationKey: entry.conversationKey }), title: entry.title }]));
  const ephemeraling = useApp((s) => s.ephemeraling.has(chat ?? entry.conversationKey));
  const keep = () => void store.keepAgent(chat ? { topic: chat } : { conversationKey: entry.conversationKey, title: entry.title }, !entry.kept);
  const leads = useApp((s) => (live && entry.topic ? memberTags(s.state, entry.topic).map((t) => `${t.id}\t${t.name}`).join("\n") : ""));
  const items: MenuItem[] = withManagerItems([
    ...(entry.exited ? [{ label: "Resume", icon: <Play size={15} />, disabled: !!deleting, onSelect: open }] : live ? [{ label: "Open chat", icon: <MessageSquareText size={15} />, onSelect: open }] : []),
    ...(canKeep ? [{ label: entry.kept ? "Don't keep" : "Keep", icon: entry.kept ? <BookmarkOff size={15} /> : <Bookmark size={15} />, disabled: keeping || !!deleting, onSelect: keep }] : []),
    // Ephemeral and kept exclude each other: Vendetta clears the other.
    ...(canEphemeral
      ? [
          { label: entry.ephemeral ? "Not ephemeral" : "Make ephemeral", icon: entry.ephemeral ? <Lasting size={15} /> : <Flame size={15} />, disabled: ephemeraling || !!deleting, onSelect: () => void store.ephemeralAgent(chat ? { topic: chat } : { conversationKey: entry.conversationKey, title: entry.title }, !entry.ephemeral) },
        ]
      : []),
    ...(canDelete ? [separator, { label: "Delete conversation", icon: <Trash2 size={15} />, danger: true, disabled: !!deleting, onSelect: remove }] : []),
  ], leads, live && !entry.exited ? 1 : undefined);
  // A finger's swipe to the left, as the iOS history: Resume and Delete for an ended conversation, and Keep.
  const swipe = useSwipeActions({
    trailing: deleting
      ? []
      : [
          ...(entry.exited ? [{ label: "Resume", icon: <Play size={18} />, tone: "live" as const, onSelect: open }] : []),
          ...(canDelete ? [{ label: "Delete", icon: <Trash2 size={18} />, tone: "danger" as const, onSelect: remove }] : []),
          ...(canKeep ? [{ label: entry.kept ? "Don't keep" : "Keep", icon: entry.kept ? <BookmarkOff size={18} /> : <Bookmark size={18} />, onSelect: () => !keeping && keep() }] : []),
        ],
  });
  return (
    <div
      className={cx("row", "row--history", entry.exited && "is-exited", entry.muted && "is-muted", deleting && "is-deleting", swipe.className)}
      aria-busy={deleting ? true : undefined}
      ref={swipe.ref}
      style={swipe.style}
      onContextMenu={menu.fromContext}
      onPointerDown={(event) => {
        swipe.onPointerDown(event);
        menu.fromHold(event);
      }}
    >
      {swipe.layer}
      <button type="button" className="row__link" onClick={open} disabled={!!deleting || (!entry.exited && !live)} title={entry.exited ? "Resume this conversation" : live ? "Open its chat" : "No chat in the app"}>
        <span className="row__glyph">
          <StateGlyph state={topicObj ? shown.state : entry.state} size={16} />
        </span>
        <span className="row__body">
          <span className="row__top">
            <ChatPicture avatar={avatar} />
            <span className="row__title">{highlight(entry.title, query)}</span>
            {entry.muted && <MutedMark />}
            {entry.kept && <KeptMark />}
            {entry.ephemeral && <EphemeralMark />}
            {keeping && <Spinner size={13} label={entry.kept ? "No longer keeping" : "Keeping"} className="row__busy" />}
            <span className="row__end">
              {entry.state === "starting" ? <span className="row__state">{stateLabel.starting}</span> : active > 0 && <span className="row__time num">{ago(active)}</span>}
            </span>
          </span>
          <span className="row__bottom">
            <PlaceLine parts={place} provider={entry.provider} className="row__place" />
            <span className="row__facts">
              {entry.exited ? <DeletesIn deletesMs={entry.deletesMs} className="row__deletes" /> : manager && <span className="row__under">under {manager}</span>}
              {entry.exited && <Play size={13} className="row__resume" aria-label="Resume" />}
            </span>
          </span>
        </span>
      </button>
      {deleting ? (
        <span className="row__delete">
          <Spinner size={15} label={`${busyWords().deleting} ${entry.title}`} />
        </span>
      ) : (
        canDelete && (
          <button type="button" className="row__delete icon-button icon-button--danger" onClick={remove} aria-label={`Delete ${entry.title}`} title="Delete this conversation">
            <Trash2 size={15} />
          </button>
        )
      )}
      {items.length > 0 && (
        <button type="button" className="row__more icon-button" onClick={menu.fromButton} aria-label={`Actions for ${entry.title}`} aria-haspopup="menu">
          <MoreHorizontal size={16} />
        </button>
      )}
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} />}
    </div>
  );
}

export function HistoryList({ query, onResume, onConfirm }: { query: string; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void }) {
  const history = useApp((s) => s.history);
  const error = useApp((s) => s.historyError);
  const loading = useApp((s) => s.historyLoading);
  const resuming = useApp((s) => s.resuming);
  const topics = useApp((s) => s.state.topics);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (online) store.refreshHistory();
  }, [online]);
  // The newest first, by the ages the rows say. As one string, so the selector's value stays the same between renders.
  const times = useApp((s) => (s.history ?? []).map((e) => lastActive(s.state, e)).join()).split(",").map(Number);
  const entries = (history ?? [])
    // One without a time is only starting.
    .map((entry, at) => ({ entry, time: times[at] || Number.MAX_SAFE_INTEGER }))
    .sort((a, b) => b.time - a.time)
    .filter(({ entry }) => historyMatches(entry, query))
    .map(({ entry }) => shownEntry(entry, resuming, topics));
  // The unmuted on top, live then exited; the muted below, as the owner cares less how they go.
  const { live, exited, muted } = historySections(entries);
  // The next and previous chat keys go by the chats listed here: an ended one opens only by resuming it.
  useLayoutEffect(() => listsChats([...live, ...muted].flatMap((e) => (!e.exited && e.topic && topics[e.topic] ? [e.topic] : []))));
  if (!history) return error ? <Empty title="History unavailable">{error}</Empty> : <SkeletonRows count={6} label="Loading history" />;
  return (
    <div className="list" aria-busy={loading}>
      {!entries.length && <Empty title={query ? "No matches" : "No history yet"}>{query ? `Nothing in history matches "${query}".` : "Conversations appear here once Vendetta sees them."}</Empty>}
      {Object.entries({ Live: live, Ended: exited, Muted: muted }).map(
        ([name, rows]) =>
          rows.length > 0 && (
            <Fragment key={name}>
              <div className="list__label">
                {name} <span className="band__count num">{rows.length}</span>
              </div>
              {rows.map((e) => (
                <HistoryRow key={e.id} entry={e} onResume={onResume} onConfirm={onConfirm} query={query} />
              ))}
            </Fragment>
          ),
      )}
    </div>
  );
}
