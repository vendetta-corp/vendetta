// What an agent's chat offers wherever it shows (row, chat, overview, canvas): its menu's actions and the confirmations they ask.
import { AudioLines, Bell, BellMinus, BellOff, BellRing, Bookmark, BookmarkOff, Cloud, Flame, Infinity as Lasting, Hand, LogOut, ImageIcon, Gauge, MailOpen, MessageSquareText, Mic, MoreHorizontal, OctagonX, Pencil, Pin, PinOff, Play, RefreshCw, SlidersHorizontal, SquareTerminal, StopCircle, Trash2, Undo2, UserRoundMinus, UsersRound } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { type ChatAction, type ChatMenuItem, chatLeaving, chatMenu } from "../kit/chatMenu";
import { useChatMenuItems, withPluginItems } from "./plugin/slots";
import * as chat from "../kit/chatState";
import { GROUP_WORDS } from "../kit/group";
import { canHeadlessOn, deletionWords, resumeNote } from "../kit/launch";
import { useOwnName } from "./newAgentForm";
import { fileKey } from "../kit/projectFiles";
import { type StopControl, stopControl } from "../kit/stop";
import { forceRestartPrompt, forceSwitchPrompt, restartOffersForce, restartQuestion, type RestartChange, updateLabel } from "../kit/restart";
import { providerName } from "../kit/usage";
import { type Topic, unreachableWorker } from "../kit/models";
import { outOfReach } from "../kit/rowLook";
import { type HistoryEntry } from "../kit/support";
import { type DeleteTarget } from "../model/slices/agents";
import { count, inTeams, managersOf, memberTags, teamSize } from "../kit/teams";
import { store, useApp } from "../model/store";
import { type Confirmation, Menu, type MenuItem, TeamTags, cx, separator, useMenu } from "./common";
import { ChatPictureDialog } from "./ChatPicture";
import { useHint } from "./shortcuts";
import { QuickVoiceNote } from "./Composer";
import { MessageRow } from "./MessageRow";
import { TeamChoicesDialog } from "./TeamChoices";
import { lacks } from "./chat/Reader";
import { useLogged } from "./chat/useLogged";
import { type SwipeAction, type SwipeSet } from "./touch";
import { UsageDialog } from "./Usage";
import { allows } from "../kit/sharing";
import { SnoozeDialog, lifecycleIcons, runLifecycle, snoozeItem } from "./lifecycle";

