// The home list: Master, projects and their agents, history, search, and the
// new-agent and pin dialogs.
import { GripVertical } from "lucide-react";
import { AudioLines, Bell, BellOff, Bookmark, BookmarkOff, CalendarClock, Check, ChevronLeft, Folders, ListTree, Hand, ImageIcon, Eye, EyeOff, Layers, LayoutGrid, CalendarDays, ChevronDown, ChevronUp, Clock, Container, Folder, Gauge, Info, ListChecks, MailOpen, MessageSquareText, MessagesSquare, Mic, MoreHorizontal, Pencil, Pin, PinOff, Play, Plus, Search, Settings, SlidersHorizontal, SquareCheck, SquarePen, SquareTerminal, StopCircle, Trash2, UserRoundMinus, UserRoundPlus, UsersRound, X } from "lucide-react";
import { memo, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type ChatAction, RULE, chatMenu } from "../kit/chatMenu";
import * as chat from "../kit/chatState";
import { type Choice, type LaunchProject, MACHINE_PROVIDERS, choiceArgs, keepChoice, launchKey, launchNote, launchPlace, launchProjects, modelProblem, providerChoices, rankProjects, resumeNote, shortPath, teamArg } from "../kit/launch";
import { type AgentState, type Topic, machineDown, needsAttention, rowPreview, startable, stateLabel, toolText } from "../kit/models";
import { groupingQuestions, isResolvedMenu } from "../kit/question";
import { type MessageResults, type SearchScope, INITIAL_SCOPE, NO_MESSAGES, SCOPES, findsMessages, findsTitles, searchMessages, searchPrompt, searchable } from "../kit/search";
import { type DeletionPlan, type HistoryEntry, type Launch, LAUNCHABLE_PROVIDERS, arrange, deletionTargets, historyMatches, resumeKey, shownEntry, withLaunches } from "../kit/support";
import { type FileNeed, type ProjectSummary, COUNTED_STATES, countsLabel, matchingProjects, projectSummaries } from "../kit/projects";
import { countIn, overdue } from "../kit/tasks";
import { type TeamFold, between, count, foldTeams, inTeams, isManager, managerChoices, teamSize } from "../kit/teams";
import { relative } from "../kit/time";
import { readLocal, writeLocal } from "../model/storage";
import { routePath, store, useApp, useVersion } from "../model/store";
import { ConnectionBanner } from "./Bars";
import { Avatar, Button, type Confirmation, ConfirmDialog, DeclaredMark, Dialog, Empty, Logo, Menu, type MenuItem, DeletesIn, KeptMark, MachineMark, MutedMark, Segmented, TeamTags, SkeletonRows, Spinner, StateDot, UnreadBadge, cx, mod, separator, useMenu, ChatMark, StateGlyph, TintedStatus, UnreadDot, age, ManagerMark, ProjectBar, ProjectTile, ProviderIcon, colored, colorStyle, useManagerColor } from "./common";
import { finePointer, usePhone } from "./viewport";
import { ChatPictureDialog } from "./ChatPicture";
import { QuickVoiceNote } from "./Composer";
import { MessageRow } from "./MessageRow";
import { ChoicePicker, TeamChoicesDialog, teamDefaults } from "./TeamChoices";
import { type SwipeAction, usePullToRefresh, useReorder, useSwipeActions } from "./touch";
import { UsageDialog } from "./Usage";
import { ContainerDialog, SharedMark, SharesMark, useSharedStart } from "./Sharing";
import { allows, groupTitle } from "../kit/sharing";

type Tab = "chats" | "history";
/** How the chat list shows projects: every agent in one tree, or a list of projects to open. */
type Layout = "tree" | "projects";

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
      <div className="preview__title">
        <span className="preview__name">{name}</span>
        <TeamTags topic={topic} />
      </div>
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

export const stopConfirmation = (topic: Topic): Confirmation =>
  topic.declared
    ? {
        // Its file keeps it running: the owner's stop pauses it until Start.
        title: `Pause ${chat.displayName(store.state, topic.id)}?`,
        message: "Its project’s muxscope.toml keeps it running, so stopping it pauses it: the process exits, its conversation is kept, and it stays stopped until you start it again.",
        confirm: "Pause agent",
        danger: true,
        onConfirm: () => void store.stopAgent(topic.id),
      }
    : {
        title: `Stop ${chat.displayName(store.state, topic.id)}?`,
        message: "The agent process exits; its conversation is kept and can be resumed from History.",
        confirm: "Stop agent",
        danger: true,
        onConfirm: () => void store.stopAgent(topic.id),
      };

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
      ...members.filter((m) => !managers.some((x) => x.id === m.managedBy)).map((m) => `${name(m.id)} leaves ${name(m.managedBy ?? "")}${m.manager ? " and keeps its own team" : ""}`),
    ],
    message: "Their agents keep running on their own. Each manager is told.",
    confirm: "Remove from Manager",
    onConfirm: () => void release(),
  });
}

export const resumeConfirmation = (entry: HistoryEntry): Confirmation => ({
  title: `Resume ${entry.title}?`,
  message: resumeNote(store.launchPlace(entry.project), entry.project),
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
  const starting = useApp((s) => !!topic.declared && s.fileBusy.has(`${topic.declared.folder} agent:${topic.declared.id}`));
  const menu = useMenu();
  const simple = useApp((s) => s.simple);
  /** Recording a voice note for this chat, without opening it. */
  const [recording, setRecording] = useState(false);
  const voiceOn = useApp((s) => s.state.transcription);
  const closeRecording = useCallback(() => setRecording(false), []);
  /** Choosing the chat's picture. */
  const [picture, setPicture] = useState(false);
  const closePicture = useCallback(() => setPicture(false), []);
  /** Reading the agent's usage and context. */
  const [usage, setUsage] = useState(false);
  const closeUsage = useCallback(() => setUsage(false), []);
  /** Changing what a manager's agents run on. */
  const [teamChoices, setTeamChoices] = useState(false);
  const closeTeamChoices = useCallback(() => setTeamChoices(false), []);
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
      case "teamChoices":
        return { label: "Team model & effort…", icon: <SlidersHorizontal size={15} />, onSelect: () => setTeamChoices(true) };
      case "stopManaging":
        return { label: "Stop Managing", icon: <UsersRound size={15} />, onSelect: () => onConfirm(stopManagingConfirmation(topic)) };
      case "start":
        return { label: "Start agent", icon: <Play size={15} />, disabled: starting, onSelect: () => topic.declared && void store.startDeclared(topic.declared.folder, topic.declared.id, title) };
      case "stop":
        return { label: topic.declared ? "Pause agent" : "Stop agent", icon: <StopCircle size={15} />, danger: true, disabled: stopping, onSelect: () => onConfirm(stopConfirmation(topic)) };
      case "delete":
        return { label: "Delete agent and chat", icon: <Trash2 size={15} />, danger: true, onSelect: () => onConfirm(deleteConfirmation(topic)) };
    }
  };
  // A finger's swipe on its row, as the iOS chat list: Read to the right; Delete, Stop, Pin, and Voice Note to the left.
  const swipes: { leading: SwipeAction[]; trailing: SwipeAction[] } = {
    leading: unreadCount > 0 ? [{ label: "Read", icon: <MailOpen size={18} />, onSelect: () => store.markRead(topic.id) }] : [],
    trailing: [
      ...(!topic.master && !topic.shared ? [{ label: "Delete", icon: <Trash2 size={18} />, tone: "danger" as const, onSelect: () => onConfirm(deleteConfirmation(topic)) }] : []),
      ...(topic.state !== "exited" && !topic.shared ? [{ label: topic.declared ? "Pause" : "Stop", icon: <StopCircle size={18} />, onSelect: () => !stopping && onConfirm(stopConfirmation(topic)) }] : []),
      ...(simple ? [] : [{ label: pinned ? "Unpin" : "Pin", icon: pinned ? <PinOff size={18} /> : <Pin size={18} />, onSelect: () => store.pinChat(topic.id, !pinned) }]),
      ...(voiceOn && allows(topic.shared, "send") ? [{ label: "Voice Note", icon: <Mic size={18} />, onSelect: () => setRecording(true) }] : []),
    ],
  };
  const items = chatMenu({ window: !!open, interrupt, unread: unreadCount > 0, master: topic.master, live: topic.state !== "exited", member: !!topic.managedBy, manager: topic.manager, voice: voiceOn, declared: !!topic.declared, startable: startable(topic.declared), shared: topic.shared, simple }).map((action) => (action === RULE ? separator : item(action)));
  return {
    swipes,
    onContextMenu: menu.fromContext,
    /** Opens the menu on a press held on the row. */
    onPointerDown: menu.fromHold,
    /** Opens the menu at a point on screen. */
    openAt: menu.openAt,
    voice: (className: string) =>
      voiceOn && (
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
        {teamChoices && <TeamChoicesDialog topic={topic.id} onClose={closeTeamChoices} />}
      </>
    ),
  };
}

