// The app's model: one connection, the synchronized chat state, and every
// action the screens take. Components read it through `useApp`.
import { useSyncExternalStore } from "react";
import * as chat from "../kit/chatState";
import { displayName } from "../kit/chatState";
import type * as Wire from "../kit/wire";
import { type Blob as WireBlob, type Choice, type Message, type MessageKind, fromWire, isBlank, isFinal, notifies, sourceLabel } from "../kit/models";
import { type SchedulerStatus } from "../kit/schedules";
import {
  type HistoryEntry,
  type Pins,
  type ProjectSession,
  type Resuming,
  conversationHash,
  historyMoved,
  parseHistory,
} from "../kit/support";
import { type MentionRef, photoOutgoing, photoRefs } from "../kit/mentions";
import { type LaunchOptions, parseHarnesses, withHarnesses } from "../kit/launch";
import { setKnownHarnesses } from "../kit/harnesses";
import { above, toggleFold } from "../kit/teams";
import { chatVisit, projectVisit, readVisits, withVisit } from "../kit/switcher";
import { type ProjectFile, parseProjectFiles } from "../kit/projectFiles";
import { type TaskList } from "../kit/tasks";
import { type CommandList } from "../kit/commands";
import { type AlertSound, soundFor } from "../kit/alerts";
import * as webPush from "./push";
import { type HomePin, type OpenedPage, linkedPageName, linkedPinName, parseHomePins } from "../kit/pages";
import { type Ref, type Reference, anchored, linkedReference, parseReference, refTopic, replyAnchor, withoutReferenceLink } from "../kit/references";
import { AlertPlayer } from "./alerts";
import { closeMedia } from "./viewer";
import { keptMedia } from "./kept";
import { MediaGrants } from "./media";
import { MarkStore } from "./marks";
import type { VoiceNote } from "./recorder";
import { type Credentials, type LinkState, type NetworkPath, type SendDelivery, Session, pathReconnects } from "./session";
import { carryOver, type CarryTopic, Endpoints, type WorkerAddress } from "../kit/connect";
import { workerIcon, workerIconValid } from "../kit/workers";
import { Speaker, VoiceMode } from "./speech";
import { type TransportModule, VoiceCall } from "./voice/call";
import { elevenLabs } from "./voice/elevenlabs";
import { commandFrame, earcon, markdownOf, withoutAgentLines } from "./command";
import { CommandLine } from "./commandLine";
import { testMs } from "./words";
import { VadListener } from "./vadListener";
import { type BindingId, MAC, type Overrides, boundLetters, readOverrides, rebind } from "../kit/keymap";
import { BlobCache, base64ToBlob, blobToBase64, credentials, draftAttachments, draftAttachmentsLabel, keptVoice, persistStorage, persistence, readLocal, writeLocal } from "./storage";
import { Subtitles } from "./subtitles";
import { UploadFailed, UploadStopped, VideoUploads, uploads as uploaded } from "./upload";
import { type KeptVoice, boundKept } from "../kit/voice";
import { repeatsEnded, type Job, type SandboxHost, type SandboxProject } from "../kit/sharing";
import { BUSY_RETRY_MS, isRead } from "../kit/retry";
import { AgentsSlice } from "./slices/agents";
import { PagesSlice } from "./slices/pages";
import { SchedulesSlice } from "./slices/schedules";
import { SharingSlice } from "./slices/sharing";
import { HostsSlice } from "./slices/hosts";
import type { SandboxRuntimes, WorkerHosts } from "../kit/hosts";
import type { Overview } from "../kit/people";
import { type UiHeld, UiSlice } from "./slices/ui";
import { draftAfter } from "../kit/forward";
import { type UiContribution, pageLink } from "../kit/ui";

const FETCH_PREFIX = "fetch:";
/** How long a given-up fetch waits before a change of the chats offers it again. */
const fetchAgainMs = () => testMs("FETCH_AGAIN", 10_000);

/** Hears a page's new saved value. */
export type PageStateListener = (value: unknown) => void;

export type Route =
  | { kind: "home" }
  | { kind: "topic"; topic?: string }
  | { kind: "project"; project: string }
  | { kind: "tasks"; project?: string; task?: string }
  | { kind: "schedules"; project?: string }
  | { kind: "schedule"; id: string; project?: string }
  | { kind: "plugin"; plugin: string; page: string }
  | { kind: "history" }
  | { kind: "settings"; section?: "connections" | "shortcuts" }
  | { kind: "people"; person?: string; project?: string; owner?: string }
  /** Hosts made as VMs; one by its worker's name (`""`: the one the app is relayed through) and its name. */
  | { kind: "hosts"; worker?: string; host?: string }
  | { kind: "items"; plugin: string; page: string }
  /** A pages-folder page by name in the viewer with its chat; `preview`: sending and saving off, no chat. */
  | { kind: "page_view"; page: string; preview?: boolean; topic?: string }
  | { kind: "command" };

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
    case "hosts":
      // `hosts`, `hosts/_/NAME` (the relayed-through worker's), `hosts/WORKER/NAME`.
      return route.host ? `hosts/${route.worker ? encodeURIComponent(route.worker) : "_"}/${encodeURIComponent(route.host)}` : "hosts";
    case "items":
      return `items/${encodeURIComponent(route.plugin)}/${encodeURIComponent(route.page)}`;
    case "plugin":
      return `p/${encodeURIComponent(route.plugin)}/${encodeURIComponent(route.page)}`;
    case "page_view":
      // `view/PAGE`, with its chat when messaging named one: `view/PAGE/TOPIC`.
      return `${route.preview ? "preview" : "view"}/${encodeURIComponent(route.page)}${route.topic ? `/${encodeURIComponent(route.topic)}` : ""}`;
    case "people":
      // `people/NAME`, `people/OWNER/PROJECT` (a person's project), `project/PROJECT/sharing` (mine).
      if (route.project) return route.owner ? `people/${encodeURIComponent(route.owner)}/${encodeURIComponent(route.project)}` : `project/${encodeURIComponent(route.project)}/sharing`;
      return route.person ? `people/${encodeURIComponent(route.person)}` : "people";
    default:
      return route.kind;
  }
}

/** Routes an app link names: `vendetta://<route>` as iOS takes them, the voice links, and items. */
const LINK_ROUTES = new Set(["topic", "root", "project", "tasks", "task", "schedules", "schedule", "settings", "people", "hosts", "connections", "items", "overview", "voice", "shortcuts"]);

