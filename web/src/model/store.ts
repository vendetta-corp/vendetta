// The app's model: one connection, the synchronized chat state, and every
// action the screens take. Components read it through `useApp`.
import { useSyncExternalStore } from "react";
import * as chat from "../kit/chatState";
import { displayName } from "../kit/chatState";
import type * as Wire from "../kit/wire";
import { type Blob as WireBlob, type Choice, type Message, type MessageKind, fromWire, isBlank, isFinal, obj, preview, str } from "../kit/models";
import { type SchedulerStatus, type TimingPreview, parsePreview, parseStatus } from "../kit/schedules";
import {
  type DeletionPlan,
  type HistoryEntry,
  LAUNCH_WAIT,
  type Launch,
  type Pins,
  type ProjectSession,
  RESUME_WAIT,
  type Resuming,
  claimLaunches,
  conversationHash,
  launchedChat,
  launchesSeeing,
  parseDeletionPlan,
  parseHistory,
  parseProjects,
  resumeKey,
  stillResuming,
} from "../kit/support";
import { type PictureChoice, avatarArgs } from "../kit/avatar";
import { type Mention, type MentionRef, agentMention, taskMention } from "../kit/mentions";
import { type Choice as LaunchPick, type LaunchOptions, type LaunchPlace, launchPlace, parseLaunchOptions, parseTeamChoices, teamChoiceArgs } from "../kit/launch";
import { count, selectable, toggleFold } from "../kit/teams";
import { type Overview, parseOverview } from "../kit/overview";
import { type ProjectFile, changedRefusal, parseProjectFiles } from "../kit/projectFiles";
import { type Canvas, type CanvasMode, type CanvasMove, type Point, type View, boardArgs, canvasMode, parseCanvas, sameSizes } from "../kit/canvas";
import { type Screen, parseScreens } from "../kit/screen";
import { type TaskChange, type TaskList, changeArgs } from "../kit/tasks";
import { type AgentInfo, parseAgentInfo } from "../kit/usage";
import { COMMANDS_TTL, type CommandList, parseCommands } from "../kit/commands";
import { type AlertSound, soundFor } from "../kit/alerts";
import * as webPush from "./push";
import { type OpenedPage, linkedPageName, parseOpened, withoutPageLink } from "../kit/pages";
import { type Ref, type Reference, anchored, linkedReference, parseReference, refTopic, replyAnchor, withoutReferenceLink } from "../kit/references";
import { AlertPlayer } from "./alerts";
import { closeMedia } from "./viewer";
import { keptMedia } from "./kept";
import { MediaGrants } from "./media";
import { MarkStore } from "./marks";
import type { VoiceNote } from "./recorder";
import { type Credentials, type LinkState, type NetworkPath, type SendDelivery, Session, pathReconnects } from "./session";
import { Speaker, VoiceMode } from "./speech";
import { BlobCache, base64ToBlob, blobToBase64, credentials, keptVoice, persistStorage, persistence, readLocal, writeLocal } from "./storage";
import { Subtitles } from "./subtitles";
import { type KeptVoice, boundKept } from "../kit/voice";
import { type Shares, type EndedShare, endedShares, endedText, repeatsEnded, type ClaudeLogin, type ContainerProject, type Instance, type Job, type Pairing, type RemovalPlan, parseClaudeLogin, parseContainerProjects, parseInstances, parseMachinesShared, parseJobs, parsePairing, parsePeople, parsePlan, parseShares } from "../kit/sharing";
import { BUSY_RETRY_MS, isRead } from "../kit/retry";
import { type Provider, parseProviders } from "../kit/providers";

const FETCH_PREFIX = "fetch:";
/** Seconds a manager's start may take: Muxscope answers once the manager has taken its brief. */
export const MANAGER_TIMEOUT = 210;

export type Route =
  | { kind: "home" }
  | { kind: "topic"; topic?: string }
  | { kind: "project"; project: string }
  | { kind: "tasks"; project?: string; task?: string }
  | { kind: "schedules"; project?: string }
  | { kind: "schedule"; id: string; project?: string }
  | { kind: "overview" }
  | { kind: "history" }
  | { kind: "settings"; section?: "connections" | "claude-login" }
  | { kind: "people" }
  | { kind: "sharing" }
  | { kind: "items"; provider: string; owner: string };

/** Recolors buttons, links, the owner's bubbles, and highlights; index.html applies it before the first paint too. */
export function applyAccent(choice: string, custom: string) {
  const root = document.documentElement;
  if (choice === "default") delete root.dataset.accent;
  else root.dataset.accent = choice;
  if (choice === "custom") root.style.setProperty("--accent-base", custom);
  else root.style.removeProperty("--accent-base");
}

export function routePath(route: Route): string {
  switch (route.kind) {
    case "home":
      return "";
    case "topic":
      return route.topic ? `topic/${encodeURIComponent(route.topic)}` : "root";
    case "project":
      return `project/${encodeURIComponent(route.project)}`;
    case "tasks":
      if (route.task) return `task/${encodeURIComponent(route.task)}`;
      return route.project ? `tasks/${encodeURIComponent(route.project)}` : "tasks";
    case "schedules":
      return route.project ? `schedules/${encodeURIComponent(route.project)}` : "schedules";
    case "schedule":
      return route.project ? `schedules/${encodeURIComponent(route.project)}/${encodeURIComponent(route.id)}` : `schedule/${encodeURIComponent(route.id)}`;
    case "settings":
      return route.section ?? "settings";
    case "items":
      return `items/${encodeURIComponent(route.provider)}${route.owner ? `/${encodeURIComponent(route.owner)}` : ""}`;
    default:
      return route.kind;
  }
}

/** Routes an app link names: `muxscope://<route>` as iOS takes them, the voice links, and items. */
const LINK_ROUTES = new Set(["topic", "root", "project", "tasks", "task", "schedules", "schedule", "settings", "people", "sharing", "claude-login", "connections", "items", "overview", "voice"]);