export type ChatActions = ReturnType<typeof useChatActions>;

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
function TeamRails({ topic, depth, open }: { topic: string; depth: number; open: boolean }) {
  const chain = useApp((s) => {
    const ids: string[] = [];
    let id = s.state.topics[topic]?.managedBy;
    for (let i = 0; i < depth && id; i++) {
      ids.unshift(id);
      id = s.state.topics[id]?.managedBy;
    }
    return ids.join("\n");
  });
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
  onOpen,
}: TeamProps & {
  /** What a tap does instead of opening the chat: Simple mode resumes an ended one. */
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
  const latest = useApp((s) => chat.latest(s.state, topic.id));
  const unreadCount = useApp((s) => chat.unread(s.state, topic.id));
  const draft = useApp((s) => s.drafts[topic.id]);
  const busy = useApp((s) => (s.stopping.has(topic.id) ? "Stopping" : s.renaming.has(topic.id) ? "Renaming" : undefined));
  const selecting = useApp((s) => !!s.selection) && !!onPick && !topic.master;
  const checked = useApp((s) => !!s.selection?.includes(topic.id));
  const actions = useChatActions(topic, title, onConfirm);
  const swipe = useSwipeActions(selecting ? {} : actions.swipes);
  // Simple mode: no teams, keeping, pins, or declared agents' marks.
  const simple = useApp((s) => s.simple);
  const subtitle = needsAttention(topic.state) || draft ? undefined : rowPreview(latest, topic.state);
  // The second line is the state itself, not the agent's words: it takes the state's tone.
  const stateWords = (topic.state === "running" || topic.state === "idle") && subtitle === stateLabel[topic.state];
  const asking = useAsking(topic);
  const body = (
    <>
      {selecting && (
        <span className={cx("check", checked && "is-on")} aria-hidden>
          {checked && <Check size={12} strokeWidth={2.5} />}
        </span>
      )}
      {isManager(topic) && !topic.avatar && !simple ? (
        <ManagerMark topic={topic.id} state={topic.state} dim={machineDown(topic.machine) || (!!topic.shared && topic.shared.state !== "linked")} />
      ) : (
        <ChatMark state={topic.state} master={topic.master} avatar={topic.avatar} dim={machineDown(topic.machine) || (!!topic.shared && topic.shared.state !== "linked")} />
      )}
      <span className="row__body">
        <span className="row__top">
          {unreadCount > 0 && <UnreadDot muted={topic.muted} />}
          <span className="row__title">{highlight(title, query)}</span>
          <MachineMark machine={topic.machine} className="row__machine" />
          <SharedMark shared={topic.shared} className="row__shared" />
          <SharesMark shares={topic.shares} className="row__shared" />
          {topic.muted && <MutedMark className="row__muted" />}
          {topic.kept && !simple && <KeptMark className="row__kept" />}
          {!simple && <DeclaredMark declared={topic.declared} />}
          {busy && <Spinner size={12} label={busy} className="row__busy" />}
          {pinned && !simple && <Pin size={12} className="row__pin" aria-label="Pinned" />}
          <UnreadBadge count={unreadCount} muted={topic.muted} />
        </span>
        <span className="row__bottom">
          {/* The name keeps the first line: its team tag leads the second. */}
          {!simple && <TeamTags topic={topic.id} nested={depth > 0} className="line-tag" />}
          {needsAttention(topic.state) ? (
            // The mark's corner carries the glyph; the words take the colour.
            <TintedStatus state={topic.state} glyph={false} className="row__status">
              {stateLabel[topic.state]}
            </TintedStatus>
          ) : draft ? (
            <span className="row__subtitle">
              <span className="row__draft">Draft:</span> {draft}
            </span>
          ) : simple && topic.state === "exited" ? (
            // Simple: an ended chat says so first, whatever was said in it last, a refused send included.
            <span className="row__subtitle">
              <span className="row__ended">Ended</span>
              {latest && subtitle && subtitle !== stateLabel.exited ? ` · ${subtitle}` : ""}
            </span>
          ) : stateWords ? (
            <TintedStatus state={topic.state} glyph={false} className="row__status">
              {subtitle}
            </TintedStatus>
          ) : (
            <span className="row__subtitle">{subtitle}</span>
          )}
          {folded && team !== undefined && <FoldedTeam team={team} urgent={urgent} attention={attention} />}
          <DeletesIn deletesMs={topic.deletesMs} className="row__deletes" />
          {latest && <span className="row__time num">{age(latest.ts)}</span>}
        </span>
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
      onContextMenu={selecting ? undefined : actions.onContextMenu}
      onPointerDown={(event) => {
        swipe.onPointerDown(event);
        if (!selecting) actions.onPointerDown(event);
      }}
    >
      {swipe.layer}
      {(depth > 0 || (team !== undefined && !folded)) && <TeamRails topic={topic.id} depth={depth} open={team !== undefined && !folded} />}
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

/** An agent started from here, until its chat appears. */
export function LaunchRow({ launch }: { launch: Launch }) {
  const provider = launch.provider ? (PROVIDER_NAMES[launch.provider] ?? launch.provider) : undefined;
  const title = launch.manager ? `New ${provider ? `${provider} manager` : "manager"}` : `New ${provider ?? "agent"}`;
  return (
    <div className="row row--launch" aria-busy="true">
      <span className="row__link">
        <ChatMark state="starting" />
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

/** Which counts a narrow place keeps, in the order it gives them up: exited first, then all but what needs the owner. */
const COUNT_TIERS: ((state: AgentState) => boolean)[] = [() => true, (state) => state !== "exited", (state) => state === "approval" || state === "question", () => false];

/**
 * A project's agents by state beside its name: each count before its state's
 * icon, only the states it has, then its exited conversations. With `fit`, it
 * keeps only what fits beside its siblings at their full width, so the name
 * stays whole; its label and tooltip always say every count.
 */
function StateCounts({ summary, className, fit = false }: { summary?: ProjectSummary; className?: string; fit?: boolean }) {
  const ref = useRef<HTMLSpanElement>(null);
  const [tier, setTier] = useState(0);
  const items: { state: AgentState; count: number }[] = summary
    ? [...COUNTED_STATES.filter((state) => summary.counts[state]).map((state) => ({ state, count: summary.counts[state] ?? 0 })), ...(summary.exited ? [{ state: "exited" as const, count: summary.exited }] : [])]
    : [];
  const key = items.map((i) => `${i.state}${i.count}`).join(" ");
  useLayoutEffect(() => {
    const own = ref.current;
    const parent = own?.parentElement;
    if (!fit || !own || !parent) return;
    const measure = () => {
      const style = getComputedStyle(parent);
      const gap = parseFloat(style.columnGap) || 0;
      const siblings = [...parent.children].filter((el): el is HTMLElement => el !== own && el instanceof HTMLElement && el.offsetParent !== null);
      // Each sibling at its whole width: a clipped name counts as unclipped.
      const taken = siblings.reduce((sum, el) => sum + Math.max(el.scrollWidth, el.offsetWidth) + gap, 0) + gap;
      const room = parent.clientWidth - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0) - taken - (parseFloat(getComputedStyle(own).marginLeft) || 0);
      const cells = [...own.querySelectorAll<HTMLElement>("[data-state]")];
      const inner = parseFloat(getComputedStyle(own).columnGap) || 0;
      const width = (keep: (state: AgentState) => boolean) => {
        const kept = cells.filter((cell) => keep(cell.dataset.state as AgentState));
        return kept.reduce((sum, cell) => sum + cell.offsetWidth, 0) + Math.max(0, kept.length - 1) * inner;
      };
      const next = COUNT_TIERS.findIndex((keep) => width(keep) <= room + 0.5);
      setTier(next < 0 ? COUNT_TIERS.length - 1 : next);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(parent);
    // The name settles once its font has loaded: measure again then too.
    for (const el of parent.children) if (el !== own) observer.observe(el);
    return () => observer.disconnect();
  }, [fit, key]);
  if (!summary) return null;
  const label = countsLabel(summary, stateLabel);
  const keep = COUNT_TIERS[fit ? tier : 0];
  return (
    <span ref={ref} className={cx("state-counts", fit && "is-fitted", className)} role="img" aria-label={label} title={label}>
      {items.map(({ state, count }) => (
        <span key={state} data-state={state} className={cx("state-count", "num", `is-${state}`, state === "exited" && "state-count--exited", !keep(state) && "is-dropped")} aria-hidden>
          {count}
          <StateGlyph state={state} size={9} />
        </span>
      ))}
    </span>
  );
}

/** Starts an agent or a manager in this project, from right where it is listed. */
function NewHere({ project, group, onNewAgent, className }: { project: string; group?: chat.TreeSection["group"]; onNewAgent: (project: string) => void; className?: string }) {
  // A shared project's agents start at its sharer's, and not while they are out of reach.
  const shared = useSharedStart(group);
  if (!shared.own && !shared.start) return null;
  const start = shared.own ? () => onNewAgent(project) : shared.start!;
  return (
    <button type="button" className={cx("icon-button", "project__new", className)} onClick={start} aria-label={`Start an agent in ${project}`} title={`New agent or manager in ${project}`}>
      <Plus size={15} aria-hidden />
    </button>
  );
}

/** A project's task and schedule buttons, when it has any. */
function ProjectLinks({ project }: { project: string }) {
  const scheduled = useApp((s) => s.schedules?.schedules.filter((x) => x.tmuxSession === project).length ?? 0);
  const todos = useApp((s) => countIn(s.tasks, project));
  return (
    <>
      {todos > 0 && (
        <a className="project__link num" href={`#/${routePath({ kind: "tasks", project })}`} aria-label={`${project} tasks, ${todos}`} title={`${project} tasks`}>
          <ListChecks size={14} aria-hidden />
          {todos}
        </a>
      )}
      {scheduled > 0 && (
        <a className="project__link num" href={`#/${routePath({ kind: "schedules", project })}`} aria-label={`${project} schedules, ${scheduled}`} title={`${project} schedules`}>
          <CalendarClock size={14} aria-hidden />
          {scheduled}
        </a>
      )}
    </>
  );
}

/** A project's actions: open it, pin it, start an agent there, its tasks. */
function useProjectMenu(project: string, pinned: boolean, onNewAgent: (project: string) => void, group?: chat.TreeSection["group"]) {
  const menu = useMenu();
  const shared = useSharedStart(group);
  const start = shared.own ? () => onNewAgent(project) : shared.start;
  const personalHub = useApp((s) => s.state.personalHub);
  // Simple mode: no pins and no tasks.
  const simple = useApp((s) => s.simple);
  const layer = menu.at && (
    <Menu
      at={menu.at}
      onClose={menu.close}
      items={[
        { label: "Open project", icon: <Folder size={15} />, onSelect: () => store.show({ kind: "project", project }) },
        ...(simple ? [] : [{ label: pinned ? "Unpin project" : "Pin project", icon: pinned ? <PinOff size={15} /> : <Pin size={15} />, onSelect: () => store.pinProject(project, !pinned) }]),
        ...(start ? [{ label: "New agent here", icon: <Plus size={15} />, onSelect: start }] : []),
        ...(personalHub && !simple ? [{ label: "Project tasks", icon: <ListChecks size={15} />, onSelect: () => store.show({ kind: "tasks", project }) }] : []),
      ]}
    />
  );
  return { menu, layer };
}

function ProjectHeader({ section, summary, collapsed, pinned, onNewAgent }: { section: chat.TreeSection; summary?: ProjectSummary; collapsed: boolean; pinned: boolean; onNewAgent: (project: string) => void }) {
  const { menu, layer } = useProjectMenu(section.title, pinned, onNewAgent, section.group);
  const simple = useApp((s) => s.simple);
  return (
    <div className={cx("project", simple && "is-simple")} onContextMenu={menu.fromContext}>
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
        <ProjectBar project={section.title} />
        <span className="project__name">{section.title}</span>
        {pinned && <Pin size={11} className="project__pin" aria-label="Pinned" />}
        {summary?.fileNeed && !simple && <FileNeedTag need={summary.fileNeed} />}
        {/* Simple marks a container project always, naming its machine's state only when it is not running. */}
        {section.status && (simple && section.status === "running" ? <MachineMark machine={{ name: section.title, state: "running" }} named={false} className="project__machine" /> : <ProjectStatusTag status={section.status} />)}
        {/* A container project with agents keeps its machine's mark, as one without them does. */}
        {!section.status && section.group?.machine && <MachineMark machine={section.group.machine} named={false} className="project__machine" />}
        {!simple && <StateCounts summary={summary} className="project__counts" fit />}
      </a>
      {!simple && <ProjectLinks project={section.title} />}
      <NewHere project={section.title} group={section.group} onNewAgent={onNewAgent} />
      <button type="button" className="icon-button project__more" onClick={menu.fromButton} aria-label={`Actions for ${section.title}`} aria-haspopup="menu">
        <MoreHorizontal size={15} />
      </button>
      {layer}
    </div>
  );
}

/** A project in the projects view: its agents by state; it opens to list them. */
const FILE_NEED: Record<FileNeed, string> = { untrusted: "trust?", invalid: "toml invalid", approval: "approve?" };
const FILE_NEED_TITLE: Record<FileNeed, string> = {
  untrusted: "Its muxscope.toml waits for you to trust the folder; nothing in it runs until then",
  invalid: "Its muxscope.toml does not check; nothing changed from it",
  approval: "Its muxscope.toml added agents or schedules that wait for your approval",
};

const PROJECT_STATUS: Record<chat.ProjectStatus, string> = { building: "building", failed: "not finished", running: "running", stopped: "stopped", unreachable: "unreachable", unavailable: "unavailable" };
const PROJECT_STATUS_TITLE: Record<chat.ProjectStatus, string> = {
  building: "Its machine is being made; agents can start in it once it is ready",
  failed: "Its machine was never finished; its Machine sheet finishes creating it, or removes it",
  running: "Its machine runs; no agents in it yet",
  stopped: "Its machine is stopped; starting an agent starts it",
  unreachable: "Its machine cannot be reached",
  unavailable: "The container runtime is not available",
};

/** How a container project with no agents yet is, beside its name. */
function ProjectStatusTag({ status }: { status: chat.ProjectStatus }) {
  return (
    <span className={cx("team-tag", "project-status", status === "failed" && "is-alarm")} title={PROJECT_STATUS_TITLE[status]} aria-label={`Machine ${PROJECT_STATUS[status]}`}>
      <Container size={11} aria-hidden />
      {PROJECT_STATUS[status]}
    </span>
  );
}

/** What a project's muxscope.toml needs, beside its name wherever the project is listed. */
function FileNeedTag({ need }: { need: FileNeed }) {
  return (
    <span className={cx("team-tag", "file-need", need === "invalid" && "is-alarm")} title={FILE_NEED_TITLE[need]}>
      {FILE_NEED[need]}
    </span>
  );
}

function ProjectRow({ summary, pinned, onEnter, onNewAgent }: { summary: ProjectSummary; pinned: boolean; onEnter: (project: string) => void; onNewAgent: (project: string) => void }) {
  const { menu, layer } = useProjectMenu(summary.name, pinned, onNewAgent, summary.section?.group);
  const group = summary.section?.group;
  const machine = group?.machine ?? summary.section?.topics.find((t) => t.machine)?.machine;
  return (
    <div className={cx("row", "project-row", summary.attention > 0 && "needs-you", summary.unread > 0 && "is-unread")} onContextMenu={menu.fromContext} onPointerDown={menu.fromHold}>
      <button type="button" className="row__link" onClick={() => onEnter(summary.name)} aria-label={`${summary.name}: ${countsLabel(summary, stateLabel)}${summary.unread ? `, ${summary.unread} unread` : ""}${summary.fileNeed ? `. ${FILE_NEED_TITLE[summary.fileNeed]}` : ""}`}>
        <ProjectTile project={summary.name} className="project-row__icon" />
        <span className="row__body">
          <span className="row__top">
            {summary.unread > 0 && <UnreadDot />}
            <span className="row__title">{summary.name}</span>
            {summary.section?.status ? <ProjectStatusTag status={summary.section.status} /> : machine && <MachineMark machine={machine} named={false} className="row__machine" />}
            {summary.fileNeed && <FileNeedTag need={summary.fileNeed} />}
            {pinned && <Pin size={12} className="row__pin" aria-label="Pinned" />}
          </span>
          <span className="row__bottom">
            <StateCounts summary={summary} className="project-row__counts" fit />
            <UnreadBadge count={summary.unread} />
          </span>
        </span>
      </button>
      <NewHere project={summary.name} group={group} onNewAgent={onNewAgent} className="project-row__new" />
      {layer}
    </div>
  );
}

export function HistoryRow({ entry, onResume, onConfirm, query }: { entry: HistoryEntry; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void; query: string }) {
  const live = useApp((s) => !!entry.topic && !!s.state.topics[entry.topic]);
  const avatar = useApp((s) => (entry.topic ? s.state.topics[entry.topic]?.avatar : undefined));
  const muted = useApp((s) => !!entry.topic && !!s.state.topics[entry.topic]?.muted);
  const manager = useApp((s) => isManager(entry.topic ? s.state.topics[entry.topic] : undefined));
  // The Master's conversation is never the owner's to keep.
  const master = useApp((s) => !!entry.topic && !!s.state.topics[entry.topic]?.master);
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
    ...((entry.conversationKey || chat) && !master
      ? [{ label: entry.kept ? "Don’t keep" : "Keep", icon: entry.kept ? <BookmarkOff size={15} /> : <Bookmark size={15} />, disabled: keeping || !!deleting, onSelect: keep }]
      : []),
    ...(entry.exited ? [separator, { label: "Delete conversation", icon: <Trash2 size={15} />, danger: true, disabled: !!deleting, onSelect: () => void remove() }] : []),
  ];
  // A finger's swipe to the left, as the iOS history: Resume and Delete for an ended conversation, and Keep.
  const swipe = useSwipeActions({
    trailing: deleting
      ? []
      : [
          ...(entry.exited
            ? [
                { label: "Resume", icon: <Play size={18} />, tone: "live" as const, onSelect: open },
                { label: "Delete", icon: <Trash2 size={18} />, tone: "danger" as const, onSelect: () => void remove() },
              ]
            : []),
          ...((entry.conversationKey || chat) && !master ? [{ label: entry.kept ? "Don’t Keep" : "Keep", icon: entry.kept ? <BookmarkOff size={18} /> : <Bookmark size={18} />, onSelect: () => !keeping && keep() }] : []),
        ],
  });
  return (
    <div
      className={cx("row", "row--history", entry.exited && "is-exited", deleting && "is-deleting", swipe.className)}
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
        {manager && live && entry.topic && !avatar ? (
          <ManagerMark topic={entry.topic} state={entry.state} dim={entry.exited || machineDown(entry.machine)} />
        ) : (
          <ChatMark state={entry.state} avatar={avatar} dim={entry.exited || machineDown(entry.machine)} />
        )}
        <span className="row__body">
          <span className="row__top">
            <span className="row__title">{highlight(entry.title, query)}</span>
            <SharedMark shared={entry.shared} className="row__shared" />
            {muted && <MutedMark className="row__muted" />}
            {entry.kept && <KeptMark className="row__kept" />}
            {keeping && <Spinner size={12} label={entry.kept ? "No longer keeping" : "Keeping"} className="row__busy" />}
            {entry.state === "starting" && <span className="row__state">{stateLabel.starting}</span>}
          </span>
          <span className="row__bottom">
            <span className="row__subtitle row__meta">
              <TeamTags topic={live ? entry.topic : undefined} part="manager" className="line-tag" />
              {/* A machine is named after its project: its badge stands where the project would. */}
              <ProjectBar project={entry.shared ? groupTitle({ name: entry.project, sharedBy: entry.shared.by }) : entry.project} small className="row__bar" />
              {entry.machine ? <MachineMark machine={entry.machine} /> : <span className="row__project">{highlight(entry.project, query)}</span>}
              {entry.provider && (
                <span className="row__provider">
                  <ProviderIcon provider={entry.provider} />
                </span>
              )}
              {/* Its manager on this line, so the name keeps the first. */}
              <TeamTags topic={live ? entry.topic : undefined} part="member" className="row__lead" />
            </span>
            {entry.exited && <DeletesIn deletesMs={entry.deletesMs} className="row__deletes" />}
            {entry.exited ? <Play size={14} className="row__resume" aria-label="Resume" /> : <StateDot state={entry.state} size={8} />}
            {entry.state !== "starting" && entry.updatedMs > 0 && <span className="row__time num">{age(entry.updatedMs)}</span>}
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

/** Every project's agents counted by state, exited chats and history's exited conversations included. */
function useSummaries() {
  const state = useApp((s) => s.view);
  const pins = useApp((s) => s.pins);
  const history = useApp((s) => s.history);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    // Exited conversations come from history: the counts wait for it.
    if (online && !store.history && !store.historyLoading) store.refreshHistory();
  }, [online]);
  const containers = useApp((s) => s.containers[""]);
  const all = useMemo(() => arrange(chat.withProjects(chat.tree(state, "", true), state, containers ?? []), pins), [state, pins, containers]);
  const files = useApp((s) => s.projectFiles);
  const summaries = useMemo(() => projectSummaries(state, all, history ?? [], files), [state, all, history, files]);
  return { all, summaries };
}

/**
 * Simple mode's home: one list of chats grouped by project, with no teams,
 * views, or history. A project's ended chats follow its live ones, greyed,
 * the newest few shown; tapping one resumes it.
 */
/** Simple mode's tap on an ended chat: confirm resuming its conversation, else open the chat. */
export function useResumeEnded(onConfirm: (c: Confirmation) => void) {
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    // Ended chats resume from their history entries.
    if (online && !store.history && !store.historyLoading) store.refreshHistory();
  }, [online]);
  return async (topic: Topic) => {
    // Tapped before the history came: read it first, never opening the chat by mistake.
    if (!store.history) await store.refreshHistory();
    const entry = store.history?.find((e) => e.topic === topic.id && e.exited);
    if (entry) onConfirm(resumeConfirmation(entry));
    else store.show({ kind: "topic", topic: topic.id });
  };
}

function SimpleList({ query, onNewAgent, onConfirm }: { query: string; onNewAgent: (p?: string) => void; onConfirm: (c: Confirmation) => void }) {
  const s = useVersion();
  const state = s.view;
  const route = s.route;
  const selected = route.kind === "topic" ? route.topic : undefined;
  const containers = s.containers[""];
  const tree = useMemo(
    () => arrange(chat.withProjects(withLaunches(chat.tree(state, query, true), query ? [] : s.launches), state, containers ?? [], query), s.pins),
    [state, query, s.launches, containers, s.pins],
  );
  /** Projects whose every ended chat shows. */
  const [more, setMore] = useState<ReadonlySet<string>>(new Set());
  const resume = useResumeEnded(onConfirm);
  const empty = !tree.master && !tree.sections.length;
  return (
    <div className="list" aria-label="Chats">
      {tree.master && !query && <TopicRow topic={tree.master} title="Master" pinned={false} selected={selected === tree.master.id} onConfirm={onConfirm} query="" />}
      {tree.sections.map((section) => {
        const hidden = !query && s.collapsedProjects.includes(section.title);
        const { live, ended } = chat.simpleChats(state, section);
        const shownEnded = more.has(section.id) || query ? ended : ended.slice(0, chat.SIMPLE_ENDED);
        return (
          <section key={section.id} className="group" aria-label={section.title}>
            <ProjectHeader section={section} collapsed={hidden} pinned={false} onNewAgent={onNewAgent} />
            {!hidden && section.launches?.map((launch) => <LaunchRow key={launch.id} launch={launch} />)}
            {!hidden && live.map((topic) => <TopicRow key={topic.id} topic={topic} title={topic.title} pinned={false} selected={selected === topic.id} onConfirm={onConfirm} query={query} />)}
            {!hidden &&
              shownEnded.map((topic) => (
                <TopicRow key={topic.id} topic={topic} title={topic.title} pinned={false} selected={selected === topic.id} onConfirm={onConfirm} query={query} onOpen={() => void resume(topic)} />
              ))}
            {!hidden && shownEnded.length < ended.length && (
              <button type="button" className="see-all" onClick={() => setMore(new Set(more).add(section.id))}>
                <ChevronDown size={15} aria-hidden /> Show {ended.length - shownEnded.length} more
              </button>
            )}
          </section>
        );
      })}
      {query && empty && <Empty title="No matches">Nothing matches "{query}".</Empty>}
      {!query &&
        empty &&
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
            Pick a project and say what you need.
          </Empty>
        ))}
    </div>
  );
}

