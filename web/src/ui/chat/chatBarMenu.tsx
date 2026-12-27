// Chat header overflow menu: icons, pending flags, actions, and phone view choices.
import { AudioLines, Bell, BellMinus, BellOff, BellRing, Bookmark, BookmarkOff, Flame, Gauge, Hand, ImageIcon, Images, Infinity as Lasting, MailOpen, Pencil, Pin as PinIcon, PinOff, Play, RefreshCw, RotateCw, Search, SlidersHorizontal, SquareTerminal, StopCircle, Trash2, Undo2, UserPlus, Users, UsersRound } from "lucide-react";
import { type ReactNode, useMemo } from "react";
import { type ChatAction, type ChatMenuItem, chatMenu } from "../../kit/chatMenu";
import { type ChatState } from "../../kit/chatState";
import { type Topic, unreachableWorker } from "../../kit/models";
import { belowButton } from "../../kit/press";
import { type ChatMode, store, useApp } from "../../model/store";
import { type Confirmation, type MenuItem, separator, useMenu } from "../common";
import { chatTarget, deleteConfirmation, renameConfirmation, restartAgent, stopConfirmation, stopItem, useStopControl, useUpdateLabel } from "../chatActions";
import { lifecycleIcons, runLifecycle, snoozeItem } from "../lifecycle";
import { useChatMenuItems } from "../plugin/slots";
import { useShortcut } from "../shortcuts";
import { usePhone } from "../viewport";

const barIcons: Partial<Record<ChatAction, ReactNode>> = {
  interrupt: <Hand size={15} />,
  voiceMode: <AudioLines size={15} />,
  photos: <Images size={15} />,
  refresh: <RotateCw size={15} />,
  search: <Search size={15} />,
  usage: <Gauge size={15} />,
  terminal: <SquareTerminal size={15} />,
  agents: <Users size={15} />,
  pin: <PinIcon size={15} />,
  unpin: <PinOff size={15} />,
  mute: <BellOff size={15} />,
  unmute: <Bell size={15} />,
  teamUpdatesOn: <BellRing size={15} />,
  teamUpdatesOff: <BellMinus size={15} />,
  read: <MailOpen size={15} />,
  ...lifecycleIcons,
  keep: <Bookmark size={15} />,
  unkeep: <BookmarkOff size={15} />,
  ephemeral: <Flame size={15} />,
  notEphemeral: <Lasting size={15} />,
  rename: <Pencil size={15} />,
  managers: <UsersRound size={15} />,
  teamChoices: <SlidersHorizontal size={15} />,
  newInTeam: <UserPlus size={15} />,
  picture: <ImageIcon size={15} />,
  start: <Play size={15} />,
  restart: <RefreshCw size={15} />,
  pause: <StopCircle size={15} />,
  stop: <StopCircle size={15} />,
  delete: <Trash2 size={15} />,
  takeBack: <Undo2 size={15} />,
};

