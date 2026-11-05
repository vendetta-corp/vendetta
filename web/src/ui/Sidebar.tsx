// The home list: Master, projects and their agents, history, search, and the
// new-agent and pin dialogs.
import { AudioLines, Bell, BellOff, Bookmark, BookmarkOff, CalendarClock, Check, Hand, ImageIcon, Eye, EyeOff, Layers, LayoutGrid, CalendarDays, ChevronDown, ChevronUp, Clock, Folder, Gauge, Info, ListChecks, MailOpen, MessageSquareText, Mic, MoreHorizontal, Pencil, Pin, PinOff, Play, Plus, Search, Settings, SquareCheck, SquarePen, SquareTerminal, StopCircle, Trash2, UserRoundMinus, UserRoundPlus, UsersRound, X } from "lucide-react";
import { memo, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { type ChatAction, RULE, chatMenu } from "../kit/chatMenu";
import * as chat from "../kit/chatState";
import { type Choice, choiceArgs, keepChoice, modelProblem, providerChoices, rankProjects, shortPath, teamDefaults } from "../kit/launch";
import { type AgentState, type Topic, needsAttention, preview, stateLabel } from "../kit/models";
import { groupingQuestions } from "../kit/question";
import { type MessageResults, type SearchScope, INITIAL_SCOPE, NO_MESSAGES, SCOPES, findsMessages, findsTitles, searchMessages, searchPrompt, searchable } from "../kit/search";
import { type DeletionPlan, type HistoryEntry, type Launch, LAUNCHABLE_PROVIDERS, arrange, deletionTargets, historyMatches, resumeKey, shownEntry, withLaunches } from "../kit/support";
import { countIn } from "../kit/tasks";
import { type TeamFold, between, count, foldTeams, inTeams, managerChoices, teamSize } from "../kit/teams";
import { relative } from "../kit/time";
import { readLocal, writeLocal } from "../model/storage";
import { routePath, store, useApp, useVersion } from "../model/store";
import { Avatar, Button, type Confirmation, ConfirmDialog, Dialog, Empty, Logo, Menu, type MenuItem, DeletesIn, KeptMark, MutedMark, Segmented, SkeletonRows, Spinner, StateDot, UnreadBadge, cx, mod, separator, useMenu } from "./common";
import { ChatPictureDialog } from "./ChatPicture";
import { QuickVoiceNote } from "./Composer";
import { MessageRow } from "./MessageRow";
import { UsageDialog } from "./Usage";

type Tab = "chats" | "history";

const PROVIDER_NAMES: Record<string, string> = { "": "Default", claude: "Claude", codex: "Codex", omp: "OMP", opencode: "OpenCode" };

function highlight(text: string, query: string) {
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

/** The end of a conversation, shown beside a row's menu. */
function ChatPreview({ topic }: { topic: string }) {
  const messages = useApp((s) => s.state.messages[topic]);
  const name = useApp((s) => (s.state.topics[topic]?.master ? "Master" : chat.displayName(s.state, topic)));
  const shown = groupingQuestions((messages ?? []).slice(-12));
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.scrollTop = ref.current.scrollHeight;
  }, []);
  return (
    <div className="preview" aria-label={`Preview of ${name}`}>
      <div className="preview__title">{name}</div>
      <div className="preview__body" ref={ref}>
        {shown.length ? (
          shown.map((m, i) => (
            <MessageRow key={m.id} message={m} latest={false} running={false} firstInRun={i === 0 || shown[i - 1].from !== m.from} lastInRun={i === shown.length - 1 || shown[i + 1].from !== m.from} gallery={[]} preview />
          ))
        ) : (
          <p className="muted">No messages yet.</p>
        )}
      </div>
    </div>
  );
}

export const stopConfirmation = (topic: Topic): Confirmation => ({
  title: `Stop ${chat.displayName(store.state, topic.id)}?`,
  message: "The agent process exits; its conversation is kept and can be resumed from History.",
  confirm: "Stop agent",
  danger: true,
  onConfirm: () => void store.stopAgent(topic.id),
});

export const deleteConfirmation = (topic: Topic): Confirmation => ({
  title: `Delete ${chat.displayName(store.state, topic.id)}?`,
  message: "Muxscope asks once more in the chat before ending the agent and removing this chat with all its messages.",
  confirm: "Ask to delete",
  danger: true,
  onConfirm: () => {
    store.send("/delete", topic.id);
    // Muxscope's own Yes/No arrives in the chat.
    store.show({ kind: "topic", topic: topic.id });
  },
});

export const renameConfirmation = (topic: string): Confirmation => ({
  title: "Rename agent",
  message: "Every app shows this name. Leave it empty for the agent's own title.",
  confirm: "Save",
  field: { label: "Name", value: chat.displayName(store.state, topic) },
  onConfirm: (name) => store.renameAgent(topic, name),
});

/** Ends a manager's team; its members keep running on their own. */
export const stopManagingConfirmation = (topic: Topic): Confirmation => {
  const name = chat.displayName(store.state, topic.id);
  const size = teamSize(store.state, topic.id);
  return {
    title: `Dissolve ${name}’s team?`,
    message: `${size ? `${count(size, "agent")} leave the team and keep running on their own.` : "Its team is empty."} ${name} is told.`,
    confirm: "Stop Managing",
    onConfirm: () => void store.releaseAgents([topic.id]),
  };
};

/** Takes the chosen members out of their teams, and dissolves the teams of the chosen managers once confirmed. */
function removeFromManager(chosen: string[], onConfirm: (c: Confirmation) => void) {
  const { members, managers } = inTeams(store.state, chosen);
  const topics = [...new Set([...members, ...managers].map((t) => t.id))];
  const release = async () => {
    if ((await store.releaseAgents(topics)).kind === "done") store.endSelecting();
  };
  if (!managers.length) return void release();
  const name = (id: string) => chat.displayName(store.state, id);
  onConfirm({
    title: managers.length === 1 ? `Dissolve ${name(managers[0].id)}’s team?` : `Dissolve ${managers.length} teams?`,
    items: [
      ...managers.map((m) => `${name(m.id)}: ${count(teamSize(store.state, m.id), "agent")}`),
      ...members.filter((m) => !managers.some((x) => x.id === m.managedBy)).map((m) => `${name(m.id)} leaves ${name(m.managedBy ?? "")}`),
    ],
    message: "Their agents keep running on their own. Each manager is told.",
    confirm: "Remove from Manager",
    onConfirm: () => void release(),
  });
}

export const resumeConfirmation = (entry: HistoryEntry): Confirmation => ({
  title: `Resume ${entry.title}?`,
  message: `Restores the conversation in a new pane of ${entry.project || "its project"}'s Agents window.`,
  confirm: "Resume",
  onConfirm: () => store.resumeAgent(entry),
});

export const historyDeletionConfirmation = (entry: HistoryEntry, plan: DeletionPlan): Confirmation => ({
  title: `Delete ${plan.title || entry.title}?`,
  items: deletionTargets(plan),
  message: "The conversation’s files stay on the computer.",
  confirm: "Delete",
  danger: true,
  onConfirm: () => store.deleteConversation(entry, plan),
});

/**
 * A chat's actions wherever it is listed: a voice note button, the actions
 * menu (also on a right-click or a held press), and the note being recorded,
 * all as its row in the chat list offers them.
 */