/** The end of a conversation, shown beside a row's menu. */
function ChatPreview({ topic }: { topic: string }) {
  const live = useApp((s) => s.state.messages[topic]);
  const logged = useLogged(topic);
  const messages = logged ? logged.drawn : live;
  // Each resolved question as one message, its pages inside, and how each row draws: worked out as its messages change.
  // A running turn's status stays out, as the chat shows it in its bar.
  const running = useApp((s) => s.state.topics[topic]?.state === "running");
  const zone = chat.readerZone();
  const drawn = useMemo(() => chat.rows(store.state, topic, { rows: 12, showThinking: true, showToolCalls: true, running }), [messages, topic, running, zone]);
  const shown = drawn.shown;
  const name = useApp((s) => (s.state.topics[topic]?.master ? "Master" : chat.displayName(s.state, topic)));
  const info = useApp((s) => s.state.topics[topic]);
  const history = logged ? undefined : info?.lacks;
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
          shown.map((m) => {
            const look = drawn.looks.get(m.id);
            return look && <MessageRow key={m.id} message={m} look={look} gallery={[]} preview />;
          })
        ) : (
          <p className="muted">
            {history && info ? (lacks(info) ? `${lacks(info)}.` : "Loading history…") : (logged && !logged.stand?.read && logged.says(true)?.instead?.title) || "No messages yet."}
          </p>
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
        message: "Its project's vendetta.toml keeps it running, so stopping it pauses it: the process exits, its conversation is kept, and it stays stopped until you start it again.",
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

/** Asks before Force stop, which ends the process a Stop did not. */
export const forceStopConfirmation = (topic: string): Confirmation => ({
  title: "Force stop this agent?",
  message: "It didn't exit when stopped. Force stop ends its process now; what it was doing is lost. Its conversation is kept and resumes with your next prompt.",
  confirm: "Force stop",
  danger: true,
  onConfirm: () => void store.forceStopAgent(topic),
});

/** Asks before restarting an agent that works or waits on a question: its current turn stops. */
export const forceRestartConfirmation = (topic: string, change: RestartChange = {}): Confirmation => ({
  title: restartQuestion(chat.displayName(store.state, topic), change),
  message: change.headless === undefined ? forceRestartPrompt() : forceSwitchPrompt(change.headless),
  confirm: change.headless === undefined ? "Restart" : change.headless ? "Go on headless" : "Go on in a terminal",
  danger: true,
  onConfirm: () => void store.restartAgent(topic, true, change),
});

/**
 * Restarts a chat's agent on the harness build a launch starts now, with what
 * `change` names: headless or a terminal, another login; refused as busy,
 * it asks through `onConfirm` and, confirmed, restarts it anyway.
 */
export async function restartAgent(topic: string, onConfirm: (c: Confirmation) => void, change?: RestartChange): Promise<void> {
  const outcome = await store.restartAgent(topic, false, change);
  if (outcome.kind === "failed" && restartOffersForce(outcome.message)) onConfirm(forceRestartConfirmation(topic, change));
}

/** "Claude 2.1.330 · update available" while a chat's agent runs an older build of its harness. */
export function useUpdateLabel(topic: Topic | undefined): string | undefined {
  const build = topic?.staleBuild;
  const historyProvider = useApp((s) => (build && topic && !topic.provider ? s.history?.find((e) => e.topic === topic.id)?.provider : undefined));
  if (!build) return undefined;
  const provider = topic?.provider ?? historyProvider;
  return provider ? updateLabel(providerName(provider), build.running) : "Update available";
}

/** A chat's Stop control now, as the kit words it from `stoppingMs`; drawn again each time its label changes. */
export function useStopControl(stoppingMs: number | undefined): StopControl {
  const [, redraw] = useState(0);
  const control = stopControl(stoppingMs);
  useEffect(() => {
    if (control.redrawInMs === undefined) return;
    const timer = setTimeout(() => redraw((n) => n + 1), control.redrawInMs);
    return () => clearTimeout(timer);
  });
  return control;
}

/**
 * The Stop item as its control is now: `stop` itself; while stopping, a disabled item
 * with its time; past that, Force stop, which asks first.
 */
export function stopItem(topic: string, control: StopControl, stop: MenuItem, forcing: boolean, onConfirm: (c: Confirmation) => void): MenuItem {
  if (control.phase === "stop") return stop;
  if (control.phase === "stopping") return { label: control.label, icon: <StopCircle size={15} />, disabled: true };
  return { label: control.label, icon: <OctagonX size={15} />, danger: true, disabled: forcing, onSelect: () => onConfirm(forceStopConfirmation(topic)) };
}

/** Asks once, where Delete was chosen, then deletes: no chat opens, nothing is sent into one. */
export const deleteConfirmation = (targets: DeleteTarget[]): Confirmation => {
  const words = deletionWords(targets.map((t) => t.title));
  // A group alone takes no conversation of an agent with it.
  const group = targets.length === 1 && targets[0].topic && store.state.topics[targets[0].topic]?.groupChat;
  return { title: words.question, message: group ? GROUP_WORDS.deleting : words.message, confirm: "Delete", danger: true, onConfirm: () => void store.deleteAgents(targets) };
};

/** A chat as a deletion's target. */
export const chatTarget = (topic: string): DeleteTarget => ({ topic, title: chat.displayName(store.state, topic) });

/** Takes the reader out of a group another keeps. */
export const leaveConfirmation = (topic: string): Confirmation => ({
  title: `Leave ${chat.displayName(store.state, topic)}?`,
  message: GROUP_WORDS.leaving,
  confirm: "Leave",
  danger: true,
  onConfirm: () => void store.changeGroup("group_leave", { topic }),
});

export const renameConfirmation = (topic: string): Confirmation => {
  const group = !!store.state.topics[topic]?.groupChat;
  return {
    title: group ? "Rename group" : "Rename agent",
    message: group ? "Every app shows this name." : "Every app shows this name. Leave it empty for the agent's own title.",
    confirm: "Save",
    field: { label: "Name", value: chat.displayName(store.state, topic), needed: group },
    onConfirm: (name) => store.renameAgent(topic, name),
  };
};

/** Ends a manager's team; its members keep running on their own. */
export const stopManagingConfirmation = (topic: Topic): Confirmation => {
  const name = chat.displayName(store.state, topic.id);
  const size = teamSize(store.state, topic.id);
  return {
    title: `Stop managing ${name}'s team?`,
    message: `${size ? `${count(size, "agent")} leave the team and keep running on their own.` : "Its team is empty."} ${name} is told.`,
    confirm: "Stop managing",
    onConfirm: () => void store.releaseAgents([topic.id]),
  };
};

/** Takes the chosen members out of their teams, and dissolves the teams of the chosen managers once confirmed. */
export function removeFromManager(chosen: string[], onConfirm: (c: Confirmation) => void) {
  const { members, managers } = inTeams(store.state, chosen);
  const topics = [...new Set([...members, ...managers].map((t) => t.id))];
  const release = async () => {
    if ((await store.releaseAgents(topics)).kind === "done") store.endSelecting();
  };
  if (!managers.length) return void release();
  const name = (id: string) => chat.displayName(store.state, id);
  onConfirm({
    title: managers.length === 1 ? `Stop managing ${name(managers[0].id)}'s team?` : `Stop managing ${managers.length} teams?`,
    items: [
      ...managers.map((m) => `${name(m.id)}: ${count(teamSize(store.state, m.id), "agent")}`),
      ...members
        .filter((m) => !managersOf(store.state, m.id).every((id) => managers.some((x) => x.id === id)))
        .map((m) => `${name(m.id)} leaves ${managersOf(store.state, m.id).map(name).join(", ")}${m.manager ? " and keeps its own team" : ""}`),
    ],
    message: [
      managers.length === 1 ? `Its members keep running, each on its own. Vendetta tells ${name(managers[0].id)}.` : "Their members keep running, each on its own. Vendetta tells the managers.",
      ...(members.length === 1 ? ["The chosen member leaves every team it is in, keeping any of its own."] : members.length > 1 ? ["The chosen members leave every team they are in, keeping any of their own."] : []),
    ].join(" "),
    confirm: "Stop managing",
    onConfirm: () => void release(),
  });
}

export const resumeConfirmation = (entry: HistoryEntry): Confirmation => ({
  title: `Resume ${entry.title}?`,
  message: resumeNote(entry.shared ? "app" : store.launchPlace(entry.project), entry.project),
  confirm: "Resume",
  onConfirm: () => store.resumeAgent(entry),
});


/** How many swipe actions a phone's row holds and still lets a full swipe run the first. */
const SWIPE_FITS = 4;

/** A swipe action's icon, bigger than a menu's. */
const SWIPE_ICONS: Partial<Record<ChatAction, ReactNode>> = {
  read: <MailOpen size={18} />,
  delete: <Trash2 size={18} />,
  leaveGroup: <LogOut size={18} />,
  takeBack: <Undo2 size={18} />,
  stop: <StopCircle size={18} />,
  pause: <StopCircle size={18} />,
  pin: <Pin size={18} />,
  unpin: <PinOff size={18} />,
  voiceNote: <Mic size={18} />,
  ...lifecycleIcons,
};

/**
 * A chat's actions wherever it is listed: a voice note button, the actions
 * menu (also on a right-click or a held press), and the note being recorded,
 * all as its row in the chat list offers them.
 */
/**
 * A chat's actions menu and what it opens. With `open`, it is its window's on
 * the board: Open chat and a voice note first, then Interrupt and the rest.
 */
export function useChatActions(topic: Topic, title: string, onConfirm: (c: Confirmation) => void, { interrupt = false, open, under }: { interrupt?: boolean; open?: () => void; under?: string } = {}) {
  const unreadCount = useApp((s) => chat.unread(s.state, topic.id));
  const stopping = useApp((s) => s.stopping.has(topic.id));
  const forcing = useApp((s) => s.forceStopping.has(topic.id));
  const restarting = useApp((s) => s.restarting.has(topic.id));
  const control = useStopControl(topic.stoppingMs);
  const interrupting = useApp((s) => s.interrupting.has(topic.id));
  const muting = useApp((s) => s.muting.has(topic.id));
  const teamUpdating = useApp((s) => s.teamUpdating.has(topic.id));
  const pinned = useApp((s) => s.state.pinned.agents.includes(topic.id));
  const deleting = useApp((s) => s.deleting.has(topic.id));
  const keeping = useApp((s) => s.keeping.has(topic.id));
  const ephemeraling = useApp((s) => s.ephemeraling.has(topic.id));
  const starting = useApp((s) => !!topic.declared && s.fileBusy.has(`${fileKey(topic.declared)} agent:${topic.declared.id}`));
  const menu = useMenu();
  const openHere = useApp((s) => s.route.kind === "topic" && s.route.topic === topic.id);
  const readKeys = useHint("markRead");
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
  /** Picking a time to snooze until. */
  const [snoozing, setSnoozing] = useState(false);
  const closeSnoozing = useCallback(() => setSnoozing(false), []);
  const leaving = useMemo(() => chatLeaving(topic, under), [topic, under]);
  const leavingName = useApp((s) => (leaving ? s.state.topics[leaving]?.title ?? "" : ""));
  const icons: Partial<Record<ChatAction, ReactNode>> = {
    open: <MessageSquareText size={15} />,
    voiceNote: <Mic size={15} />,
    interrupt: <Hand size={15} />,
    read: <MailOpen size={15} />,
    ...lifecycleIcons,
    pin: <Pin size={15} />,
    unpin: <PinOff size={15} />,
    mute: <BellOff size={15} />,
    unmute: <Bell size={15} />,
    teamUpdatesOn: <BellRing size={15} />,
    teamUpdatesOff: <BellMinus size={15} />,
    keep: <Bookmark size={15} />,
    unkeep: <BookmarkOff size={15} />,
    ephemeral: <Flame size={15} />,
    notEphemeral: <Lasting size={15} />,
    usage: <Gauge size={15} />,
    terminal: <SquareTerminal size={15} />,
    voiceMode: <AudioLines size={15} />,
    rename: <Pencil size={15} />,
    picture: <ImageIcon size={15} />,
    removeFromManager: <UserRoundMinus size={15} />,
    managers: <UsersRound size={15} />,
    teamChoices: <SlidersHorizontal size={15} />,
    stopManaging: <UsersRound size={15} />,
    start: <Play size={15} />,
    retry: <RefreshCw size={15} />,
    restart: <RefreshCw size={15} />,
    goHeadless: <Cloud size={15} />,
    goTerminal: <SquareTerminal size={15} />,
    pause: <StopCircle size={15} />,
    stop: <StopCircle size={15} />,
    delete: <Trash2 size={15} />,
    leaveGroup: <LogOut size={15} />,
    takeBack: <Undo2 size={15} />,
  };
  const run = (action: ChatAction) => {
    switch (action) {
      case "open":
        return open?.();
      case "voiceNote":
        return setRecording(true);
      case "interrupt":
        return void store.interruptAgent(topic.id);
      case "pin":
      case "unpin":
        return void store.pinAgent(topic.id, action === "pin");
      case "mute":
      case "unmute":
        return void store.muteAgent(topic.id, action === "mute");
      case "teamUpdatesOn":
      case "teamUpdatesOff":
        return void store.setTeamUpdates(topic.id, action === "teamUpdatesOn");
      case "keep":
      case "unkeep":
        return void store.keepAgent({ topic: topic.id }, action === "keep");
      // Ephemeral and kept exclude each other: Vendetta clears the other.
      case "ephemeral":
      case "notEphemeral":
        return void store.ephemeralAgent({ topic: topic.id }, action === "ephemeral");
      case "read":
        return store.markReadAll({ chats: [topic.id] });
      case "unsnooze":
      case "settle":
      case "unsettle":
        return runLifecycle(action, topic.id);
      case "snooze":
        return setSnoozing(true);
      case "usage":
        return setUsage(true);
      case "terminal":
        return store.inspect(topic.id);
      case "voiceMode":
        return store.startVoiceMode(topic.id);
      case "rename":
        return onConfirm(renameConfirmation(topic.id));
      case "picture":
        return setPicture(true);
      case "managers":
        return store.editManagers(topic.id);
      case "removeFromManager":
        return void store.releaseAgents([topic.id], leaving);
      case "teamChoices":
        return setTeamChoices(true);
      case "stopManaging":
        return onConfirm(stopManagingConfirmation(topic));
      case "start":
        return topic.declared && void store.startDeclared(topic.declared, topic.declared.id, title);
      case "retry":
        return void store.retryStart(topic.id);
      case "restart":
        return void restartAgent(topic.id, onConfirm);
      case "goHeadless":
        return void restartAgent(topic.id, onConfirm, { headless: true });
      case "goTerminal":
        return void restartAgent(topic.id, onConfirm, { headless: false });
      case "stop":
      case "pause":
        return onConfirm(stopConfirmation(topic));
      case "delete":
        return onConfirm(deleteConfirmation([chatTarget(topic.id)]));
      case "leaveGroup":
        return onConfirm(leaveConfirmation(topic.id));
      case "takeBack":
        return void store.takeBackDeletion(topic.id);
    }
  };
  const item = ({ action, title: label, destructive, enabled, badge }: ChatMenuItem): MenuItem => {
    const shown: MenuItem = { label, icon: icons[action], danger: destructive, disabled: !enabled, badge: badge ?? undefined, onSelect: () => run(action) };
    // The keys mark the open chat read: the hint shows only in its own menu.
    if (action === "read" && openHere) return { ...shown, hint: readKeys };
    if (action === "snooze") return snoozeItem(topic.id, label, () => setSnoozing(true));
    if (action === "stop" || action === "pause") return stopItem(topic.id, control, shown, forcing, onConfirm);
    return shown;
  };
  const away = useApp((s) => outOfReach(topic, s.endpoints));
  const hostAway = useApp((s) => !!unreachableWorker(topic, s.endpoints));
  const restartHeadless = useApp((s) => s.state.restartHeadless);
  useApp((s) => s.harnesses);
  const takingBack = useApp((s) => s.takingBack.has(topic.id));
  const pluginItems = useChatMenuItems(topic.id, topic.state !== "exited");
  const leads = useApp((s) => memberTags(s.state, topic.id, under).map((t) => `${t.id}\t${t.name}`).join("\n"));
  const pending: ChatAction[] = [
    ...(interrupting ? (["interrupt"] as const) : []),
    ...(muting ? (["mute"] as const) : []),
    ...(teamUpdating ? (["teamUpdates"] as const) : []),
    ...(keeping ? (["keep"] as const) : []),
    ...(ephemeraling ? (["ephemeral"] as const) : []),
    ...(starting ? (["start"] as const) : []),
    ...(restarting ? (["restart"] as const) : []),
    ...(stopping ? (["stop"] as const) : []),
    ...(deleting ? (["delete"] as const) : []),
    ...(takingBack ? (["takeBack"] as const) : []),
  ];
  const hasOpen = !!open;
  const controlPhase = control.phase;
  const controlLabel = control.label;
  const launchOptions = useApp((s) => s.launchOptions);
  const ownName = useOwnName();
  const harnessHeadless = !!topic.headless || canHeadlessOn(launchOptions, topic.worker?.name, ownName, topic.provider);
  const context = { window: !!open, interrupt, voice: voiceOn, voiceMode: voiceOn, unreachable: away, hostAway, pinned, under, pending, harnessHeadless, restartHeadless };
  // Built only when they open: the menu on a click, a right-click or a held press; the swipes when a swipe starts.
  const items = (): MenuItem[] => {
    const unread = unreadCount > 0 || (topic.manager && store.hasUnread({ chats: [topic.id] }));
    const sections = chatMenu(topic, { ...context, unread }, leaving && leavingName ? { [leaving]: leavingName } : {});
    const actions = sections.flatMap((section, i) => [...(i ? [separator] : []), ...section.map(item)]);
    // Read-only, its agent out of reach: the kit's menu alone, nothing a plugin or a team adds.
    return away ? actions : withPluginItems(withManagerItems(actions, leads), pluginItems);
  };
  // Called when a swipe action is chosen, as the row is now: kept apart from what the swipes show.
  const now = useRef({ run, onConfirm, openAt: menu.openAt });
  now.current = { run, onConfirm, openAt: menu.openAt };
  const pendingKey = pending.join(" ");
  // A finger's swipe on its row, as the iOS chat list, as the kit lists them: Read to the right; Delete, Stop, Pin, and Voice note to the left.
  // A new builder only when what the swipes show changes: an open row builds them again only then.
  const swipes = useCallback((): SwipeSet => {
    const confirm = (c: Confirmation) => now.current.onConfirm(c);
    const swipe = ({ action, title: label, destructive }: ChatMenuItem): SwipeAction => {
      const icon = SWIPE_ICONS[action];
      switch (action) {
        case "read":
          return { label, icon, onSelect: () => store.markReadAll({ chats: [topic.id] }) };
        case "stop":
        case "pause":
          if (controlPhase === "stopping") return { label: controlLabel, icon, onSelect: () => {} };
          if (controlPhase !== "stop") return { label: controlLabel, icon: <OctagonX size={18} />, tone: "danger", onSelect: () => !forcing && confirm(forceStopConfirmation(topic.id)) };
          return { label, icon, onSelect: () => !stopping && confirm(stopConfirmation(topic)) };
        case "delete":
          return { label, icon, tone: destructive ? "danger" : undefined, onSelect: () => !deleting && confirm(deleteConfirmation([chatTarget(topic.id)])) };
        default:
          return { label, icon, onSelect: () => now.current.run(action) };
      }
    };
    // Read on a swipe marks only this chat read: its own unread decides it, not its team's.
    const context = { window: hasOpen, interrupt, voice: voiceOn && !!allows(topic.shared, "send"), voiceMode: voiceOn, unreachable: away, hostAway, pinned, under, pending: pendingKey ? (pendingKey.split(" ") as ChatAction[]) : [], unread: unreadCount > 0 };
    const [leading, trailing] = chatMenu(topic, context, {}, "swipes");
    // The kit orders them so a full swipe still deletes; what does not fit a phone's row folds into More.
    const shown = trailing.length > SWIPE_FITS ? trailing.slice(0, SWIPE_FITS - 1).map(swipe) : trailing.map(swipe);
    const more: SwipeAction = { label: "More", icon: <MoreHorizontal size={18} />, onSelect: (at) => now.current.openAt(at ?? { x: window.innerWidth / 2, y: window.innerHeight / 2 }) };
    return { leading: leading.map(swipe), trailing: trailing.length > SWIPE_FITS ? [...shown, more] : shown };
  }, [topic, controlPhase, controlLabel, forcing, stopping, deleting, hasOpen, interrupt, voiceOn, away, hostAway, pinned, under, pendingKey, unreadCount]);
  return {
    swipes,
    items,
    dialogs: (
      <>
        {recording && <QuickVoiceNote topic={topic.id} title={title} onClose={closeRecording} />}
        {picture && <ChatPictureDialog topic={topic.id} onClose={closePicture} />}
        {usage && <UsageDialog topic={topic.id} onClose={closeUsage} />}
        {teamChoices && <TeamChoicesDialog topic={topic.id} onClose={closeTeamChoices} />}
        {snoozing && <SnoozeDialog topic={topic.id} onClose={closeSnoozing} />}
      </>
    ),
    onContextMenu: menu.fromContext,
    /** Opens the menu on a press held on the row. */
    onPointerDown: menu.fromHold,
    /** Opens the menu at a point on screen. */
    openAt: menu.openAt,
    voice: (className: string) =>
      voiceOn && !topic.start && !topic.ended && !away && (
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
        {menu.at && <Menu items={items()} at={menu.at} onClose={menu.close} head={{ name: title }} side={<ChatPreview topic={topic.id} />} />}
        {recording && <QuickVoiceNote topic={topic.id} title={title} onClose={closeRecording} />}
        {picture && <ChatPictureDialog topic={topic.id} onClose={closePicture} />}
        {usage && <UsageDialog topic={topic.id} onClose={closeUsage} />}
        {teamChoices && <TeamChoicesDialog topic={topic.id} onClose={closeTeamChoices} />}
        {snoozing && <SnoozeDialog topic={topic.id} onClose={closeSnoozing} />}
      </>
    ),
  };
}

/**
 * A member's Open manager items, at the end of the menu's first group or after item
 * `at`: one manager's, or each of several by name. `leads` is the managers its tag
 * names, a line each, id and name.
 */
export function withManagerItems(items: MenuItem[], leads: string, after?: number): MenuItem[] {
  if (!leads) return items;
  const tags = leads.split("\n").map((line) => line.split("\t") as [string, string]);
  const opens = tags.map(([id, name]): MenuItem => ({ label: tags.length === 1 ? "Open manager" : `Open ${name}`, icon: <UsersRound size={15} />, onSelect: () => store.show({ kind: "topic", topic: id }) }));
  const at = after ?? items.indexOf(separator);
  return at < 0 ? [...items, separator, ...opens] : [...items.slice(0, at), ...opens, ...items.slice(at)];
}