export function useChatBarMenu({
  topic,
  info,
  state,
  name,
  away,
  voiceOn,
  chatMode,
  unreadCount,
  starting,
  interrupting,
  onRefresh,
  onPhotos,
  onSearch,
  onUsage,
  onSnooze,
  onTeamChoices,
  onNewInTeam,
  onPicture,
  onConfirm,
}: {
  topic?: string;
  info?: Topic;
  state: ChatState;
  name: string;
  away: boolean;
  voiceOn: boolean;
  chatMode: ChatMode;
  unreadCount: number;
  starting: boolean;
  interrupting: boolean;
  onRefresh: () => void;
  onPhotos: () => void;
  onSearch: () => void;
  onUsage: () => void;
  onSnooze: () => void;
  onTeamChoices: () => void;
  onNewInTeam: () => void;
  onPicture: () => void;
  onConfirm: (c: Confirmation) => void;
}) {
  const menu = useMenu();
  // Alt+.: this chat's actions, under its More button, ↑↓ and Enter to pick.
  useShortcut(
    "chatActions",
    () => {
      if (menu.open) return menu.close();
      const more = document.querySelector<HTMLElement>(".chat__head button[aria-label^='More']");
      if (!more) return false;
      menu.openAt(belowButton(more.getBoundingClientRect()));
    },
    !!topic,
  );

  const teamUpdatingThis = useApp((s) => !!topic && s.teamUpdating.has(topic));
  const mutingThis = useApp((s) => !!topic && s.muting.has(topic));
  const keepingThis = useApp((s) => !!topic && s.keeping.has(topic));
  const ephemeraling = useApp((s) => !!topic && s.ephemeraling.has(topic));
  const stopRequested = useApp((s) => !!topic && s.stopping.has(topic));
  const forcing = useApp((s) => !!topic && s.forceStopping.has(topic));
  const stopControl = useStopControl(info?.stoppingMs);
  const restarting = useApp((s) => !!topic && s.restarting.has(topic));
  const deletingThis = useApp((s) => !!topic && s.deleting.has(topic));
  const takingBack = useApp((s) => !!topic && s.takingBack.has(topic));
  const hostAway = useApp((s) => !!unreachableWorker(info, s.endpoints));
  const updateLabel = useUpdateLabel(info);
  const pluginItems = useChatMenuItems(topic, info ? info.state !== "exited" : true);
  const agentPinned = useApp((s) => !!topic && s.state.pinned.agents.includes(topic));

  const barRun = (action: ChatAction) => {
    switch (action) {
      case "interrupt":
        return topic && void store.interruptAgent(topic);
      case "voiceMode":
        return store.startVoiceMode(topic);
      case "photos":
        return onPhotos();
      case "refresh":
        return onRefresh();
      case "search":
        return onSearch();
      case "usage":
        return onUsage();
      case "terminal":
        return topic && store.inspect(topic);
      case "agents":
        return store.send("/agents");
    }
    if (!topic) return;
    switch (action) {
      case "pin":
      case "unpin":
        return void store.pinAgent(topic, action === "pin");
      case "mute":
      case "unmute":
        return void store.muteAgent(topic, action === "mute");
      case "teamUpdatesOn":
      case "teamUpdatesOff":
        return void store.setTeamUpdates(topic, action === "teamUpdatesOn");
      case "read":
        return store.markReadAll({ chats: [topic] });
      case "unsnooze":
      case "settle":
      case "unsettle":
        return runLifecycle(action, topic);
      case "snooze":
        return onSnooze();
      case "keep":
      case "unkeep":
        return void store.keepAgent({ topic }, action === "keep");
      // Ephemeral and kept exclude each other: Vendetta clears the other.
      case "ephemeral":
      case "notEphemeral":
        return void store.ephemeralAgent({ topic }, action === "ephemeral");
      case "rename":
        return onConfirm(renameConfirmation(topic));
      case "managers":
        return store.editManagers(topic);
      case "teamChoices":
        return onTeamChoices();
      case "newInTeam":
        return onNewInTeam();
      case "picture":
        return onPicture();
      case "start":
        return info?.declared && void store.startDeclared(info.declared, info.declared.id, name);
      case "restart":
        return void restartAgent(topic, onConfirm);
      case "pause":
        return info && onConfirm(stopConfirmation(info));
      case "stop":
        return onConfirm({
          title: "Stop this agent?",
          message: "The agent process exits; its conversation is kept and resumes with your next prompt or from History.",
          confirm: "Stop agent",
          danger: true,
          onConfirm: () => void store.stopAgent(topic),
        });
      case "delete":
        return onConfirm(deleteConfirmation([chatTarget(topic)]));
      case "takeBack":
        return void store.takeBackDeletion(topic);
    }
  };

  const barPending: ChatAction[] = [
    ...(interrupting ? (["interrupt"] as const) : []),
    ...(mutingThis ? (["mute"] as const) : []),
    ...(teamUpdatingThis ? (["teamUpdates"] as const) : []),
    ...(keepingThis ? (["keep"] as const) : []),
    ...(ephemeraling ? (["ephemeral"] as const) : []),
    ...(starting ? (["start"] as const) : []),
    ...(restarting ? (["restart"] as const) : []),
    ...(stopRequested ? (["stop"] as const) : []),
    ...(deletingThis ? (["delete"] as const) : []),
    ...(takingBack ? (["takeBack"] as const) : []),
  ];
  // A manager's team counts too: asked again only as the chats change.
  const barUnread = useMemo(() => unreadCount > 0 || (!!topic && !!info?.manager && store.hasUnread({ chats: [topic] })), [unreadCount, topic, info?.manager, state]);
  const barPendingKey = barPending.join(" ");
  // Worked out again only when what it reads changes, not on each frame that redraws the chat.
  const barSections = useMemo(
    () => chatMenu(info, { voiceMode: voiceOn, unread: barUnread, unreachable: away, hostAway, pinned: agentPinned, root: !topic, pending: barPendingKey ? (barPendingKey.split(" ") as ChatAction[]) : [] }, {}, "bar"),
    [info, voiceOn, barUnread, away, hostAway, agentPinned, topic, barPendingKey],
  );
  // A waiting update, which leads the menu, is counted on its button.
  const barBadge = barSections.some((section) => section.some((item) => item.badge));
  const barItem = ({ action, title: label, destructive, enabled, badge, checked }: ChatMenuItem): MenuItem[] => {
    if (action === "plugins") return pluginItems;
    if (action === "snooze" && topic) return [snoozeItem(topic, label, onSnooze)];
    const item: MenuItem = { label, icon: barIcons[action], danger: destructive, disabled: !enabled, badge: badge ?? undefined, checked, onSelect: () => barRun(action) };
    if ((action === "stop" || action === "pause") && topic) return [stopItem(topic, stopControl, item, forcing, onConfirm)];
    return [item];
  };
  // On a phone the header has no room for the View switch: its three choices lead the menu.
  const phone = usePhone();
  const viewItems: MenuItem[] =
    phone && topic && !info?.start
      ? [
          ...(["reply", "normal", "all"] as const).map((mode) => ({ label: `View: ${mode[0].toUpperCase()}${mode.slice(1)}`, selected: chatMode === mode, onSelect: () => store.setChatMode(mode) })),
        ]
      : [];
  const barItems = barSections.flatMap((section, i) => [...(i ? [separator] : []), ...section.flatMap(barItem)]);
  const menuItems = [...viewItems, ...(viewItems.length && barItems.length ? [separator] : []), ...barItems];

  return { menu, menuItems, barBadge, updateLabel };
}