/**
 * A chat's actions menu and what it opens. With `open`, it is its window's on
 * the board: Open chat and a voice note first, then Interrupt and the rest.
 */
export function useChatActions(topic: Topic, title: string, onConfirm: (c: Confirmation) => void, { interrupt = false, open }: { interrupt?: boolean; open?: () => void } = {}) {
  const pinned = useApp((s) => s.pins.chats.includes(topic.id));
  const unreadCount = useApp((s) => chat.unread(s.state, topic.id));
  const stopping = useApp((s) => s.stopping.has(topic.id));
  const interrupting = useApp((s) => s.interrupting.has(topic.id));
  const muting = useApp((s) => s.muting.has(topic.id));
  const keeping = useApp((s) => s.keeping.has(topic.id));
  const menu = useMenu();
  /** Recording a voice note for this chat, without opening it. */
  const [recording, setRecording] = useState(false);
  const closeRecording = useCallback(() => setRecording(false), []);
  /** Choosing the chat's picture. */
  const [picture, setPicture] = useState(false);
  const closePicture = useCallback(() => setPicture(false), []);
  /** Reading the agent's usage and context. */
  const [usage, setUsage] = useState(false);
  const closeUsage = useCallback(() => setUsage(false), []);
  const item = (action: ChatAction): MenuItem => {
    switch (action) {
      case "open":
        return { label: "Open chat", icon: <MessageSquareText size={15} />, onSelect: open };
      case "voice":
        return { label: open ? "Voice note" : "Send voice note", icon: <Mic size={15} />, onSelect: () => setRecording(true) };
      // Where the agent's terminal shows; it works only mid-turn.
      case "interrupt":
        return { label: "Interrupt", icon: <Hand size={15} />, disabled: topic.state !== "running" || interrupting, onSelect: () => void store.interruptAgent(topic.id) };
      case "pin":
        return { label: pinned ? "Unpin" : "Pin", icon: pinned ? <PinOff size={15} /> : <Pin size={15} />, onSelect: () => store.pinChat(topic.id, !pinned) };
      case "mute":
        return { label: topic.muted ? "Unmute" : "Mute", icon: topic.muted ? <Bell size={15} /> : <BellOff size={15} />, disabled: muting, onSelect: () => void store.muteAgent(topic.id, !topic.muted) };
      case "keep":
        return { label: topic.kept ? "Don’t keep" : "Keep", icon: topic.kept ? <BookmarkOff size={15} /> : <Bookmark size={15} />, disabled: keeping, onSelect: () => void store.keepAgent({ topic: topic.id }, !topic.kept) };
      case "read":
        return { label: "Mark as read", icon: <MailOpen size={15} />, onSelect: () => store.markRead(topic.id) };
      case "status":
        return { label: "Check status", icon: <Info size={15} />, onSelect: () => store.inspect("status", topic.id) };
      case "usage":
        return { label: "Usage & Context", icon: <Gauge size={15} />, onSelect: () => setUsage(true) };
      case "terminal":
        return { label: "View terminal", icon: <SquareTerminal size={15} />, onSelect: () => store.inspect("terminal", topic.id) };
      case "voiceMode":
        return { label: "Voice mode", icon: <AudioLines size={15} />, onSelect: () => store.startVoiceMode(topic.id) };
      case "rename":
        return { label: "Rename", icon: <Pencil size={15} />, onSelect: () => onConfirm(renameConfirmation(topic.id)) };
      case "picture":
        return { label: "Change picture…", icon: <ImageIcon size={15} />, onSelect: () => setPicture(true) };
      case "removeFromManager":
        return { label: "Remove from Manager", icon: <UserRoundMinus size={15} />, onSelect: () => void store.releaseAgents([topic.id]) };
      case "stopManaging":
        return { label: "Stop Managing", icon: <UsersRound size={15} />, onSelect: () => onConfirm(stopManagingConfirmation(topic)) };
      case "stop":
        return { label: "Stop agent", icon: <StopCircle size={15} />, danger: true, disabled: stopping, onSelect: () => onConfirm(stopConfirmation(topic)) };
      case "delete":
        return { label: "Delete agent and chat", icon: <Trash2 size={15} />, danger: true, onSelect: () => onConfirm(deleteConfirmation(topic)) };
    }
  };
  const items = chatMenu({ window: !!open, interrupt, unread: unreadCount > 0, master: topic.master, live: topic.state !== "exited", member: !!topic.managedBy, manager: topic.manager }).map((action) => (action === RULE ? separator : item(action)));
  return {
    onContextMenu: menu.fromContext,
    /** Opens the menu on a press held on the row. */
    onPointerDown: menu.fromHold,
    /** Opens the menu at a point on screen. */
    openAt: menu.openAt,
    voice: (className: string) => (
      <button type="button" className={cx(className, "icon-button")} onClick={() => setRecording(true)} aria-label={`Voice note to ${title}`} title="Send a voice note">
        <Mic size={16} />
      </button>
    ),
    more: (className: string) => (
      <button type="button" className={cx(className, "icon-button")} onClick={menu.fromButton} aria-label={`Actions for ${title}`} aria-haspopup="menu">
        <MoreHorizontal size={16} />
      </button>
    ),
    layers: (
      <>
        {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} side={<ChatPreview topic={topic.id} />} />}
        {recording && <QuickVoiceNote topic={topic.id} title={title} onClose={closeRecording} />}
        {picture && <ChatPictureDialog topic={topic.id} onClose={closePicture} />}
        {usage && <UsageDialog topic={topic.id} onClose={closeUsage} />}
      </>
    ),
  };
}

export type ChatActions = ReturnType<typeof useChatActions>;