/** This client's own address for a `muxscope://` link to one of its screens; nothing for any other link. */
export function appLink(href: string): string | undefined {
  const match = /^muxscope:\/\/([^/?#]+)(\/[^?#]*)?$/i.exec(href.trim());
  if (!match || !LINK_ROUTES.has(match[1].toLowerCase())) return undefined;
  return `#/${match[1].toLowerCase()}${match[2] ?? ""}`;
}

export function parseRoute(hash: string): Route {
  const [head, ...rest] = hash.replace(/^#\/?/, "").split("/");
  const tail = decodeURIComponent(rest.join("/"));
  switch (head) {
    case "topic":
      return tail ? { kind: "topic", topic: tail } : { kind: "home" };
    case "root":
      return { kind: "topic" };
    case "project":
      return rest[0] ? { kind: "project", project: decodeURIComponent(rest[0]) } : { kind: "home" };
    case "schedules": {
      // `schedules/<project>[/<id>]`: one project's schedules, and one of them open.
      const [project, id] = rest.map(decodeURIComponent);
      if (!project) return { kind: "schedules" };
      return id ? { kind: "schedule", id, project } : { kind: "schedules", project };
    }
    case "tasks":
      return rest[0] ? { kind: "tasks", project: decodeURIComponent(rest[0]) } : { kind: "tasks" };
    case "task":
      // One task's editor over the whole list, as the overview opens it.
      return tail ? { kind: "tasks", task: tail } : { kind: "tasks" };
    case "overview":
    case "history":
    case "people":
    case "sharing":
      return { kind: head };
    case "settings":
      return { kind: "settings" };
    case "connections":
    case "claude-login":
      return { kind: "settings", section: head };
    case "items":
      // A provider's rows: one's own (from Connections), or a person's or the admin's machines' (from People).
      return rest[0] ? { kind: "items", provider: decodeURIComponent(rest[0]), owner: rest[1] ? decodeURIComponent(rest[1]) : "" } : { kind: "settings", section: "connections" };
    case "schedule":
      return tail ? { kind: "schedule", id: tail } : { kind: "schedules" };
    default:
      return { kind: "home" };
  }
}

/** An attachment prepared for upload. */
export interface Outgoing {
  kind: "photo" | "voice" | "document";
  mime: string;
  data: Blob;
  fileName?: string;
  duration?: number;
}

/** The page a message is sent from: its blob, and its title for the chat. */
export interface PageOrigin {
  blob: string;
  title: string;
}

/** A narration's piece of audio, base64, with the server's estimate of the whole reading's seconds. */
type NarrationPart = { index: number; mime: string; data: string; length?: number };

export type RequestOutcome = { kind: "done"; value: unknown } | { kind: "failed"; message: string; reason?: Wire.Refusal; busy?: boolean } | { kind: "uncertain"; message: string };

export interface Toast {
  id: number;
  text: string;
  error: boolean;
  /** Done, but with something the owner should know, such as a manager that was not told. */
  warning?: true;
}

/** A chat's slash commands: the last list and when it came, and whether one is on its way. */
export interface ChatCommands {
  list?: CommandList;
  at?: number;
  loading: boolean;
}

/** A read-only router command whose reply the app shows in a sheet, never the chat. */
export interface Inspection {
  token: number;
  kind: "status" | "terminal";
  topic?: string;
  clientId: string;
  /** The server ID of the command; its reply follows it. */
  command?: number;
  reply?: Message;
  failed?: string;
}

export const TERMINAL_PREFIX = "Terminal snapshot";

/** Seconds hidden after which a page coming back replaces its link instead of checking it. */
const FOREGROUND_RECONNECT = 5;

/** `navigator.connection`, where the browser has it (Chromium). */
function networkInformation(): (EventTarget & { type?: string }) | undefined {
  return typeof navigator === "undefined" ? undefined : (navigator as { connection?: EventTarget & { type?: string } }).connection;
}

/** The network now: online or not, and the kind of link as the browser says it. */
function currentPath(): NetworkPath {
  const connection = networkInformation();
  return { online: typeof navigator === "undefined" || navigator.onLine !== false, via: connection?.type ?? "" };
}

/** A send whose connection dropped before Muxscope confirmed it: shown failed, to send again by hand. */
export const UNCONFIRMED = "Not confirmed";
/** Seconds a dropped connection's sends wait for the next one to say whether Muxscope has them. */
const UNCONFIRMED_WAIT = 10;

type Listener = () => void;

/** An agent's alert shown over a screen that hides its chat: the message, its chat's name, and its sound. */
export interface AlertNotice {
  id: number;
  message: Message;
  chat: string;
  sound: AlertSound;
}

/** Pages shown full screen over a chat, which hide it as another screen does. */
function pagesOpen(): Element[] {
  return typeof document.querySelectorAll === "function" ? [...document.querySelectorAll("dialog.dialog--page[open]")] : [];
}

/** How long the alert banner shows, as iOS shows it. */
export const ALERT_NOTICE_MS = 8000;

let toastSeq = 0;
let inspectionSeq = 0;
let focusSeq = 0;

/** What a reference asked a chat to show: one reply, by its anchor, or else the chat's end. */
export interface Focus {
  token: number;
  topic: string;
  anchor?: string;
}

/** The choices for how many chats a project lists before "See all"; 0 lists them all. */
export const PROJECT_LIMITS = [1, 2, 3, 5, 8, 10, 15, 20, 0];

export class AppStore {
  state: chat.ChatState = chat.emptyState();
  link: LinkState = { kind: "idle" };
  server?: string;
  hasCredentials = false;
  loaded = false;
  route: Route = parseRoute(location.hash);
  toast?: Toast;
  /** An agent's alert over a screen that hides its chat, for 8 s or until tapped or swiped away. */
  alertNotice?: AlertNotice;
  tasks?: TaskList;
  tasksLoading = false;
  schedules?: SchedulerStatus;
  schedulesError?: string;
  schedulesLoading = false;
  projects?: ProjectSession[];
  projectsError?: string;
  projectsLoading = false;
  /** What a new agent can start with, read once a connection needs it. */
  launchOptions?: LaunchOptions;
  private launchOptionsPending: Promise<void> | undefined;
  history?: HistoryEntry[];
  historyError?: string;
  historyLoading = false;
  overview?: Overview;
  overviewError?: string;
  /** Every project's muxscope.toml, as the server last listed or pushed them. */
  projectFiles?: ProjectFile[];
  /** Project file actions waiting on Muxscope, by `folder` or `folder agent:id`. */
  fileBusy: ReadonlySet<string> = new Set();
  private overviewPending = false;
  /** The board as the server last laid it out. */
  canvas?: Canvas;
  canvasError?: string;
  /** Windows moved here that a reread has not shown yet, by key: drawn where they were dropped. */
  canvasMoves: ReadonlyMap<string, Point> = new Map();
  /** Whether the canvas windows show their chats or their terminals; this browser's choice. */
  canvasMode: CanvasMode = canvasMode(readLocal("canvasMode", "chat"));
  /** Where the board was and which window was selected when it last showed, so coming back from a chat finds it as it was. */
  canvasView?: View;
  canvasSelected?: string;
  /** The rows this client draws Chat view windows at, by key, sent with every read and move. */
  canvasSizes: ReadonlyMap<string, number> = new Map();
  /** The rows the board in hand was read with, so a board just opened can tell it is laid out with its chats' heights. */
  canvasReadWith?: ReadonlyMap<string, number>;
  /** Whether the canvas shows every recent ended conversation too; this browser's choice. */
  canvasExited: boolean = readLocal<unknown>("canvasExited", false) === true;
  private canvasRead?: Promise<void>;
  private canvasStale = false;
  /** Chats of just-resumed conversations, empty until their history arrives. */
  awaitingHistory = new Set<string>();
  /** Conversations resumed here, by key: they read as starting until the server shows them live. */
  resuming: ReadonlyMap<string, Resuming> = new Map();
  /** Agents started here whose chats have not appeared yet. */
  launches: Launch[] = [];
  /** The agents chosen on the chat list while selecting, in the order chosen; none while not selecting. */
  selection?: readonly string[];
  /** Chats whose new names Muxscope has not confirmed yet. */
  renaming: ReadonlySet<string> = new Set();
  /** Chats whose agents are being stopped, until Muxscope answers. */
  stopping: ReadonlySet<string> = new Set();
  /** Chats whose agents' turns are being interrupted, until Muxscope answers. */
  interrupting: ReadonlySet<string> = new Set();
  /**
   * Chats whose turn this device interrupted, with the newest message then: the
   * server adds nothing for an interrupt, so the chat marks it here until a newer message.
   */
  interrupted: ReadonlyMap<string, string> = new Map();
  /** Chats whose agents are being muted or unmuted, until Muxscope answers. */
  muting: ReadonlySet<string> = new Set();
  /** Chats, or history entries without one by conversation key, being kept or no longer, until Muxscope answers. */
  keeping: ReadonlySet<string> = new Set();
  /** Exited conversations whose deletion is being planned or carried out, by the key `resumeKey` gives. */
  deleting: ReadonlyMap<string, "planning" | "deleting"> = new Map();
  pairingError?: string;
  inspection?: Inspection;
  voiceMode?: VoiceMode;
  readonly speaker = new Speaker();
  readonly blobs = new BlobCache();
  /** Streaming URLs for videos and audio files, one per blob, reused until near expiry. */
  readonly media = new MediaGrants({
    ask: (blob) => this.request({ type: "media", blob }, 20),
    endpoint: () => this.server,
    epoch: () => this.state.epoch,
    online: () => this.isOnline,
  });
  /** The owner's mark drafts and marked sends, kept until accepted. */
  readonly marks: MarkStore = new MarkStore(this);
  /** Videos' subtitle tracks and the caption chosen over each. */
  readonly subtitles = new Subtitles(async (id, fresh) => {
    const grant = await this.media.grant(id, fresh);
    if (grant.kind !== "url") return undefined;
    const response = await fetch(grant.url);
    if (response.ok) return await response.text();
    this.media.drop(id);
    return undefined;
  });
  drafts: Record<string, string> = readLocal("drafts", {});
  collapsed: string[] = readLocal("collapsed", []);
  collapsedProjects: string[] = readLocal("collapsedProjects", []);
  /** Managers whose teams are folded beneath them on this device, by chat. */
  foldedTeams: string[] = readLocal("foldedTeams", []);
  /** Project files' sections the owner folded (true) or unfolded (false), by folder, on this device. */
  foldedFiles: Record<string, boolean> = readLocal("foldedFiles", {});
  /** Chats of exited agents show in the list too; searching always finds them. */
  showExited: boolean = readLocal("showExited", false);
  /** What agents write between a prompt and the final reply folds into one row, in every chat. */
  foldResponses: boolean = readLocal("foldResponses", false);
  /** The agent's thinking shows in chats, styled apart; this device's choice. */
  showThinking: boolean = readLocal("showThinking", true);
  /**
   * Simple mode, this device's own and the default: chats by project, a project and a
   * first message for a new agent, and none of models, managers, history, the overview,
   * tasks, or schedules. Advanced shows everything.
   */
  simple: boolean = readLocal("simple", true);
  /** A running agent's tool calls in flight show in its chat's working line; this device's choice. */
  showCurrentTools: boolean = readLocal("showCurrentTools", true);
  /** Chats a project lists before "See all"; 0 lists them all. */
  projectLimit: number = readLocal("projectLimit", 5);
  pins: Pins = readLocal("pins", { projects: [], chats: [] });
  notificationsEnabled: boolean = readLocal("notifications", false);
  /** Web Push is on for this browser: pushes reach it with no tab open. */
  pushEnabled: boolean = readLocal("webPush", false);
  /** Why turning Web Push on did not work, as Settings says it. */
  pushProblem?: string;
  /** Agents' alerts sound as they arrive, even with notifications off; this browser's choice. */
  alertSounds: boolean = readLocal("alertSounds", true);
  readonly alerts = new AlertPlayer();
  /** The page a `?page=<name>` link opened, full size over whatever shows. */
  linkedPage?: OpenedPage;
  /** A page the address names, opened once connected, even after pairing. */
  private pageLink = linkedPageName(location.search);
  /** A chat or reply the address names with `?conversation=…&reply=…`, opened once paired. */
  private referenceLink = linkedReference(location.search);
  /** The reply a reference asked the open chat to show; the chat takes it once. */
  focus?: Focus;
  private openingLink = false;
  appearance: "system" | "light" | "dark" = readLocal("appearance", "system");
  /** Every person's instance, as the admin's People screen last read them. */
  instances?: Instance[];
  /** What the admin picks for their own container projects, with `instances`. */
  machinesShared?: Provider;
  instancesError?: string;
  /** Container projects by person (`""` for this one's own), as last listed. */
  containers: Readonly<Record<string, ContainerProject[]>> = {};
  containersError?: string;
  /** The Claude login's status, as Settings last read it. */
  claudeLogin?: ClaudeLogin;
  claudeLoginError?: string;
  /** Sharing and people requests waiting on Muxscope, by a key naming what they act on. */
  sharingBusy: ReadonlySet<string> = new Set();
  /** Provider calls waiting on Muxscope, as `provider:action`. */
  providerBusy: ReadonlySet<string> = new Set();
  /** This connection asked for the providers list since the layer was offered. */
  private providersAsked = false;
  /** Why the providers could not be read, while none are known. */
  providersError: string | undefined;

  /** Each chat's slash commands for the composer's suggestions, by topic; a new connection drops them. */
  commands: ReadonlyMap<string, ChatCommands> = new Map();
  /** Bumped on every change so `useApp` selectors re-run. */
  version = 0;

  private listeners = new Set<Listener>();
  private session?: Session;
  private saveTimer?: ReturnType<typeof setTimeout>;
  private requests = new Map<string, { resolve: (o: RequestOutcome) => void; timer: ReturnType<typeof setTimeout>; part?: (part: NarrationPart) => void }>();
  /** Pages' sends waiting for Muxscope to take them, by client ID. */
  private pageSends = new Map<string, { resolve: (o: RequestOutcome) => void; timer: ReturnType<typeof setTimeout> }>();
  private blobWaiters = new Map<string, ((url: string | undefined) => void)[]>();
  private localUploads = new Map<string, Outgoing[]>();
  /** The owner's voice notes kept in this browser until Muxscope accepts them, the newest 20 within 7 days. */
  private kept: KeptVoice[] = [];
  /** Kept notes are read from storage; until then nothing is written over them. */
  private keptReady = false;
  /** The voice limit last saved, so it is written only when it changes. */
  private voiceLimit = readLocal<number | undefined>("voiceMaxSeconds", undefined);
  /** Sends handed to the connection that Muxscope has not confirmed or refused yet, by client ID. */
  private inFlight = new Set<string>();
  /** Sends whose connection dropped before Muxscope answered: once the next one's missed events are in, those still unconfirmed read as failed. */
  private unconfirmed = new Set<string>();
  private unconfirmedTimer?: ReturnType<typeof setTimeout>;
  /** The seq a resumed connection's missed events reach. */
  private replayTo?: number;
  /** Failed messages being sent again, so a second click does not send them twice. */
  private retrying = new Set<string>();
  /** Callers waiting for the full state a refresh asked for. */
  private refreshing: ((ok: boolean) => void)[] = [];
  private refreshes = 0;
  private suppressed = new Set<string>();
  private shown?: { state: chat.ChatState; resuming: ReadonlyMap<string, Resuming>; view: chat.ChatState };
  private historyRecheck?: ReturnType<typeof setTimeout>;
  private foreground = document.visibilityState === "visible" && document.hasFocus();
  /** Bumped when the commands are dropped, so a list asked for before is not kept. */
  private commandsGeneration = 0;

  constructor() {
    webPush.onOpen((topic) => {
      window.focus();
      this.show({ kind: "topic", topic });
    });
    this.speaker.onChange = () => this.changed();
    this.alerts.listen();
    this.speaker.narrate = (text, part) => this.narrate(text, part);
    const stored = credentials.load();
    if (stored) {
      this.server = stored.server;
      this.hasCredentials = true;
    }
    void keptVoice.load().then((saved) => {
      const known = new Set(this.kept.map((k) => k.clientId));
      this.kept = [...saved.filter((k) => !known.has(k.clientId)), ...this.kept];
      this.keptReady = true;
      this.saveKept();
    });
    // Unsent attachments and kept voice notes live only here: ask the browser not to evict them.
    void persistStorage();
    void this.blobs.prune();
    persistence.load().then((saved) => {
      if (saved && this.state.epoch === "") {
        this.state = saved;
        // Sends this page never made: the first connection's missed events say whether Muxscope has them.
        this.awaitConfirmation(chat.unconfirmed(saved));
      }
      this.loaded = true;
      this.changed();
      this.start();
      this.voiceLink();
      this.conversationLink();
      this.openLinkedReference();
    });
    window.addEventListener("hashchange", () => {
      if (this.voiceLink() || this.conversationLink()) return;
      this.route = parseRoute(location.hash);
      // A reference's reply is shown only by the chat it opened.
      if (this.focus && !(this.route.kind === "topic" && this.route.topic === this.focus.topic)) this.focus = undefined;
      // A started agent's chat no longer opens once the owner opens another.
      this.launches = launchesSeeing(this.launches, this.openChat);
      this.sendPresence();
      if (this.route.kind === "topic") this.markRead(this.route.topic);
      this.changed();
    });
    const focus = () => this.setForeground(document.visibilityState === "visible" && document.hasFocus());
    document.addEventListener("visibilitychange", focus);
    let hiddenAt = 0;
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") {
        hiddenAt = Date.now();
        return;
      }
      // Away long enough to be suspended, as on a phone, the socket is likely
      // dead without knowing it: replace it at once rather than wait for it to fail.
      const away = hiddenAt ? Date.now() - hiddenAt : 0;
      hiddenAt = 0;
      if (away > FOREGROUND_RECONNECT * 1000 && this.session) this.session.reconnect();
      else this.reconnectNow();
    });
    window.addEventListener("focus", focus);
    window.addEventListener("blur", focus);
    window.addEventListener("online", () => this.pathChanged());
    window.addEventListener("offline", () => this.pathChanged());
    networkInformation()?.addEventListener?.("change", () => this.pathChanged(currentPath(), true));
    this.networkPath = currentPath();
    window.addEventListener("pagehide", () => this.flush());
  }

  subscribe = (listener: Listener) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  changed() {
    this.version++;
    for (const listener of this.listeners) listener();
  }

  // MARK: Navigation

  /** `#/conversation/<hash>[/reply/<anchor>]`, as ntfy alerts name a conversation: opens its chat. */
  conversationLink(): boolean {
    const match = /^#\/conversation\/([0-9a-fA-F]{32})(?:\/reply\/([0-9a-fA-F]{16}))?$/.exec(location.hash);
    if (!match || !this.hasCredentials) return false;
    history.replaceState(null, "", "#/" + routePath(this.route));
    this.openConversation(match[1].toLowerCase(), match[2]?.toLowerCase());
    return true;
  }

  /** The `?conversation=…&reply=…` the page was opened with; the address loses it at once. */
  private openLinkedReference() {
    const reference = this.referenceLink;
    if (!reference || !this.hasCredentials) return;
    this.referenceLink = undefined;
    history.replaceState(history.state, "", withoutReferenceLink(location.href));
    void this.openReferenced(reference);
  }

  /** A `muxscope://conversation/…` link a message holds: the chat its `refs` give, else the one history names. */
  openReference(link: string, refs?: Ref[]) {
    const reference = parseReference(link);
    if (reference) void this.openReferenced(reference, refTopic(refs, link));
  }

  /** Opens the chat a reference names, at its reply when it names one: `topic` when the server gave it, else one another reference gave, else the one history names. */
  async openReferenced(reference: Reference, topic?: string) {
    const known = topic && this.state.topics[topic] ? topic : this.referencedTopic(reference.hash);
    if (known) return this.focusChat(known, reference.anchor);
    await this.openConversation(reference.hash, reference.anchor);
  }

  /** The chat another message's reference already named for this conversation. */
  private referencedTopic(hash: string): string | undefined {
    for (const list of Object.values(this.state.messages)) {
      for (const message of list) {
        for (const ref of message.refs ?? []) if (ref.topic && this.state.topics[ref.topic] && parseReference(ref.link)?.hash === hash) return ref.topic;
      }
    }
    return undefined;
  }

  /** Opens a chat at one of its replies, or at its end. */
  focusChat(topic: string, anchor?: string) {
    this.focus = { token: ++focusSeq, topic, anchor };
    this.changed();
    this.show({ kind: "topic", topic });
  }

  /** The chat took what a reference asked it to show. */
  consumeFocus(token: number) {
    if (this.focus?.token !== token) return;
    this.focus = undefined;
  }

  /** The newest message of a chat a reply's anchor names; replies kept from before anchors came are found by their text. */
  async findReply(topic: string, anchor: string): Promise<string | undefined> {
    const list = this.state.messages[chat.key(topic)] ?? [];
    const found = anchored(list, anchor);
    if (found) return found.id;
    for (let i = list.length - 1; i >= 0; i--) {
      const message = list[i];
      if (message.anchor || !isFinal(message) || !message.text.trim()) continue;
      if ((await replyAnchor(message.text)) === anchor) return message.id;
    }
    return undefined;
  }

  async openConversation(hash: string, anchor?: string) {
    const match = async (entries: HistoryEntry[]) => {
      for (const entry of entries) if (entry.conversationKey && (await conversationHash(entry.conversationKey)) === hash) return entry;
      return undefined;
    };
    const open = (entry: HistoryEntry) => {
      if (entry.topic && this.state.topics[entry.topic]) this.focusChat(entry.topic, anchor);
      else this.showToast("That conversation has no chat in the app", true);
    };
    // The history already loaded may know it, even before the connection is back.
    const known = await match(this.history ?? []);
    if (known) return open(known);
    // Otherwise load it; an empty or failed load must not read as "gone".
    const deadline = Date.now() + 30_000;
    let loaded: HistoryEntry[] | undefined;
    while (!loaded && Date.now() < deadline) {
      if (this.isOnline) {
        const outcome = await this.call("agents", "history", undefined, 8);
        if (outcome.kind === "done") loaded = parseHistory(outcome.value);
      }
      if (!loaded) await new Promise((r) => setTimeout(r, 500));
    }
    if (!loaded) return this.showToast("Couldn’t reach Muxscope to open that conversation", true);
    this.history = loaded;
    this.historyError = undefined;
    this.changed();
    const entry = await match(loaded);
    if (entry) open(entry);
    else this.showToast("That conversation is no longer in Muxscope’s history", true);
  }


  /** `#/voice` talks to Master from wherever you are; `#/voice/<topic>` opens that chat to talk there. */
  voiceLink(): boolean {
    const match = /^#\/voice(?:\/(.+))?$/.exec(location.hash);
    if (!match || !this.hasCredentials) return false;
    const topic = match[1] ? decodeURIComponent(match[1]) : undefined;
    history.replaceState(null, "", topic ? `#/topic/${encodeURIComponent(topic)}` : location.pathname + location.search + (this.route.kind === "home" ? "#/" : "#/" + routePath(this.route)));
    if (topic) this.route = { kind: "topic", topic };
    this.startVoiceMode(topic ?? this.masterTopic);
    this.changed();
    return true;
  }

  show(route: Route) {
    if (route.kind === "topic" && route.topic && !this.state.topics[route.topic]) return;
    const path = "#/" + routePath(route);
    if (location.hash !== path) location.hash = path;
  }

  /** The chat state as shown: chats of conversations being resumed read as starting. */
  get view(): chat.ChatState {
    if (this.shown?.state !== this.state || this.shown.resuming !== this.resuming) {
      const topics = [...this.resuming.values()].flatMap((r) => (r.topic ? [r.topic] : []));
      this.shown = { state: this.state, resuming: this.resuming, view: chat.starting(this.state, topics) };
    }
    return this.shown.view;
  }

  get viewingTopic(): string | undefined | null {
    return this.route.kind === "topic" ? this.route.topic : null;
  }

  /** The chat on screen: a topic, "" for the root chat, or undefined on any other screen. */
  private get openChat(): string | undefined {
    return this.route.kind === "topic" ? (this.route.topic ?? "") : undefined;
  }

  isViewing(topic?: string): boolean {
    return this.foreground && this.route.kind === "topic" && this.route.topic === topic;
  }

  // MARK: Connection

  start() {
    const stored = credentials.load();
    if (this.session || !stored) return;
    this.connect(stored.server, { kind: "token", token: stored.token });
  }

  pair(url: string, code: string, deviceName: string) {
    this.pairingError = undefined;
    this.session?.stop();
    this.session = undefined;
    this.server = url;
    this.connect(url, { kind: "pairing", code, deviceName });
    this.changed();
  }

  private connect(url: string, creds: Credentials) {
    const session = new Session({
      url,
      credentials: creds,
      resume: () => ({ epoch: this.state.epoch, seq: this.state.seq }),
      known: () => chat.knownKeys(this.state),
      onFrame: (frame) => this.handle(frame),
      onState: (state) => this.linkChanged(state),
    });
    this.session = session;
    session.start();
  }

  /** Reloads everything from the server, for a reply the app may have
   *  missed; local history stays. True once the full state arrived. */
  refreshAll(): Promise<boolean> {
    const session = this.session;
    if (!session) return Promise.resolve(false);
    return new Promise((resolve) => {
      this.refreshing.push(resolve);
      if (this.refreshing.length > 1) return;
      const refresh = ++this.refreshes;
      session.resync();
      this.changed();
      setTimeout(() => {
        if (refresh !== this.refreshes || !this.refreshing.length) return;
        for (const done of this.refreshing.splice(0)) done(false);
        this.changed();
      }, 10_000);
    });
  }

  /** A refresh asked for the full state, which has not arrived yet. */
  get isRefreshing(): boolean {
    return this.refreshing.length > 0;
  }

  /** The network as last reported, so a change can tell what moved. */
  private networkPath?: NetworkPath;

  /** The network changed: gone, the link reads as down; back, or over another
   *  kind of link, the connection is replaced at once with the backoff reset.
   *  `moved` is a change the browser reported without saying the kind of
   *  link, as desktop Chromium does: the link is pinged and replaced if silent. */
  pathChanged(next: NetworkPath = currentPath(), moved = false) {
    const previous = this.networkPath;
    this.networkPath = next;
    if (!next.online) return this.session?.down();
    if (pathReconnects(next, previous)) {
      if (this.session) this.session.reconnect();
      else this.start();
    } else if (moved && !next.via) this.session?.probe();
  }

  reconnectNow() {
    if (!this.session) this.start();
    else this.session.nudge();
  }

  /** What modules outside the store keep of this pairing, forgotten as it ends. */
  private unpairHooks: (() => void)[] = [];
  onUnpair(forget: () => void) {
    this.unpairHooks.push(forget);
  }

  async unpair() {
    for (const forget of this.unpairHooks) forget();
    if (this.pushEnabled) void webPush.unsubscribe().catch(() => {});
    this.pushEnabled = false;
    writeLocal("webPush", false);
    this.session?.stop();
    this.session = undefined;
    credentials.clear();
    await persistence.clear();
    await this.blobs.clear();
    this.media.clear();
    await this.marks.clear();
    await keptMedia.clear();
    await this.subtitles.clear();
    this.kept = [];
    await keptVoice.save([]);
    this.state = chat.emptyState();
    this.tasks = undefined;
    this.schedules = undefined;
    this.history = undefined;
    this.overview = undefined;
    this.projectFiles = undefined;
    this.canvas = undefined;
    this.canvasReadWith = undefined;
    this.canvasMoves = new Map();
    this.projects = undefined;
    this.launchOptions = undefined;
    this.dropCommands();
    this.resuming = new Map();
    this.launches = [];
    this.renaming = new Set();
    this.stopping = new Set();
    this.interrupting = new Set();
    this.endVoiceMode();
    this.speaker.stop();
    this.drafts = {};
    this.collapsed = [];
    this.foldedTeams = [];
    this.foldedFiles = {};
    writeLocal("foldedFiles", null);
    writeLocal("drafts", null);
    writeLocal("collapsed", null);
    writeLocal("foldedTeams", null);
    this.server = undefined;
    this.hasCredentials = false;
    this.link = { kind: "idle" };
    location.hash = "#/";
    this.updateBadge();
    this.changed();
  }

  private linkChanged(state: LinkState) {
    this.link = state;
    if (state.kind !== "online") {
      this.awaitConfirmation([...this.inFlight]);
      this.inFlight.clear();
      this.replayTo = undefined;
      // Replies to fetches and requests on the old connection will not arrive.
      for (const id of [...this.blobWaiters.keys()]) this.failFetch(id);
      for (const id of [...this.requests.keys()]) this.settle(id, { kind: "uncertain", message: "The connection dropped before Muxscope replied." });
      for (const id of [...this.pageSends.keys()]) this.settlePageSend(id, { kind: "uncertain", message: "The connection dropped before Muxscope replied; check the chat before sending again." });
    }
    if (state.kind === "online") {
      // Agents may have changed while away: each chat asks again for its commands.
      this.dropCommands();
      this.sendPresence();
      if (this.pageLink) void this.openPageLink(this.pageLink);
      this.openLinkedReference();
      // Changes made while disconnected aren't replayed, so lists shown before are reread.
      this.refreshSchedules();
      void this.refreshProjectFiles();
      if (this.state.personalHub || this.tasks) this.refreshTasks();
      // The server's config may have changed: launch options read before are read again.
      if (this.launchOptions) void this.refreshLaunchOptions();
      void this.refreshPeople();
      void this.refreshShares();
      this.providersAsked = false;
      if (this.state.providersVersion) void this.refreshProviders();
      void this.refreshJobs();
      // Home lists every container project, those without agents too.
      void this.refreshContainers();
      if (this.state.admin && this.instances) void this.refreshInstances();
      this.boardColorsAt = 0;
      this.readBoardColors();
    }
    if (state.kind === "refused") {
      if (state.code === "pairing" || !this.hasCredentials) {
        this.pairingError = state.message;
        this.session = undefined;
      } else {
        this.showToast(state.message, true);
      }
    }
    this.changed();
  }

  private handle(frame: Record<string, unknown>) {
    // A batch's events are applied in one pass, so views redraw once.
    const events = frame.type === "events" && Array.isArray(frame.events) ? (frame.events as Record<string, unknown>[]) : [frame];
    for (const event of events) this.observeInspection(event);
    if (frame.type === "welcome") this.replayTo = Number(frame.seq) || 0;
    const sharesBefore = this.state.shares;
    const jobsBefore = this.state.jobs;
    const [next, effects] = chat.apply(this.state, frame);
    this.state = next;
    // Container projects are reread as a job to make, remove, or recreate one starts and ends, so home shows it building, then ready.
    for (const instance of chat.changedProjectJobs(jobsBefore, this.state.jobs)) void this.refreshContainers(instance);
    this.applySuppression();
    // Each connection names this browser's subscription again, as the iPhone app sends its token.
    if (frame.type === "welcome" || frame.type === "snapshot") void this.syncPush();
    for (const event of events) {
      // Pushed whenever a file is found, edited, or trusted, or a declared agent's state changes.
      if (event.type === "project_files") this.projectFiles = parseProjectFiles(event.files);
      if (event.type === "sent" || event.type === "send_failed") this.inFlight.delete(String(event.client_id));
      if (event.type !== "message") continue;
      const message = event.message as Record<string, unknown>;
      const client = typeof message?.client_id === "string" ? message.client_id : undefined;
      if (message?.from === "owner" && client) {
        this.inFlight.delete(client);
        this.unconfirmed.delete(client);
      }
      const uploads = client ? this.localUploads.get(client) : undefined;
      // A kept voice note follows its message and its attachments' new names, after a reload too.
      const note = message?.from === "owner" && client ? this.kept.find((k) => k.clientId === client) : undefined;
      if (message?.from === "owner" && client && uploads) {
        // Our own uploads are cached under their server IDs without a download; a kept note's stays kept.
        const ids = ((message.blobs as { id: string }[] | undefined) ?? (message.blob ? [message.blob as { id: string }] : [])).map((b) => b.id);
        ids.forEach((id, index) => {
          if (!uploads[index]) return;
          this.blobs.store(id, uploads[index].data, !!note);
          this.blobs.remove(`local-${client}-${index}`);
        });
        this.localUploads.delete(client);
      }
      if (note) {
        const ids = ((message.blobs as { id: string }[] | undefined) ?? (message.blob ? [message.blob as { id: string }] : [])).map((b) => b.id);
        // Without our upload in memory, the audio is still under its local name.
        if (!uploads) ids.forEach((id, index) => void this.blobs.blob(`local-${client}-${index}`).then((data) => data && (this.blobs.store(id, data, true), this.blobs.remove(`local-${client}-${index}`))));
        note.message = String(message.id);
        note.blobs = ids;
        this.saveKept();
      }
    }
    this.reconcileKept();
    this.marks.settle();
    if (frame.type === "snapshot") this.marks.prune();
    this.rememberVoiceLimit();
    // The layer may be offered only once the worker answered: its list is read then.
    if (this.state.providersVersion && !this.providersAsked && this.link.kind === "online") void this.refreshProviders();
    for (const effect of effects) {
      switch (effect.type) {
        case "resynced":
          for (const done of this.refreshing.splice(0)) done(true);
          break;
        case "getMessage":
          // A running turn's change that does not build on our copy: the server answers with the message.
          this.sendFrame({ type: "get_message", topic: effect.topic ?? null, id: effect.id });
          break;
        case "paired":
          if (this.server) {
            credentials.save({ server: this.server, token: effect.token, device: effect.device });
            this.hasCredentials = true;
          }
          break;
        case "rejected":
          if (effect.code !== "unauthorized" && effect.code !== "pairing") this.showToast(effect.message, true);
          break;
        case "toast":
          // A share's end this app already said is not said twice.
          if (repeatsEnded(effect.text, this.endedRecently())) break;
          // Muxscope may say it before its shares list arrives: held a moment, so this app's own goes alone.
          if (/ stopped sharing /.test(effect.text)) {
            const text = effect.text;
            setTimeout(() => !repeatsEnded(text, this.endedRecently()) && this.showToast(text), 1500);
            break;
          }
          this.showToast(effect.text);
          break;
        case "sendFailed":
          // Kept at once: a failed note must survive the page closing right after.
          this.flush();
          this.showToast(effect.message, true);
          this.settlePageSend(effect.clientId, { kind: "failed", message: effect.message });
          break;
        case "sent":
          this.settlePageSend(effect.clientId, { kind: "done", value: effect.id });
          break;
        case "incoming":
          this.voiceMode?.received(effect.message);
          if (this.isViewing(effect.message.topic)) this.markRead(effect.message.topic);
          // An alert that sounds says so itself.
          else if (!soundFor(effect.message, Date.now())) this.notify(effect.message);
          break;
        case "alerted": {
          const sound = soundFor(effect.message, Date.now());
          if (sound) this.alert(effect.message, sound);
          if (this.isViewing(effect.message.topic)) this.markRead(effect.message.topic);
          break;
        }
        case "blob": {
          const url = this.blobs.store(effect.id, base64ToBlob(effect.data, effect.mime));
          this.blobWaiters.get(effect.id)?.forEach((resolve) => resolve(url));
          this.blobWaiters.delete(effect.id);
          break;
        }
        case "tasks":
          this.tasks = effect.list;
          this.tasksLoading = false;
          break;
        case "requestFailed":
          if (effect.request === "fetch") {
            // The server no longer holds this attachment.
            for (const id of [...this.blobWaiters.keys()]) if (!this.blobs.url(id)) this.failFetch(id);
          } else if (effect.request === "tasks") {
            this.tasksLoading = false;
            this.tasks = { available: false, message: effect.message, tasks: [], timezone: "UTC", pending: 0 };
          } else {
            this.showToast(effect.message, true);
          }
          break;
        case "claudeLogin":
          if (this.claudeLogin || this.claudeLoginError) void this.refreshClaudeLogin();
          break;
        case "machines":
          // Each list shown is read again: a recreated machine reads running once it does.
          for (const instance of Object.keys(this.containers)) void this.refreshContainers(instance || undefined);
          break;
        case "narrationPart":
          this.requests.get(effect.request)?.part?.(effect);
          break;
        case "result": {
          const r = effect.result;
          if (r.request.startsWith(FETCH_PREFIX)) {
            // The server no longer holds this attachment.
            this.failFetch(r.request.slice(FETCH_PREFIX.length));
            break;
          }
          const message = r.message ?? "Request failed";
          this.settle(r.request, r.ok ? { kind: "done", value: r.value } : r.uncertain ? { kind: "uncertain", message } : { kind: "failed", message, ...(r.reason ? { reason: r.reason } : {}), ...(r.busy ? { busy: true } : {}) });
          break;
        }
        default:
          break;
      }
    }
    if (this.state.shares !== sharesBefore) {
      this.sharesEvents += 1;
      this.sharesChanged(sharesBefore);
    }
    // Missed events are in: what Muxscope has not confirmed by now never reached it, as far as anyone knows.
    if (frame.type === "snapshot" || (this.replayTo !== undefined && this.state.seq >= this.replayTo)) {
      this.replayTo = undefined;
      this.settleUnconfirmed();
    }
    this.settleStarting();
    // A resumed conversation without a chat shows live only in history.
    if ([...this.resuming.values()].some((r) => !r.topic) && events.some((e) => e.type === "topic" || e.type === "snapshot")) {
      clearTimeout(this.historyRecheck);
      this.historyRecheck = setTimeout(() => this.refreshHistory(), 500);
    }
    const voice = this.voiceMode;
    if (voice?.topic) {
      const state = this.state.topics[voice.topic]?.state;
      if (state) voice.agentState(state);
    }
    this.updateBadge();
    this.scheduleSave();
    this.changed();
  }

  private scheduleSave() {
    clearTimeout(this.saveTimer);
    this.saveTimer = setTimeout(() => persistence.save(this.state), 800);
  }

  flush() {
    clearTimeout(this.saveTimer);
    persistence.save(this.state);
  }

  private sendFrame(frame: unknown): boolean {
    return this.session?.send(frame) ?? false;
  }

  get isOnline(): boolean {
    return this.link.kind === "online";
  }

  // MARK: Sending

  /** Sends a message as the owner; `page` names the page it came from. Returns its client ID. */
  send(text: string, topic?: string, replyTo?: string, attachments: Outgoing[] = [], mentions: MentionRef[] = [], page?: PageOrigin): string | undefined {
    const trimmed = text.trim();
    if (!trimmed && !attachments.length) return undefined;
    const clientId = this.stage(trimmed, topic, replyTo, attachments, page);
    (async () => {
      const frame: Record<string, unknown> = { type: "send", client_id: clientId, topic: topic ?? null };
      if (trimmed) frame.text = trimmed;
      if (mentions.length) frame.mentions = mentions;
      if (replyTo) frame.reply_to = replyTo;
      if (page) frame.page = page.blob;
      if (attachments.length) {
        frame.attachments = await Promise.all(
          attachments.map(async (a) => {
            const value: Record<string, unknown> = { kind: a.kind, mime: a.mime, data: await blobToBase64(a.data) };
            if (a.fileName) value.file_name = a.fileName;
            if (a.duration !== undefined) value.duration = a.duration;
            return value;
          }),
        );
      }
      await this.sendOwned(frame, clientId);
    })();
    this.scheduleSave();
    return clientId;
  }

  /**
   * Sends a frame the owner wrote, checking a silent link first, and fails it
   * at once when it could not go: offline, it was not sent; a failed write may
   * have reached Muxscope, so it is unconfirmed. Never sent again on its own.
   */
  async sendOwned(frame: Record<string, unknown>, clientId: string): Promise<SendDelivery> {
    const delivery: SendDelivery = (await this.session?.sendChecked(frame)) ?? "notSent";
    if (delivery === "written") this.inFlight.add(clientId);
    else this.failLocal(clientId, delivery === "notSent" ? "Offline. Not sent." : UNCONFIRMED);
    return delivery;
  }

  /** Puts the owner's marked reply in the chat; its pictures and recordings are the marks store's. */
  stageMarked(clientId: string, message: { topic?: string; text: string; replyTo: string; marks: Wire.Mark[]; marked: Wire.BlobRef[]; spoken?: Wire.Spoken[] }) {
    this.state = chat.addOutgoing(this.state, { clientId, kind: "text", blobs: [], ...message });
    this.scheduleSave();
    this.changed();
  }

  /** Takes a failed message out of the chat, as Send again replaces it. */
  discardFailed(clientId: string) {
    this.state = chat.discard(this.state, clientId);
    this.scheduleSave();
    this.changed();
  }

  /** Puts the owner's message in the chat, its attachments kept in this browser until it is sent or discarded. Returns its client ID. */
  private stage(text: string, topic: string | undefined, replyTo: string | undefined, attachments: Outgoing[], page?: PageOrigin): string {
    const clientId = crypto.randomUUID();
    let kind: MessageKind = "text";
    if (attachments.length === 1) kind = attachments[0].kind === "photo" ? "image" : attachments[0].kind;
    else if (attachments.length > 1) kind = "album";
    const local: WireBlob[] = attachments.map((a, index) => {
      const id = `local-${clientId}-${index}`;
      this.blobs.store(id, a.data);
      return { id, mime: a.mime, size: a.data.size, fileName: a.fileName, duration: a.duration };
    });
    this.state = chat.addOutgoing(this.state, { clientId, topic, text, kind, blobs: local, replyTo, page: page?.title });
    if (attachments.length) this.localUploads.set(clientId, attachments);
    if (kind === "voice") this.keep({ clientId, topic, blobs: local.map((b) => b.id), at: Date.now() });
    this.changed();
    return clientId;
  }

  /**
   * A voice note recorded but not sent, as when its chat closed while
   * recording: it waits in its chat, failed, until the owner sends or discards it.
   */
  keepVoice(topic: string | undefined, note: VoiceNote, reason: string, replyTo?: string) {
    const clientId = this.stage("", topic, replyTo, [{ kind: "voice", mime: note.mime, data: note.data, fileName: note.fileName, duration: note.duration }]);
    this.failLocal(clientId, reason);
  }

  /** These sends wait for the next connection's missed events to say whether Muxscope has them, a while at most. */
  private awaitConfirmation(clientIds: string[]) {
    if (!clientIds.length) return;
    for (const id of clientIds) this.unconfirmed.add(id);
    clearTimeout(this.unconfirmedTimer);
    this.unconfirmedTimer = setTimeout(() => this.settleUnconfirmed(), UNCONFIRMED_WAIT * 1000);
  }

  /** Sends still unconfirmed read as failed, kept with their attachments for the owner to send again. Never resent. */
  private settleUnconfirmed() {
    clearTimeout(this.unconfirmedTimer);
    const ids = [...this.unconfirmed];
    this.unconfirmed.clear();
    for (const id of ids) if (chat.findLocal(this.state, id)?.delivery === "sending") this.failLocal(id, UNCONFIRMED);
  }

  /**
   * Sends what a page asked to, as the owner, from that page. `accepted`
   * settles once Muxscope took it or refused it; it is never resent.
   */
  sendFromPage(topic: string | undefined, text: string, page: PageOrigin): { clientId?: string; accepted: Promise<RequestOutcome> } {
    let settle: (outcome: RequestOutcome) => void = () => {};
    const accepted = new Promise<RequestOutcome>((resolve) => (settle = resolve));
    const clientId = this.send(text, topic, undefined, [], [], page);
    if (!clientId) {
      settle({ kind: "failed", message: "Nothing to send" });
      return { accepted };
    }
    const timer = setTimeout(() => this.settlePageSend(clientId, { kind: "uncertain", message: "Muxscope did not answer; check the chat before sending again." }), 30_000);
    // An offline send fails before this is set; its outcome is already in the chat.
    const failed = chat.find(this.state, topic, `local-${clientId}`)?.delivery === "failed";
    this.pageSends.set(clientId, { resolve: settle, timer });
    if (failed) this.settlePageSend(clientId, { kind: "failed", message: "Offline. Not sent." });
    return { clientId, accepted };
  }

  private settlePageSend(clientId: string, outcome: RequestOutcome) {
    const pending = this.pageSends.get(clientId);
    if (!pending) return;
    clearTimeout(pending.timer);
    this.pageSends.delete(clientId);
    pending.resolve(outcome);
  }

  sendVoice(topic: string | undefined, note: VoiceNote, replyTo?: string) {
    this.send("", topic, replyTo, [{ kind: "voice", mime: note.mime, data: note.data, fileName: note.fileName, duration: note.duration }]);
  }

  private failLocal(clientId: string, message: string) {
    this.state = chat.apply(this.state, { type: "send_failed", client_id: clientId, message })[0];
    this.settlePageSend(clientId, { kind: "failed", message });
    this.flush();
    this.changed();
  }

  /** Send a failed or refused message again as a new message. A failed one
   *  never reached the server and is replaced; a refused one stays as it was. */
  async resend(message: Message) {
    const retry = message.clientId ?? message.id;
    // A machine refusal never reached the machine; only the owner sends it anew, once the machine is back.
    if (message.refusal || this.retrying.has(retry)) return;
    // A marked send goes again whole, with the pictures and recordings this browser kept.
    if (message.marks?.length && message.clientId) {
      await this.marks.resend(message);
      return;
    }
    this.retrying.add(retry);
    try {
      if (message.delivery === "failed" && message.clientId) {
        // After a reload its attachments are only in this browser's storage; it stays until they are found.
        const attachments = this.localUploads.get(message.clientId) ?? (message.blobs.length ? await this.savedAttachments(message) : []);
        if (!attachments) return this.showToast("Its attachments are no longer in this browser", true);
        const current = chat.findLocal(this.state, message.clientId);
        if (current?.delivery !== "failed") return;
        this.state = chat.discard(this.state, message.clientId);
        this.localUploads.delete(message.clientId);
        for (const blob of current.blobs) if (blob.id.startsWith("local-")) this.blobs.remove(blob.id);
        this.release(message.clientId);
        this.send(message.text, message.topic, message.replyTo, attachments);
      } else if (message.delivery === "rejected") {
        const attachments = await this.savedAttachments(message);
        if (!attachments) return this.showToast("Its attachments are no longer in this browser", true);
        this.send(message.text, message.topic, message.replyTo, attachments);
      }
    } finally {
      this.retrying.delete(retry);
    }
  }

  /** A message's attachments, as this browser kept them, or else as Muxscope still holds them. */
  private async savedAttachments(message: Message): Promise<Outgoing[] | undefined> {
    const attachments: Outgoing[] = [];
    for (const blob of message.blobs) {
      let data = await this.blobs.blob(blob.id);
      // Read whole, so the copy this browser kept can go once it is sent again.
      if (data) data = new Blob([await data.arrayBuffer()], { type: data.type });
      else if (!blob.id.startsWith("local-")) {
        const url = await this.blobUrl(blob.id);
        data = url ? await fetch(url).then((r) => r.blob()).catch(() => undefined) : undefined;
      }
      if (!data) return undefined;
      const kind = message.kind === "voice" ? "voice" : blob.mime.startsWith("image/") ? "photo" : "document";
      attachments.push({ kind, mime: blob.mime, data, fileName: blob.fileName, duration: blob.duration });
    }
    return attachments;
  }

  discard(message: Message) {
    if (!message.clientId) return;
    const current = chat.findLocal(this.state, message.clientId);
    if (current?.delivery !== "failed") return;
    this.state = chat.discard(this.state, message.clientId);
    this.localUploads.delete(message.clientId);
    for (const blob of current.blobs) if (blob.id.startsWith("local-")) this.blobs.remove(blob.id);
    this.release(message.clientId);
    this.marks.discarded(message.clientId);
    this.scheduleSave();
    this.changed();
  }

  /** The voice limit Muxscope last said, kept in this browser, which every recording reads at its start. */
  private rememberVoiceLimit() {
    const seconds = this.state.voiceMaxSeconds;
    if (seconds === undefined || seconds === this.voiceLimit) return;
    this.voiceLimit = seconds;
    writeLocal("voiceMaxSeconds", seconds);
  }

  // MARK: Kept voice notes

  /** Keeps a voice note's audio in this browser, within the bound: older or surplus notes' audio goes. */
  private keep(note: KeptVoice) {
    this.kept.push(note);
    this.saveKept();
  }

  /** Stops keeping a note: accepted, discarded, or sent again as another. Its audio stays as any attachment's. */
  private release(clientId: string) {
    const note = this.kept.find((k) => k.clientId === clientId);
    if (!note) return;
    this.kept = this.kept.filter((k) => k !== note);
    // Muxscope has it: its audio is a download like any other now, under the bound.
    for (const id of note.blobs) void this.blobs.unkeep(id);
    this.saveKept();
  }

  /** Releases notes Muxscope accepted, or that have their transcription, as the chat now says. */
  private reconcileKept() {
    for (const note of [...this.kept]) {
      if (!note.message) continue;
      const message = chat.find(this.state, note.topic, note.message);
      if (message && (message.delivery === "accepted" || !!message.transcript)) this.release(note.clientId);
    }
  }

  private saveKept() {
    if (!this.keptReady) return;
    const { kept, dropped } = boundKept(this.kept, Date.now());
    this.kept = kept;
    for (const note of dropped) for (const id of note.blobs) this.blobs.remove(id);
    void keptVoice.save(kept);
  }

  press(button: Choice, message: Message) {
    const sent = this.sendFrame({ type: "press", topic: message.topic ?? null, message: message.id, data: button.data });
    if (!sent) this.showToast("Offline. Choice not sent.", true);
  }

  // MARK: Inspection

  inspect(kind: Inspection["kind"], topic?: string) {
    const request: Inspection = { token: ++inspectionSeq, kind, topic, clientId: crypto.randomUUID() };
    this.inspection = request;
    // The request and its reply belong to the sheet, never the chat.
    this.suppressed.add(request.clientId);
    this.changed();
    const sent = this.sendFrame({ type: "send", client_id: request.clientId, topic: topic ?? null, text: kind === "status" ? "/status" : "/read" });
    if (!sent) {
      this.inspectionFailed(request.token, "Offline");
      return;
    }
    setTimeout(() => this.inspectionFailed(request.token, "No reply from Muxscope"), 15_000);
  }

  closeInspection() {
    this.inspection = undefined;
    this.changed();
  }

  private inspectionFailed(token: number, message: string) {
    if (this.inspection?.token !== token || this.inspection.reply) return;
    this.inspection = { ...this.inspection, failed: message };
    this.changed();
  }

  /** Captures the router's reply to a pending inspection. */
  private observeInspection(frame: Record<string, unknown>) {
    const request = this.inspection;
    if (!request || request.reply || request.failed) return;
    if (frame.type === "sent" && frame.client_id === request.clientId) {
      this.inspection = { ...request, command: Number(frame.id) };
    } else if (frame.type === "send_failed" && frame.client_id === request.clientId) {
      this.inspection = { ...request, failed: typeof frame.message === "string" ? frame.message : "Not sent" };
    } else if (frame.type === "message" && request.command) {
      const message = fromWire(frame.message as Wire.Message);
      if (message.from !== "agent" || message.topic !== request.topic || Number(message.id) <= request.command || isBlank(message)) return;
      // Only the exact snapshot reply; anything else stays an ordinary message.
      if (request.kind === "terminal" && !message.text.startsWith(TERMINAL_PREFIX)) return;
      this.suppressed.add(message.id);
      this.inspection = { ...request, reply: message };
    }
  }

  private applySuppression() {
    if (!this.suppressed.size) return;
    const hidden = this.suppressed;
    const matches = (m: Message) => hidden.has(m.id) || (!!m.clientId && hidden.has(m.clientId));
    for (const topic of [undefined, ...Object.keys(this.state.topics)]) {
      this.state = chat.removeWhere(this.state, topic, matches);
    }
  }

  // MARK: Local preferences

  isCollapsed(id: string) {
    return this.collapsed.includes(id);
  }

  toggleCollapsed(id: string) {
    this.collapsed = this.collapsed.includes(id) ? this.collapsed.filter((x) => x !== id) : [...this.collapsed, id].slice(-1000);
    writeLocal("collapsed", this.collapsed);
    this.changed();
  }

  draft(topic?: string): string {
    return this.drafts[chat.key(topic)] ?? "";
  }

  setDraft(text: string, topic?: string) {
    const k = chat.key(topic);
    const value = text.trim() ? text : undefined;
    if (this.drafts[k] === value) return;
    const drafts = { ...this.drafts };
    if (value) drafts[k] = value;
    else delete drafts[k];
    this.drafts = drafts;
    writeLocal("drafts", drafts);
    this.changed();
  }

  setShowExited(value: boolean) {
    this.showExited = value;
    writeLocal("showExited", value);
    this.changed();
  }

  setProjectLimit(value: number) {
    this.projectLimit = value;
    writeLocal("projectLimit", value);
    this.changed();
  }

  setFoldResponses(value: boolean) {
    this.foldResponses = value;
    writeLocal("foldResponses", value);
    this.changed();
  }

  setSimple(value: boolean) {
    this.simple = value;
    writeLocal("simple", value);
    this.changed();
  }

  setShowThinking(value: boolean) {
    this.showThinking = value;
    writeLocal("showThinking", value);
    this.changed();
  }

  setShowCurrentTools(value: boolean) {
    this.showCurrentTools = value;
    writeLocal("showCurrentTools", value);
    this.changed();
  }

  setCanvasMode(mode: CanvasMode) {
    this.canvasMode = mode;
    writeLocal("canvasMode", mode);
    this.changed();
  }

  /** Folds or unfolds a manager's team in the chat list, remembered on this device. */
  toggleTeam(manager: string) {
    const known = Object.keys(this.state.topics).length > 0;
    this.foldedTeams = toggleFold(this.foldedTeams, manager, (id) => !known || !!this.state.topics[id]);
    writeLocal("foldedTeams", this.foldedTeams);
    this.changed();
  }

  /** Folds or unfolds a project file's section, remembered for its folder on this device. */
  setFileFolded(folder: string, folded: boolean) {
    this.foldedFiles = { ...this.foldedFiles, [folder]: folded };
    writeLocal("foldedFiles", this.foldedFiles);
    this.changed();
  }

  toggleProject(name: string) {
    this.collapsedProjects = this.collapsedProjects.includes(name) ? this.collapsedProjects.filter((x) => x !== name) : [...this.collapsedProjects, name].sort();
    writeLocal("collapsedProjects", this.collapsedProjects);
    this.changed();
  }

  /** The app's color: a preset, the theme's own (`default`), or `custom`. */
  accent: string = readLocal("accent", "default");
  accentCustom: string = readLocal("accentCustom", "#3fb8af");

  setAccent(choice: string, custom?: string) {
    this.accent = choice;
    if (custom) this.accentCustom = custom;
    writeLocal("accent", choice === "default" ? null : choice);
    writeLocal("accentCustom", this.accentCustom);
    applyAccent(choice, this.accentCustom);
    this.changed();
  }

  setAppearance(value: "system" | "light" | "dark") {
    this.appearance = value;
    writeLocal("appearance", value === "system" ? null : value);
    if (value === "system") delete document.documentElement.dataset.mode;
    else document.documentElement.dataset.mode = value;
    this.changed();
  }

  setPins(pins: Pins) {
    this.pins = pins;
    writeLocal("pins", pins);
    this.changed();
  }

  pinProject(name: string, pinned: boolean) {
    const projects = this.pins.projects.filter((p) => p !== name);
    this.setPins({ ...this.pins, projects: pinned ? [...projects, name] : projects });
  }

  pinChat(topic: string, pinned: boolean) {
    const chats = this.pins.chats.filter((t) => t !== topic);
    this.setPins({ ...this.pins, chats: pinned ? [...chats, topic] : chats });
  }

  // MARK: Reading, presence, and attention

  markRead(topic?: string) {
    const [next, upto] = chat.markAllRead(this.state, topic);
    if (upto === undefined) return;
    this.state = next;
    this.sendFrame({ type: "read", topic: topic ?? null, upto: String(upto) });
    this.updateBadge();
    this.scheduleSave();
    this.changed();
  }

  private setForeground(value: boolean) {
    if (value === this.foreground) return;
    this.foreground = value;
    this.sendPresence();
    if (value) {
      this.reconnectNow();
      if (this.route.kind === "topic") this.markRead(this.route.topic);
    } else this.flush();
  }

  /** Only a focused, visible tab counts as looking: a background tab must not silence the phone. */
  sendPresence() {
    const frame: Record<string, unknown> = { type: "presence", foreground: this.foreground };
    if (this.route.kind === "topic") frame.topic = this.route.topic ?? null;
    this.sendFrame(frame);
  }

  private updateBadge() {
    const count = chat.totalUnread(this.state);
    document.title = count ? `(${count}) Muxscope` : "Muxscope";
    const nav = navigator as Navigator & { setAppBadge?: (n: number) => Promise<void>; clearAppBadge?: () => Promise<void> };
    if (count) nav.setAppBadge?.(count).catch(() => {});
    else nav.clearAppBadge?.().catch(() => {});
  }

  async enableNotifications(): Promise<NotificationPermission | "unsupported"> {
    if (!("Notification" in window)) return "unsupported";
    const permission = Notification.permission === "default" ? await Notification.requestPermission() : Notification.permission;
    this.notificationsEnabled = permission === "granted";
    writeLocal("notifications", this.notificationsEnabled);
    this.changed();
    return permission;
  }

  disableNotifications() {
    this.notificationsEnabled = false;
    writeLocal("notifications", false);
    this.changed();
  }

  private notify(message: Message) {
    if (!this.notificationsEnabled || !("Notification" in window) || Notification.permission !== "granted") return;
    // In the background the server's push shows it.
    if (this.pushEnabled && !this.foreground) return;
    // A muted chat notifies no one; its alerts still sound, as `alert` does.
    if (message.topic && (!this.state.topics[message.topic] || this.state.topics[message.topic].muted)) return;
    const title = message.topic && this.state.topics[message.topic]?.master ? "Master" : displayName(this.state, message.topic);
    const n = new Notification(title, { body: preview(message) || "New message", tag: `muxscope-${message.topic ?? "root"}` });
    n.onclick = () => {
      window.focus();
      this.show({ kind: "topic", topic: message.topic });
      n.close();
    };
  }

  /** An agent's alert as it falls due: its sound, and a notification while this tab is hidden. */
  private alert(message: Message, sound: AlertSound) {
    if (this.alertSounds) this.alerts.play(sound);
    if (message.topic && !this.state.topics[message.topic]) return;
    const title = message.topic && this.state.topics[message.topic]?.master ? "Master" : displayName(this.state, message.topic);
    // In the background the server's push shows it.
    if (this.pushEnabled && !this.foreground) return;
    if (document.visibilityState === "hidden" && "Notification" in window && Notification.permission === "granted") {
      const n = new Notification(title, { body: message.text || "Alert", tag: `muxscope-alert-${message.id}`, requireInteraction: sound === "alarm" });
      n.onclick = () => {
        window.focus();
        this.show({ kind: "topic", topic: message.topic });
        n.close();
      };
    } else if (!this.isViewing(message.topic) || pagesOpen().length) this.noticeAlert({ id: ++toastSeq, message, chat: title, sound });
  }

  private noticeAlert(notice: AlertNotice) {
    this.alertNotice = notice;
    this.changed();
    setTimeout(() => this.dismissAlertNotice(notice.id), ALERT_NOTICE_MS);
  }

  /** Takes the alert banner away: that one, or whichever shows. */
  dismissAlertNotice(id?: number) {
    if (!this.alertNotice || (id !== undefined && this.alertNotice.id !== id)) return;
    this.alertNotice = undefined;
    this.changed();
  }

  /** Opens the alert's chat, closing a page or the media viewer that shows over it first. */
  openAlertNotice() {
    const notice = this.alertNotice;
    if (!notice) return;
    for (const page of pagesOpen()) page.dispatchEvent(new Event("cancel", { cancelable: true }));
    closeMedia();
    this.alertNotice = undefined;
    this.show({ kind: "topic", topic: notice.message.topic });
  }

  /** Turns Web Push on: the browser's permission, a subscription with the server's key, and the server told. */
  async enablePush(): Promise<void> {
    this.pushProblem = webPush.unsupported();
    if (this.pushProblem) return this.changed();
    const permission = Notification.permission === "default" ? await Notification.requestPermission() : Notification.permission;
    if (permission !== "granted") {
      this.pushProblem = permission === "denied" ? "Blocked in the browser’s site settings." : "Notifications were not allowed.";
      return this.changed();
    }
    this.pushEnabled = true;
    writeLocal("webPush", true);
    await this.syncPush();
  }

  async disablePush(): Promise<void> {
    this.pushEnabled = false;
    this.pushProblem = undefined;
    writeLocal("webPush", false);
    this.sendFrame({ type: "web_push_unsubscribe" });
    this.changed();
    await webPush.unsubscribe().catch(() => {});
  }

  private async syncPush(): Promise<void> {
    if (!this.pushEnabled) return;
    const key = this.state.webPushKey;
    if (!key) {
      // Said only once the server has: an older snapshot may lack it.
      if (this.link.kind === "online") this.pushProblem = "The server has Web Push turned off.";
      return this.changed();
    }
    if (webPush.unsupported() || Notification.permission !== "granted") {
      this.pushProblem = Notification.permission === "denied" ? "Blocked in the browser’s site settings." : webPush.unsupported();
      return this.changed();
    }
    try {
      const subscription = await webPush.subscribe(key);
      if (!this.pushEnabled || key !== this.state.webPushKey) return;
      this.sendFrame({ type: "web_push_subscribe", key, subscription });
      this.pushProblem = undefined;
    } catch {
      this.pushProblem = "The browser’s push service could not be reached. It is tried again on the next connection.";
    }
    this.changed();
  }

  setAlertSounds(value: boolean) {
    this.alertSounds = value;
    writeLocal("alertSounds", value);
    this.changed();
  }

  /** Asks the browser to allow notifications, which alerts use while this tab is hidden. */
  async allowNotifications(): Promise<NotificationPermission | "unsupported"> {
    if (!("Notification" in window)) return "unsupported";
    const permission = Notification.permission === "default" ? await Notification.requestPermission() : Notification.permission;
    this.changed();
    return permission;
  }

  showToast(text: string, error = false) {
    this.toastFor({ id: ++toastSeq, text, error }, 2800);
  }

  /** Something that worked, but not wholly, such as a manager that did not get its brief; it stays longer. */
  showWarning(text: string) {
    this.toastFor({ id: ++toastSeq, text, error: false, warning: true }, 9000);
  }

  private toastFor(toast: Toast, ms: number) {
    this.toast = toast;
    this.changed();
    setTimeout(() => {
      if (this.toast?.id === toast.id) {
        this.toast = undefined;
        this.changed();
      }
    }, ms);
  }

  dismissToast() {
    this.toast = undefined;
    this.changed();
  }

  // MARK: Attachments

  /** The object URL of an attachment, downloading it once when needed. */
  async blobUrl(id: string): Promise<string | undefined> {
    const cached = this.blobs.url(id) ?? (await this.blobs.load(id));
    if (cached) return cached;
    if (!this.isOnline) return undefined;
    return new Promise((resolve) => {
      const waiting = this.blobWaiters.get(id);
      if (waiting) {
        waiting.push(resolve);
        return;
      }
      this.blobWaiters.set(id, [resolve]);
      // The request ID names the blob, so a refusal fails only its own fetch.
      if (!this.sendFrame({ type: "fetch", blob: id, request: FETCH_PREFIX + id })) {
        this.failFetch(id);
        return;
      }
      // A reply lost to a reconnect must not leave a spinner forever.
      setTimeout(() => this.failFetch(id), 20_000);
    });
  }

  /**
   * A kept video or audio file's streaming URL for this device, an hour long:
   * `gone` when the copy was removed since, `undefined` when it failed.
   */
  async mediaUrl(id: string, fresh = false): Promise<{ url: string; expires: number } | { gone: true } | undefined> {
    const grant = await this.media.grant(id, fresh);
    if (grant.kind === "gone") return { gone: true };
    return grant.kind === "url" ? { url: grant.url, expires: grant.expires } : undefined;
  }

  private failFetch(id: string) {
    this.blobWaiters.get(id)?.forEach((resolve) => resolve(undefined));
    this.blobWaiters.delete(id);
  }

  // MARK: Requests

  /**
   * Sends a frame under a fresh request ID and waits for its own reply; `part` gets a narration's pieces before it.
   * A read the server refused as busy, having run nothing, is asked again after a pause; nothing else is ever resent.
   */
  async request(fields: Record<string, unknown>, timeout = 45, part?: (part: NarrationPart) => void): Promise<RequestOutcome> {
    const read = isRead(String(fields.type), typeof fields.action === "string" ? fields.action : "");
    let outcome = await this.requestOnce(fields, timeout, part);
    for (const pause of BUSY_RETRY_MS) {
      if (!read || outcome.kind !== "failed" || !outcome.busy) break;
      await new Promise((resolve) => setTimeout(resolve, pause));
      outcome = await this.requestOnce(fields, timeout, part);
    }
    return outcome;
  }

  private requestOnce(fields: Record<string, unknown>, timeout: number, part?: (part: NarrationPart) => void): Promise<RequestOutcome> {
    const id = crypto.randomUUID();
    return new Promise((resolve) => {
      const timer = setTimeout(() => this.settle(id, { kind: "uncertain", message: "Muxscope did not reply in time." }), timeout * 1000);
      this.requests.set(id, { resolve, timer, part });
      if (!this.sendFrame({ ...fields, request: id })) this.settle(id, { kind: "failed", message: "Offline. Nothing was sent." });
    });
  }

  call(kind: string, action: string, args?: unknown, timeout = 45): Promise<RequestOutcome> {
    const frame: Record<string, unknown> = { type: kind, action };
    if (args !== undefined) frame.args = args;
    return this.request(frame, timeout);
  }

  private settle(id: string, outcome: RequestOutcome) {
    const pending = this.requests.get(id);
    if (!pending) return;
    clearTimeout(pending.timer);
    this.requests.delete(id);
    pending.resolve(outcome);
  }

  // MARK: Narration and voice mode

  /** Reads text with the server's voice, handing each piece to `part` as it arrives with the server's estimate of the whole reading's seconds; resolves with their number once all came. */
  async narrate(text: string, part: (index: number, audio: Blob, length?: number) => void): Promise<number | undefined> {
    if (!this.state.narration) return undefined;
    // The server bounds a reading itself; long ones take minutes.
    const outcome = await this.request({ type: "narrate", text }, 300, (p) => part(p.index, base64ToBlob(p.data, p.mime), p.length));
    if (outcome.kind !== "done") return undefined;
    const parts = (outcome.value as { parts?: unknown }).parts;
    return typeof parts === "number" ? parts : undefined;
  }

  startVoiceMode(topic?: string) {
    // Without transcription nothing said reaches an agent.
    if (!this.state.transcription) return this.showToast("Voice is off: Muxscope has no transcription set up.", true);
    this.voiceMode?.end();
    const mode = new VoiceMode(
      topic,
      {
        sendVoice: (t, note) => this.sendVoice(t, note),
        agentState: (t) => (t ? this.state.topics[t]?.state : undefined),
        toast: (text, error) => this.showToast(text, error),
      },
      this.speaker,
    );
    mode.onChange = () => this.changed();
    this.voiceMode = mode;
    mode.start();
    this.changed();
  }

  endVoiceMode() {
    this.voiceMode?.end();
    this.voiceMode = undefined;
    this.changed();
  }

  /** Master's chat: the newest live Master topic. */
  get masterTopic(): string | undefined {
    return chat.tree(this.state).master?.id;
  }

  // MARK: Tasks

  refreshTasks() {
    this.tasksLoading = true;
    this.changed();
    if (!this.sendFrame({ type: "tasks" })) {
      this.tasksLoading = false;
      this.tasks ??= { available: false, message: "Offline", tasks: [], timezone: "UTC", pending: 0 };
      this.changed();
    }
  }

  /**
   * Applies one task edit and returns the hub's result with the task's new hash.
   * A conflict means it changed elsewhere; either way the list is reread, never retried.
   */
  async changeTask(change: TaskChange, success?: string): Promise<Record<string, unknown> | undefined> {
    const outcome = await this.call("task", "mutate", changeArgs(change));
    let applied: Record<string, unknown> | undefined;
    if (outcome.kind === "done") {
      applied = (outcome.value as Record<string, unknown>) ?? {};
      if (success) this.showToast(success);
    } else if (outcome.kind === "failed") {
      const conflict = outcome.message.includes("expected_hash") || outcome.message.includes("conflict");
      this.showToast(conflict ? "This task changed elsewhere. Showing the latest version." : outcome.message, true);
    } else {
      this.showToast(`${outcome.message} The change may or may not be saved; showing the latest.`, true);
    }
    this.refreshTasks();
    return applied;
  }

  // MARK: Schedules

  async refreshSchedules() {
    this.schedulesLoading = true;
    this.changed();
    const outcome = await this.call("schedule", "list");
    this.schedulesLoading = false;
    if (outcome.kind === "done") {
      this.schedules = parseStatus(outcome.value);
      this.schedulesError = undefined;
    } else {
      this.schedulesError = outcome.message;
    }
    this.changed();
  }

  /** A schedule change; the list is reread afterwards whatever happened. */
  /** Checks a draft's timing with the scheduler: its next run and cron in words, or why it is invalid. */
  async previewSchedule(args: Record<string, unknown>): Promise<TimingPreview | { problem: string }> {
    const outcome = await this.call("schedule", "preview", args, 10);
    return outcome.kind === "done" ? parsePreview(outcome.value) : { problem: outcome.message };
  }

  async changeSchedule(action: string, args: unknown, success?: string): Promise<RequestOutcome> {
    const outcome = await this.call("schedule", action, args, action === "run" ? 200 : 45);
    if (outcome.kind === "done") {
      if (success) this.showToast(success);
    } else if (outcome.kind === "failed") {
      this.showToast(outcome.message, true);
    } else {
      this.showToast(`${outcome.message} Check the schedule's history before trying again.`, true);
    }
    this.refreshSchedules();
    return outcome;
  }

  // MARK: Project files

  async refreshProjectFiles(): Promise<void> {
    const outcome = await this.call("agents", "project_files", undefined, 20);
    if (outcome.kind === "done") {
      this.projectFiles = parseProjectFiles(obj(outcome.value).files);
      this.changed();
    }
  }

  /**
   * One owner action on a project file: trusting or untrusting its folder,
   * approving what a trusted file added, or starting a paused or failed
   * declared agent. Trust and approval carry the hash the owner was shown; a
   * file changed since is reread and said so. Never resent.
   */
  private async fileAction(key: string, action: string, args: Record<string, unknown>, success: string): Promise<RequestOutcome> {
    this.fileBusy = new Set(this.fileBusy).add(key);
    this.changed();
    const outcome = await this.call("agents", action, args, 30);
    const busy = new Set(this.fileBusy);
    busy.delete(key);
    this.fileBusy = busy;
    if (outcome.kind === "done") this.showToast(success);
    else if (outcome.kind === "failed" && changedRefusal(outcome.message)) this.showToast("The file changed since it was shown. Look at it again.", true);
    else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} It may have changed; the project shows which.`, true);
    this.changed();
    if (outcome.kind !== "done") void this.refreshProjectFiles();
    return outcome;
  }

  trustProject(file: ProjectFile, trusted: boolean): Promise<RequestOutcome> {
    return this.fileAction(file.folder, "trust_project", { folder: file.folder, trusted, hash: file.hash }, trusted ? `Trusted ${file.project}’s muxscope.toml` : `No longer trusting ${file.project}’s muxscope.toml`);
  }

  approveProjectItem(file: ProjectFile, kind: string, id: string): Promise<RequestOutcome> {
    return this.fileAction(`${file.folder} ${kind}:${id}`, "approve_project_item", { folder: file.folder, kind, id, hash: file.hash }, `Approved ${id}`);
  }

  startDeclared(folder: string, id: string, name = id): Promise<RequestOutcome> {
    return this.fileAction(`${folder} agent:${id}`, "start_declared", { folder, id }, `Starting ${name}`);
  }

  // MARK: People, shares, and container projects

  /**
   * One sharing or people request. A refusal says why and changed nothing; an
   * uncertain one is never sent again, and says to look before trying. `busy`
   * names what it acts on, so its button waits.
   */
  /** `inline`: the caller shows a refusal where it was asked, so it is not toasted too. */
  async sharing(kind: "people" | "projects" | "shares", action: string, args: Record<string, unknown> | undefined, busy: string, success?: string, timeout = 45, inline = false): Promise<RequestOutcome> {
    this.sharingBusy = new Set(this.sharingBusy).add(busy);
    this.changed();
    const outcome = await this.call(kind, action, args, timeout);
    const left = new Set(this.sharingBusy);
    left.delete(busy);
    this.sharingBusy = left;
    if (outcome.kind === "done") {
      if (success) this.showToast(success);
      this.trackJob(outcome.value);
    } else if (outcome.kind === "failed") {
      // `not_git` is a question for the person, asked where they started it.
      if (outcome.reason !== "not_git" && !inline) this.showToast(outcome.message, true);
    } else {
      this.showToast(`${outcome.message} It may or may not have happened; look before trying again.`, true);
    }
    this.changed();
    return outcome;
  }

  /** A started job's first state, until its `jobs` events arrive. */
  private trackJob(value: unknown) {
    const job = obj(value).job;
    if (!job || typeof job !== "object") return;
    const [parsed] = parseJobs({ jobs: [job] });
    if (!parsed) return;
    const others = (this.state.jobs ?? []).filter((j) => j.id !== parsed.id);
    this.state = { ...this.state, jobs: [parsed, ...others] };
  }

  /** The job a request started, by the id its value names. */
  jobOf(value: unknown): Job | undefined {
    const job = obj(value).job;
    const id = typeof job === "string" ? job : str(obj(job).id);
    return id ? this.state.jobs?.find((j) => j.id === id) : undefined;
  }

  async refreshPeople(): Promise<void> {
    const outcome = await this.call("people", "list", undefined, 20);
    if (outcome.kind !== "done") return;
    this.state = { ...this.state, people: parsePeople(outcome.value) };
    this.changed();
  }

  /** Jobs as they are now: `jobs` events missed while away are not replayed. */
  async refreshJobs(): Promise<void> {
    const before = this.state.jobs;
    const outcome = await this.call("jobs", "list", undefined, 20);
    // A jobs event or a started job since it was asked for is newer than this reply.
    if (outcome.kind !== "done" || this.state.jobs !== before) return;
    this.state = { ...this.state, jobs: parseJobs(outcome.value) };
    this.changed();
  }

  async refreshShares(): Promise<void> {
    const asked = this.sharesEvents;
    const outcome = await this.call("shares", "list", undefined, 20);
    // A shares event since it was asked for is newer than this reply.
    if (outcome.kind !== "done" || this.sharesEvents !== asked) return;
    const before = this.state.shares;
    this.state = { ...this.state, shares: parseShares(outcome.value) };
    this.sharesChanged(before);
    this.changed();
  }

  /** Shares events taken, so a list reply older than one is dropped. */
  private sharesEvents = 0;
  /** Shares this person is leaving, whose going is theirs and needs no toast. */
  private leaving = new Set<string>();
  /** Share ends this app said, for 15 s, so Muxscope's own toast for one is dropped. */
  private ended: { by: string; at: number }[] = [];

  private endedRecently(): { by: string }[] {
    const now = Date.now();
    this.ended = this.ended.filter((e) => now - e.at < 15_000);
    return this.ended;
  }

  private announceEnded(list: EndedShare[]) {
    for (const e of list) {
      this.ended.push({ by: e.by, at: Date.now() });
      this.showToast(endedText(e));
    }
  }

  /** Says which received shares went since `before`, unless this person left them. */
  private sharesChanged(before: Shares | undefined) {
    // Only a list that was read before can tell what went.
    if (before) this.announceEnded(endedShares(before.received, this.state.shares?.received ?? [], this.leaving));
  }


  async refreshInstances(): Promise<void> {
    const outcome = await this.call("people", "instances", undefined, 30);
    if (outcome.kind === "done") {
      this.instances = parseInstances(outcome.value);
      this.machinesShared = parseMachinesShared(outcome.value);
      this.instancesError = undefined;
    } else {
      this.instancesError = outcome.message;
    }
    this.changed();
  }

  async refreshContainers(instance?: string): Promise<void> {
    const outcome = await this.call("projects", "list", instance ? { instance } : undefined, 30);
    if (outcome.kind === "done") {
      this.containers = { ...this.containers, [instance ?? ""]: parseContainerProjects(outcome.value) };
      this.containersError = undefined;
    } else {
      this.containersError = outcome.message;
    }
    this.changed();
  }

  /** This person's own container project of that name, as last listed. */
  container(project: string, instance?: string): ContainerProject | undefined {
    return this.containers[instance ?? ""]?.find((p) => p.name === project);
  }

  /** Where an agent in `project` starts, for saying so: its machine, the project (an app-only person), or the computer's Agents window. */
  launchPlace(project: string): LaunchPlace {
    const container = !!this.container(project) || Object.values(this.state.groups).some((g) => g.name === project && !!g.machine);
    return launchPlace(this.state.admin, container);
  }

  // MARK: Providers

  /** What this person can connect or is given; `providers` events keep it current after. */
  async refreshProviders(): Promise<void> {
    this.providersAsked = true;
    const before = this.state.providers;
    this.providersError = undefined;
    this.changed();
    const outcome = await this.call("providers", "list", undefined, 20);
    if (outcome.kind !== "done") {
      if (!this.state.providers) this.providersError = outcome.message;
      this.changed();
      return;
    }
    // An event since it was asked for is newer than this reply.
    if (this.state.providers !== before) return;
    const parsed = parseProviders(outcome.value);
    if (!parsed) {
      if (!this.state.providers) this.providersError = "Muxscope sent a list this app cannot read.";
      this.changed();
      return;
    }
    this.state = { ...this.state, providers: parsed.providers };
    this.changed();
  }

  /**
   * One provider call, never resent. The caller shows a refusal where it was
   * asked; the provider's new state arrives as a `providers` event.
   */
  async providerCall(provider: string, action: string, args?: Record<string, unknown>): Promise<RequestOutcome> {
    const busy = `${provider}:${action}`;
    this.providerBusy = new Set(this.providerBusy).add(busy);
    this.changed();
    const outcome = await this.call("providers", "call", { provider, action, ...(args ? { args } : {}) }, action === "list" ? 35 : 15);
    const left = new Set(this.providerBusy);
    left.delete(busy);
    this.providerBusy = left;
    this.changed();
    return outcome;
  }

  async refreshClaudeLogin(): Promise<void> {
    const outcome = await this.request({ type: "claude_login" }, 20);
    if (outcome.kind === "done") {
      this.claudeLogin = parseClaudeLogin(outcome.value);
      this.claudeLoginError = this.claudeLogin ? undefined : "Muxscope sent a status this app cannot read.";
    } else {
      this.claudeLoginError = outcome.message;
    }
    this.changed();
  }

  /** A person's new pairing code, to hand over. */
  async pairPerson(name: string): Promise<Pairing | undefined> {
    const outcome = await this.sharing("people", "pair", { name }, `pair:${name}`);
    return outcome.kind === "done" ? parsePairing(outcome.value) : undefined;
  }

  /** A removal's plan, shown before anything goes. */
  async removalPlan(kind: "people" | "projects", args: Record<string, unknown>, busy: string): Promise<RemovalPlan | undefined> {
    const outcome = await this.sharing(kind, "remove_plan", args, busy);
    if (outcome.kind !== "done") return undefined;
    const plan = parsePlan(outcome.value);
    if (!plan) this.showToast("Muxscope sent a plan this app cannot read. Nothing was removed.", true);
    return plan;
  }

  /** A share change; the lists are reread after, whatever happened. */
  async changeShare(action: "share" | "set_role" | "unshare" | "leave", args: Record<string, unknown>, success?: string): Promise<RequestOutcome> {
    if (action === "leave") {
      // Leaving is this person's own doing: no "stopped sharing" toast for it, from here or from Muxscope.
      this.leaving.add(String(args.id));
      const by = this.state.shares?.received.find((r) => r.id === args.id)?.by;
      if (by) this.ended.push({ by, at: Date.now() });
    }
    const outcome = await this.sharing("shares", action, args, `share:${action}:${String(args.id ?? args.topic ?? args.project ?? "")}`, success);
    void this.refreshShares();
    return outcome;
  }

  // MARK: Queue

  /** One change to a chat's queue; the server's `queue` event updates the view. */
  async queue(action: string, topic: string, fields: { id?: string; text?: string; index?: number; mentions?: MentionRef[] } = {}): Promise<boolean> {
    const outcome = await this.request({ type: "queue", action, topic, ...fields });
    if (outcome.kind === "done") return true;
    this.showToast(outcome.message, true);
    return false;
  }

  /** Queues messages a server restart dropped again, or forgets them. */
  async restoreDropped(topic: string, again: boolean) {
    const items = this.state.droppedQueues[topic] ?? [];
    const droppedQueues = { ...this.state.droppedQueues };
    delete droppedQueues[topic];
    this.state = { ...this.state, droppedQueues };
    this.scheduleSave();
    this.changed();
    if (!again) return;
    for (const item of items) await this.queue("add", topic, { text: item.text });
  }

  // MARK: Pages

  /** Pins a page to its chat; the chat's topic event brings the pin. False after a failure, which is a toast. */
  async pinPage(topic: string, blob: string): Promise<boolean> {
    return this.pageChange("pin", { topic, blob }, "Pinned to this chat");
  }

  /** Removes a page's pin by its name; the chat's topic event shows it gone. */
  async unpinPage(topic: string, page: string): Promise<boolean> {
    return this.pageChange("unpin", { topic, page }, "Unpinned");
  }

  private async pageChange(action: "pin" | "unpin", args: Record<string, string>, success: string): Promise<boolean> {
    const outcome = await this.call("page", action, args, 20);
    if (outcome.kind === "done") {
      this.showToast(success);
      return true;
    }
    this.showToast(outcome.kind === "uncertain" ? `${outcome.message} Check the chat's pins.` : outcome.message, true);
    return false;
  }

  /**
   * Opens a page by name full size, bound to the chat it was sent in, as a
   * `?page=<name>` link asks. The address loses the parameter once it is
   * open or refused; a dropped connection tries again on the next.
   */
  async openPageLink(name: string): Promise<boolean> {
    if (this.openingLink) return false;
    this.openingLink = true;
    const outcome = await this.call("page", "open", { page: name }, 20);
    this.openingLink = false;
    if (outcome.kind === "uncertain") return false;
    if (this.pageLink === name) {
      this.pageLink = undefined;
      if (linkedPageName(location.search) === name) history.replaceState(history.state, "", withoutPageLink(location.href));
    }
    const opened = outcome.kind === "done" ? parseOpened(name, outcome.value) : undefined;
    if (!opened) {
      this.showToast(outcome.kind === "failed" ? outcome.message : "The server sent a page this client cannot open", true);
      return false;
    }
    this.linkedPage = opened;
    this.changed();
    return true;
  }

  /** Whether a web link points at this app or the server it pairs with, as agents link pages. */
  isOwnOrigin(origin: string): boolean {
    if (origin === location.origin) return true;
    try {
      return !!this.server && new URL(this.server.replace(/^ws/, "http")).origin === origin;
    } catch {
      return false;
    }
  }

  closeLinkedPage() {
    this.linkedPage = undefined;
    this.changed();
  }

  /** Cancels an agent's running timer; its message's edit then shows it cancelled. False after a failure, which is a toast. */
  async cancelTimer(id: string): Promise<boolean> {
    const outcome = await this.request({ type: "timer", action: "cancel", id }, 20);
    if (outcome.kind === "done") return true;
    this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The timer may still ring.` : outcome.message, true);
    return false;
  }

  /** A page's saved state, `null` before it saved any. */
  loadPageState(blob: string): Promise<RequestOutcome> {
    return this.call("page", "load", { blob }, 20);
  }

  /** Replaces a page's saved state, which the agent and every device see. */
  savePageState(blob: string, data: unknown): Promise<RequestOutcome> {
    return this.call("page", "save", { blob, data }, 20);
  }

  // MARK: Agents

  /** Agents and open tasks the message box can @mention. History supplies each chat's provider. */
  mentions(): Mention[] {
    const tree = chat.tree(this.state);
    const entries = new Map<string, HistoryEntry>();
    for (const entry of this.history ?? []) if (entry.topic && !entries.has(entry.topic)) entries.set(entry.topic, entry);
    const found: Mention[] = [];
    if (tree.master) {
      const entry = entries.get(tree.master.id);
      found.push(agentMention(tree.master.id, "Master", undefined, entry?.provider));
    }
    for (const section of tree.sections) {
      for (const topic of section.topics) {
        const entry = entries.get(topic.id);
        // A member listed beneath its manager may run in another project.
        const project = (topic.group && this.state.groups[topic.group]?.name) || section.title;
        found.push(agentMention(topic.id, displayName(this.state, topic.id), project, entry?.provider));
      }
    }
    for (const task of this.tasks?.tasks ?? []) if (task.status !== "done" && task.status !== "canceled") found.push(taskMention(task));
    return found;
  }

  async refreshProjects(): Promise<void> {
    this.projectsLoading = true;
    this.changed();
    const outcome = await this.call("agents", "projects");
    this.projectsLoading = false;
    if (outcome.kind === "done") {
      this.projects = parseProjects(outcome.value);
      this.projectsError = undefined;
    } else {
      this.projectsError = outcome.message;
      this.showToast(outcome.message, true);
    }
    this.changed();
  }

  /** Reads the providers' models and efforts a new agent can take; a request still out is not repeated. */
  async refreshLaunchOptions(): Promise<void> {
    // A second caller waits for the request already out.
    if (this.launchOptionsPending) return this.launchOptionsPending;
    this.launchOptionsPending = (async () => {
      const outcome = await this.call("agents", "options");
      // Without them, new agents start on their providers' defaults.
      if (outcome.kind === "done") this.launchOptions = parseLaunchOptions(outcome.value);
      this.launchOptionsPending = undefined;
      this.changed();
    })();
    return this.launchOptionsPending;
  }

  /** Rereads the overview; a request still out is not repeated. */
  async refreshOverview(): Promise<void> {
    if (this.overviewPending) return;
    this.overviewPending = true;
    const outcome = await this.call("agents", "overview");
    this.overviewPending = false;
    if (outcome.kind === "done") {
      const overview = parseOverview(outcome.value);
      this.overview = overview ?? this.overview;
      this.overviewError = overview ? undefined : "The server sent an overview this client cannot read";
      if (overview) {
        const live = [...overview.attention, ...overview.running, ...overview.ready];
        this.settleStarting(live.map((agent) => ({ key: agent.conversation_key || agent.id, state: agent.state })));
      }
    } else {
      this.overviewError = outcome.message;
    }
    this.changed();
  }

  /** When the lists last read the board for its colours. */
  private boardColorsAt = 0;
  /** How many boards show, which read it themselves. */
  private boards = 0;

  /** A board shows until the returned function says it no longer does. */
  boardShown(): () => void {
    this.boards++;
    return () => {
      this.boards--;
    };
  }

  /** The lists' project and manager colours are the board's: they read it, read-only, at most once a minute, unless a board shows and reads it. */
  readBoardColors(): void {
    if (this.boards > 0 || this.link.kind !== "online" || this.canvasRead || Date.now() - this.boardColorsAt < 60_000) return;
    this.boardColorsAt = Date.now();
    void this.refreshCanvas();
  }

  /** Rereads the canvas; asked again while a read is out, it reads once more after it, and both callers wait for that. */
  refreshCanvas(): Promise<void> {
    if (this.canvasRead) {
      this.canvasStale = true;
      return this.canvasRead;
    }
    this.canvasRead = (async () => {
      do {
        this.canvasStale = false;
        const sizes = this.canvasSizes;
        const outcome = await this.call("agents", "canvas", this.canvasArgs(), 20);
        if (outcome.kind === "done") {
          const canvas = parseCanvas(outcome.value);
          if (canvas) {
            this.canvas = canvas;
            this.canvasReadWith = sizes;
          }
          this.canvasError = canvas ? undefined : "The server sent a canvas this client cannot read";
        } else this.canvasError = outcome.message;
        this.changed();
      } while (this.canvasStale);
      this.canvasRead = undefined;
    })();
    return this.canvasRead;
  }

  /**
   * Saves where windows were dropped. They show there at once and stay
   * there until the reread that follows; a refused move puts them back.
   */
  async moveWindows(moves: CanvasMove[]): Promise<boolean> {
    if (!moves.length) return true;
    const held = new Map(this.canvasMoves);
    const mine = moves.map((m) => ({ key: m.key, point: { x: m.x, y: m.y } }));
    for (const { key, point } of mine) held.set(key, point);
    this.canvasMoves = held;
    this.changed();
    const outcome = await this.call("agents", "canvas_move", { moves, ...this.canvasArgs() }, 20);
    if (outcome.kind !== "done") this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The windows may have moved.` : outcome.message, true);
    await this.refreshCanvas();
    // A later drop of the same window keeps its own place.
    const left = new Map(this.canvasMoves);
    for (const { key, point } of mine) if (left.get(key) === point) left.delete(key);
    this.canvasMoves = left;
    this.changed();
    return outcome.kind === "done";
  }

  /** How the board is drawn, as each read, move, and tidy says: its heights, and whether ended conversations show. */
  private canvasArgs() {
    return boardArgs(this.canvasSizes, this.canvasExited);
  }

  /** Shows every recent ended conversation on the canvas, or only those that started live ones. */
  setCanvasExited(on: boolean) {
    this.canvasExited = on;
    writeLocal("canvasExited", on);
    this.changed();
    void this.refreshCanvas();
  }

  /** The rows Chat view windows need now; a change rereads the board, which makes room for them. */
  setCanvasSizes(sizes: ReadonlyMap<string, number>) {
    if (sameSizes(this.canvasSizes, sizes)) return;
    this.canvasSizes = sizes;
    void this.refreshCanvas();
  }

  /** Gives a project another of the 12 colors, then rereads the board. */
  async setProjectColor(project: string, color: number, person?: string): Promise<boolean> {
    const outcome = await this.call("agents", "canvas_color", { project, color, ...(person ? { person } : {}) }, 20);
    if (outcome.kind !== "done") this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The color may have changed.` : outcome.message, true);
    await this.refreshCanvas();
    return outcome.kind === "done";
  }

  /** Lays every window out again, then rereads the board. */
  async tidyCanvas(): Promise<boolean> {
    const outcome = await this.call("agents", "canvas_tidy", this.canvasExited ? { exited: true } : undefined, 20);
    if (outcome.kind !== "done") this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The board may have been tidied.` : outcome.message, true);
    await this.refreshCanvas();
    return outcome.kind === "done";
  }

  /** These chats' terminal screens, each with the hash last read; nothing when the read failed. */
  async readScreens(topics: { topic: string; hash?: string }[]): Promise<Screen[] | undefined> {
    if (!topics.length) return [];
    const outcome = await this.call("agents", "screens", { topics }, 10);
    return outcome.kind === "done" ? parseScreens(outcome.value) : undefined;
  }

  async refreshHistory(): Promise<void> {
    this.historyLoading = true;
    this.changed();
    const outcome = await this.call("agents", "history");
    this.historyLoading = false;
    if (outcome.kind === "done") {
      this.history = parseHistory(outcome.value);
      this.historyError = undefined;
      this.settleStarting(this.history.map((entry) => ({ key: resumeKey(entry), state: entry.state })));
    } else {
      this.historyError = outcome.message;
    }
    this.changed();
  }

  /**
   * Ends what reads as starting once the server answers for it: resumes whose
   * chat or reported conversation is live, and launches whose chat appeared.
   */
  private settleStarting(reported: { key: string; state: Wire.TopicState }[] = []): boolean {
    const resuming = stillResuming(this.resuming, this.state.topics, reported);
    const { pending: launches, claims } = claimLaunches(this.launches, this.state);
    if (resuming === this.resuming && launches === this.launches) return false;
    this.resuming = resuming;
    this.launches = launches;
    // An agent started here opens once its chat appears, unless the owner went to another chat.
    const opened = launchedChat(claims);
    if (opened) this.show({ kind: "topic", topic: opened });
    return true;
  }

  /**
   * Starts a new agent in a project's Agents window. Launches are never retried.
   * A manager also takes `members`, chats to put in its team, and `task`, the
   * owner's request; Muxscope answers once it has its brief, which can take
   * minutes, so its row shows starting from the start.
   */
  async createAgent(args: { project: string; cwd: string; provider?: string; model?: string; effort?: string; manager?: boolean; members?: string[]; task?: string; team?: Record<string, Wire.LaunchChoice>; group?: string; prompt?: string }): Promise<RequestOutcome> {
    if (args.manager) return this.createManager(args);
    const payload: Record<string, unknown> = { project: args.project, cwd: args.cwd };
    // A project another person shares is named by its group: it starts in their machine.
    if (args.group) payload.group = args.group;
    if (args.provider) payload.provider = args.provider;
    if (args.model) payload.model = args.model;
    if (args.effort) payload.effort = args.effort;
    // Its first message: the worker sends it once the agent takes input, and answers after.
    const prompt = args.prompt?.trim();
    if (prompt) return this.createPrompted({ ...args, prompt }, payload);
    const known = Object.keys(this.state.topics);
    const from = this.openChat;
    const outcome = await this.call("agents", "create", payload, 60);
    if (outcome.kind === "done") {
      // Its row shows starting until its chat appears.
      const launch: Launch = { id: crypto.randomUUID(), project: args.project, provider: args.provider, since: Date.now(), known, from };
      this.launches = [...this.launches, ...launchesSeeing([launch], this.openChat)];
      this.settleStarting();
      setTimeout(() => this.settleStarting() && this.changed(), LAUNCH_WAIT);
      this.showToast(`Starting an agent in ${args.project}`);
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} The agent may have started; check the list before trying again.`, true);
    return outcome;
  }

  /** An agent with its first message: it shows as starting at once, since the worker answers once the message went in, up to about half a minute later. */
  private async createPrompted(args: { project: string; provider?: string; prompt: string }, payload: Record<string, unknown>): Promise<RequestOutcome> {
    const since = Date.now();
    const launch: Launch = { id: crypto.randomUUID(), project: args.project, provider: args.provider, since, known: Object.keys(this.state.topics), until: since + MANAGER_TIMEOUT * 1000, from: this.openChat };
    this.launches = [...this.launches, launch];
    this.changed();
    const outcome = await this.call("agents", "create", { ...payload, prompt: args.prompt }, MANAGER_TIMEOUT);
    // Refused: nothing started. Otherwise its row waits a while longer for its chat.
    const until = Date.now() + LAUNCH_WAIT;
    this.launches = outcome.kind === "failed" ? this.launches.filter((l) => l.id !== launch.id) : this.launches.map((l) => (l.id === launch.id ? { ...l, until } : l));
    this.settleStarting();
    setTimeout(() => this.settleStarting() && this.changed(), LAUNCH_WAIT);
    if (outcome.kind === "done") {
      const receipt = obj(outcome.value);
      // Started either way; a message that did not go in is said, never sent again.
      if (receipt.prompted === false) this.showWarning(`The agent started in ${args.project}, but its first message wasn’t sent: ${typeof receipt.prompt_error === "string" ? receipt.prompt_error : "it did not take it"}. Write it in its chat.`);
      else this.showToast(`Started an agent in ${args.project}`);
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} The agent may have started; check the list before trying again.`, true);
    this.changed();
    return outcome;
  }

  private async createManager(args: { project: string; cwd: string; provider?: string; model?: string; effort?: string; members?: string[]; task?: string; team?: Record<string, Wire.LaunchChoice> }): Promise<RequestOutcome> {
    const payload: Record<string, unknown> = { project: args.project, cwd: args.cwd, manager: true };
    if (args.provider) payload.provider = args.provider;
    if (args.model) payload.model = args.model;
    if (args.effort) payload.effort = args.effort;
    if (args.members?.length) payload.members = args.members;
    if (args.team && Object.keys(args.team).length) payload.team = args.team;
    const task = args.task?.trim();
    if (task) payload.task = task;
    const since = Date.now();
    const launch: Launch = { id: crypto.randomUUID(), project: args.project, provider: args.provider, since, known: Object.keys(this.state.topics), manager: true, until: since + MANAGER_TIMEOUT * 1000, from: this.openChat };
    this.launches = [...this.launches, launch];
    this.changed();
    const outcome = await this.call("agents", "create", payload, MANAGER_TIMEOUT);
    // Refused: nothing started. Otherwise its row waits a while longer for its chat.
    const until = Date.now() + LAUNCH_WAIT;
    this.launches = outcome.kind === "failed" ? this.launches.filter((l) => l.id !== launch.id) : this.launches.map((l) => (l.id === launch.id ? { ...l, until } : l));
    this.settleStarting();
    setTimeout(() => this.settleStarting() && this.changed(), LAUNCH_WAIT);
    if (outcome.kind === "done") {
      const value = obj(outcome.value);
      if (value.briefed === false) this.showWarning(`The manager in ${args.project} started without its brief: ${str(value.brief_error) ?? "it did not take it"}. Tell it what to do in its chat.`);
      else this.showToast(`Started a manager in ${args.project}`);
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} The manager may have started; check the list before trying again.`, true);
    this.changed();
    return outcome;
  }

  /** Puts chats in the team of the agent behind `manager`, which Muxscope tells. Never retried. */
  async assignAgents(manager: string, members: string[]): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "assign", { manager, members }, 60);
    const name = displayName(this.state, manager);
    if (outcome.kind === "done") {
      const value = obj(outcome.value);
      const joined = Array.isArray(value.members) ? value.members.length : members.length;
      const done = `Added ${count(joined, "agent")} to ${name}`;
      if (value.notified === false) this.showWarning(`${done}, but ${name} was not told: ${str(value.notice_error) ?? "the notice was refused"}.`);
      else this.showToast(done);
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} The team may have changed; check the list before trying again.`, true);
    return outcome;
  }

  /** What the agents of the manager behind a chat run with, by provider. A read: the dialog shows a failure. */
  async teamChoices(topic: string): Promise<{ choices: Record<string, Wire.LaunchChoice> } | { error: string }> {
    const outcome = await this.call("agents", "team_choices", { topic }, 30);
    const choices = outcome.kind === "done" ? parseTeamChoices(outcome.value) : undefined;
    if (choices) return { choices };
    return { error: outcome.kind === "done" ? "The server sent team choices this client cannot read" : outcome.message };
  }

  /**
   * Replaces what the manager behind a chat runs one provider's agents with: the
   * whole pair, a part left out going back to the config. Replies with every
   * provider's choice; never retried, so an uncertain one says to check.
   */
  async setTeamChoice(topic: string, provider: string, choice: LaunchPick): Promise<{ choices: Record<string, Wire.LaunchChoice> } | { error: string }> {
    const outcome = await this.call("agents", "set_team_choice", teamChoiceArgs(topic, provider, choice), 30);
    const choices = outcome.kind === "done" ? parseTeamChoices(outcome.value) : undefined;
    if (choices) return { choices };
    if (outcome.kind === "done") return { error: "The server sent team choices this client cannot read; reopen this to check." };
    return { error: outcome.kind === "uncertain" ? `${outcome.message} It may have changed; reopen this to check.` : outcome.message };
  }

  /** Takes chats out of their teams, and dissolves the teams of managers among them; their managers are told. Never retried. */
  async releaseAgents(topics: string[]): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "release", { topics }, 60);
    if (outcome.kind === "done") {
      const value = obj(outcome.value);
      const released = Array.isArray(value.released) ? value.released.length : 0;
      const dismissed = Array.isArray(value.dismissed) ? value.dismissed.length : 0;
      const done = dismissed ? `Dissolved ${count(dismissed, "team")}` : `Removed ${count(released, "agent")} from ${released === 1 ? "its" : "their"} manager`;
      if (value.notified === false) this.showWarning(`${done}, but the manager was not told: ${str(value.notice_error) ?? "the notice was refused"}.`);
      else this.showToast(done);
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} The team may have changed; check the list before trying again.`, true);
    return outcome;
  }

  // MARK: Selection

  /** Starts choosing agents on the chat list, with these chosen. */
  startSelecting(chosen: string[] = []) {
    this.selection = chosen.filter((id) => selectable(this.state.topics[id]));
    this.changed();
  }

  endSelecting() {
    if (!this.selection) return;
    this.selection = undefined;
    this.changed();
  }

  /** Chooses these agents, or with `on` false leaves them out; the Master never. */
  select(ids: string[], on: boolean) {
    const current = this.selection ?? [];
    const chosen = ids.filter((id) => selectable(this.state.topics[id]));
    this.selection = on ? [...current, ...chosen.filter((id) => !current.includes(id))] : current.filter((id) => !chosen.includes(id));
    this.changed();
  }

  /** Names a chat's agent for every app; an empty name restores its own title.
   *  The new title arrives with the chat's next topic event. */
  async renameAgent(topic: string, name: string) {
    this.renaming = new Set(this.renaming).add(topic);
    this.changed();
    const outcome = await this.call("agents", "rename", { topic, name });
    const renaming = new Set(this.renaming);
    renaming.delete(topic);
    this.renaming = renaming;
    if (outcome.kind !== "done") this.showToast(outcome.message, true);
    this.changed();
  }

  /** What a chat's agent's own records say about its model, context, and usage.
   *  A read: a failure is a toast, and the dialog shows it too. */
  async agentInfo(topic: string, quiet = false): Promise<{ info: AgentInfo } | { error: string }> {
    const outcome = await this.call("agents", "info", { topic }, 30);
    const info = outcome.kind === "done" ? parseAgentInfo(outcome.value) : undefined;
    if (info) return { info };
    const error = outcome.kind === "done" ? "The server sent usage this client cannot read" : outcome.message;
    if (!quiet) this.showToast(error, true);
    return { error };
  }

  /** Asks for a chat's slash commands, unless a list from the last ten minutes is
   *  here or one is on its way; an old list shows until the new one comes. A read:
   *  a failure shows no commands and no toast, and the next ask tries again. */
  async loadCommands(topic: string) {
    const known = this.commands.get(topic);
    if (known?.loading) return;
    if (known?.list && known.at !== undefined && Date.now() - known.at < COMMANDS_TTL) return;
    const generation = this.commandsGeneration;
    this.setCommands(topic, { ...known, loading: true });
    const outcome = await this.call("agents", "commands", { topic }, 30);
    if (generation !== this.commandsGeneration) return;
    const list = outcome.kind === "done" ? parseCommands(outcome.value) : undefined;
    this.setCommands(topic, list ? { list, at: Date.now(), loading: false } : { loading: false });
  }

  private setCommands(topic: string, entry: ChatCommands) {
    this.commands = new Map(this.commands).set(topic, entry);
    this.changed();
  }

  private dropCommands() {
    this.commandsGeneration++;
    this.commands = new Map();
  }

  /** Sets a chat's picture for every app, or removes it with `null`; the chat's
   *  topic event brings it. True once Muxscope took it; a failure is a toast. */
  async setAvatar(topic: string, choice: PictureChoice): Promise<boolean> {
    const outcome = await this.call("agents", "avatar", avatarArgs(topic, choice), 30);
    if (outcome.kind === "done") return true;
    this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The picture may have changed.` : outcome.message, true);
    return false;
  }

  /** Mutes or unmutes a chat's agent for every app; the chat's topic event brings the change. Never resent. */
  async muteAgent(topic: string, muted: boolean): Promise<RequestOutcome> {
    this.muting = new Set(this.muting).add(topic);
    this.changed();
    const outcome = await this.call("agents", "mute", { topic, muted }, 20);
    const muting = new Set(this.muting);
    muting.delete(topic);
    this.muting = muting;
    const name = this.state.topics[topic]?.master ? "Master" : displayName(this.state, topic);
    if (outcome.kind === "done") this.showToast(`${muted ? "Muted" : "Unmuted"} ${name}`);
    else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} It may have changed; the chat shows which.`, true);
    this.changed();
    return outcome;
  }

  /**
   * Keeps a conversation from auto-delete, or no longer, for every app: by its chat,
   * or a history entry without one by its key. The chat's topic event brings the
   * change; history is read again for the rest. Never resent.
   */
  async keepAgent(target: { topic: string } | { conversationKey: string; title: string }, kept: boolean): Promise<RequestOutcome> {
    const key = "topic" in target ? target.topic : target.conversationKey;
    this.keeping = new Set(this.keeping).add(key);
    this.changed();
    const args = "topic" in target ? { topic: target.topic, kept } : { conversation_key: target.conversationKey, kept };
    const outcome = await this.call("agents", "keep", args, 20);
    const keeping = new Set(this.keeping);
    keeping.delete(key);
    this.keeping = keeping;
    const name = "topic" in target ? (this.state.topics[target.topic]?.master ? "Master" : displayName(this.state, target.topic)) : target.title;
    if (outcome.kind === "done") this.showToast(kept ? `Keeping ${name}` : `No longer keeping ${name}`);
    else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} It may have changed; ${"topic" in target ? "the chat" : "History"} shows which.`, true);
    this.changed();
    if (this.history && outcome.kind !== "failed") void this.refreshHistory();
    return outcome;
  }

  /** Ends a chat's agent with the core's guarded shutdown: nothing is typed to it
   *  or added to the chat, whose topic event then shows it exited. Never resent. */
  async stopAgent(topic: string): Promise<RequestOutcome> {
    this.stopping = new Set(this.stopping).add(topic);
    this.changed();
    // Muxscope answers once the agent has exited.
    const outcome = await this.call("agents", "stop", { topic }, 60);
    const stopping = new Set(this.stopping);
    stopping.delete(topic);
    this.stopping = stopping;
    if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else if (outcome.kind === "uncertain") this.showToast(`${outcome.message} The agent may have stopped; check its chat before trying again.`, true);
    this.changed();
    return outcome;
  }

  /** Ends the turn a chat's agent is working on, as Escape does in its terminal; the
   *  agent keeps running, and its topic event then shows it ready. Nothing is added
   *  to the chat. Never resent. */
  async interruptAgent(topic: string): Promise<RequestOutcome> {
    this.interrupting = new Set(this.interrupting).add(topic);
    this.changed();
    const outcome = await this.call("agents", "interrupt", { topic }, 30);
    const interrupting = new Set(this.interrupting);
    interrupting.delete(topic);
    this.interrupting = interrupting;
    if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else if (outcome.kind === "uncertain") this.showToast(`${outcome.message} The turn may have ended; check its chat before trying again.`, true);
    else {
      const last = this.state.messages[topic]?.at(-1);
      if (last) this.interrupted = new Map(this.interrupted).set(topic, last.id);
    }
    this.changed();
    return outcome;
  }

  /** Resumes an exited conversation from history. Launches are never retried. */
  async resumeAgent(entry: HistoryEntry): Promise<RequestOutcome> {
    // It reads as starting from now on, here and in its chat.
    const key = resumeKey(entry);
    this.resuming = new Map(this.resuming).set(key, { key, topic: entry.topic, since: Date.now() });
    this.changed();
    setTimeout(() => this.settleStarting() && this.changed(), RESUME_WAIT);
    const outcome = await this.call("agents", "resume", { id: entry.id }, 60);
    if (outcome.kind === "failed" && this.resuming.has(key)) {
      const resuming = new Map(this.resuming);
      resuming.delete(key);
      this.resuming = resuming;
    }
    if (outcome.kind === "done") {
      this.showToast(`Resuming ${entry.title || "the conversation"}`);
      const topic = entry.topic;
      if (topic && !this.state.messages[topic]?.length) {
        this.awaitingHistory = new Set(this.awaitingHistory).add(topic);
        this.changed();
        // History may never come, such as for providers without transcripts.
        setTimeout(() => {
          const awaiting = new Set(this.awaitingHistory);
          if (awaiting.delete(topic)) {
            this.awaitingHistory = awaiting;
            this.changed();
          }
        }, 30_000);
      }
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} It may be resuming; check the list before trying again.`, true);
    this.refreshHistory();
    return outcome;
  }

  private markDeleting(entry: HistoryEntry, phase?: "planning" | "deleting") {
    const deleting = new Map(this.deleting);
    if (phase) deleting.set(resumeKey(entry), phase);
    else deleting.delete(resumeKey(entry));
    this.deleting = deleting;
    this.changed();
  }

  /** What deleting an exited conversation removes, for the owner to confirm; a failure is a toast. */
  async planDeletion(entry: HistoryEntry): Promise<DeletionPlan | undefined> {
    this.markDeleting(entry, "planning");
    const outcome = await this.call("agents", "delete_plan", { id: entry.id });
    this.markDeleting(entry);
    const plan = outcome.kind === "done" ? parseDeletionPlan(outcome.value) : undefined;
    if (plan) return plan;
    this.showToast(outcome.kind === "done" ? "The server sent a deletion this client cannot read" : outcome.message, true);
    // A stale handle or a changed entry reads right after the next listing.
    this.refreshHistory();
    return undefined;
  }

  /** Deletes an exited conversation as the plan the owner confirmed says. Never resent. */
  async deleteConversation(entry: HistoryEntry, plan: DeletionPlan) {
    this.markDeleting(entry, "deleting");
    const outcome = await this.call("agents", "delete", { plan: plan.plan }, 60);
    this.markDeleting(entry);
    if (outcome.kind === "done") {
      // Its row goes now; its app chat goes with the server's topic_deleted.
      this.history = this.history?.filter((e) => e.id !== entry.id && !(entry.conversationKey && e.conversationKey === entry.conversationKey));
      this.showToast(`Deleted ${plan.title || entry.title}`);
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} It may have been deleted; check the list before trying again.`, true);
    this.refreshHistory();
    if (this.overview) this.refreshOverview();
  }
}

export const store = new AppStore();

/** Re-renders when the selected value changes; selectors must return stable values. */
export function useApp<T>(select: (store: AppStore) => T): T {
  return useSyncExternalStore(store.subscribe, () => select(store));
}

/** Re-renders on any change, for components that read many fields. */
export function useVersion(): AppStore {
  useSyncExternalStore(store.subscribe, () => store.version);
  return store;
}