function ChatsList({ query, scope, onNewAgent, onResume, onConfirm }: { query: string; scope: SearchScope; onNewAgent: (p?: string) => void; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void }) {
  const s = useVersion();
  const state = s.view;
  const { summaries } = useSummaries();
  const summaryOf = useMemo(() => new Map(summaries.map((p) => [p.name, p])), [summaries]);
  const route = s.route;
  const selected = route.kind === "topic" ? route.topic : undefined;
  const searching = searchable(query);
  const titles = !searching || findsTitles(scope);
  const launches = searching ? [] : s.launches;
  const tree = useMemo(
    () => arrange(chat.withProjects(withLaunches(chat.tree(state, titles ? query : "", s.showExited || searching), launches), state, s.containers[""] ?? [], titles ? query : ""), s.pins),
    [state, titles, query, s.pins, s.showExited, searching, launches, s.containers],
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
                <span className="hit__chat">
                  <span className="hit__name">{hit.topic && state.topics[hit.topic]?.master ? "Master" : chat.displayName(state, hit.topic)}</span>
                </span>
                <span className="num muted">{relative(hit.message.ts)}</span>
              </span>
              <span className="hit__text">
                <TeamTags topic={hit.topic} className="line-tag" />
                {highlight(snippet(hit.message.text || hit.message.transcript || "", found.query), found.query)}
              </span>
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
              <ProjectHeader section={section} summary={summaryOf.get(section.title)} collapsed={hidden} pinned={s.pins.projects.includes(section.title)} onNewAgent={onNewAgent} />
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

/**
 * The projects view: every project as a row with its agents by state, or,
 * entered, one project's agents as the tree lists them, live first, then
 * exited, with a way back. A search filters the projects by name, or the
 * entered project's agents by title.
 */
function ProjectsList({ query, entered, onEnter, onNewAgent, onResume, onConfirm }: { query: string; entered?: string; onEnter: (project?: string) => void; onNewAgent: (p?: string) => void; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void }) {
  const s = useVersion();
  const { all, summaries } = useSummaries();
  const route = s.route;
  const selected = route.kind === "topic" ? route.topic : undefined;
  const summary = entered ? summaries.find((p) => p.name === entered) : undefined;
  const pick = useCallback((topic: string, event: React.MouseEvent) => {
    if (event.shiftKey) return;
    store.select([topic], !store.selection?.includes(topic));
  }, []);
  if (!summary) {
    const shown = matchingProjects(summaries, query);
    const master = all.master;
    return (
      <div className="list" aria-label="Projects">
        {master && !query.trim() && <TopicRow topic={master} title="Master" pinned={false} selected={selected === master.id} onConfirm={onConfirm} query="" />}
        {shown.map((p) => (
          <ProjectRow key={p.name} summary={p} pinned={s.pins.projects.includes(p.name)} onEnter={onEnter} onNewAgent={onNewAgent} />
        ))}
        {!shown.length &&
          (query.trim() ? (
            <Empty title="No matches">No project matches "{query}".</Empty>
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
  const q = query.trim().toLowerCase();
  const matches = (title: string) => !q || title.toLowerCase().includes(q);
  const rows = chat.keepRows(summary.section?.rows ?? [], (t) => matches(t.title));
  const filtering = !!q;
  const live = foldTeams(chat.keepRows(rows, (t) => t.state !== "exited"), filtering ? [] : s.foldedTeams);
  const exited = foldTeams(chat.keepRows(rows, (t) => t.state === "exited"), filtering ? [] : s.foldedTeams);
  const launches = q ? [] : s.launches.filter((l) => l.project === summary.name);
  // Exited conversations of this project without a chat here, ready to resume.
  const resumable = (s.history ?? []).filter((e) => e.exited && e.project === summary.name && !(e.topic && s.state.topics[e.topic]) && matches(e.title)).map((e) => shownEntry(e, s.resuming, s.state.topics));
  const row =
    (teams: typeof live.teams) =>
    ({ topic, depth }: chat.TreeRow) => (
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
        {...teamProps(teams.get(topic.id), !filtering)}
      />
    );
  const pinned = s.pins.projects.includes(summary.name);
  return (
    <section className="list project-agents" aria-label={summary.name}>
      <div className="project project--entered">
        <button type="button" className="icon-button project__back" onClick={() => onEnter(undefined)} aria-label="Back to projects" title="Back to projects">
          <ChevronLeft size={16} aria-hidden />
        </button>
        <a className="project__toggle" href={`#/${routePath({ kind: "project", project: summary.name })}`} title="Open the project with all its agents">
          <ProjectBar project={summary.name} />
          <span className="project__name">{summary.name}</span>
          {pinned && <Pin size={11} className="project__pin" aria-label="Pinned" />}
          <StateCounts summary={summary} className="project__counts" fit />
        </a>
        <ProjectLinks project={summary.name} />
        <NewHere project={summary.name} group={summary.section?.group} onNewAgent={onNewAgent} />
      </div>
      {launches.map((launch) => (
        <LaunchRow key={launch.id} launch={launch} />
      ))}
      {live.rows.map(row(live.teams))}
      {exited.rows.length + resumable.length > 0 && <div className="list__label">Exited</div>}
      {exited.rows.map(row(exited.teams))}
      {resumable.map((e) => (
        <HistoryRow key={e.id} entry={e} onResume={onResume} onConfirm={onConfirm} query={query} />
      ))}
      {!rows.length && !resumable.length && !launches.length && (q ? <Empty title="No matches">No agent in {summary.name} matches "{query}".</Empty> : <Empty title="No agents here">Start one with New agent.</Empty>)}
    </section>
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

/** The projects a manager's list shows before "Show all". */
const MANAGER_PROJECTS = 5;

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

/**
 * Starts an agent in any project, including ones without agents right now, or a
 * manager: with a team of chosen chats, and the owner's request for it. An agent
 * starts when its project is picked; a manager once the owner says so, so its
 * request can be written first. Either may run on a model and effort of its
 * provider's, or the provider's own defaults. Opened from a project, it offers
 * that one alone with Start, until the owner asks for another.
 */
export function NewAgentDialog({ project, members: chosen, manager = false, onClose }: { project?: string; members?: string[]; manager?: boolean; onClose: () => void }) {
  const listed = useApp((s) => s.projects);
  const containers = useApp((s) => s.containers[""]);
  const received = useApp((s) => s.state.shares?.received);
  const jobs = useApp((s) => s.state.jobs);
  const admin = useApp((s) => s.state.admin);
  const projects = useMemo(
    () => (listed || containers?.length || received?.some((r) => r.group) ? launchProjects(listed ?? [], containers ?? [], manager ? [] : (received ?? []), jobs) : undefined),
    [listed, containers, received, manager, jobs],
  );
  /** A project made here, then offered with the others. */
  const [making, setMaking] = useState(false);
  const projectsError = useApp((s) => s.projectsError);
  const projectsLoading = useApp((s) => s.projectsLoading);
  const options = useApp((s) => s.launchOptions);
  const online = useApp((s) => s.link.kind === "online");
  const live = useApp((s) => s.state);
  const [members, setMembers] = useState<string[]>(() => chosen ?? []);
  const [kind, setKind] = useState<AgentKind>(manager || members.length ? "manager" : "agent");
  // Simple mode: a project and a first message, no type, provider, model, or effort.
  const simple = useApp((s) => s.simple) && !manager && !members.length;
  /** What the new agent is asked first, sent once it takes input. */
  const [firstMessage, setFirstMessage] = useState("");
  // A team's manager starts where its first agent runs, unless a project was named.
  const [query, setQuery] = useState("");
  /** Opened from a project, the dialog offers it alone until asked for others. */
  const [others, setOthers] = useState(project === undefined);
  /** A manager's projects show past the first few once asked. */
  const [all, setAll] = useState(false);
  const [place, setPlace] = useState<string | undefined>(() => {
    const first = chosen?.map((id) => live.topics[id]).find(Boolean);
    return project ?? ((first?.group && live.groups[first.group]?.name) || undefined);
  });
  const [request, setRequest] = useState("");
  const [provider, setProvider] = useState<string>(() => readLocal("newAgentProvider", ""));
  const [choice, setChoice] = useState<Choice>({ model: "", effort: "" });
  /** What a manager's own agents run on, for the provider chosen. */
  const [teamPick, setTeamPick] = useState<Choice>({ model: "", effort: "" });
  const [starting, setStarting] = useState<string | null>(null);
  /** The project Enter picks, moved with the arrow keys. */
  const [active, setActive] = useState(0);
  const listId = useId();
  const projectField = useRef<HTMLInputElement>(null);
  useEffect(() => {
    store.refreshProjects();
    void store.refreshContainers();
    // After the dialog opens, which focuses its first control. On a touch screen the
    // keyboard would cover the choices, so the field waits for a tap, as on iOS.
    if (finePointer()) projectField.current?.focus();
  }, []);
  useEffect(() => {
    if (online && !store.launchOptions) void store.refreshLaunchOptions();
  }, [online]);
  const counts = useMemo(() => liveIn(live), [live]);
  const searching = query.trim() !== "";
  // Best matches first while searching, else with the named project on top: alone, unless the owner looks further.
  const found = useMemo(() => {
    const ranked = rankProjects(projects ?? [], query);
    const named = project === undefined || searching ? -1 : ranked.findIndex((p) => p.name === project);
    if (named < 0) return ranked;
    return others ? [ranked[named], ...ranked.filter((_, i) => i !== named)] : [ranked[named]];
  }, [projects, query, project, searching, others]);
  // A manager's request and team follow, so its list starts short.
  const short = kind === "manager" && !searching && !all && found.length > MANAGER_PROJECTS + 1;
  const shown = useMemo(() => {
    if (!short) return found;
    const first = found.slice(0, MANAGER_PROJECTS);
    const picked = found.find((p) => p.name === place);
    return picked && !first.includes(picked) ? [...first, picked] : first;
  }, [short, found, place]);
  const highlighted = Math.min(active, shown.length - 1);
  useEffect(() => {
    document.getElementById(`${listId}-${highlighted}`)?.scrollIntoView({ block: "nearest" });
  }, [listId, highlighted]);
  const managing = kind === "manager";
  // A project is chosen for a manager, and for an agent whose project was named.
  const picking = managing || simple || project !== undefined;
  const chosenProject = projects?.find((p) => p.name === place);
  const simpleChosen = simple ? chosenProject : undefined;
  const lone = !others && !searching && found.length === 1 && found[0].name === project;
  const projectLabel = managing
    ? `Project · ${chosenProject?.name ?? "choose one"}`
    : lone || searching
      ? "Project"
      : picking && chosenProject
        ? `Project · ${chosenProject.name}, or pick another`
        : "Project · pick one to start";
  // Where it starts, for saying so; a container project's machine runs Claude alone.
  // A project another person shares is always a container project, at their machine.
  const machineOnly = (p: LaunchProject) => !!p.group || store.launchPlace(p.name) === "machine";
  const target: LaunchProject | undefined = chosenProject ?? (project !== undefined ? { name: project, cwd: "" } : undefined);
  const inMachine = !!target && machineOnly(target);
  const placeKind = inMachine ? "machine" : target ? store.launchPlace(target.name) : launchPlace(admin, false);
  /** A provider a project's agents can run: in a machine, Claude, the default included. */
  const runs = (p: LaunchProject) => !machineOnly(p) || !provider || MACHINE_PROVIDERS.includes(provider);
  const choices = providerChoices(options, inMachine ? "claude" : provider);
  // The model fields say what is wrong with them.
  const problem = modelProblem(choice.model) ?? (managing ? modelProblem(teamPick.model) : undefined);
  const changeProvider = (value: string) => {
    const next = providerChoices(options, value);
    setChoice(keepChoice(choice, choices, next));
    setTeamPick(keepChoice(teamPick, choices, next));
    setProvider(value);
    writeLocal("newAgentProvider", value);
  };
  /** Enter in a typed model's field moves on to the project. */
  const toProject = () => projectField.current?.focus();
  const start = async (p: LaunchProject) => {
    if (problem) return;
    setStarting(launchKey(p));
    // A machine's agent is Claude: the server's default may be another provider its image lacks.
    // Simple mode leaves the provider and its model and effort to the server, but for a machine's Claude.
    const launch = simple
      ? { project: p.name, cwd: p.cwd, provider: machineOnly(p) ? "claude" : undefined, ...(p.group ? { group: p.group } : {}), prompt: firstMessage }
      : { project: p.name, cwd: p.cwd, provider: machineOnly(p) ? "claude" : provider || undefined, ...choiceArgs(choice), ...(p.group ? { group: p.group } : {}) };
    const outcome = managing ? await store.createAgent({ ...launch, manager: true, members, task: request, team: teamArg(choices?.provider, teamPick) }) : await store.createAgent(launch);
    setStarting(null);
    if (outcome.kind === "failed") return;
    // Whatever was chosen for its team is in it now, or the owner checks the list.
    if (managing && chosen) store.endSelecting();
    if (outcome.kind === "done") onClose();
  };
  const pick = (p: LaunchProject) => (managing || simple ? setPlace(p.name) : void start(p));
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
        // A manager always waits for Start; an agent does when its project was named.
        picking && (
          <>
            {managing && starting !== null && <span className="muted small dialog__note">It reads its brief before Muxscope answers.</span>}
            {simple && starting !== null && firstMessage.trim() && <span className="muted small dialog__note">It gets your message once it is ready.</span>}
            <Button onClick={onClose}>{starting !== null ? "Close" : "Cancel"}</Button>
            <Button
              variant="primary"
              busy={starting !== null}
              disabled={!chosenProject || (!simple && !!problem) || starting !== null}
              label={!managing && chosenProject ? `Start the agent in ${chosenProject.name}` : undefined}
              onClick={() => chosenProject && start(chosenProject)}
            >
              {managing ? "Start manager" : "Start"}
            </Button>
          </>
        )
      }
    >
      {!simple && (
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
          value={inMachine ? "claude" : provider}
          onChange={changeProvider}
          options={(inMachine ? MACHINE_PROVIDERS : ["", ...LAUNCHABLE_PROVIDERS]).map((p) => ({
            value: p,
            label: PROVIDER_NAMES[p] ?? p,
            title: p ? undefined : options?.default_provider ? `The server’s default: ${PROVIDER_NAMES[options.default_provider] ?? options.default_provider}` : "The server’s default",
          }))}
        />
        {choices && <ChoicePicker key={choices.provider} provider={choices} choice={choice} onChange={setChoice} onModelEnter={toProject} />}
        {managing && choices && (
          <ChoicePicker
            key={`team-${choices.provider}`}
            provider={choices}
            choice={teamPick}
            onChange={setTeamPick}
            onModelEnter={toProject}
            names={{ model: "Team model", effort: "Team effort" }}
            defaults={teamDefaults(choices)}
          />
        )}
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
                      <span className="team-list__who">
                        <span className="team-list__name">{name}</span>
                        <TeamTags topic={id} />
                      </span>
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
      )}
      {simpleChosen ? (
        // Simple, in two steps: the project, then what to say to the agent there.
        <div className="field">
          <span className="field__label">Project</span>
          <div className="project-option is-chosen chosen-project">
            <Folder size={16} aria-hidden />
            <span className="project-option__text">
              <span className="project-option__name">{simpleChosen.name}</span>
            </span>
            <button type="button" className="link-button" disabled={starting !== null} onClick={() => setPlace(undefined)}>
              Change
            </button>
          </div>
        </div>
      ) : (
        <>
      <label className="field">
        <span className="field__label">{projectLabel}</span>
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
            placeholder={lone ? "Find another project" : "Find a project by name or folder"}
            aria-label="Find a project"
            role="combobox"
            aria-expanded
            aria-controls={listId}
            aria-autocomplete="list"
            aria-activedescendant={shown.length ? `${listId}-${highlighted}` : undefined}
          />
        </span>
      </label>
      <div className={cx("project-picker", lone && "is-lone")} id={listId} role="listbox" aria-label="Projects">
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
        {!projects && projectsError && !projectsLoading && (
          <button type="button" className="project-picker__more" onClick={() => setMaking(true)}>
            <Plus size={15} aria-hidden /> New project…
          </button>
        )}
        {projects && !shown.length && searching && <p className="muted project-picker__none">No project matches “{query.trim()}”.</p>}
        {projects && !projects.length && !searching && (
          <Empty title="No projects yet" action={<Button variant="primary" icon={<Plus size={16} />} onClick={() => setMaking(true)}>New project</Button>}>
            An agent starts in a project. Make one: empty, cloned from a URL, or one of your folders.
          </Empty>
        )}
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
              key={launchKey(p)}
              className={cx("project-option", i === highlighted && "is-active", isPlace && "is-chosen")}
              disabled={starting !== null || !runs(p)}
              title={runs(p) ? undefined : "Its machine runs Claude only"}
              onMouseMove={() => i !== highlighted && setActive(i)}
              onClick={() => pick(p)}
            >
              <Folder size={16} aria-hidden />
              <span className="project-option__text">
                <span className="project-option__name">{highlight(p.name, query)}</span>
                {p.by ? <span className="muted small">Shared by {p.by}</span> : (!simple || projects!.filter((o) => o.name === p.name).length > 1) && <span className="mono muted">{highlight(shortPath(p.cwd), query)}</span>}
              </span>
              {!!running && <span className="project-option__live muted small num">{running} live</span>}
              {!runs(p) && <span className="project-option__live muted small">Claude only</span>}
              {!managing && !simple && starting === launchKey(p) ? (
                <Spinner label={`Starting an agent in ${p.name}`} />
              ) : !managing && !simple && p.name === project ? (
                <span className="project-option__start">Start</span>
              ) : picking && place === p.name ? (
                <Check size={16} className="project-option__check" aria-hidden />
              ) : null}
            </button>
          );
        })}
      </div>
      {projects && lone && (
        <button type="button" className="project-picker__more" disabled={starting !== null} onClick={() => setOthers(true)}>
          <Folder size={15} aria-hidden /> Another Project…
        </button>
      )}
      {short && (
        <button type="button" className="project-picker__more" onClick={() => setAll(true)}>
          <ChevronDown size={15} aria-hidden /> Show all {found.length} projects
        </button>
      )}
      {/* Simple ends the list with a way to make the project wanted. */}
      {simple && projects && projects.length > 0 && (
        <button type="button" className="project-picker__more" disabled={starting !== null} onClick={() => setMaking(true)}>
          <Plus size={15} aria-hidden /> New project…
        </button>
      )}
        </>
      )}
      {making && (
        <ContainerDialog
          onClose={() => {
            setMaking(false);
            store.refreshProjects();
            void store.refreshContainers();
          }}
        />
      )}
      {simpleChosen && (
        <label className="field">
          <span className="field__label">First message</span>
          <textarea
            autoFocus
            value={firstMessage}
            onChange={(e) => setFirstMessage(e.target.value)}
            rows={3}
            placeholder="What should it do? (optional)"
            aria-label="First message"
            disabled={starting !== null}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && chosenProject && starting === null) {
                e.preventDefault();
                void start(chosenProject);
              }
            }}
          />
        </label>
      )}
      {!simple && <p className="muted small">{launchNote(placeKind, managing)}</p>}
    </Dialog>
  );
}