/** A manager's mark beside its name, with its team's size. */
function ManagerMark({ topic }: { topic: string }) {
  const size = useApp((s) => teamSize(s.state, topic));
  const label = `Manager of ${count(size, "agent")}`;
  return (
    <span className="row__manager" role="img" aria-label={label} title={label}>
      <UsersRound size={12} aria-hidden />
      <span className="num" aria-hidden>
        {size}
      </span>
    </span>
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

export const TopicRow = memo(function TopicRow({
  topic,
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
}: TeamProps & {
  topic: Topic;
  title: string;
  pinned: boolean;
  selected: boolean;
  onConfirm: (c: Confirmation) => void;
  query: string;
  /** 1 beneath its manager. */
  depth?: 0 | 1;
  /** Chooses the row while the list selects agents; without it, the row is never chosen. */
  onPick?: (topic: string, event: React.MouseEvent) => void;
}) {
  const latest = useApp((s) => chat.latest(s.state, topic.id));
  const unreadCount = useApp((s) => chat.unread(s.state, topic.id));
  const draft = useApp((s) => s.drafts[topic.id]);
  const busy = useApp((s) => (s.stopping.has(topic.id) ? "Stopping" : s.renaming.has(topic.id) ? "Renaming" : undefined));
  const selecting = useApp((s) => !!s.selection) && !!onPick && !topic.master;
  const checked = useApp((s) => !!s.selection?.includes(topic.id));
  const actions = useChatActions(topic, title, onConfirm);
  const subtitle = needsAttention(topic.state) || draft ? undefined : latest && topic.state !== "starting" ? preview(latest) : stateLabel[topic.state];
  const body = (
    <>
      {selecting && (
        <span className={cx("check", checked && "is-on")} aria-hidden>
          {checked && <Check size={12} strokeWidth={2.5} />}
        </span>
      )}
      <Avatar name={title} state={topic.state} master={topic.master} avatar={topic.avatar} size={32} />
      <span className="row__body">
        <span className="row__top">
          {topic.manager && !topic.master && <ManagerMark topic={topic.id} />}
          <span className="row__title">{highlight(title, query)}</span>
          {topic.muted && <MutedMark className="row__muted" />}
          {topic.kept && <KeptMark className="row__kept" />}
          {busy && <Spinner size={12} label={busy} className="row__busy" />}
          {pinned && <Pin size={12} className="row__pin" aria-label="Pinned" />}
          {latest && <span className="row__time num">{relative(latest.ts)}</span>}
        </span>
        <span className="row__bottom">
          {needsAttention(topic.state) ? (
            <span className={cx("chip", topic.state === "approval" ? "chip--alarm" : "chip--ask")}>
              <StateDot state={topic.state} size={7} />
              {stateLabel[topic.state]}
            </span>
          ) : draft ? (
            <span className="row__subtitle">
              <span className="row__draft">Draft:</span> {draft}
            </span>
          ) : (
            <span className="row__subtitle">{subtitle}</span>
          )}
          {folded && team !== undefined && <FoldedTeam team={team} urgent={urgent} attention={attention} />}
          <DeletesIn deletesMs={topic.deletesMs} className="row__deletes" />
          <UnreadBadge count={unreadCount} />
        </span>
      </span>
    </>
  );
  return (
    <div
      // While choosing, only the chosen rows stand out.
      className={cx("row", selected && !selecting && "is-selected", unreadCount > 0 && "is-unread", topic.master && "row--master", depth === 1 && "row--member", team !== undefined && "row--team", checked && selecting && "is-checked")}
      onContextMenu={selecting ? undefined : actions.onContextMenu}
      onPointerDown={selecting ? undefined : actions.onPointerDown}
    >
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
        <a className="row__link" href={`#/topic/${encodeURIComponent(topic.id)}`} aria-current={selected ? "page" : undefined}>
          {body}
        </a>
      )}
      {!selecting && actions.voice("row__voice")}
      {!selecting && actions.more("row__more")}
      {actions.layers}
    </div>
  );
});

/** An agent started from here, until its chat appears. */
export function LaunchRow({ launch }: { launch: Launch }) {
  const provider = launch.provider ? (PROVIDER_NAMES[launch.provider] ?? launch.provider) : undefined;
  const title = launch.manager ? `New ${provider ? `${provider} manager` : "manager"}` : `New ${provider ?? "agent"}`;
  return (
    <div className="row row--launch" aria-busy="true">
      <span className="row__link">
        <Avatar name={title} state="starting" size={32} />
        <span className="row__body">
          <span className="row__top">
            <span className="row__title">{title}</span>
          </span>
          <span className="row__bottom">
            <span className="row__subtitle">{stateLabel.starting}</span>
          </span>
        </span>
      </span>
    </div>
  );
}

function ProjectHeader({ section, collapsed, pinned, onNewAgent }: { section: chat.TreeSection; collapsed: boolean; pinned: boolean; onNewAgent: (project: string) => void }) {
  const menu = useMenu();
  const attention = section.topics.filter((t) => needsAttention(t.state)).length;
  const scheduled = useApp((s) => s.schedules?.schedules.filter((x) => x.tmuxSession === section.title).length ?? 0);
  const todos = useApp((s) => countIn(s.tasks, section.title));
  const personalHub = useApp((s) => s.state.personalHub);
  return (
    <div className={cx("project", (scheduled > 0 || todos > 0) && "has-counts")} onContextMenu={menu.fromContext}>
      <button
        type="button"
        className="icon-button project__fold"
        aria-expanded={!collapsed}
        aria-label={collapsed ? `Show ${section.title}'s agents` : `Hide ${section.title}'s agents`}
        onClick={() => store.toggleProject(section.title)}
      >
        <ChevronDown size={14} className={cx("project__chevron", collapsed && "is-folded")} aria-hidden />
      </button>
      <a className="project__toggle" href={`#/${routePath({ kind: "project", project: section.title })}`} title="Open the project with all its agents">
        <span className="project__name">{section.title}</span>
        <span className="project__count num">{section.topics.length + (section.launches?.length ?? 0)}</span>
        {pinned && <Pin size={11} className="project__pin" aria-label="Pinned" />}
        {attention > 0 && (
          <span className="project__attention num" aria-label={`${attention} need attention`}>
            {attention}
          </span>
        )}
      </a>
      {todos > 0 && (
        <a className="project__link num" href={`#/${routePath({ kind: "tasks", project: section.title })}`} aria-label={`${section.title} tasks, ${todos}`} title={`${section.title} tasks`}>
          <ListChecks size={14} aria-hidden />
          {todos}
        </a>
      )}
      {scheduled > 0 && (
        <a
          className="project__link num"
          href={`#/${routePath({ kind: "schedules", project: section.title })}`}
          aria-label={`${section.title} schedules, ${scheduled}`}
          title={`${section.title} schedules`}
        >
          <CalendarClock size={14} aria-hidden />
          {scheduled}
        </a>
      )}
      <button type="button" className="icon-button project__more" onClick={menu.fromButton} aria-label={`Actions for ${section.title}`} aria-haspopup="menu">
        <MoreHorizontal size={15} />
      </button>
      {menu.at && (
        <Menu
          at={menu.at}
          onClose={menu.close}
          items={[
            { label: "Open project", icon: <Folder size={15} />, onSelect: () => store.show({ kind: "project", project: section.title }) },
            { label: pinned ? "Unpin project" : "Pin project", icon: pinned ? <PinOff size={15} /> : <Pin size={15} />, onSelect: () => store.pinProject(section.title, !pinned) },
            { label: "New agent here", icon: <Plus size={15} />, onSelect: () => onNewAgent(section.title) },
            ...(personalHub ? [{ label: "Project tasks", icon: <ListChecks size={15} />, onSelect: () => store.show({ kind: "tasks", project: section.title }) }] : []),
          ]}
        />
      )}
    </div>
  );
}