/** This client's own address for a `vendetta://` link to one of its screens; nothing for any other link. */
export function appLink(href: string): string | undefined {
  // A plugin's page: `vendetta://page/PLUGIN/PAGE`.
  const page = pageLink(href);
  if (page) return `#/${routePath({ kind: "plugin", ...page })}`;
  const match = /^vendetta:\/\/([^/?#]+)(\/[^?#]*)?$/i.exec(href.trim());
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
      if (rest[0] && rest[1] === "sharing") return { kind: "people", project: decodeURIComponent(rest[0]) };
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
    case "p":
      // A plugin's page: `p/<plugin>/<page>`.
      return rest[0] && rest[1] ? { kind: "plugin", plugin: decodeURIComponent(rest[0]), page: decodeURIComponent(rest[1]) } : { kind: "home" };
    case "view":
    case "preview":
      // A pages-folder page in the viewer: `view/<page>`, or `preview/<page>` with sending and saving off.
      return rest[0] ? { kind: "page_view", page: decodeURIComponent(rest[0]), ...(head === "preview" ? { preview: true } : {}), ...(rest[1] ? { topic: decodeURIComponent(rest[1]) } : {}) } : { kind: "home" };
    case "history":
      return { kind: "history" };
    case "command":
      return { kind: "command" };
    case "people": {
      const [person, project] = rest.map(decodeURIComponent);
      if (person && project) return { kind: "people", project, owner: person };
      return person ? { kind: "people", person } : { kind: "people" };
    }
    case "settings":
      return { kind: "settings" };
    case "hosts": {
      const [worker, host] = rest.map(decodeURIComponent);
      return host ? { kind: "hosts", worker: worker === "_" ? "" : worker, host } : { kind: "hosts" };
    }
    case "connections":
    case "shortcuts":
      return { kind: "settings", section: head };
    case "items":
      // A connection's rows, from its page on Connections: `items/<plugin>/<page>`.
      return rest[0] && rest[1] ? { kind: "items", plugin: decodeURIComponent(rest[0]), page: decodeURIComponent(rest[1]) } : { kind: "settings", section: "connections" };
    case "schedule":
      return tail ? { kind: "schedule", id: tail } : { kind: "schedules" };
    default:
      return { kind: "home" };
  }
}

/** An attachment prepared for upload. */
export interface Outgoing {
  kind: "photo" | "voice" | "document" | "video";
  mime: string;
  data: Blob;
  fileName?: string;
  duration?: number;
  /** An uploaded video's or large file's upload ID, once its upload started: sending again resumes it. */
  upload?: string;
}

/** Attachments as `send` and `agents create` carry them; a video or large file by its complete upload, without its bytes. */
export function uploads(attachments: Outgoing[]): Promise<Wire.Upload[]> {
  return Promise.all(
    attachments.map(async (a) => {
      if (uploaded(a)) {
        if (!a.upload) throw new Error("It goes once it is uploaded");
        return { kind: a.kind, mime: a.mime, upload: a.upload, ...(a.fileName ? { file_name: a.fileName } : {}) };
      }
      const value: Wire.Upload = { kind: a.kind, mime: a.mime, data: await blobToBase64(a.data) };
      if (a.fileName) value.file_name = a.fileName;
      if (a.duration !== undefined) value.duration = a.duration;
      return value;
    }),
  );
}

/** The page a message is sent from: its blob, and its title for the chat. */
/** The Progress item a reply goes to: its chat, its plan's and its own `id`, and its text for the quote. */
export interface ProgressReply {
  topic: string;
  plan: string;
  item: string;
  text: string;
}

/** What an owner message replies to: a message's ID, or a Progress item. */
export type ReplyTarget = string | Pick<ProgressReply, "plan" | "item" | "text">;

export interface PageOrigin {
  blob: string;
  title: string;
}

/** A narration's piece of audio, base64, with the server's estimate of the whole reading's seconds. */
type NarrationPart = { index: number; mime: string; data: string; length?: number };

/** What the inspector shows beside a chat, besides its usage: its terminal or team. */
export type InspectorView = "terminal" | "team";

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

/** A look at an agent's terminal (`/read`), whose reply the app shows in a sheet, never the chat. */
export interface Inspection {
  token: number;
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

/** A send whose connection dropped before Vendetta confirmed it: shown failed, to send again by hand. */
export const UNCONFIRMED = "Not confirmed";
/** A send Vendetta lost in a restart, as `lost` names it. */
type LostSend = { client_id: string; id: string; topic?: string | null };

/** A send's uploads' IDs, from its client ID, so sending it again finds what Vendetta holds (1 to 64 characters). */
export const uploadId = (clientId: string, index: number) => `${clientId}-${index}`;

/** Why a failed send of a page's marks does not go again from its chat. */
const PAGE_MARKS_AGAIN = "Send the marks again from their page.";

/** What Vendetta did with a send once it passed it on: what kept it to send again goes. */
const PASSED_ON = new Set(["delivered", "accepted", "rejected"]);

type Listener = () => void;

/**
 * An agent's alert, or a message for another chat while this tab is in front, shown over a
 * screen that hides its chat: the message, its chat's name, and an alert's sound.
 */
export interface AlertNotice {
  id: number;
  message: Message;
  /** The chat's name, or for a root-chat alert what sounded it: "From bambu-watch-p1p". */
  chat: string;
  /** `chat` names the alert's source, not its chat. */
  source?: boolean;
  /** An alert's sound; a message has none. */
  sound?: AlertSound;
  /** A message's preview, in place of its text. */
  text?: string;
}

/** Pages shown full screen over a chat, which hide it as another screen does. */
function pagesOpen(): Element[] {
  return typeof document.querySelectorAll === "function" ? [...document.querySelectorAll("dialog.dialog--page[open]")] : [];
}

/** How long the alert banner shows, as iOS shows it. */
export const ALERT_NOTICE_MS = 8000;
/** How long a message for another chat shows in the page. */
export const MESSAGE_NOTICE_MS = 5000;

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
  /** The worker serving directly while the coordinator does not answer; null on the paired server. */
  direct: WorkerAddress | null = null;
  /** A coordinator pairing's endpoints: which worker serves, and which workers its chats can reach. */
  endpoints?: Endpoints;
  /** Whether the paired server is a coordinator: it named workers to fall back to. */
  coordinator = false;
  /** The worker the app is paired with (`self_worker`): it never falls back, and other workers' chats are read-only. */
  pairedWorker?: string;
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
  /** The etag of the `projects` read held, which the next read names. */
  projectsEtag?: string;
  projectsError?: string;
  projectsLoading = false;
  /** The server's harnesses, as its snapshot, welcome, or latest `harnesses` event says. */
  harnesses: Wire.Harness[] = [];
  /** What a new agent can start with, read once a connection needs it. */
  launchOptions?: LaunchOptions;
  launchOptionsPending: Promise<void> | undefined;
  history?: HistoryEntry[];
  /** The etag of the `history` read held, which the next read names. */
  historyEtag?: string;
  historyError?: string;
  historyLoading = false;
  /** Every project colour the server keeps, as `project_colors` last said. */
  projectColors?: Wire.ProjectColor[];
  /** Every project's vendetta.toml, as the server last listed or pushed them. */
  projectFiles?: ProjectFile[];
  /** Project file actions waiting on Vendetta, by `folder` or `folder agent:id`. */
  fileBusy: ReadonlySet<string> = new Set();
  colorsRead?: Promise<void>;
  colorsStale = false;
  /** Chats of just-resumed conversations, empty until their history arrives. */
  awaitingHistory = new Set<string>();
  /** Conversations resumed here, by key: they read as starting until the server shows them live. */
  resuming: ReadonlyMap<string, Resuming> = new Map();
  /** New agents' chats Create replied with, until they arrive: the chat shows them starting meanwhile. */
  opening: ReadonlySet<string> = new Set();
  /** Chats whose failed start is being retried, until Vendetta answers. */
  startRetries: ReadonlySet<string> = new Set();
  /** Chats being made ephemeral or no longer, until Vendetta answers. */
  ephemeraling: ReadonlySet<string> = new Set();
  /** The agents chosen on the chat list while selecting, in the order chosen; none while not selecting. */
  selection?: readonly string[];
  /** Chats whose new names Vendetta has not confirmed yet. */
  renaming: ReadonlySet<string> = new Set();
  /** Chats whose agents are being stopped, until Vendetta answers. */
  stopping: ReadonlySet<string> = new Set();
  /** Chats whose agents are being force stopped, until Vendetta answers. */
  forceStopping: ReadonlySet<string> = new Set();
  /** Chats whose agents are being restarted, until Vendetta answers. */
  restarting: ReadonlySet<string> = new Set();
  /** Chats whose agents' turns are being interrupted, until Vendetta answers. */
  interrupting: ReadonlySet<string> = new Set();
  /**
   * Chats whose turn this device interrupted, with the newest message then: the
   * server adds nothing for an interrupt, so the chat marks it here until a newer message.
   */
  interrupted: ReadonlyMap<string, string> = new Map();
  /** Chats whose agents are being muted or unmuted, until Vendetta answers. */
  muting: ReadonlySet<string> = new Set();
  /** Chats, or history entries without one by conversation key, being kept or no longer, until Vendetta answers. */
  keeping: ReadonlySet<string> = new Set();
  /** Chats and history entries being deleted, by chat or, without one, by conversation key. */
  deleting: ReadonlySet<string> = new Set();
  pairingError?: string;
  inspection?: Inspection;
  /** The inspector beside a chat, where there is room for it: shown unless the owner hid it, remembered. */
  inspectorOpen: boolean = readLocal<unknown>("inspectorOpen", true) !== false;
  /** The owner's own keyboard shortcuts, where they differ from the defaults. */
  shortcuts: Overrides = readOverrides(readLocal<unknown>("shortcuts", null), MAC);
  /** The keyboard's own dialog open: the chat switcher or the shortcuts' cheat sheet. */
  keyboard?: "switcher" | "cheatSheet";
  /** What the switcher opens with, once: the text typed in the chat list's search box. */
  switcherQuery = "";
  /** Settings is recording a shortcut: no shortcut runs meanwhile. */
  recordingShortcut = false;
  /** The inspector's view beside a chat, kept across chats and reloads. */
  inspectorView: InspectorView | undefined = (["terminal", "team"] as const).find((v) => v === readLocal<unknown>("inspectorView", null));
  /** The chat whose managers are being changed: its dialog outlives the row it opened from, which moves as they change. */
  editingManagers?: string;
  voiceMode?: VoiceMode;
  /** A voice call, where the server offers them (`features.voice_conversation`): voice mode then starts one. */
  voiceCall?: VoiceCall;
  voiceConversation = false;
  /** `features.worker_outdated`: the worker still runs a binary an install replaced, so the chats ask for a restart. */
  workerOutdated = false;
  /** The transport kinds a call offers, most preferred first; tests replace them. */
  voiceTransports: TransportModule[] = [elevenLabs()];
  /** Command mode: an open line to the Master on this device, since when, and the agent open beside it by chat and conversation hash. */
  command?: { since: number; lookingAt?: { topic: string; hash?: string } };
  /** Where the owner was when command mode began: where ending it returns. */
  commandFrom?: Route;
  /** Command mode's cards, words, read-backs, and tick, while it is on. */
  commandLine?: CommandLine;
  readonly speaker = new Speaker();
  readonly blobs = new BlobCache();
  /** Streaming URLs for videos and audio files, one per blob, reused until near expiry. */
  readonly media = new MediaGrants({
    ask: (blob) => this.request({ type: "media", blob }, 20),
    // A worker serving directly grants its own media, on its own origin.
    endpoint: () => this.direct?.url ?? this.server,
    epoch: () => this.state.epoch,
    online: () => this.isOnline,
  });
  /** The owner's mark drafts and marked sends, kept until accepted. */
  readonly marks: MarkStore = new MarkStore(this);
  /** The owner's videos and large files uploading before the message that names them. */
  readonly videoUploads = new VideoUploads({ send: (frame) => this.sendFrame(frame), online: () => this.isOnline });
  /** How much of each message's uploads Vendetta holds, 0 to 1, by client ID, while they upload. */
  uploading: ReadonlyMap<string, number> = new Map();
  /** How much of a new agent's uploads Vendetta holds, 0 to 1, while they upload. */
  creatingUpload?: number;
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
  /** What each chat's draft has attached, as the chat list names it ("2 attachments"); the attachments are on this device. */
  draftMedia: Record<string, string> = readLocal("draftMedia", {});
  collapsed: string[] = readLocal("collapsed", []);
  /** The chat list's folded project sections, by group: two projects may share a name. */
  collapsedProjects: string[] = readLocal("collapsedProjects", []);
  /** Projects whose every agent the list shows, past Agents per project, since See all. */
  expandedProjects: string[] = readLocal("expandedProjects", []);
  /** Managers whose teams are folded beneath them on this device, by chat. */
  foldedTeams: string[] = readLocal("foldedTeams", []);
  /** When this device last showed each chat and project page, the newest few: the jump dialog's order. */
  visits: Record<string, number> = readVisits(readLocal("visits", {}));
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
  /** The tool calls agents made show in chats, between their responses; this device's choice. */
  showToolCalls: boolean = readLocal("showToolCalls", true);
  /** The Progress item the composer replies to, in its chat; one reference at a time, so a replied-to message clears it. */
  progressReply?: ProgressReply;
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
  /** Pages followed for their saved state (`watch`), by name: the blob watched, who hears each change, and the last value heard as JSON. */
  readonly pageWatch = new Map<string, { blob: string; listeners: Set<PageStateListener>; last?: string; on?: boolean }>();
  /** The page a `?page=<name>` link opened, full size over whatever shows. */
  linkedPage?: OpenedPage;
  /** A page the address names, opened once connected, even after pairing. */
  pageLink = linkedPageName(location.search);
  /** The owner's Home Screen pins, as the server last listed them; kept for the next load, since a reconnect replays only what changed. */
  homePins: HomePin[] = parseHomePins(readLocal<unknown>("homePins", []));
  /** The Home Screen pin a `?pin=<name>` address shows full screen, without the app around it. */
  pinView = linkedPinName(location.search);
  /** A chat or reply the address names with `?conversation=…&reply=…`, opened once paired. */
  private referenceLink = linkedReference(location.search);
  /** The reply a reference asked the open chat to show; the chat takes it once. */
  focus?: Focus;
  openingLink = false;
  appearance: "system" | "light" | "dark" = readLocal("appearance", "system");
  /** People and what is shared, as the People screens last read them. */
  overview?: Overview;
  overviewError?: string;
  overviewAsked?: number;
  /** Sandbox projects by person (`""` for this one's own), as last listed. */
  sandboxes: Readonly<Record<string, SandboxProject[]>> = {};
  /** The hosts a new sandbox project can run on, by person as `sandboxes` ("" for one's own); none for a person. */
  sandboxHosts: Readonly<Record<string, SandboxHost[]>> = {};
  sandboxesError?: string;
  /** What a new sandbox project can run on here, as last read. */
  runtimes?: SandboxRuntimes;
  /** The coordinator's workers with their OS and icon, as its last `workers` named them, kept between
   *  runs so icons draw before the first snapshot; none without one. */
  workerList: readonly WorkerAddress[] = readLocal<WorkerAddress[]>("workerList", []);
  /** Each worker's options and made hosts, the relayed-through one first. */
  hostWorkers: readonly WorkerHosts[] = [];
  hostsLoading = false;
  /** Jobs on other workers, by id, as `jobs list {at}` last read them. */
  remoteJobs: Readonly<Record<string, Job>> = {};
  /** The ids of other workers' jobs being polled now. */
  followedJobs = new Set<string>();
  /** Sharing and people requests waiting on Vendetta, by a key naming what they act on. */
  sharingBusy: ReadonlySet<string> = new Set();
  /** Plugin actions waiting on their plugin, by `uiBusyKey`. */
  uiBusy: ReadonlySet<string> = new Set();

  /** The plugin UI's contributions, as the newest `ui` frame listed them; `uiContributions()` gives them while the layer is offered. */
  uiSlots: UiContribution[] = [];
  /** Plugin pages shown or shown before, by `plugin/page`. */
  uiPages: ReadonlyMap<string, UiHeld> = new Map();
  /** How many screens show each plugin page, by `plugin/page`: patches come while any does. */
  uiOpen = new Map<string, number>();
  /** The newest `ui_open` asked for each page, whose reply alone is taken. */
  uiAsked = new Map<string, string>();

  /** Each chat's slash commands for the composer's suggestions, by topic; a new connection drops them. */
  commands: ReadonlyMap<string, ChatCommands> = new Map();
  /** Bumped on every change so `useApp` selectors re-run. */
  version = 0;

  private listeners = new Set<Listener>();
  private session?: Session;
  private saveTimer?: ReturnType<typeof setTimeout>;
  /** Requests waiting for their reply; `again`, one sent again once, under its own ID, should its connection drop first. */
  private requests = new Map<string, { resolve: (o: RequestOutcome) => void; timer: ReturnType<typeof setTimeout>; part?: (part: NarrationPart) => void; again?: { frame: Record<string, unknown>; sent: boolean } }>();
  /**
   * The owner's sends written to a connection and not yet answered, by client
   * ID: should it drop, each goes again once on the next, under that ID, which
   * Vendetta runs at most once. `again` once it has.
   */
  private unanswered = new Map<string, { frame: Record<string, unknown>; again: boolean }>();
  /** Sends a restart lost that this browser could not send again, said once per page load. */
  private lostUnsendable = new Set<string>();
  /** Pages' sends waiting for Vendetta to take them, by client ID. */
  private pageSends = new Map<string, { resolve: (o: RequestOutcome) => void; timer: ReturnType<typeof setTimeout> }>();
  private blobWaiters = new Map<string, ((url: string | undefined) => void)[]>();
  /** Each pending fetch's deadline: a reply lost to a reconnect fails it, never a later fetch of the same attachment. */
  private blobDeadlines = new Map<string, ReturnType<typeof setTimeout>>();
  /** Attachments a view gave up fetching, with when: asked again once the chats change `fetchAgainMs` later. */
  private unfetched = new Map<string, number>();
  /** How often each given-up attachment was offered again: a view showing it fetches once more when this grows. */
  readonly fetchRounds = new Map<string, number>();
  private localUploads = new Map<string, Outgoing[]>();
  /** The owner's voice notes kept in this browser until Vendetta accepts them, the newest 20 within 7 days. */
  private kept: KeptVoice[] = [];
  /** Kept notes are read from storage; until then nothing is written over them. */
  private keptReady = false;
  /** The voice limit last saved, so it is written only when it changes. */
  private voiceLimit = readLocal<number | undefined>("voiceMaxSeconds", undefined);
  /** Failed messages being sent again, so a second click does not send them twice. */
  private retrying = new Set<string>();
  /** Callers waiting for the full state a refresh asked for. */
  private refreshing: ((ok: boolean) => void)[] = [];
  private refreshes = 0;
  private suppressed = new Set<string>();
  private shown?: { state: chat.ChatState; resuming: ReadonlyMap<string, Resuming>; view: chat.ChatState };
  private historyRecheck?: ReturnType<typeof setTimeout>;
  private historyChanged?: ReturnType<typeof setTimeout>;

  /** Reads the history held again shortly, once for a burst of chat changes. */
  private historySoon() {
    if (this.historyChanged) return;
    this.historyChanged = setTimeout(() => {
      this.historyChanged = undefined;
      if (this.isOnline) void this.refreshHistory();
    }, 300);
  }
  private foreground = document.visibilityState === "visible" && document.hasFocus();
  /** Bumped when the commands are dropped, so a list asked for before is not kept. */
  commandsGeneration = 0;

  /** Shares events taken, so a list reply older than one is dropped. */
  sharesEvents = 0;
  /** Shares this person is leaving, whose going is theirs and needs no toast. */
  leaving = new Set<string>();
  /** Share ends this app said, for 15 s, so Vendetta's own toast for one is dropped. */
  ended: { by: string; at: number }[] = [];
  /** When the projects' colours were last read. */
  colorsAt = 0;

  constructor() {
    webPush.onOpen((target) => {
      window.focus();
      this.openPush(target);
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
        // A send the page ended before Vendetta answered is no longer on its way:
        // it waits as failed for the owner to send again or discard.
        this.state = chat.failUnconfirmed(saved)[0];
      }
      this.loaded = true;
      this.changed();
      this.start();
      this.voiceLink();
      this.conversationLink();
      this.pushLink();
      this.openLinkedReference();
    });
    window.addEventListener("hashchange", () => {
      // A key took this address up already ([`catchUpRoute`]).
      const caught = this.caughtUp === location.hash;
      this.caughtUp = undefined;
      if (!caught) this.followHash();
    });
    this.noteVisit();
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

  /** `#/push/<topic>[/<fleet key>]`, the page the service worker opens for a clicked push: opens its chat. */
  pushLink(): boolean {
    const target = webPush.parsePushLink(location.hash);
    if (!target || !this.hasCredentials) return false;
    this.route = parseRoute("#/" + routePath(this.route));
    history.replaceState(null, "", "#/" + routePath(this.route));
    this.openPush(target);
    return true;
  }

  /** A clicked push waiting for its chat to be listed, and the address it was clicked from. */
  private pendingPush?: { target: webPush.PushTarget; from: string };

  /**
   * Opens a clicked push's chat, by its fleet key first, since the push may come from another
   * endpoint of the fleet. A chat not listed yet, as when the page has just loaded, opens once
   * it is, within 30 s, unless the owner went elsewhere meanwhile.
   */
  openPush(target: webPush.PushTarget) {
    this.pendingPush = undefined;
    const resolved = webPush.resolvePush(target, this.state.topics);
    if (resolved !== "wait") return this.show({ kind: "topic", topic: resolved.topic });
    const pending = { target, from: location.hash };
    this.pendingPush = pending;
    setTimeout(() => {
      if (this.pendingPush !== pending) return;
      this.pendingPush = undefined;
      if (location.hash !== pending.from) return;
      this.showToast(this.isOnline ? "That chat is no longer in Vendetta" : "Couldn’t reach Vendetta to open that chat", true);
    }, testMs("PUSH_WAIT", 30_000));
  }

  /** A waiting push's chat is listed now. */
  private openPendingPush() {
    const pending = this.pendingPush;
    if (!pending) return;
    const resolved = webPush.resolvePush(pending.target, this.state.topics);
    if (resolved === "wait") return;
    this.pendingPush = undefined;
    if (location.hash === pending.from) this.show({ kind: "topic", topic: resolved.topic });
  }

  /** The `?conversation=…&reply=…` the page was opened with; the address loses it at once. */
  private openLinkedReference() {
    const reference = this.referenceLink;
    if (!reference || !this.hasCredentials) return;
    this.referenceLink = undefined;
    history.replaceState(history.state, "", withoutReferenceLink(location.href));
    void this.openReferenced(reference);
  }

  /** A `vendetta://conversation/…` link a message holds: the chat its `refs` give, else the one history names. */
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
    for (const topic of Object.values(this.state.topics)) if (topic.conversation === hash) return topic.id;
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
    if (!loaded) return this.showToast("Couldn’t reach Vendetta to open that conversation", true);
    this.history = loaded;
    this.historyError = undefined;
    this.changed();
    const entry = await match(loaded);
    if (entry) open(entry);
    else this.showToast("That conversation is no longer in Vendetta’s history", true);
  }

  /** `#/voice` talks to Master from wherever you are; `#/voice/<topic>` opens that chat to talk there. */
  voiceLink(): boolean {
    const match = /^#\/voice(?:\/(.+))?$/.exec(location.hash);
    if (!match || !this.hasCredentials) return false;
    const topic = match[1] ? decodeURIComponent(match[1]) : undefined;
    history.replaceState(null, "", topic ? `#/topic/${encodeURIComponent(topic)}` : location.pathname + location.search + (this.route.kind === "home" ? "#/" : "#/" + routePath(this.route)));
    if (topic) this.route = { kind: "topic", topic };
    this.noteVisit();
    this.startVoiceMode(topic ?? this.masterTopic);
    this.changed();
    return true;
  }

  /** Remembers that the chat or project page on screen was shown now, for the jump dialog. */
  noteVisit() {
    const key = this.route.kind === "topic" && this.route.topic ? chatVisit(this.route.topic) : this.route.kind === "project" ? projectVisit(this.route.project) : undefined;
    if (!key) return;
    this.visits = withVisit(this.visits, key, Date.now());
    writeLocal("visits", this.visits);
  }

  /** Unfolds the chat list where it lists a chat: its projects and every team above it. */
  reveal(topic: string) {
    if (!this.state.topics[topic]) return;
    const listing = new Set(chat.tree(this.view, "", true).sections.filter((s) => s.topics.some((t) => t.id === topic)).map((s) => s.id));
    this.unfold(listing, new Set(above(this.state, topic)));
  }

  /** Unfolds a project in the chat list: each of its sections, folded by their group. */
  revealProject(project: string) {
    this.unfold(new Set(chat.tree(this.view, "", true).sections.filter((s) => s.title === project).map((s) => s.id)), new Set());
  }

  private unfold(projects: ReadonlySet<string>, managers: ReadonlySet<string>) {
    const collapsed = this.collapsedProjects.filter((p) => !projects.has(p));
    const folded = this.foldedTeams.filter((m) => !managers.has(m));
    if (collapsed.length === this.collapsedProjects.length && folded.length === this.foldedTeams.length) return;
    if (collapsed.length !== this.collapsedProjects.length) writeLocal("collapsedProjects", (this.collapsedProjects = collapsed));
    if (folded.length !== this.foldedTeams.length) writeLocal("foldedTeams", (this.foldedTeams = folded));
    this.changed();
  }

  /** The icon worker `id` is drawn with: the owner's pick, else its OS's. */
  workerIconOf(id: string): string {
    return workerIcon(this.workerList.find((worker) => worker.id === id));
  }

  /** Gives worker `id` the owner's icon, a built-in one or one emoji, or its OS's default with null:
   *  undefined once the coordinator took it, else what to show. */
  async setWorkerIcon(id: string, icon: string | null): Promise<string | undefined> {
    if (icon !== null && !workerIconValid(icon)) return "Pick one of the icons or a single emoji.";
    const outcome = await this.call("workers", "set_icon", { id, icon });
    if (outcome.kind === "done") return undefined;
    if (outcome.kind === "failed" && outcome.reason === "coordinator_unreachable") return "The coordinator can't be reached, so icons can't change until it's back.";
    if (outcome.kind === "failed" && outcome.reason === "admin_only") return "Only the admin's devices can change a worker's icon.";
    return outcome.message;
  }

  /** The chats of the endpoint switched away from, until the new one's snapshot is in. */
  private carryFrom?: CarryTopic[];

  private carryTopics(): CarryTopic[] {
    return Object.values(this.state.topics).map((topic) => ({ id: topic.id, fleet_key: topic.fleetKey }));
  }

  /** When the open chat stops waiting for the new endpoint to name it. */
  private carryUntil = 0;

  /** Whether chat `topic` is open and waits for the new endpoint to name it. */
  carrying(topic: string | undefined): boolean {
    return !!this.carryFrom && this.route.kind === "topic" && this.route.topic === topic;
  }

  /** Moves the open chat and the drafts to the new endpoint's chats of the same conversations.
   *  A just-started endpoint may name the open chat only after its snapshot: the chat stays
   *  open, its draft kept, until a later change names it, and closes after `CARRY_MS`. */
  private carry(before: CarryTopic[]) {
    const open = this.route.kind === "topic" ? this.route.topic : undefined;
    const carried = carryOver(open, this.drafts, before, this.carryTopics());
    if (JSON.stringify(carried.drafts) !== JSON.stringify(this.drafts)) {
      this.drafts = carried.drafts;
      writeLocal("drafts", carried.drafts);
    }
    const waiting = !!open && !carried.open && !this.state.topics[open];
    if (waiting && Date.now() < this.carryUntil) return;
    this.carryFrom = undefined;
    if (open && carried.open !== open) this.show(carried.open ? { kind: "topic", topic: carried.open } : { kind: "home" }, true);
    this.changed();
  }

  /** The address that changed, as the screen shown. */
  private followHash() {
    if (this.voiceLink() || this.conversationLink() || this.pushLink()) return;
    const before = this.route;
    this.route = parseRoute(location.hash);
    // Ending the line goes back to where the owner was.
    if (this.route.kind === "command" && before.kind !== "command") this.commandFrom = before;
    if (this.route.kind === "command") this.enterCommand();
    else if (this.command) this.leaveCommand();
    // A reference's reply is shown only by the chat it opened.
    if (this.focus && !(this.route.kind === "topic" && this.route.topic === this.focus.topic)) this.focus = undefined;
    this.sendPresence();
    if (this.route.kind === "topic") this.markRead(this.route.topic);
    this.noteVisit();
    this.changed();
  }

  /** The address `catchUpRoute` took up before its `hashchange`. */
  private caughtUp?: string;

  /**
   * Takes up an address changed since the screen was drawn, before its `hashchange`, which a
   * browser may run after a key pressed meanwhile: whether it did. The key then acts on the
   * screen the address names.
   */
  catchUpRoute(): boolean {
    if (routePath(parseRoute(location.hash)) === routePath(this.route)) return false;
    this.caughtUp = location.hash;
    this.followHash();
    return true;
  }

  /** Opens an app page; `inPlace` puts it in the shown page's place in the browser's history, as a picker's choice does. */
  show(route: Route, inPlace = false) {
    if (route.kind === "topic" && route.topic && !this.state.topics[route.topic]) return;
    const path = "#/" + routePath(route);
    if (location.hash === path) return;
    if (route.kind === "page_view") this.pageViewFrom = location.hash || "#/";
    if (inPlace) location.replace(path);
    else location.hash = path;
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
  get openChat(): string | undefined {
    return this.route.kind === "topic" ? (this.route.topic ?? "") : undefined;
  }

  /** The address a page in the viewer was opened from, its narrow Back. */
  pageViewFrom?: string;
  /** The chat a page in the viewer shows beside it, or in its open sheet. */
  pageViewChat?: string;

  setPageViewChat(topic: string | undefined) {
    this.pageViewChat = topic;
  }

  isViewing(topic?: string): boolean {
    if (!this.foreground) return false;
    if (this.route.kind === "command") return !!topic && (topic === this.masterTopic || topic === this.command?.lookingAt?.topic);
    if (this.route.kind === "page_view") return !!topic && topic === this.pageViewChat;
    return this.route.kind === "topic" && this.route.topic === topic;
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
    // A coordinator's workers, kept from the last run, for when it does not answer.
    const endpoints = new Endpoints(url);
    this.endpoints = endpoints;
    const saved = readLocal<string | null>("endpoints", null);
    if (saved) endpoints.load(saved);
    this.direct = null;
    this.coordinator = endpoints.hasWorkers();
    this.pairedWorker = endpoints.pairedWorker();
    const session = new Session({
      url,
      endpoints,
      onEndpoint: (direct) => {
        writeLocal("endpoints", endpoints.save());
        const coordinator = endpoints.hasWorkers();
        const paired = endpoints.pairedWorker();
        if (direct?.id === this.direct?.id && coordinator === this.coordinator && paired === this.pairedWorker) return;
        // Another endpoint: its snapshot names the same chats by other ids.
        if (direct?.id !== this.direct?.id) {
          this.carryFrom = this.carryTopics();
          this.carryUntil = 0;
        }
        // A worker that names no `self_worker` any more left its coordinator: its fleet goes.
        if (this.pairedWorker && !paired) this.takeWorkers([]);
        this.direct = direct;
        this.coordinator = coordinator;
        this.pairedWorker = paired;
        this.changed();
      },
      // A worker linked or dropped off: its chats' rows and screens read it.
      onWorkers: (workers) => {
        if (this.takeWorkers(workers)) this.changed();
      },
      credentials: creds,
      resume: () => ({ epoch: this.state.epoch, seq: this.state.seq }),
      known: () => chat.knownKeys(this.state),
      onFrame: (frame, text) => this.handle(frame, text),
      onState: (state) => this.linkChanged(state),
      onFrameError: (error, frame) => this.frameFailed(error, frame),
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

  /** A snapshot's, welcome's, or `workers` event's list; an empty one is no fleet. True if it changed. */
  private takeWorkers(workers: readonly WorkerAddress[]): boolean {
    if (JSON.stringify(workers) === JSON.stringify(this.workerList)) return false;
    this.workerList = workers;
    writeLocal("workerList", workers.length ? workers : null);
    return true;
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
    this.projectColors = undefined;
    this.uiSlots = [];
    this.uiPages = new Map();
    this.projectFiles = undefined;
    this.projects = undefined;
    this.launchOptions = undefined;
    this.dropCommands();
    this.resuming = new Map();
    this.opening = new Set();
    this.startRetries = new Set();
    this.renaming = new Set();
    this.stopping = new Set();
    this.forceStopping = new Set();
    this.restarting = new Set();
    this.interrupting = new Set();
    this.endVoiceMode();
    this.speaker.stop();
    this.drafts = {};
    this.draftMedia = {};
    await draftAttachments.clear();
    writeLocal("draftMedia", null);
    this.collapsed = [];
    this.foldedTeams = [];
    this.foldedFiles = {};
    writeLocal("foldedFiles", null);
    writeLocal("drafts", null);
    writeLocal("collapsed", null);
    writeLocal("foldedTeams", null);
    this.visits = {};
    writeLocal("visits", null);
    this.takeWorkers([]);
    this.pairedWorker = undefined;
    writeLocal("endpoints", null);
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
      // Sends the old connection carried will hear nothing more. Each goes again
      // once on the next, under its own ID, and waits as sending; one that already
      // did waits as failed for the owner, cleared if Vendetta had it after all.
      // An upload under way resumes from what Vendetta holds once a connection is back.
      for (const [clientId, held] of [...this.unanswered]) if (held.again) this.unanswered.delete(clientId);
      const [failed, unconfirmed] = chat.failUnconfirmed(this.state, [...this.uploading.keys(), ...this.unanswered.keys()]);
      if (unconfirmed.length) {
        this.state = failed;
        this.updateBadge();
        this.scheduleSave();
      }
      // A dropped connection ends the call on the server.
      this.voiceCall?.dropped();
      // Replies to fetches and requests on the old connection will not arrive.
      for (const id of [...this.blobWaiters.keys()]) this.failFetch(id);
      // A stop or an interrupt goes again once on the next, as a send does.
      for (const [id, pending] of [...this.requests]) if (!pending.again || pending.again.sent) this.settle(id, { kind: "uncertain", message: "The connection dropped before Vendetta replied." });
      for (const id of [...this.pageSends.keys()]) this.settlePageSend(id, { kind: "uncertain", message: "The connection dropped before Vendetta replied; check the chat before sending again." });
      // Uploads resume from what Vendetta holds once a connection is back.
      this.videoUploads.dropped();
    }
    if (state.kind === "online") {
      this.sendUnanswered();
      this.videoUploads.online();
      // Agents may have changed while away: each chat asks again for its commands.
      this.dropCommands();
      // A dropped connection took this device out of command mode.
      if (this.command) this.sendFrame(commandFrame(true, this.command.lookingAt?.hash));
      this.sendPresence();
      this.sendKeys();
      if (this.pageLink) void this.openPageLink(this.pageLink);
      // The old connection's follows ended with it: follow again, and hear what changed meanwhile.
      this.rewatchPages();
      this.openLinkedReference();
      // Changes made while disconnected aren't replayed, so lists shown before are reread.
      this.refreshSchedules();
      void this.refreshProjectFiles();
      if (this.state.personalHub || this.tasks) this.refreshTasks();
      // The server's config may have changed: launch options read before are read again.
      if (this.launchOptions) void this.refreshLaunchOptions();
      void this.refreshPeople();
      void this.refreshShares();
      void this.refreshJobs();
      // Home lists every sandbox project, those without agents too.
      void this.refreshSandboxes();
      void this.refreshOverview();
      this.colorsAt = 0;
      this.readColors();
      this.reopenUiPages();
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

  /**
   * Sends, stops, and interrupts the last connection wrote and heard nothing
   * of go again once, under the same IDs: Vendetta answers one it had with its
   * first reply and runs nothing twice.
   */
  private sendUnanswered() {
    for (const [clientId, held] of [...this.unanswered]) {
      if (held.again) continue;
      if (chat.findLocal(this.state, clientId)?.delivery !== "sending") {
        this.unanswered.delete(clientId);
        continue;
      }
      held.again = true;
      void this.sendOwned(held.frame, clientId, true);
    }
    for (const [id, pending] of [...this.requests]) {
      if (!pending.again || pending.again.sent) continue;
      pending.again.sent = true;
      if (!this.sendFrame(pending.again.frame)) this.settle(id, { kind: "uncertain", message: "The connection dropped before Vendetta replied." });
    }
  }

  /** When this client last started over from the server after a frame it could not apply. */
  private startedOver = 0;

  /**
   * A frame this client could not apply, most likely onto a state saved by an
   * older build: that state is dropped, here and in storage, and the server sends
   * everything again on the same link. Once more soon after, it is said, and
   * the link stays as it is, never closed and reopened in a loop.
   */
  frameFailed(error: unknown, frame?: Record<string, unknown>) {
    const what = frame?.type ? `a ${String(frame.type)} update` : "an update";
    const now = Date.now();
    if (now - this.startedOver < 60_000) {
      this.showToast(`Couldn’t read ${what} from Vendetta: ${error instanceof Error ? error.message : String(error)}`, true);
      return;
    }
    this.startedOver = now;
    // A page left open across an update runs the old client against the new server: it loads the new one.
    void newBuild()
      .catch(() => false)
      .then((newer) => {
        if (newer) location.reload();
        else this.startOver(error);
      });
  }

  /** Drops the state held, here and in storage, and has the server send everything again. */
  private startOver(error: unknown) {
    console.warn("Vendetta: starting over from the server's state", error);
    void persistence.clear();
    this.state = chat.emptyState();
    this.changed();
    this.session?.resync();
  }

  private handle(frame: Record<string, unknown>, text?: string) {
    // A batch's events are applied in one pass, so views redraw once.
    const events = frame.type === "events" && Array.isArray(frame.events) ? (frame.events as Record<string, unknown>[]) : [frame];
    for (const event of events) this.observeInspection(event);
    const sharesBefore = this.state.shares;
    const jobsBefore = this.state.jobs;
    const topicsBefore = this.state.topics;
    const [next, effects] = chat.apply(this.state, frame, text);
    this.state = next;
    if (this.carryFrom && (frame.type === "snapshot" || (this.carryUntil && this.state.topics !== topicsBefore))) {
      if (frame.type === "snapshot") {
        this.carryUntil = Date.now() + testMs("CARRY", 30_000);
        const from = this.carryFrom;
        setTimeout(() => this.carryFrom === from && this.carry(from), testMs("CARRY", 30_000) + 1);
      }
      this.carry(this.carryFrom);
    }
    if (this.state.topics !== topicsBefore) this.openPendingPush();
    // What failed while a worker restarted or the relay moved is there again once the chats move: no reload needed.
    if (this.unfetched.size && (this.state.topics !== topicsBefore || frame.type === "welcome")) this.fetchAgain();
    if (this.history && historyMoved(topicsBefore, this.state.topics)) this.historySoon();
    // Sandbox projects are reread as a job to make, remove, or recreate one starts and ends, so home shows it building, then ready.
    for (const instance of chat.changedProjectJobs(jobsBefore, this.state.jobs)) void this.refreshSandboxes(instance);
    this.applySuppression();
    // Each connection names this browser's subscription again, as the iPhone app sends its token.
    if (frame.type === "welcome" || frame.type === "snapshot") void this.syncPush();
    for (const event of events) {
      if (this.takeUi(event)) continue;
      if (event.type === "page_state") {
        this.pageStateHeard(event);
        continue;
      }
      // A snapshot without `home` has none; a `home` event replaces the whole list.
      if (event.type === "snapshot" || event.type === "home") this.homeHeard(parseHomePins(event.type === "home" ? event.pins : event.home));
      if (event.type === "ui_action_result" && typeof event.request === "string") {
        this.settle(event.request, event.ok === true ? { kind: "done", value: event } : { kind: "failed", message: typeof event.message === "string" ? event.message : "The plugin refused" });
        continue;
      }
      // Pushed whenever a file is found, edited, or trusted, or a declared agent's state changes.
      if (event.type === "project_files") this.projectFiles = parseProjectFiles(event.files);
      if (event.type === "snapshot" || event.type === "welcome" || event.type === "harnesses") {
        this.harnesses = parseHarnesses(event.harnesses);
        setKnownHarnesses(this.harnesses);
        if (this.launchOptions) this.launchOptions = withHarnesses(this.launchOptions, this.harnesses);
      }
      if (event.type === "upload_status") this.videoUploads.status(event as unknown as Wire.UploadStatus);
      if (event.type === "snapshot" || event.type === "welcome") this.voiceConversation = (event.features as Wire.Features | undefined)?.voice_conversation === true;
      if (event.type === "snapshot" || event.type === "welcome" || event.type === "features") this.workerOutdated = (event.features as Wire.Features | undefined)?.worker_outdated === true;
      if (event.type === "voice_started") {
        const started = event as unknown as Wire.VoiceCallStarted;
        this.settle(started.request, started.ok ? { kind: "done", value: started } : { kind: "failed", message: started.message ?? "Vendetta didn't start the conversation." });
        continue;
      }
      if (event.type === "voice") this.voiceCall?.voice(event as unknown as Wire.VoiceCall);
      if (event.type === "voice_provider") this.voiceCall?.provider(event as unknown as Wire.VoiceCallProvider);
      if (event.type === "lost" && Array.isArray(event.sends)) void this.sendLost(event.sends as LostSend[]);
      if ((event.type === "delivered" || event.type === "outcome") && event.id != null) this.passedOn(String(event.id));
      if (event.type !== "message") continue;
      const message = event.message as Record<string, unknown>;
      const client = typeof message?.client_id === "string" ? message.client_id : undefined;
      const uploads = client ? this.localUploads.get(client) : undefined;
      // A kept voice note follows its message and its attachments' new names, after a reload too.
      const note = message?.from === "owner" && client ? this.kept.find((k) => k.clientId === client) : undefined;
      if (message?.from === "owner" && client && uploads) {
        // Our own uploads are cached under their server IDs without a download; a kept note's stays kept.
        const ids = ((message.blobs as { id: string }[] | undefined) ?? []).map((b) => b.id);
        // They stay kept under the client ID too, to send again should Vendetta lose it before passing it on.
        ids.forEach((id, index) => {
          // An uploaded one streams from Vendetta like an agent's media.
          if (uploads[index] && !uploaded(uploads[index])) this.blobs.store(id, uploads[index].data, !!note);
        });
      }
      if (note) {
        const ids = ((message.blobs as { id: string }[] | undefined) ?? []).map((b) => b.id);
        // Without our upload in memory, the audio is still under its local name.
        if (!uploads) ids.forEach((id, index) => void this.blobs.blob(`local-${client}-${index}`).then((data) => data && (this.blobs.store(id, data, true), this.blobs.remove(`local-${client}-${index}`))));
        note.message = String(message.id);
        note.blobs = ids;
        this.saveKept();
      }
    }
    if (frame.type === "snapshot") for (const client of [...this.localUploads.keys()]) {
      const message = chat.findLocal(this.state, client);
      if (message && PASSED_ON.has(message.delivery ?? "")) this.letGo(client, message.blobs.length);
    }
    this.reconcileKept();
    this.marks.settle();
    if (frame.type === "snapshot") this.marks.prune();
    this.rememberVoiceLimit();
    for (const effect of effects) {
      switch (effect.type) {
        case "resynced":
          for (const done of this.refreshing.splice(0)) done(true);
          break;
        case "getMessage":
          // A running turn's change that does not build on our copy: the server answers with the message.
          this.sendFrame({ type: "get_message", topic: effect.topic ?? null, id: effect.id });
          break;
        case "older":
          this.askOlder(effect.topic, effect.before);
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
          // Vendetta may say it before its shares list arrives: held a moment, so this app's own goes alone.
          if (/ stopped sharing /.test(effect.text)) {
            const text = effect.text;
            setTimeout(() => !repeatsEnded(text, this.endedRecently()) && this.showToast(text), 1500);
            break;
          }
          if (effect.warning) this.showWarning(effect.text);
          else this.showToast(effect.text);
          break;
        case "sendFailed":
          this.unanswered.delete(effect.clientId);
          // Kept at once: a failed note must survive the page closing right after.
          this.flush();
          this.showToast(effect.message, true);
          this.settlePageSend(effect.clientId, { kind: "failed", message: effect.message });
          break;
        case "sent":
          this.unanswered.delete(effect.clientId);
          this.settlePageSend(effect.clientId, { kind: "done", value: effect.id });
          break;
        case "incoming":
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
          clearTimeout(this.blobDeadlines.get(effect.id));
          this.blobDeadlines.delete(effect.id);
          this.unfetched.delete(effect.id);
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
        case "sandboxes":
          // Each list shown is read again: a recreated sandbox reads running once it does.
          for (const instance of Object.keys(this.sandboxes)) void this.refreshSandboxes(instance || undefined);
          break;
        case "projects":
          // Only once read: a screen that offers projects reads them when it opens.
          if (this.projects) void this.refreshProjects();
          break;
        case "peopleOverview":
          // The app plugin pushes it whenever what People shows changed.
          this.takeOverview(effect.value);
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
    this.settleStarting();
    // A resumed conversation without a chat shows live only in history.
    if ([...this.resuming.values()].some((r) => !r.topic) && events.some((e) => e.type === "topic" || e.type === "snapshot")) {
      clearTimeout(this.historyRecheck);
      this.historyRecheck = setTimeout(() => this.refreshHistory(), 500);
    }
    // Voice mode reads the chat as this frame left it.
    this.voiceMode?.update();
    this.commandLine?.update();
    // Opened by its address; not on the way out, before the address change is heard.
    if (this.route.kind === "command" && !this.command && parseRoute(location.hash).kind === "command") this.enterCommand();
    // Read here or anywhere, or answered: those notices are done.
    const clears = events.flatMap((e): webPush.Cleared[] => {
      const topic = typeof e.topic === "string" ? e.topic : null;
      if (e.type === "read" && typeof e.upto === "string") return [{ topic, upto: e.upto }];
      if (e.type === "buttons_cleared" && typeof e.id === "string") return [{ topic, message: e.id }];
      return [];
    });
    webPush.closeShown(clears).catch(() => {});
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

  sendFrame(frame: unknown): boolean {
    return this.session?.send(frame) ?? false;
  }

  get isOnline(): boolean {
    return this.link.kind === "online";
  }

  // MARK: Sending

  /** Sends a message as the owner; `page` names the page it came from. Returns its client ID. */
  send(text: string, topic?: string, replyTo?: ReplyTarget, attachments: Outgoing[] = [], mentions: MentionRef[] = [], page?: PageOrigin, sameAs?: string): string | undefined {
    const trimmed = text.trim();
    if (!trimmed && !attachments.length) return undefined;
    // Its photo references show as chips while it goes, as Vendetta's copy will.
    const clientId = this.stage(photoOutgoing(trimmed, mentions, attachments.length), topic, replyTo, attachments, page, sameAs);
    (async () => {
      const frame: Record<string, unknown> = { type: "send", client_id: clientId, topic: topic ?? null };
      if (trimmed) frame.text = trimmed;
      if (mentions.length) frame.mentions = mentions;
      if (typeof replyTo === "string") frame.reply_to = replyTo;
      else if (replyTo) frame.progress_item = { plan: replyTo.plan, item: replyTo.item };
      if (page) frame.page = page.blob;
      if (attachments.length) {
        try {
          await this.uploadFiles(attachments, (fraction) => this.setUploading(clientId, fraction), clientId);
        } catch (error) {
          this.setUploading(clientId, undefined);
          // Stopped by the owner, or failed: it waits, failed, for Send again, which resumes it.
          if (chat.findLocal(this.state, clientId)?.delivery === "sending") this.failLocal(clientId, error instanceof UploadStopped ? "Upload stopped" : error instanceof UploadFailed ? error.message : "It could not be uploaded.");
          return;
        }
        this.setUploading(clientId, undefined);
        frame.attachments = await uploads(attachments);
      }
      await this.sendOwned(frame, clientId);
    })();
    this.scheduleSave();
    return clientId;
  }

  /**
   * Uploads the videos and large files among `attachments`, one after another,
   * each under the ID it keeps for sending again, made from the message's
   * `clientId` when it has one, so sending it again finds what Vendetta holds;
   * `progress` gets the share of their bytes held.
   */
  async uploadFiles(attachments: Outgoing[], progress: (fraction: number) => void, clientId?: string) {
    const files = attachments.filter(uploaded);
    if (!files.length) return;
    const total = files.reduce((sum, a) => sum + a.data.size, 0) || 1;
    let before = 0;
    progress(0);
    for (const file of files) {
      file.upload ??= clientId ? uploadId(clientId, attachments.indexOf(file)) : crypto.randomUUID();
      await this.videoUploads.upload(file.upload, file.kind === "video" ? "video" : "document", file.data, file.mime, file.fileName, (received) => progress((before + received) / total));
      before += file.data.size;
    }
  }

  private setUploading(clientId: string, fraction: number | undefined) {
    if (this.uploading.get(clientId) === fraction) return;
    const next = new Map(this.uploading);
    if (fraction === undefined) next.delete(clientId);
    else next.set(clientId, fraction);
    this.uploading = next;
    this.changed();
  }

  /** Stops a message's uploads: it waits, failed, and Send again resumes it. */
  stopUpload(clientId: string) {
    for (const a of this.localUploads.get(clientId) ?? []) if (a.upload) this.videoUploads.stop(a.upload);
  }

  /**
   * Sends a frame the owner wrote, checking a silent link first, and fails it
   * at once when it could not go: offline, it was not sent; a failed write may
   * have reached Vendetta, so it is unconfirmed. One written whose connection
   * drops before Vendetta answers goes again once on the next (`again`).
   */
  async sendOwned(frame: Record<string, unknown>, clientId: string, again = false): Promise<SendDelivery> {
    const delivery: SendDelivery = (await this.session?.sendChecked(frame)) ?? "notSent";
    if (delivery === "written") this.unanswered.set(clientId, { frame, again });
    else {
      this.unanswered.delete(clientId);
      this.failLocal(clientId, delivery === "notSent" ? "Offline. Not sent." : UNCONFIRMED);
    }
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
  private stage(text: string, topic: string | undefined, replyTo: ReplyTarget | undefined, attachments: Outgoing[], page?: PageOrigin, sameAs?: string): string {
    const clientId = sameAs ?? crypto.randomUUID();
    let kind: MessageKind = "text";
    if (attachments.length === 1) kind = attachments[0].kind === "photo" ? "image" : attachments[0].kind;
    else if (attachments.length > 1) kind = "album";
    const local: WireBlob[] = attachments.map((a, index) => {
      const id = `local-${clientId}-${index}`;
      this.blobs.store(id, a.data);
      return { id, mime: a.mime, size: a.data.size, fileName: a.fileName, duration: a.duration };
    });
    const reply = typeof replyTo === "string" ? { replyTo } : replyTo ? { progressItem: { plan: replyTo.plan, item: replyTo.item, text: replyTo.text } } : {};
    this.state = chat.addOutgoing(this.state, { clientId, topic, text, kind, blobs: local, ...reply, page: page?.title });
    if (attachments.length) this.localUploads.set(clientId, attachments);
    if (kind === "voice") this.keep({ clientId, topic, blobs: local.map((b) => b.id), at: Date.now() });
    this.changed();
    return clientId;
  }

  /**
   * A voice note recorded but not sent, as when its chat closed while
   * recording: it waits in its chat, failed, until the owner sends or discards it.
   */
  keepVoice(topic: string | undefined, note: VoiceNote, reason: string, replyTo?: ReplyTarget) {
    const clientId = this.stage("", topic, replyTo, [{ kind: "voice", mime: note.mime, data: note.data, fileName: note.fileName, duration: note.duration }]);
    this.failLocal(clientId, reason);
  }

  /**
   * Sends what a page asked to, as the owner, from that page. `accepted`
   * settles once Vendetta took it or refused it; it is never resent.
   */
  sendFromPage(topic: string | undefined, text: string, page: PageOrigin): { clientId?: string; accepted: Promise<RequestOutcome> } {
    let settle: (outcome: RequestOutcome) => void = () => {};
    const accepted = new Promise<RequestOutcome>((resolve) => (settle = resolve));
    const clientId = this.send(text, topic, undefined, [], [], page);
    if (!clientId) {
      settle({ kind: "failed", message: "Nothing to send" });
      return { accepted };
    }
    const timer = setTimeout(() => this.settlePageSend(clientId, { kind: "uncertain", message: "Vendetta did not answer; check the chat before sending again." }), 30_000);
    // An offline send fails before this is set; its outcome is already in the chat.
    const failed = chat.find(this.state, topic, `local-${clientId}`)?.delivery === "failed";
    this.pageSends.set(clientId, { resolve: settle, timer });
    if (failed) this.settlePageSend(clientId, { kind: "failed", message: "Offline. Not sent." });
    return { clientId, accepted };
  }

  /**
   * Sends the owner's marks on a plugin page to its chat, shown there at once
   * with `shown`. Settles once Vendetta took or refused it; a refused or failed
   * send leaves the chat, as its drafts stay on the page to send again.
   */
  sendPageMarks(topic: string, text: string, marks: Wire.PageMark[], shown: Wire.PageMarkShown[]): Promise<RequestOutcome> {
    const clientId = crypto.randomUUID();
    const trimmed = text.trim();
    this.state = chat.addOutgoing(this.state, { clientId, topic, text: trimmed, kind: "text", blobs: [], pageMarks: shown });
    this.scheduleSave();
    this.changed();
    const accepted = new Promise<RequestOutcome>((resolve) => {
      const timer = setTimeout(() => this.settlePageSend(clientId, { kind: "uncertain", message: "Vendetta did not answer; check the chat before sending again." }), 30_000);
      this.pageSends.set(clientId, { resolve, timer });
    });
    void this.sendOwned({ type: "send", client_id: clientId, topic, ...(trimmed ? { text: trimmed } : {}), page_marks: marks }, clientId);
    return accepted.then((outcome) => {
      if (outcome.kind === "failed") this.discardFailed(clientId);
      return outcome;
    });
  }

  private settlePageSend(clientId: string, outcome: RequestOutcome) {
    const pending = this.pageSends.get(clientId);
    if (!pending) return;
    clearTimeout(pending.timer);
    this.pageSends.delete(clientId);
    pending.resolve(outcome);
  }

  sendVoice(topic: string | undefined, note: VoiceNote, replyTo?: ReplyTarget): string | undefined {
    return this.send("", topic, replyTo, [{ kind: "voice", mime: note.mime, data: note.data, fileName: note.fileName, duration: note.duration }]);
  }

  private failLocal(clientId: string, message: string) {
    this.state = chat.apply(this.state, { type: "send_failed", client_id: clientId, message })[0];
    this.settlePageSend(clientId, { kind: "failed", message });
    this.flush();
    this.changed();
  }

  /** Send a failed or refused message again. A failed one goes under its own
   *  ID, which Vendetta runs at most once, and is replaced; a refused one goes
   *  as a new message and stays as it was. */
  async resend(message: Message) {
    const retry = message.clientId ?? message.id;
    // Only what the kit offers Send again on: a sandbox refusal never reached the sandbox; only the owner sends it anew, once the sandbox is back.
    if (!message.offersSendAgain || this.retrying.has(retry)) return;
    this.retrying.add(retry);
    try {
      if (message.delivery === "failed" && message.clientId) {
        // If Vendetta got it before the link dropped, it answers with that message and runs nothing twice.
        const why = await this.sendAgain(message, message.clientId);
        if (why) this.showToast(why, true);
      } else if (message.pageMarks?.length) {
        this.showToast(PAGE_MARKS_AGAIN, true);
      } else if (message.marks?.length && message.clientId) {
        // A marked send goes again whole, as a new send, with the pictures and recordings this browser kept.
        await this.marks.resend(message);
      } else if (message.delivery === "rejected") {
        const attachments = await this.savedAttachments(message);
        if (!attachments) return this.showToast("Its attachments are no longer in this browser", true);
        this.send(message.text, message.topic, message.replyTo ?? message.progressItem, attachments, photoRefs(message.text, attachments));
      }
    } finally {
      this.retrying.delete(retry);
    }
  }

  /**
   * Sends one of the owner's messages again under its own client ID, as it
   * first went: its words, reply, marks, and attachments as this browser kept
   * them, its uploads under the same IDs. Its old copy goes as the new one is
   * staged. Undefined once it is on its way, else why not; "" when it changed meanwhile.
   */
  private async sendAgain(message: Message, clientId: string): Promise<string | undefined> {
    if (message.pageMarks?.length) return PAGE_MARKS_AGAIN;
    const held = { ...message, clientId };
    if (message.marks?.length) return this.marks.again(held, true);
    if (!message.blobs.length && !message.text.trim()) return "Nothing to send.";
    // After a reload its attachments are only in this browser's storage.
    const attachments = message.blobs.length ? await this.heldAttachments(held) : [];
    if (!attachments) return "Its attachments are no longer in this browser.";
    const current = chat.find(this.state, message.topic, message.id);
    if (!current || current.delivery !== message.delivery) return "";
    this.removeCopy(current);
    // A voice note is kept again as it goes.
    this.release(clientId);
    // It names the same photos again, as it did the first time.
    this.send(message.text, message.topic, message.replyTo ?? message.progressItem, attachments, photoRefs(message.text, attachments), undefined, clientId);
    return undefined;
  }

  /** Takes the owner's copy of a send out of the chat, as it goes again under its client ID. */
  forget(clientId: string) {
    const copy = chat.findLocal(this.state, clientId);
    if (copy) this.removeCopy(copy);
  }

  private removeCopy(copy: Message) {
    this.state = chat.removeWhere(this.state, copy.topic, (m) => m.id === copy.id);
    this.scheduleSave();
    this.changed();
  }

  /** A failed send's attachments: those it went with, else as this browser kept them. */
  private async heldAttachments(message: Message): Promise<Outgoing[] | undefined> {
    return (message.clientId && this.localUploads.get(message.clientId)) || (await this.savedAttachments(message));
  }

  /** A message's attachments, as this browser kept them, or else as Vendetta still holds them. */
  private async savedAttachments(message: Message): Promise<Outgoing[] | undefined> {
    const attachments: Outgoing[] = [];
    for (const [index, blob] of message.blobs.entries()) {
      const video = blob.mime === "video/mp4" || blob.mime === "video/quicktime";
      // Kept under its client ID until Vendetta passed it on.
      let data = (await this.blobs.blob(blob.id)) ?? (message.clientId ? await this.blobs.blob(`local-${message.clientId}-${index}`) : undefined);
      // Read whole, so the copy this browser kept can go once it is sent again.
      if (data) data = new Blob([await data.arrayBuffer()], { type: data.type });
      else if (blob.id.startsWith("m-")) {
        // What Vendetta keeps as media (a video, an uploaded file) comes from its URL, never through `fetch`.
        const grant = await this.media.grant(blob.id);
        data = grant.kind === "url" ? await fetch(grant.url).then((r) => (r.ok ? r.blob() : undefined)).catch(() => undefined) : undefined;
      } else if (!blob.id.startsWith("local-")) {
        const url = await this.blobUrl(blob.id);
        data = url ? await fetch(url).then((r) => r.blob()).catch(() => undefined) : undefined;
      }
      if (!data) return undefined;
      const kind = message.kind === "voice" ? "voice" : blob.mime.startsWith("image/") ? "photo" : video ? "video" : "document";
      attachments.push({ kind, mime: blob.mime, data, fileName: blob.fileName, duration: blob.duration });
    }
    return attachments;
  }

  discard(message: Message) {
    if (!message.clientId) return;
    const current = chat.findLocal(this.state, message.clientId);
    if (current?.delivery !== "failed") return;
    this.state = chat.discard(this.state, message.clientId);
    this.unanswered.delete(message.clientId);
    // Its uploads are no longer wanted: Vendetta drops what it holds of them.
    this.letGo(message.clientId, current.blobs.length);
    this.release(message.clientId);
    this.marks.discarded(message.clientId);
    this.scheduleSave();
    this.changed();
  }

  /** Vendetta passed a send on, or the owner discarded it: what this browser kept to send it again goes, and Vendetta drops its uploads. */
  private letGo(clientId: string, count: number) {
    const held = this.localUploads.get(clientId) ?? [];
    for (const a of held) if (a.upload) this.videoUploads.cancel(a.upload);
    this.localUploads.delete(clientId);
    for (let index = 0; index < Math.max(count, held.length); index++) this.blobs.remove(`local-${clientId}-${index}`);
  }

  /** Vendetta passed the owner's message `id` on, or settled it: its attachments need not be kept to send again. */
  private passedOn(id: string) {
    for (const list of Object.values(this.state.messages)) {
      const message = list.find((m) => m.id === id);
      if (!message) continue;
      if (message.from === "owner" && message.clientId && message.blobs.length) this.letGo(message.clientId, message.blobs.length);
      return;
    }
  }

  /**
   * Sends Vendetta lost in a restart before passing them on, as one `lost`
   * frame names them: each copy this browser still holds goes again once,
   * under its own ID and with its attachments, and runs; one it can no longer
   * send stays, not sent, for the owner.
   */
  private async sendLost(sends: LostSend[]) {
    const seen = new Set<string>();
    for (const lost of sends) {
      const clientId = lost?.client_id;
      if (typeof clientId !== "string" || lost.id == null || seen.has(clientId)) continue;
      seen.add(clientId);
      // Already on its way, or said it cannot go: Vendetta says `lost` on every connection until it arrives.
      if (this.unanswered.has(clientId) || this.uploading.has(clientId) || this.retrying.has(clientId) || this.lostUnsendable.has(clientId)) continue;
      // Only the stale copy: one already going again is a local one.
      const id = String(lost.id);
      const copy = chat.find(this.state, lost.topic ?? undefined, id) ?? chat.findLocal(this.state, clientId);
      if (!copy || copy.id !== id || copy.from !== "owner") continue;
      this.retrying.add(clientId);
      let why: string | undefined;
      try {
        why = await this.sendAgain(copy, clientId);
      } finally {
        this.retrying.delete(clientId);
      }
      if (!why) continue;
      this.lostUnsendable.add(clientId);
      this.failLocal(clientId, "Not sent");
      this.showToast(`Vendetta restarted before your message reached its agent. ${why}`, true);
    }
  }

  /** The voice limit Vendetta last said, kept in this browser, which every recording reads at its start. */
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
    // Vendetta has it: its audio is a download like any other now, under the bound.
    for (const id of note.blobs) void this.blobs.unkeep(id);
    this.saveKept();
  }

  /** Releases notes Vendetta accepted, or that have their transcription, as the chat now says. */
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

  /** Presses a message's button; false when it could not be sent. */
  /** Presses a message's button; a secret request's choice on a save carries the `vault` the owner saw picked. */
  /** Each press carries its own `request`, which a retry of the same press reuses, so Vendetta runs it once. */
  /** A secret ask's Send carries `value`, what the owner typed: sent with the press and kept nowhere. */
  press(button: Choice, message: Message, vault?: string, request: string = crypto.randomUUID(), value?: string): boolean {
    const sent = this.sendFrame({ type: "press", topic: message.topic ?? null, message: message.id, data: button.data, ...(vault !== undefined ? { vault } : {}), ...(value !== undefined ? { value } : {}), request });
    if (!sent) this.showToast("Offline. Choice not sent.", true);
    return sent;
  }

  /** Opens, or with none closes, the dialog that changes a chat's managers. */
  editManagers(topic?: string) {
    this.editingManagers = topic;
    this.changed();
  }

  // MARK: Inspection

  /** Reads the agent's terminal, its reply shown beside or over the chat. */
  inspect(topic?: string) {
    const request: Inspection = { token: ++inspectionSeq, topic, clientId: crypto.randomUUID() };
    this.inspection = request;
    // The request and its reply belong to the sheet, never the chat.
    this.suppressed.add(request.clientId);
    this.changed();
    const sent = this.sendFrame({ type: "send", client_id: request.clientId, topic: topic ?? null, text: "/read" });
    if (!sent) {
      this.inspectionFailed(request.token, "Offline");
      return;
    }
    setTimeout(() => this.inspectionFailed(request.token, "No reply from Vendetta"), 15_000);
  }

  closeInspection() {
    this.inspection = undefined;
    if (this.inspectorView !== "team") this.inspectorView = undefined;
    writeLocal("inspectorView", this.inspectorView ?? null);
    this.changed();
  }

  /** Sets one action's keys, or with none puts back its defaults; remembered. */
  setShortcut(id: BindingId, keys: string[] | undefined) {
    this.shortcuts = rebind(this.shortcuts, id, keys, MAC);
    writeLocal("shortcuts", Object.keys(this.shortcuts).length ? this.shortcuts : null);
    this.sendKeys();
    this.changed();
  }

  /** Every action back to its default keys. */
  resetShortcuts() {
    this.shortcuts = {};
    writeLocal("shortcuts", null);
    this.sendKeys();
    this.changed();
  }

  /** Opens the chat switcher or the cheat sheet, or with nothing closes them. */
  openKeyboard(which?: "switcher" | "cheatSheet") {
    this.keyboard = which;
    this.changed();
  }

  /** Opens the switcher with what was typed in the chat list's search box; it takes the text as it opens. */
  openSearch(query = "") {
    this.switcherQuery = query;
    this.openKeyboard("switcher");
  }

  setRecordingShortcut(on: boolean) {
    this.recordingShortcut = on;
    this.changed();
  }

  /** Shows or hides the inspector beside a chat, remembered. */
  toggleInspector(open = !this.inspectorOpen) {
    this.inspectorOpen = open;
    writeLocal("inspectorOpen", open);
    this.changed();
  }

  /** The inspector's view, kept as the owner moves between chats: Terminal reads the chat shown, Team draws its hierarchy. */
  showInspectorView(view: InspectorView | undefined, topic?: string) {
    this.inspectorView = view;
    writeLocal("inspectorView", view ?? null);
    if (view === "terminal") {
      if (topic) this.inspect(topic);
    } else this.inspection = undefined;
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
      if (!message.text.startsWith(TERMINAL_PREFIX)) return;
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

  /** The newest draft put into a chat from outside its composer, which then shows it. */
  draftPut?: { key: string; n: number };

  /** Puts `text` after a chat's draft, and a composer showing that chat takes it at once. */
  putDraft(text: string, topic?: string) {
    this.setDraft(draftAfter(this.draft(topic), text), topic);
    this.draftPut = { key: chat.key(topic), n: (this.draftPut?.n ?? 0) + 1 };
    this.changed();
  }

  /** The attachments a chat's draft keeps on this device, as it left them. */
  async draftAttachments(topic?: string): Promise<Outgoing[]> {
    return draftAttachments.load(chat.key(topic));
  }

  /** Keeps a chat's draft attachments on this device, or forgets them when there are none. */
  setDraftAttachments(attachments: Outgoing[], topic?: string) {
    const k = chat.key(topic);
    void draftAttachments.save(k, attachments);
    const label = draftAttachmentsLabel(attachments.length);
    if (this.draftMedia[k] === label) return;
    const media = { ...this.draftMedia };
    if (label) media[k] = label;
    else delete media[k];
    this.draftMedia = media;
    writeLocal("draftMedia", media);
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

  setShowToolCalls(value: boolean) {
    this.showToolCalls = value;
    writeLocal("showToolCalls", value);
    this.changed();
  }

  /** Replies to a Progress item from the strip or a card: the composer shows it as a replied-to message. */
  replyToProgressItem(reply: ProgressReply | undefined) {
    if (this.progressReply === reply) return;
    this.progressReply = reply;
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

  /** Lists every agent of a project past the limit, or with `on` false the limit again; remembered. */
  expandProject(name: string, on: boolean) {
    this.expandedProjects = on ? [...new Set([...this.expandedProjects, name])].sort() : this.expandedProjects.filter((x) => x !== name);
    writeLocal("expandedProjects", this.expandedProjects);
    this.changed();
  }

  /** Folds or unfolds a project's section in the chat list, by its group. */
  toggleProject(section: string) {
    this.collapsedProjects = this.collapsedProjects.includes(section) ? this.collapsedProjects.filter((x) => x !== section) : [...this.collapsedProjects, section].sort();
    writeLocal("collapsedProjects", this.collapsedProjects);
    this.changed();
  }

  /** The app's color: a preset, the theme's own (`default`), or `custom`. */
  accent: string = readLocal("accent", "default");
  accentCustom: string = readLocal("accentCustom", "#3fb8af");

  /** The accent takes the colour of the project or team on screen; this browser's own, on until switched. */
  matchProjects: boolean = readLocal("matchProjects", true);

  /** Whether controls show their keys beside them, on a device with a keyboard. */
  shortcutHints: boolean = readLocal("shortcutHints", true);

  setShortcutHints(value: boolean) {
    this.shortcutHints = value;
    writeLocal("shortcutHints", value);
    this.changed();
  }

  setMatchProjects(value: boolean) {
    this.matchProjects = value;
    writeLocal("matchProjects", value);
    this.changed();
  }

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

  /** Vendetta holds older messages of the chat than this browser does. */
  hasOlder(topic?: string): boolean {
    return chat.hasOlder(this.state, topic);
  }

  /** The chat's older messages are on their way. */
  loadingOlder(topic?: string): boolean {
    return chat.loadingOlder(this.state, topic);
  }

  /** Asks for the chat's messages before the oldest held, as the owner scrolls up to it; nothing while some are on their way. */
  loadOlder(topic?: string) {
    const [next, effects] = chat.loadOlder(this.state, topic);
    this.state = next;
    for (const effect of effects) if (effect.type === "older") this.askOlder(effect.topic, effect.before);
    this.changed();
  }

  /** The owner's Retry on a chat whose history could not be read: the topic's `history` says how it goes. */
  retryHistory(topic: string) {
    this.sendFrame({ type: "retry_history", topic });
  }

  /** Its `older_result` answers on this connection; a new one asks again for a gap. */
  private askOlder(topic: string | undefined, before: string) {
    this.sendFrame({ type: "older", request: `older-${Math.random().toString(36).slice(2, 10)}`, topic: topic ?? null, before, limit: 50 });
  }

  markRead(topic?: string) {
    const [next, upto] = chat.markAllRead(this.state, topic);
    if (upto === undefined) return;
    this.state = next;
    this.sendFrame({ type: "read", topic: topic ?? null, upto: String(upto) });
    this.updateBadge();
    this.scheduleSave();
    this.changed();
  }

  /** Whether Mark as Read for these would mark anything. */
  hasUnread(targets: { chats?: string[]; projects?: string[] }): boolean {
    return chat.readCovers(this.state, targets.chats, targets.projects).some((topic) => chat.unreadUpto(this.state, topic) !== undefined);
  }

  /**
   * Mark as Read for chats, managers, projects, or a selection: every chat
   * they cover, each once, in one `read`. The toast says how many had
   * anything unread; returns that.
   */
  markReadAll(targets: { chats?: string[]; projects?: string[] }): number {
    return this.markReadCovering(chat.readCovers(this.state, targets.chats, targets.projects));
  }

  /** How many chats have anything unread: what Mark all as read would mark. */
  unreadChats(): number {
    return Object.keys(this.state.topics).filter((topic) => chat.unreadUpto(this.state, topic) !== undefined).length;
  }

  /** Mark all as read: every chat with anything unread, teams and shared chats included, in one `read`. */
  markAllRead(): number {
    return this.markReadCovering(chat.readAll(this.state));
  }

  private markReadCovering(topics: string[]): number {
    const reads: { topic: string; upto: string }[] = [];
    let state = this.state;
    for (const topic of topics) {
      const [next, upto] = chat.markAllRead(state, topic);
      if (upto === undefined) continue;
      state = next;
      reads.push({ topic, upto: String(upto) });
    }
    if (reads.length > 0) {
      this.state = state;
      this.sendFrame({ type: "read", reads });
      this.updateBadge();
      this.scheduleSave();
      this.changed();
    }
    this.showToast(reads.length === 0 ? "Nothing unread" : reads.length === 1 ? "Marked 1 chat as read" : `Marked ${reads.length} chats as read`);
    return reads.length;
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
  /** The letters this device's keys bind, which the worker keeps plugin pages' letters clear of. */
  sendKeys() {
    this.sendFrame({ type: "ui_keys", taken: [...boundLetters(this.shortcuts, MAC)].sort() });
  }

  sendPresence() {
    const frame: Record<string, unknown> = { type: "presence", foreground: this.foreground };
    const topic = this.presenceTopic();
    if (topic !== undefined) frame.topic = topic;
    this.sendFrame(frame);
  }

  /** The chat presence names; null, the root chat, and none, a screen of chats, hold back every push. */
  private presenceTopic(): string | null | undefined {
    if (this.route.kind === "topic") return this.route.topic ?? null;
    if (this.route.kind === "command") return this.command?.lookingAt?.topic ?? this.masterTopic ?? null;
    return undefined;
  }

  private updateBadge() {
    // A pin full screen is titled and installed as its page.
    if (this.pinView) return;
    const count = chat.totalUnread(this.state);
    document.title = count ? `(${count}) Vendetta` : "Vendetta";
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
    if (!this.notificationsEnabled && !this.pushEnabled) return;
    // A muted chat notifies no one; its alerts still sound, as `alert` does.
    if (message.topic && (!this.state.topics[message.topic] || this.state.topics[message.topic].muted)) return;
    // A turn's in-between responses notify no one, as the server's pushes do not: only its end does.
    if (!notifies(message)) return;
    const body = chat.preview(this.state, message);
    const title = message.topic && this.state.topics[message.topic]?.master ? "Master" : displayName(this.state, message.topic);
    // In front, it shows in the page, as the iPhone app shows a push for another chat; over the
    // root chat or a screen of chats, where the server pushes nothing, the screen shows it.
    if (this.foreground) {
      if (this.presenceTopic()) this.noticeAlert({ id: ++toastSeq, message, chat: title, text: body || "New message" });
      return;
    }
    // In the background the server's push shows it.
    if (this.pushEnabled) return;
    if (!this.notificationsEnabled || !("Notification" in window) || Notification.permission !== "granted") return;
    const n = new Notification(title, { body: body || "New message", tag: `vendetta-${message.topic ?? "root"}` });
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
    // A root-chat alert says what sounded it, "From bambu-watch-p1p"; an agent's names its chat.
    const source = message.topic ? undefined : sourceLabel(message);
    const title = source ?? (message.topic && this.state.topics[message.topic]?.master ? "Master" : displayName(this.state, message.topic));
    // In the background the server's push shows it.
    if (this.pushEnabled && !this.foreground) return;
    if (document.visibilityState === "hidden" && "Notification" in window && Notification.permission === "granted") {
      const n = new Notification(title, { body: message.text || "Alert", tag: `vendetta-alert-${message.id}`, requireInteraction: sound === "alarm" });
      n.onclick = () => {
        window.focus();
        this.show({ kind: "topic", topic: message.topic });
        n.close();
      };
    } else if (!this.isViewing(message.topic) || pagesOpen().length) this.noticeAlert({ id: ++toastSeq, message, chat: title, ...(source ? { source: true } : {}), sound });
  }

  private noticeAlert(notice: AlertNotice) {
    this.alertNotice = notice;
    this.changed();
    setTimeout(() => this.dismissAlertNotice(notice.id), notice.sound ? ALERT_NOTICE_MS : MESSAGE_NOTICE_MS);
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
      this.blobDeadlines.set(id, setTimeout(() => this.failFetch(id), 20_000));
    });
  }

  /** A view stopped trying to fetch `id`: it is offered again on a later change of the chats. */
  gaveUpFetch(id: string) {
    this.unfetched.set(id, Date.now());
  }

  /** Offers again each attachment given up on at least `fetchAgainMs` ago. */
  private fetchAgain(now = Date.now()) {
    for (const [id, at] of [...this.unfetched]) {
      if (now - at < fetchAgainMs()) continue;
      this.unfetched.delete(id);
      this.fetchRounds.set(id, (this.fetchRounds.get(id) ?? 0) + 1);
    }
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
    clearTimeout(this.blobDeadlines.get(id));
    this.blobDeadlines.delete(id);
    this.blobWaiters.get(id)?.forEach((resolve) => resolve(undefined));
    this.blobWaiters.delete(id);
  }

  // MARK: Requests

  /**
   * Sends a frame under a fresh request ID and waits for its own reply; `part` gets a narration's pieces before it.
   * A read the server refused as busy, having run nothing, is asked again after a pause; nothing else is ever resent.
   */
  async request(fields: Record<string, unknown>, timeout = 45, part?: (part: NarrationPart) => void, again = false): Promise<RequestOutcome> {
    const read = isRead(String(fields.type), typeof fields.action === "string" ? fields.action : "");
    let outcome = await this.requestOnce(fields, timeout, part, again);
    for (const pause of BUSY_RETRY_MS) {
      if (!read || outcome.kind !== "failed" || !outcome.busy) break;
      await new Promise((resolve) => setTimeout(resolve, pause));
      outcome = await this.requestOnce(fields, timeout, part);
    }
    return outcome;
  }

  /** `again`: written and unanswered when its connection drops, it goes once more on the next, under the same ID. */
  private requestOnce(fields: Record<string, unknown>, timeout: number, part?: (part: NarrationPart) => void, again = false): Promise<RequestOutcome> {
    const id = crypto.randomUUID();
    const frame = { ...fields, request: id };
    return new Promise((resolve) => {
      const timer = setTimeout(() => this.settle(id, { kind: "uncertain", message: "Vendetta did not reply in time." }), timeout * 1000);
      this.requests.set(id, { resolve, timer, part, ...(again ? { again: { frame, sent: false } } : {}) });
      if (!this.sendFrame(frame)) this.settle(id, { kind: "failed", message: "Offline. Nothing was sent." });
    });
  }

  call(kind: string, action: string, args?: unknown, timeout = 45, again = false): Promise<RequestOutcome> {
    const frame: Record<string, unknown> = { type: kind, action };
    if (args !== undefined) frame.args = args;
    return this.request(frame, timeout, undefined, again);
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

  /** What a voice note says, as the server transcribes it without sending it anywhere; undefined when it could not. */
  async transcribe(note: VoiceNote): Promise<string | undefined> {
    if (!this.state.transcription) return undefined;
    const voice = { mime: note.mime, data: await blobToBase64(note.data) };
    const outcome = await this.request({ type: "transcribe", voice }, 60);
    if (outcome.kind !== "done") return undefined;
    const text = (outcome.value as { text?: unknown } | null)?.text;
    return typeof text === "string" ? text : undefined;
  }

  startVoiceMode(topic?: string, options?: import("./speech").VoiceOptions) {
    if (this.voiceConversation && !options) return this.startVoiceCall(topic);
    // Without transcription nothing said reaches an agent.
    if (!this.state.transcription) return this.showToast("Voice is off: Vendetta has no transcription set up.", true);
    // Talking to one agent ends the open line and leaves its screen.
    if (this.command && !options) this.leaveCommand();
    this.voiceMode?.end();
    const mode = new VoiceMode(
      topic,
      {
        sendVoice: (t, note) => this.sendVoice(t, note),
        sendText: (t, text) => this.send(text, t),
        state: () => this.state,
        toast: (text, error) => this.showToast(text, error),
      },
      this.speaker,
      new VadListener(),
      options,
    );
    mode.onChange = () => this.changed();
    this.voiceMode = mode;
    mode.start();
    this.changed();
  }

  endVoiceMode() {
    this.voiceMode?.end();
    this.voiceMode = undefined;
    this.voiceCall?.stop();
    this.voiceCall = undefined;
    this.changed();
  }

  /** A voice call about `topic`'s agent, the Master's when it is the Master's chat. */
  private startVoiceCall(topic?: string) {
    if (this.command) this.leaveCommand();
    this.voiceMode?.end();
    this.voiceMode = undefined;
    this.speaker.stop();
    this.voiceCall?.stop();
    const host = {
      request: (fields: Record<string, unknown>) => this.request(fields, 20),
      send: (frame: unknown) => this.sendFrame(frame),
      toast: (text: string, error?: boolean) => this.showToast(text, error),
      ended: (ended: VoiceCall) => {
        if (this.voiceCall !== ended) return;
        this.voiceCall = undefined;
        this.changed();
      },
    };
    const call = new VoiceCall(topic && topic !== this.masterTopic ? topic : undefined, host, this.voiceTransports);
    call.onChange = () => this.changed();
    this.voiceCall = call;
    void call.start();
    this.changed();
  }

  /** The chat the call is about: the Master's for the Master. */
  get voiceCallTopic(): string | undefined {
    return this.voiceCall ? (this.voiceCall.topic ?? this.masterTopic) : undefined;
  }

  // MARK: Command mode

  /** Opens the line to the Master: the Command screen, listening and reading what arrives. */
  enterCommand() {
    if (this.route.kind !== "command") return this.show({ kind: "command" });
    if (this.command) return;
    // Opened by its address: once the chats are known.
    if (!this.state.epoch) return;
    const master = this.masterTopic;
    if (!master || !this.state.transcription) {
      this.showToast(master ? "Command mode needs voice: Vendetta has no transcription set up." : "Command mode needs the Master running.", true);
      return this.show(master ? { kind: "topic", topic: master } : { kind: "home" }, true);
    }
    this.command = { since: Date.now() };
    this.sendFrame(commandFrame(true));
    const line = new CommandLine({
      state: () => this.state,
      voice: () => this.voiceMode,
      lookingAt: () => this.command?.lookingAt?.topic,
      press: (button, message) => this.press(button, message),
      stopMaster: () => {
        if (this.masterTopic) void this.interruptAgent(this.masterTopic);
      },
      masterRunning: () => !!this.masterTopic && this.state.topics[this.masterTopic]?.state === "running",
      leave: () => this.leaveCommand(),
      changed: () => this.changed(),
    });
    this.commandLine = line;
    this.startVoiceMode(master, {
      continuous: true,
      earcon,
      spoken: (message, text) => withoutAgentLines(markdownOf(message), text),
      bargeIn: true,
      overhear: true,
      words: line.words,
      transcribe: (note) => this.transcribe(note),
      intercept: (text) => line.intercept(text),
      onPhase: (phase) => line.onPhase(phase),
      onRead: (id) => line.onRead(id),
    });
    line.start();
    this.sendPresence();
    this.changed();
  }

  /** Ends the line, and goes from the Command screen back to where the owner was, or to `to`. */
  leaveCommand(to?: Route) {
    if (!this.command) return;
    this.command = undefined;
    this.commandLine?.close();
    this.commandLine = undefined;
    this.sendFrame(commandFrame(false));
    this.voiceMode?.end();
    this.voiceMode = undefined;
    if (this.route.kind === "command") {
      const back = to ?? this.commandFrom ?? { kind: "home" };
      this.commandFrom = undefined;
      this.show(back.kind === "topic" && back.topic && !this.state.topics[back.topic] ? { kind: "home" } : back, true);
    }
    this.changed();
  }

  /** The agent open beside the Master, or none: the Master is told whom "it" means. */
  lookAt(target?: { topic: string; hash?: string }) {
    if (!this.command || this.command.lookingAt?.topic === target?.topic) return;
    this.command = { ...this.command, lookingAt: target };
    this.sendFrame(commandFrame(true, target?.hash));
    this.sendPresence();
    if (target) this.markRead(target.topic);
    this.changed();
  }

  /** A chat's conversation hash: its own, else as a reference to it gave it; undefined while it has none. */
  hashOfTopic(topic: string): string | undefined {
    const own = this.state.topics[topic]?.conversation;
    if (own) return own;
    for (const list of Object.values(this.state.messages))
      for (const message of list) for (const ref of message.refs ?? []) if (ref.topic === topic) return parseReference(ref.link)?.hash;
    return undefined;
  }

  /** The chat a conversation hash names: the one a message's `refs` give, else one another reference gave. */
  topicOfHash(hash: string, refs?: Ref[]): string | undefined {
    const link = `vendetta://conversation/${hash}`;
    const given = refTopic(refs, link);
    if (given && this.state.topics[given]) return given;
    return this.referencedTopic(hash);
  }

  /** Master's chat: the newest live Master topic. */
  get masterTopic(): string | undefined {
    return chat.tree(this.state).master?.id;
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
    this.state = chat.forgetDropped(this.state, topic);
    this.scheduleSave();
    this.changed();
    if (!again) return;
    for (const item of items) await this.queue("add", topic, { text: item.text });
  }

}

// Each domain's actions live in a slice file; the store is one object with all of them.
export interface AppStore extends AgentsSlice, PagesSlice, SchedulesSlice, SharingSlice, HostsSlice, UiSlice {}
for (const slice of [AgentsSlice, PagesSlice, SchedulesSlice, SharingSlice, HostsSlice, UiSlice]) {
  for (const name of Object.getOwnPropertyNames(slice.prototype)) {
    if (name !== "constructor") Object.defineProperty(AppStore.prototype, name, Object.getOwnPropertyDescriptor(slice.prototype, name)!);
  }
}

export const store = new AppStore();

/** Whether voice mode is offered: turn by turn with transcription, or a voice call, as on iOS. */
export const voiceModeOn = (s: AppStore): boolean => s.state.transcription || s.voiceConversation;

/** Re-renders when the selected value changes; selectors must return stable values. */
export function useApp<T>(select: (store: AppStore) => T): T {
  return useSyncExternalStore(store.subscribe, () => select(store));
}

/** Re-renders on any change, for components that read many fields. */
export function useVersion(): AppStore {
  useSyncExternalStore(store.subscribe, () => store.version);
  return store;
}

/**
 * Whether the server now serves another build of this client than the one
 * running: its page names another script. False when it cannot be told.
 */
export async function newBuild(): Promise<boolean> {
  try {
    const running = document.querySelector<HTMLScriptElement>("script[type=module][src]")?.getAttribute("src");
    if (!running) return false;
    const page = await (await fetch(location.pathname, { cache: "no-store" })).text();
    const served = /<script[^>]*type="module"[^>]*src="([^"]+)"/.exec(page)?.[1];
    return !!served && served !== running;
  } catch {
    return false;
  }
}