/** Puts the chosen agents in the team of an agent the owner picks: never the Master, one of them, or one in their teams at any depth. */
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
        <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Find an agent" aria-label="Find an agent" autoFocus={finePointer()} />
      </span>
      <div className="project-picker" role="list" aria-label="Agents">
        {!shown.length && <p className="muted">{choices.length ? "No agent matches." : "No agent can take them: an agent never joins a team beneath it."}</p>}
        {shown.map((topic) => {
          const where = topic.group ? state.groups[topic.group]?.name : undefined;
          const size = teamSize(state, topic.id);
          return (
            <button type="button" role="listitem" key={topic.id} className="project-option" disabled={adding !== null} onClick={() => void add(topic.id)}>
              <Avatar name={topic.title} state={topic.state} avatar={topic.avatar} size={28} />
              <span className="project-option__text">
                <span className="project-option__title">{topic.title}</span>
                <span className="mono muted">
                  <TeamTags topic={topic.id} className="line-tag" />
                  {where ?? "Other"}
                  {topic.manager && ` · manages ${count(size, "agent")}`}
                </span>
              </span>
              {adding === topic.id ? <Spinner label={`Adding to ${topic.title}`} /> : null}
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
  // A finger drags a pin by its grip to reorder, as iOS's edit mode; Move up and down stay for the rest.
  const drags = {
    projects: useReorder(pins.projects, (next) => store.setPins({ ...store.pins, projects: next })),
    chats: useReorder(pins.chats, (next) => store.setPins({ ...store.pins, chats: next })),
  };
  const block = (kind: "projects" | "chats", label: (id: string) => string, empty: string) => (
    <section className="pins">
      <h3>{kind === "projects" ? "Projects" : "Chats"}</h3>
      {pins[kind].length === 0 && <p className="muted small">{empty}</p>}
      <ol className={cx(drags[kind].dragging !== undefined && "is-reordering")}>
        {pins[kind].map((id, index) => (
          <li key={id} className={cx("pins__item", drags[kind].dragging === index && "is-lifted")} ref={drags[kind].ref(index)} style={drags[kind].style(index)}>
            <span className="reorder-grip" aria-hidden {...drags[kind].grip(index)}>
              <GripVertical size={15} />
            </span>
            {kind === "projects" ? <Folder size={15} aria-hidden /> : <Pin size={15} aria-hidden />}
            <span className="pins__who">
              <span className="pins__name">{label(id)}</span>
              {kind === "chats" && <TeamTags topic={id} />}
            </span>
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
        <Button size="sm" icon={<UsersRound size={14} />} onClick={() => onNewManager(ids)}>
          New Manager
        </Button>
        <Button size="sm" icon={<UserRoundPlus size={14} />} disabled={!ids.length} onClick={() => onAddTo(ids)}>
          Add to Manager…
        </Button>
        {(members.length > 0 || managers.length > 0) && (
          <Button size="sm" icon={<UserRoundMinus size={14} />} onClick={() => removeFromManager(ids, onConfirm)}>
            Remove from Manager
          </Button>
        )}
      </div>
    </div>
  );
}

/** One of the screens beside the chats, named as well as drawn. */
/** What needs the owner and what is at work, in one line under the name: display only, never a filter. */
function StatusSummary() {
  const key = useApp((s) => {
    const n = { question: 0, approval: 0, running: 0 };
    for (const t of Object.values(s.view.topics)) if (t.state === "question" || t.state === "approval" || t.state === "running") n[t.state]++;
    const now = new Date();
    // Tasks are Advanced's.
    const late = s.simple ? 0 : s.tasks?.tasks.filter((t) => t.status !== "done" && t.status !== "canceled" && overdue(t, now)).length ?? 0;
    return `${n.question} ${n.approval} ${n.running} ${late}`;
  });
  const [question, approval, running, late] = key.split(" ").map(Number);
  if (!question && !approval && !running && !late) return null;
  return (
    <p className="sidebar__summary" aria-label="Summary">
      {question > 0 && <TintedStatus state="question">{question} asking</TintedStatus>}
      {approval > 0 && <TintedStatus state="approval">{approval} {approval === 1 ? "approval" : "approvals"}</TintedStatus>}
      {running > 0 && <TintedStatus state="running">{running} running</TintedStatus>}
      {late > 0 && <span className="sidebar__late">{late} overdue</span>}
    </p>
  );
}

function NavItem({ label, icon, count, current, onClick }: { label: string; icon: React.ReactNode; count?: number; current?: boolean; onClick: () => void }) {
  return (
    <button type="button" className="nav-item" aria-label={label} aria-current={current ? "page" : undefined} onClick={onClick}>
      {icon}
      <span>{label}</span>
      {!!count && <span className="nav-item__count num">{count}</span>}
    </button>
  );
}

/** The chat list's floating dock on a phone, as on iOS: the other screens, and a new agent in its own circle. */
function Dock({ personalHub, openTasks, onNewAgent, simple }: { personalHub: boolean; openTasks: number; onNewAgent: () => void; simple: boolean }) {
  const chats = { label: "Chats", icon: <MessagesSquare size={20} />, current: true, onClick: () => document.querySelector(".sidebar__list")?.scrollTo({ top: 0, behavior: "smooth" }) };
  const settings = { label: "Settings", icon: <Settings size={20} />, onClick: () => store.show({ kind: "settings" }) };
  // Simple mode: the chats and Settings, and New agent in its circle.
  const items: { label: string; icon: React.ReactNode; current?: boolean; count?: number; onClick: () => void }[] = simple ? [chats, settings] : [
    chats,
    { label: "Overview", icon: <LayoutGrid size={20} />, onClick: () => store.show({ kind: "overview" }) },
    ...(personalHub
      ? [
          {
            label: "Tasks",
            icon: <ListChecks size={20} />,
            count: openTasks,
            onClick: () => {
              writeLocal("tasksCalendar", false);
              store.show({ kind: "tasks" });
            },
          },
        ]
      : []),
    { label: "Schedules", icon: <Clock size={20} />, onClick: () => store.show({ kind: "schedules" }) },
    settings,
  ];
  return (
    <div className="dock">
      <nav className="dock__bar" aria-label="Screens">
        {items.map((item) => (
          <button key={item.label} type="button" className="dock__item" aria-label={item.label} aria-current={item.current ? "page" : undefined} onClick={item.onClick}>
            {item.icon}
            {!!item.count && <span className="dock__count num" aria-hidden>{item.count}</span>}
          </button>
        ))}
      </nav>
      <button type="button" className="dock__action" aria-label="New agent" onClick={onNewAgent}>
        <SquarePen size={20} />
      </button>
    </div>
  );
}

export function Sidebar() {
  const personalHub = useApp((s) => s.state.personalHub);
  const link = useApp((s) => s.link);
  const route = useApp((s) => s.route);
  const openTasks = useApp((s) => s.tasks?.tasks.filter((t) => t.status !== "done" && t.status !== "canceled").length ?? 0);
  const schedules = useApp((s) => s.schedules?.schedules.length ?? 0);
  const narrow = useApp(() => window.innerWidth < 900);
  const phone = usePhone();
  const simple = useApp((s) => s.simple);
  const voiceOn = useApp((s) => s.state.transcription);
  // Projects' colours are the board's: read it once online, and again when a listed project has none yet.
  const uncolored = useApp((s) => {
    const framed = new Set((s.canvas?.frames ?? []).map((f) => f.project));
    return Object.values(s.state.groups).filter((g) => !framed.has(groupTitle(g))).length;
  });
  useEffect(() => {
    if (link.kind === "online") store.readBoardColors();
  }, [link.kind, uncolored]);
  const [query, setQueryText] = useState("");
  // Each search starts on titles; clearing it forgets a picked scope.
  const [scope, setScope] = useState<SearchScope>(INITIAL_SCOPE);
  const setQuery = (value: string) => {
    setQueryText(value);
    if (!value) setScope(INITIAL_SCOPE);
  };
  const [tab, setTabState] = useState<Tab>(() => readLocal("homeTab", "chats"));
  const [layout, setLayoutState] = useState<Layout>(() => readLocal("chatsLayout", "tree"));
  const [entered, setEnteredState] = useState<string | undefined>(() => readLocal<string | null>("chatsProject", null) ?? undefined);
  const projectsLayout = layout === "projects";
  const setLayout = (value: Layout) => {
    setLayoutState(value);
    writeLocal("chatsLayout", value);
  };
  const setEntered = (project?: string) => {
    setEnteredState(project);
    writeLocal("chatsProject", project ?? null);
    // A search of the projects filters the agents of none of them.
    setQuery("");
    list.current?.scrollTo({ top: 0 });
  };
  const [newAgent, setNewAgent] = useState<{ project?: string; members?: string[]; manager?: boolean } | null>(null);
  const [newContainer, setNewContainer] = useState(false);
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
  // Pulled down, the chat list reconnects at once and the history rereads, as on iOS.
  const pull = usePullToRefresh(() => (tab === "history" ? store.refreshHistory() : store.reconnectNow()), { scroller: list });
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
          {voiceOn && !simple && <Button variant="ghost" label="Talk to Master" icon={<AudioLines size={16} />} onClick={() => store.startVoiceMode(store.masterTopic)} />}
          {/* On a phone the dock starts agents and the menu selects them, as on iOS. */}
          {!phone && <Button variant="ghost" label="New agent" icon={<SquarePen size={16} />} onClick={() => setNewAgent({})} />}
          {(!phone || selecting) && !simple && (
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
          )}
          <Button variant="ghost" label="More" icon={<MoreHorizontal size={16} />} onClick={more.fromButton} />
        </div>
        {more.at && (
          <Menu
            at={more.at}
            onClose={more.close}
            items={[
              ...(phone && !selecting && !simple
                ? [
                    {
                      label: "Select agents",
                      icon: <SquareCheck size={15} />,
                      onSelect: () => {
                        setTab("chats");
                        store.startSelecting();
                      },
                    },
                  ]
                : []),
              // Simple mode: a new project and Settings; ended chats always show, greyed, and there are no pins.
              ...(simple
                ? []
                : [
                    { label: "Show exited agents", icon: <Eye size={15} />, checked: showExited, onSelect: () => store.setShowExited(!showExited) },
                    { label: "Edit pins", icon: <Pin size={15} />, onSelect: () => setPins(true) },
                  ]),
              { label: simple ? "New project" : "New container project", icon: <Plus size={15} />, onSelect: () => setNewContainer(true) },
              separator,
              { label: "Settings", icon: <Settings size={15} />, onSelect: () => store.show({ kind: "settings" }) },
            ]}
          />
        )}
      </header>
      {phone && <h1 className="sidebar__title">Muxscope</h1>}
      <StatusSummary />
      {!simple && (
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
      )}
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
            placeholder={simple ? "Chats and projects" : tab !== "chats" ? "History" : projectsLayout ? (entered ? `Agents in ${entered}` : "Projects") : searchPrompt(scope)}
            aria-label={simple ? "Search chats" : tab !== "chats" ? "Search history" : projectsLayout ? (entered ? "Search agents in the project" : "Search projects") : "Search chats"}
          />
          {query ? (
            <button type="button" className="search__clear" onClick={() => setQuery("")} aria-label="Clear search">
              <X size={14} />
            </button>
          ) : (
            <kbd className="kbd">{mod} K</kbd>
          )}
        </span>
        {tab === "chats" && !projectsLayout && query && !simple && (
          <Segmented
            size="sm"
            label="Search in"
            value={scope}
            onChange={setScope}
            options={SCOPES}
          />
        )}
        {!simple && (
        <div className="sidebar__views">
          <Segmented
            label="View"
            value={tab}
            onChange={setTab}
            options={[
              { value: "chats", label: "Chats" },
              { value: "history", label: "History" },
            ]}
          />
          {tab === "chats" && (
            <Segmented
              label="Layout"
              value={layout}
              onChange={setLayout}
              options={[
                { value: "tree", label: <ListTree size={15} aria-label="Tree" />, title: "Tree: every project's agents in one list" },
                { value: "projects", label: <Folders size={15} aria-label="Projects" />, title: "Projects: one row each, opening to its agents" },
              ]}
            />
          )}
        </div>
        )}
      </div>
      <ConnectionBanner />
      <div className="sidebar__list" ref={list}>
        {pull.indicator}
        {simple ? (
          <SimpleList query={query} onNewAgent={(project) => setNewAgent({ project })} onConfirm={setConfirm} />
        ) : tab === "history" ? (
          <HistoryList query={query} onResume={onResume} onConfirm={setConfirm} />
        ) : layout === "projects" ? (
          <ProjectsList query={query} entered={entered} onEnter={setEntered} onNewAgent={(project) => setNewAgent({ project })} onResume={onResume} onConfirm={setConfirm} />
        ) : (
          <ChatsList query={query} scope={scope} onNewAgent={(project) => setNewAgent({ project })} onResume={onResume} onConfirm={setConfirm} />
        )}
      </div>
      {phone && !selecting && <Dock personalHub={!!personalHub} openTasks={openTasks} onNewAgent={() => setNewAgent({})} simple={simple} />}
      {selecting && <SelectionBar chosen={selection} onNewManager={(members) => setNewAgent({ members, manager: true })} onAddTo={setAddingTo} onConfirm={setConfirm} />}
      {newAgent && <NewAgentDialog project={newAgent.project} members={newAgent.members} manager={newAgent.manager} onClose={() => setNewAgent(null)} />}
      {newContainer && <ContainerDialog onClose={() => setNewContainer(false)} />}
      {addingTo && <AddToManagerDialog members={addingTo} onClose={() => setAddingTo(null)} />}
      {pins && <PinsDialog onClose={() => setPins(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </nav>
  );
}

export { Trash2 };