export function HistoryRow({ entry, onResume, onConfirm, query }: { entry: HistoryEntry; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void; query: string }) {
  const live = useApp((s) => !!entry.topic && !!s.state.topics[entry.topic]);
  const avatar = useApp((s) => (entry.topic ? s.state.topics[entry.topic]?.avatar : undefined));
  const muted = useApp((s) => !!entry.topic && !!s.state.topics[entry.topic]?.muted);
  const deleting = useApp((s) => s.deleting.get(resumeKey(entry)));
  // A chat keeps by its chat; an entry without one by its conversation key.
  const chat = live ? entry.topic : undefined;
  const keeping = useApp((s) => s.keeping.has(chat ?? entry.conversationKey));
  const menu = useMenu();
  const open = () => {
    if (entry.exited) onResume(entry);
    else if (entry.topic && live) store.show({ kind: "topic", topic: entry.topic });
  };
  /** The server first says what the deletion removes, for the owner to confirm. */
  const remove = async () => {
    const plan = await store.planDeletion(entry);
    if (plan) onConfirm(historyDeletionConfirmation(entry, plan));
  };
  const keep = () => void store.keepAgent(chat ? { topic: chat } : { conversationKey: entry.conversationKey, title: entry.title }, !entry.kept);
  const items: MenuItem[] = [
    ...(entry.exited ? [{ label: "Resume", icon: <Play size={15} />, disabled: !!deleting, onSelect: open }] : live ? [{ label: "Open chat", icon: <MessageSquareText size={15} />, onSelect: open }] : []),
    // Without a key there is no conversation to keep.
    ...(entry.conversationKey || chat
      ? [{ label: entry.kept ? "Don’t keep" : "Keep", icon: entry.kept ? <BookmarkOff size={15} /> : <Bookmark size={15} />, disabled: keeping || !!deleting, onSelect: keep }]
      : []),
    ...(entry.exited ? [separator, { label: "Delete conversation", icon: <Trash2 size={15} />, danger: true, disabled: !!deleting, onSelect: () => void remove() }] : []),
  ];
  return (
    <div className={cx("row", "row--history", entry.exited && "is-exited", deleting && "is-deleting")} aria-busy={deleting ? true : undefined} onContextMenu={menu.fromContext} onPointerDown={menu.fromHold}>
      <button type="button" className="row__link" onClick={open} disabled={!!deleting || (!entry.exited && !live)} title={entry.exited ? "Resume this conversation" : live ? "Open its chat" : "No chat in the app"}>
        <Avatar name={entry.title} state={entry.state} avatar={avatar} size={32} dim={entry.exited} />
        <span className="row__body">
          <span className="row__top">
            <span className="row__title">{highlight(entry.title, query)}</span>
            {muted && <MutedMark className="row__muted" />}
            {entry.kept && <KeptMark className="row__kept" />}
            {keeping && <Spinner size={12} label={entry.kept ? "No longer keeping" : "Keeping"} className="row__busy" />}
            {entry.state === "starting" ? <span className="row__state">{stateLabel.starting}</span> : entry.updatedMs > 0 && <span className="row__time num">{relative(entry.updatedMs)}</span>}
          </span>
          <span className="row__bottom">
            <span className="row__subtitle">
              {highlight(entry.project, query)}
              {entry.provider && <span className="row__provider">{PROVIDER_NAMES[entry.provider] ?? entry.provider}</span>}
            </span>
            {entry.exited && <DeletesIn deletesMs={entry.deletesMs} className="row__deletes" />}
            {entry.exited ? <Play size={14} className="row__resume" aria-label="Resume" /> : <StateDot state={entry.state} size={8} />}
          </span>
        </span>
      </button>
      {deleting ? (
        <span className="row__delete">
          <Spinner size={15} label={deleting === "planning" ? `Preparing to delete ${entry.title}` : `Deleting ${entry.title}`} />
        </span>
      ) : (
        entry.exited && (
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

function HistoryList({ query, onResume, onConfirm }: { query: string; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void }) {
  const history = useApp((s) => s.history);
  const error = useApp((s) => s.historyError);
  const loading = useApp((s) => s.historyLoading);
  const resuming = useApp((s) => s.resuming);
  const topics = useApp((s) => s.state.topics);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (online) store.refreshHistory();
  }, [online]);
  const entries = (history ?? []).filter((e) => historyMatches(e, query)).map((e) => shownEntry(e, resuming, topics));
  const live = entries.filter((e) => !e.exited);
  const exited = entries.filter((e) => e.exited);
  if (!history) return error ? <Empty title="History unavailable">{error}</Empty> : <SkeletonRows count={6} label="Loading history" />;
  return (
    <div className="list" aria-busy={loading}>
      {!entries.length && <Empty title={query ? "No matches" : "No history yet"}>{query ? `Nothing in history matches "${query}".` : "Conversations appear here once Muxscope sees them."}</Empty>}
      {live.length > 0 && <div className="list__label">Live</div>}
      {live.map((e) => (
        <HistoryRow key={e.id} entry={e} onResume={onResume} onConfirm={onConfirm} query={query} />
      ))}
      {exited.length > 0 && <div className="list__label">Exited</div>}
      {exited.map((e) => (
        <HistoryRow key={e.id} entry={e} onResume={onResume} onConfirm={onConfirm} query={query} />
      ))}
    </div>
  );
}

function ChatsList({ query, scope, onNewAgent, onResume, onConfirm }: { query: string; scope: SearchScope; onNewAgent: (p?: string) => void; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void }) {
  const s = useVersion();
  const state = s.view;
  const route = s.route;
  const selected = route.kind === "topic" ? route.topic : undefined;
  const searching = searchable(query);
  const titles = !searching || findsTitles(scope);
  const launches = searching ? [] : s.launches;
  const tree = useMemo(
    () => arrange(withLaunches(chat.tree(state, titles ? query : "", s.showExited || searching), launches), s.pins),
    [state, titles, query, s.pins, s.showExited, searching, launches],
  );
  const exitedCount = Object.values(state.topics).filter((t) => t.state === "exited" && !t.master).length;
  // Titles filter as the owner types; messages wait for a pause, and a newer query cancels them.
  const [found, setFound] = useState<MessageResults>(NO_MESSAGES);
  useEffect(() => searchMessages(() => store.view, query, scope, setFound), [query, scope]);
  const scanning = searching && findsMessages(scope);
  const hits = scanning ? found.hits : [];
  const exited = searching ? (s.history ?? []).filter((e) => e.exited && historyMatches(e, query)).slice(0, 20).map((e) => shownEntry(e, s.resuming, s.state.topics)) : [];
  // Exited conversations come from history; until it has loaded, the search is not done.
  const searchingHistory = searching && !s.history && !s.historyError && s.isOnline;
  useEffect(() => {
    // Searching also finds exited conversations, such as a paused coach.
    if (searching && !s.history && s.isOnline) store.refreshHistory();
  }, [searching, s]);
  const empty = !tree.master && !tree.sections.length && !query;
  const folded = (section: chat.TreeSection) => !query && s.collapsedProjects.includes(section.title);
  // Folded teams show only their managers, but a search shows every match.
  const filtering = !!query.trim();
  const shownRows = useMemo(() => new Map(tree.sections.map((section) => [section.id, foldTeams(section.rows, filtering ? [] : s.foldedTeams)])), [tree, filtering, s.foldedTeams]);
  const rowsOf = (section: chat.TreeSection) => shownRows.get(section.id)?.rows ?? section.rows;
  const limitOf = (section: chat.TreeSection) => (searching || s.projectLimit <= 0 ? rowsOf(section).length : s.projectLimit);
  /** The agents' rows as listed, for choosing a range of them. */
  const order = useRef<string[]>([]);
  order.current = titles ? tree.sections.flatMap((section) => (folded(section) ? [] : rowsOf(section).slice(0, limitOf(section)).map((row) => row.topic.id))) : [];
  const anchor = useRef<string>(undefined);
  const pick = useCallback((topic: string, event: React.MouseEvent) => {
    if (event.shiftKey && anchor.current) return store.select(between(order.current, anchor.current, topic), true);
    store.select([topic], !store.selection?.includes(topic));
    anchor.current = topic;
  }, []);
  return (
    <div className="list" aria-busy={scanning && found.query !== query}>
      {hits.length > 0 && (
        <>
          <div className="list__label">Messages</div>
          {hits.map((hit) => (
            <a key={`${hit.topic}-${hit.message.id}`} className="hit" href={hit.topic ? `#/topic/${encodeURIComponent(hit.topic)}` : "#/root"}>
              <span className="hit__top">
                <span className="hit__chat">{hit.topic && state.topics[hit.topic]?.master ? "Master" : chat.displayName(state, hit.topic)}</span>
                <span className="num muted">{relative(hit.message.ts)}</span>
              </span>
              <span className="hit__text">{highlight(snippet(hit.message.text || hit.message.transcript || "", found.query), found.query)}</span>
            </a>
          ))}
        </>
      )}
      {titles && tree.master && (
        <TopicRow topic={tree.master} title="Master" pinned={false} selected={selected === tree.master.id} onConfirm={onConfirm} query={query} />
      )}
      {titles &&
        tree.sections.map((section) => {
          const hidden = folded(section);
          const limit = limitOf(section);
          return (
            <section key={section.id} className="group" aria-label={section.title}>
              <ProjectHeader section={section} collapsed={hidden} pinned={s.pins.projects.includes(section.title)} onNewAgent={onNewAgent} />
              {!hidden && section.launches?.map((launch) => <LaunchRow key={launch.id} launch={launch} />)}
              {!hidden &&
                rowsOf(section)
                  .slice(0, limit)
                  .map(({ topic, depth }) => (
                    <TopicRow
                      key={topic.id}
                      topic={topic}
                      title={topic.title}
                      pinned={s.pins.chats.includes(topic.id)}
                      selected={selected === topic.id}
                      onConfirm={onConfirm}
                      query={query}
                      depth={depth}
                      onPick={pick}
                      {...teamProps(shownRows.get(section.id)?.teams.get(topic.id), !filtering)}
                    />
                  ))}
              {!hidden && rowsOf(section).length > limit && (
                <a className="see-all" href={`#/${routePath({ kind: "project", project: section.title })}`}>
                  <Layers size={15} aria-hidden /> See all {section.topics.length} agents
                </a>
              )}
            </section>
          );
        })}
      {titles && !searching && exitedCount > 0 && (
        <button type="button" className="exited-toggle" onClick={() => store.setShowExited(!s.showExited)}>
          {s.showExited ? <EyeOff size={15} aria-hidden /> : <Eye size={15} aria-hidden />}
          {s.showExited ? "Hide exited agents" : `Show ${exitedCount} exited agent${exitedCount === 1 ? "" : "s"}`}
        </button>
      )}
      {exited.length > 0 && (
        <>
          <div className="list__label">Exited</div>
          {exited.map((e) => (
            <HistoryRow key={e.id} entry={e} onResume={onResume} onConfirm={onConfirm} query={query} />
          ))}
        </>
      )}
      {searchingHistory && <SkeletonRows count={2} label="Searching history" />}
      {searching && !searchingHistory && !hits.length && !exited.length && !tree.master && !tree.sections.length && <Empty title="No matches">Nothing matches "{query}".</Empty>}
      {empty &&
        (!state.epoch && s.link.kind !== "online" ? (
          <SkeletonRows count={5} />
        ) : (
          <Empty
            title="No agents yet"
            action={
              <Button variant="primary" icon={<Plus size={16} />} onClick={() => onNewAgent()}>
                New agent
              </Button>
            }
          >
            Start one, or resume one from History.
          </Empty>
        ))}
    </div>
  );
}

function snippet(text: string, query: string): string {
  // Plain, as the chat list previews a message.
  const flat = text.replaceAll("**", "").replaceAll("`", "").replace(/^#+\s*/gm, "").replace(/\s+/g, " ");
  const at = flat.toLowerCase().indexOf(query.trim().toLowerCase());
  if (at < 40) return flat.slice(0, 140);
  return "…" + flat.slice(at - 30, at + 110);
}

type AgentKind = "agent" | "manager";

/** Live agents in each project, wherever the list shows them. */
function liveIn(state: chat.ChatState): Map<string, number> {
  const map = new Map<string, number>();
  for (const topic of Object.values(state.topics)) {
    if (topic.master || topic.state === "exited") continue;
    const name = (topic.group && state.groups[topic.group]?.name) || "Other";
    map.set(name, (map.get(name) ?? 0) + 1);
  }
  return map;
}

/** The model choice that reveals a field for typing any other model. */
const OTHER_MODEL = "\u0000other";

/**
 * Starts an agent in any project, including ones without agents right now, or a
 * manager: with a team of chosen chats, and the owner's request for it. An agent
 * starts when its project is picked; a manager once the owner says so, so its
 * request can be written first. Either may run on a model and effort of its
 * provider's, or the provider's own defaults.
 */
export function NewAgentDialog({ project, members: chosen, manager = false, onClose }: { project?: string; members?: string[]; manager?: boolean; onClose: () => void }) {
  const projects = useApp((s) => s.projects);
  const projectsError = useApp((s) => s.projectsError);
  const projectsLoading = useApp((s) => s.projectsLoading);
  const options = useApp((s) => s.launchOptions);
  const online = useApp((s) => s.link.kind === "online");
  const live = useApp((s) => s.state);
  const [members, setMembers] = useState<string[]>(() => chosen ?? []);
  const [kind, setKind] = useState<AgentKind>(manager || members.length ? "manager" : "agent");
  // A team's manager starts where its first agent runs, unless a project was named.
  const [query, setQuery] = useState(project ?? "");
  const [place, setPlace] = useState<string | undefined>(() => {
    const first = chosen?.map((id) => live.topics[id]).find(Boolean);
    return project ?? ((first?.group && live.groups[first.group]?.name) || undefined);
  });
  const [request, setRequest] = useState("");
  const [provider, setProvider] = useState<string>(() => readLocal("newAgentProvider", ""));
  const [choice, setChoice] = useState<Choice>({ model: "", effort: "" });
  /** The owner types a model of their own. */
  const [typing, setTyping] = useState(false);
  const [starting, setStarting] = useState<string | null>(null);
  /** The project Enter picks, moved with the arrow keys. */
  const [active, setActive] = useState(0);
  const listId = useId();
  const projectField = useRef<HTMLInputElement>(null);
  useEffect(() => {
    store.refreshProjects();
    // After the dialog opens, which focuses its first control.
    projectField.current?.focus();
  }, []);
  useEffect(() => {
    if (online && !store.launchOptions) void store.refreshLaunchOptions();
  }, [online]);
  const counts = useMemo(() => liveIn(live), [live]);
  const shown = useMemo(() => rankProjects(projects ?? [], query), [projects, query]);
  const highlighted = Math.min(active, shown.length - 1);
  useEffect(() => {
    document.getElementById(`${listId}-${highlighted}`)?.scrollIntoView({ block: "nearest" });
  }, [listId, highlighted]);
  const managing = kind === "manager";
  const chosenProject = projects?.find((p) => p.name === place);
  const choices = providerChoices(options, provider);
  const problem = typing ? modelProblem(choice.model) : undefined;
  const team = managing ? teamDefaults(choices?.team) : undefined;
  const changeProvider = (value: string) => {
    const next = providerChoices(options, value);
    if (next?.provider !== choices?.provider) setTyping(false);
    setChoice(keepChoice(choice, choices, next));
    setProvider(value);
    writeLocal("newAgentProvider", value);
  };
  const changeModel = (value: string) => {
    const other = value === OTHER_MODEL;
    setTyping(other);
    setChoice({ ...choice, model: other ? "" : value });
  };
  const start = async (p: { name: string; cwd: string }) => {
    // The model field says what is wrong with it.
    if (problem) return;
    setStarting(p.name);
    const launch = { project: p.name, cwd: p.cwd, provider: provider || undefined, ...choiceArgs(choice) };
    const outcome = managing ? await store.createAgent({ ...launch, manager: true, members, task: request }) : await store.createAgent(launch);
    setStarting(null);
    if (outcome.kind === "failed") return;
    // Whatever was chosen for its team is in it now, or the owner checks the list.
    if (managing && chosen) store.endSelecting();
    if (outcome.kind === "done") onClose();
  };
  const pick = (p: { name: string; cwd: string }) => (managing ? setPlace(p.name) : void start(p));
  const findKeys = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const step = e.key === "ArrowDown" ? 1 : -1;
      setActive(Math.max(0, Math.min(shown.length - 1, highlighted + step)));
    } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      const p = shown[highlighted];
      if (p && starting === null) pick(p);
    }
  };
  return (
    <Dialog
      title={managing ? "New manager" : "New agent"}
      className="dialog--create"
      onClose={onClose}
      footer={
        managing && (
          <>
            {starting !== null && <span className="muted small dialog__note">It reads its brief before Muxscope answers.</span>}
            <Button onClick={onClose}>{starting !== null ? "Close" : "Cancel"}</Button>
            <Button variant="primary" busy={starting !== null} disabled={!chosenProject || !!problem} onClick={() => chosenProject && start(chosenProject)}>
              Start manager
            </Button>
          </>
        )
      }
    >
      <div className="launch-choices">
        {!members.length && (
          <>
            <span className="launch-choices__label" aria-hidden>
              Type
            </span>
            <Segmented
              label="Type"
              value={kind}
              onChange={setKind}
              options={[
                { value: "agent", label: "Agent" },
                { value: "manager", label: "Manager", title: "An agent that runs a team of agents in a project" },
              ]}
            />
          </>
        )}
        <span className="launch-choices__label" aria-hidden>
          Provider
        </span>
        <Segmented
          label="Provider"
          value={provider}
          onChange={changeProvider}
          options={["", ...LAUNCHABLE_PROVIDERS].map((p) => ({
            value: p,
            label: PROVIDER_NAMES[p] ?? p,
            title: p ? undefined : options?.default_provider ? `The server’s default: ${PROVIDER_NAMES[options.default_provider] ?? options.default_provider}` : "The server’s default",
          }))}
        />
        {choices && (
          <>
            <span className="launch-choices__label" aria-hidden>
              Model
            </span>
            <div className="launch-choices__model">
              <Segmented
                label="Model"
                value={typing ? OTHER_MODEL : choice.model}
                onChange={changeModel}
                options={[
                  { value: "", label: "Default", title: `${PROVIDER_NAMES[choices.provider] ?? choices.provider}’s own default` },
                  ...choices.models.map((m) => ({ value: m, label: <span className="mono">{m}</span> })),
                  { value: OTHER_MODEL, label: "Other…", title: "Type any model the provider takes" },
                ]}
              />
              {typing && (
                <input
                  className="mono"
                  value={choice.model}
                  onChange={(e) => setChoice({ ...choice, model: e.target.value })}
                  onKeyDown={(e) => {
                    // Enter moves on to the project.
                    if (e.key === "Enter") {
                      e.preventDefault();
                      projectField.current?.focus();
                    }
                  }}
                  placeholder="Model name"
                  aria-label="Model name"
                  aria-invalid={!!problem}
                  spellCheck={false}
                  autoCapitalize="off"
                  autoComplete="off"
                  autoFocus
                />
              )}
              {problem && <span className="field__help is-error">{problem}</span>}
            </div>
          </>
        )}
        {choices && choices.efforts.length > 0 && (
          <>
            <span className="launch-choices__label" aria-hidden>
              Effort
            </span>
            <Segmented label="Effort" value={choice.effort} onChange={(effort) => setChoice({ ...choice, effort })} options={[{ value: "", label: "Default" }, ...choices.efforts.map((e) => ({ value: e, label: e }))]} />
          </>
        )}
        {team && <p className="launch-choices__note muted small">Agents it starts run on {team} unless it picks others.</p>}
        {managing && (
          <>
            <span className="launch-choices__label" aria-hidden>
              Team
            </span>
            {members.length ? (
              <ul className="team-list" aria-label="Team">
                {members.map((id) => {
                  const topic = live.topics[id];
                  const name = chat.displayName(live, id);
                  const where = topic?.group ? live.groups[topic.group]?.name : undefined;
                  return (
                    <li key={id} className="team-list__item">
                      <Avatar name={name} state={topic?.state} avatar={topic?.avatar} size={22} />
                      <span className="team-list__name">{name}</span>
                      {where && <span className="team-list__project mono muted">{where}</span>}
                      <Button variant="ghost" size="sm" label={`Remove ${name}`} icon={<X size={14} />} disabled={starting !== null} onClick={() => setMembers(members.filter((m) => m !== id))} />
                    </li>
                  );
                })}
              </ul>
            ) : (
              <p className="launch-choices__text muted small">No agents yet. It can start its own, or take some with Add to Manager.</p>
            )}
            <label className="launch-choices__label" htmlFor={`${listId}-request`}>
              Request
            </label>
            <textarea
              id={`${listId}-request`}
              value={request}
              onChange={(e) => setRequest(e.target.value)}
              rows={2}
              placeholder="What the team should get done (optional)"
              disabled={starting !== null}
              onKeyDown={(e) => {
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && chosenProject && starting === null) {
                  e.preventDefault();
                  void start(chosenProject);
                }
              }}
            />
          </>
        )}
      </div>
      <label className="field">
        <span className="field__label">Project</span>
        <span className="search">
          <Search size={15} aria-hidden />
          <input
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setActive(0);
            }}
            ref={projectField}
            onKeyDown={findKeys}
            placeholder="Find a project by name or folder"
            aria-label="Find a project"
            role="combobox"
            aria-expanded
            aria-controls={listId}
            aria-autocomplete="list"
            aria-activedescendant={shown.length ? `${listId}-${highlighted}` : undefined}
          />
        </span>
      </label>
      <div className="project-picker" id={listId} role="listbox" aria-label="Projects">
        {!projects &&
          (projectsError && !projectsLoading ? (
            <Empty title="Projects unavailable" action={<Button onClick={() => store.refreshProjects()}>Try again</Button>}>
              {projectsError}
            </Empty>
          ) : (
            <div className="center">
              <Spinner label="Loading projects" />
            </div>
          ))}
        {projects && !shown.length && <p className="muted project-picker__none">No project matches.</p>}
        {shown.map((p, i) => {
          const isPlace = managing && place === p.name;
          const running = counts.get(p.name);
          return (
            <button
              type="button"
              role="option"
              id={`${listId}-${i}`}
              aria-selected={managing ? isPlace : i === highlighted}
              tabIndex={-1}
              key={p.name}
              className={cx("project-option", i === highlighted && "is-active", isPlace && "is-chosen")}
              disabled={starting !== null}
              onMouseMove={() => i !== highlighted && setActive(i)}
              onClick={() => pick(p)}
            >
              <Folder size={16} aria-hidden />
              <span className="project-option__text">
                <span className="project-option__name">{highlight(p.name, query)}</span>
                <span className="mono muted">{highlight(shortPath(p.cwd), query)}</span>
              </span>
              {!!running && <span className="project-option__live muted small num">{running} live</span>}
              {!managing && starting === p.name ? <Spinner label={`Starting an agent in ${p.name}`} /> : isPlace ? <Check size={16} className="project-option__check" aria-hidden /> : null}
            </button>
          );
        })}
      </div>
      <p className="muted small">{managing ? "Managers open in the project’s Agents window and run their team from there." : "New agents open in the project’s Agents window."} Approvals still need you at the terminal.</p>
    </Dialog>
  );
}

/** Puts the chosen agents in the team of an agent the owner picks: never the Master, a member of a team, or one of them. */
export function AddToManagerDialog({ members, onClose }: { members: string[]; onClose: () => void }) {
  const state = useApp((s) => s.state);
  const [query, setQuery] = useState("");
  const [adding, setAdding] = useState<string | null>(null);
  const choices = useMemo(() => managerChoices(state, members), [state, members]);
  const q = query.trim().toLowerCase();
  const shown = choices.filter((t) => !q || t.title.toLowerCase().includes(q) || (t.group && state.groups[t.group]?.name.toLowerCase().includes(q)));
  const names = members.map((id) => chat.displayName(state, id));
  const add = async (manager: string) => {
    setAdding(manager);
    const outcome = await store.assignAgents(manager, members);
    setAdding(null);
    if (outcome.kind === "failed") return;
    store.endSelecting();
    onClose();
  };
  return (
    <Dialog title="Add to Manager" onClose={onClose}>
      <p className="muted small">Choose who manages {names.length <= 3 ? names.join(", ") : count(names.length, "agent")}. Muxscope tells it about them.</p>
      <span className="search">
        <Search size={15} aria-hidden />
        <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Find an agent" aria-label="Find an agent" autoFocus />
      </span>
      <div className="project-picker" role="list" aria-label="Agents">
        {!shown.length && <p className="muted">{choices.length ? "No agent matches." : "No agent can take them: members of a team never manage one."}</p>}
        {shown.map((topic) => {
          const where = topic.group ? state.groups[topic.group]?.name : undefined;
          const size = teamSize(state, topic.id);
          return (
            <button type="button" role="listitem" key={topic.id} className="project-option" disabled={adding !== null} onClick={() => void add(topic.id)}>
              <Avatar name={topic.title} state={topic.state} avatar={topic.avatar} size={28} />
              <span className="project-option__text">
                <span>{topic.title}</span>
                <span className="mono muted">
                  {where ?? "Other"}
                  {topic.manager && ` · manages ${count(size, "agent")}`}
                </span>
              </span>
              {adding === topic.id ? <Spinner label={`Adding to ${topic.title}`} /> : topic.manager ? <UsersRound size={16} aria-label="Manager" /> : null}
            </button>
          );
        })}
      </div>
    </Dialog>
  );
}

/** Pinned projects and chats: reorder and unpin. */
export function PinsDialog({ onClose }: { onClose: () => void }) {
  const pins = useApp((s) => s.pins);
  const state = useApp((s) => s.state);
  const move = (list: string[], index: number, step: number) => {
    const next = list.slice();
    const [item] = next.splice(index, 1);
    next.splice(index + step, 0, item);
    return next;
  };
  const block = (kind: "projects" | "chats", label: (id: string) => string, empty: string) => (
    <section className="pins">
      <h3>{kind === "projects" ? "Projects" : "Chats"}</h3>
      {pins[kind].length === 0 && <p className="muted small">{empty}</p>}
      <ol>
        {pins[kind].map((id, index) => (
          <li key={id} className="pins__item">
            {kind === "projects" ? <Folder size={15} aria-hidden /> : <Pin size={15} aria-hidden />}
            <span className="pins__name">{label(id)}</span>
            <Button variant="ghost" size="sm" label="Move up" icon={<ChevronUp size={15} />} disabled={index === 0} onClick={() => store.setPins({ ...pins, [kind]: move(pins[kind], index, -1) })} />
            <Button variant="ghost" size="sm" label="Move down" icon={<ChevronDown size={15} />} disabled={index === pins[kind].length - 1} onClick={() => store.setPins({ ...pins, [kind]: move(pins[kind], index, 1) })} />
            <Button variant="ghost" size="sm" label="Unpin" icon={<X size={15} />} onClick={() => store.setPins({ ...pins, [kind]: pins[kind].filter((x) => x !== id) })} />
          </li>
        ))}
      </ol>
    </section>
  );
  return (
    <Dialog title="Pinned" onClose={onClose}>
      {block("projects", (id) => id, "Pin a project from its menu.")}
      {block("chats", (id) => (state.topics[id] ? chat.displayName(state, id) : "A removed chat"), "Pin a chat from its menu.")}
    </Dialog>
  );
}

/** What the owner can do with the agents chosen on the chat list. */
function SelectionBar({ chosen, onNewManager, onAddTo, onConfirm }: { chosen: readonly string[]; onNewManager: (members: string[]) => void; onAddTo: (members: string[]) => void; onConfirm: (c: Confirmation) => void }) {
  const state = useApp((s) => s.state);
  // Chats that went away are no longer chosen.
  const ids = chosen.filter((id) => state.topics[id]);
  const { members, managers } = inTeams(state, ids);
  const blocked = managers.length > 0 ? "A manager cannot join a team" : undefined;
  return (
    <div className="selection-bar" role="toolbar" aria-label="Selected agents">
      <div className="selection-bar__head">
        <span className="selection-bar__count num" role="status">
          {ids.length ? `${ids.length} selected` : "Select agents"}
        </span>
        <Button variant="ghost" size="sm" onClick={() => store.endSelecting()}>
          Done
        </Button>
      </div>
      <div className="selection-bar__actions">
        <Button size="sm" icon={<UsersRound size={14} />} disabled={!!blocked} title={blocked} onClick={() => onNewManager(ids)}>
          New Manager
        </Button>
        <Button size="sm" icon={<UserRoundPlus size={14} />} disabled={!ids.length || !!blocked} title={blocked} onClick={() => onAddTo(ids)}>
          Add to Manager…
        </Button>
        {(members.length > 0 || managers.length > 0) && (
          <Button size="sm" icon={<UserRoundMinus size={14} />} onClick={() => removeFromManager(ids, onConfirm)}>
            Remove from Manager
          </Button>
        )}
      </div>
      {blocked && <p className="selection-bar__note muted small">Managers can’t join a team.</p>}
    </div>
  );
}

/** One of the screens beside the chats, named as well as drawn. */
function NavItem({ label, icon, count, current, onClick }: { label: string; icon: React.ReactNode; count?: number; current?: boolean; onClick: () => void }) {
  return (
    <button type="button" className="nav-item" aria-label={label} aria-current={current ? "page" : undefined} onClick={onClick}>
      {icon}
      <span>{label}</span>
      {!!count && <span className="nav-item__count num">{count}</span>}
    </button>
  );
}

export function Sidebar() {
  const personalHub = useApp((s) => s.state.personalHub);
  const link = useApp((s) => s.link);
  const route = useApp((s) => s.route);
  const openTasks = useApp((s) => s.tasks?.tasks.filter((t) => t.status !== "done" && t.status !== "canceled").length ?? 0);
  const schedules = useApp((s) => s.schedules?.schedules.length ?? 0);
  const narrow = useApp(() => window.innerWidth < 900);
  const [query, setQueryText] = useState("");
  // Each search starts on titles; clearing it forgets a picked scope.
  const [scope, setScope] = useState<SearchScope>(INITIAL_SCOPE);
  const setQuery = (value: string) => {
    setQueryText(value);
    if (!value) setScope(INITIAL_SCOPE);
  };
  const [tab, setTabState] = useState<Tab>(() => readLocal("homeTab", "chats"));
  const [newAgent, setNewAgent] = useState<{ project?: string; members?: string[]; manager?: boolean } | null>(null);
  const [addingTo, setAddingTo] = useState<string[] | null>(null);
  const [pins, setPins] = useState(false);
  const selection = useApp((s) => s.selection);
  const [confirm, setConfirm] = useState<Confirmation>();
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const more = useMenu();
  const online = link.kind === "online";
  useEffect(() => {
    // Project headers show task and schedule buttons when a project has any.
    if (!online) return;
    if (!store.schedules && !store.schedulesLoading) store.refreshSchedules();
    if (!store.tasks && !store.tasksLoading && personalHub) store.refreshTasks();
  }, [online, personalHub]);
  const setTab = (value: Tab) => {
    setTabState(value);
    writeLocal("homeTab", value);
    // Agents are chosen on the chat list only.
    if (value !== "chats") store.endSelecting();
  };
  const selecting = !!selection && tab === "chats";
  useEffect(() => {
    if (!selecting) return;
    const key = (event: KeyboardEvent) => {
      // Escape closes an open dialog or menu first, and clears a search before that.
      if (event.key !== "Escape" || event.defaultPrevented || document.querySelector("dialog[open], .menu-layer")) return;
      store.endSelecting();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [selecting]);
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        search.current?.focus();
        search.current?.select();
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  const showExited = useApp((s) => s.showExited);
  const onResume = (entry: HistoryEntry) => setConfirm(resumeConfirmation(entry));
  return (
    <nav className="sidebar" aria-label="Chats">
      <header className="sidebar__head">
        <a className="wordmark" href="#/" aria-label="Muxscope home">
          <Logo />
          muxscope
        </a>
        <span className={cx("link-dot", `link-${link.kind}`)} title={link.kind === "online" ? "Connected" : link.kind === "refused" ? link.message : "Not connected"} role="img" aria-label={link.kind === "online" ? "Connected" : "Not connected"} />
        <div className="sidebar__actions">
          <Button variant="ghost" label="Talk to Master" icon={<AudioLines size={16} />} onClick={() => store.startVoiceMode(store.masterTopic)} />
          <Button variant="ghost" label="New agent" icon={<SquarePen size={16} />} onClick={() => setNewAgent({})} />
          <Button
            variant="ghost"
            label={selecting ? "Stop selecting" : "Select agents"}
            icon={<SquareCheck size={16} />}
            pressed={selecting}
            onClick={() => {
              if (selecting) return store.endSelecting();
              setTab("chats");
              store.startSelecting();
            }}
          />
          <Button variant="ghost" label="More" icon={<MoreHorizontal size={16} />} onClick={more.fromButton} />
        </div>
        {more.at && (
          <Menu
            at={more.at}
            onClose={more.close}
            items={[
              { label: "Show exited agents", icon: <Eye size={15} />, checked: showExited, onSelect: () => store.setShowExited(!showExited) },
              { label: "Edit pins", icon: <Pin size={15} />, onSelect: () => setPins(true) },
              separator,
              { label: "Settings", icon: <Settings size={15} />, onSelect: () => store.show({ kind: "settings" }) },
            ]}
          />
        )}
      </header>
      <div className="sidebar__nav">
        <NavItem label="Overview" icon={<LayoutGrid size={15} />} current={route.kind === "overview" || (route.kind === "home" && !narrow)} onClick={() => store.show({ kind: "overview" })} />
        {personalHub && (
          <NavItem
            label="Tasks"
            icon={<ListChecks size={15} />}
            count={openTasks}
            current={route.kind === "tasks" && !route.project}
            onClick={() => {
              writeLocal("tasksCalendar", false);
              store.show({ kind: "tasks" });
            }}
          />
        )}
        {personalHub && (
          <NavItem
            label="Calendar"
            icon={<CalendarDays size={15} />}
            onClick={() => {
              writeLocal("tasksCalendar", true);
              store.show({ kind: "tasks" });
            }}
          />
        )}
        <NavItem label="Schedules" icon={<Clock size={15} />} count={schedules} current={(route.kind === "schedules" || route.kind === "schedule") && !route.project} onClick={() => store.show({ kind: "schedules" })} />
      </div>
      <div className="sidebar__search">
        <span className="search">
          <Search size={15} aria-hidden />
          <input
            ref={search}
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && query) {
                // The search clears first; selecting goes on.
                e.preventDefault();
                setQuery("");
              }
              // Enter opens the top result; Down moves into the results.
              const first = query.trim() ? list.current?.querySelector<HTMLElement>("a.hit, .row__link") : null;
              if (first && (e.key === "Enter" || e.key === "ArrowDown")) {
                e.preventDefault();
                if (e.key === "Enter") first.click();
                else first.focus();
              }
            }}
            placeholder={tab === "chats" ? searchPrompt(scope) : "History"}
            aria-label={tab === "chats" ? "Search chats" : "Search history"}
          />
          {query ? (
            <button type="button" className="search__clear" onClick={() => setQuery("")} aria-label="Clear search">
              <X size={14} />
            </button>
          ) : (
            <kbd className="kbd">{mod} K</kbd>
          )}
        </span>
        {tab === "chats" && query && (
          <Segmented
            size="sm"
            label="Search in"
            value={scope}
            onChange={setScope}
            options={SCOPES}
          />
        )}
        <Segmented
          label="View"
          value={tab}
          onChange={setTab}
          options={[
            { value: "chats", label: "Chats" },
            { value: "history", label: "History" },
          ]}
        />
      </div>
      <div className="sidebar__list" ref={list}>
        {tab === "chats" ? <ChatsList query={query} scope={scope} onNewAgent={(project) => setNewAgent({ project })} onResume={onResume} onConfirm={setConfirm} /> : <HistoryList query={query} onResume={onResume} onConfirm={setConfirm} />}
      </div>
      {selecting && <SelectionBar chosen={selection} onNewManager={(members) => setNewAgent({ members, manager: true })} onAddTo={setAddingTo} onConfirm={setConfirm} />}
      {newAgent && <NewAgentDialog project={newAgent.project} members={newAgent.members} manager={newAgent.manager} onClose={() => setNewAgent(null)} />}
      {addingTo && <AddToManagerDialog members={addingTo} onClose={() => setAddingTo(null)} />}
      {pins && <PinsDialog onClose={() => setPins(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </nav>
  );
}

export { Trash2 };
