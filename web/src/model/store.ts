// The app's model: one connection, the synchronized chat state, and every
// action the screens take. Components read it through `useApp`.
import { useSyncExternalStore } from "react";
import * as chat from "../kit/chatState";
import { faultName, faultPlaces } from "../kit/faults";
import { Endpoints, type WorkerAddress } from "../kit/connect";
import { MAC, type Overrides, readOverrides } from "../kit/keymap";
import { type LaunchOptions } from "../kit/launch";
import type { SectionKind } from "../kit/lists";
import { type OpenedPage } from "../kit/pages";
import { type ProjectFile } from "../kit/projectFiles";
import * as kit from "../kit/rust";
import { type SchedulerStatus } from "../kit/schedules";
import type { ServerLink } from "../kit/serverLink";
import { type HistoryEntry, type ProjectSession, type Resuming } from "../kit/support";
import { readVisits } from "../kit/switcher";
import { type TaskList } from "../kit/tasks";
import { type UiContribution } from "../kit/ui";
import { type KeptVoice } from "../kit/voice";
import type * as Wire from "../kit/wire";
import { AlertPlayer } from "./alerts";
import { CommandLine } from "./commandLine";
import { LogReader } from "./log";
import { MarkStore } from "./marks";
import { MediaGrants } from "./media";
import * as webPush from "./push";
import { type LinkState, type NetworkPath, Session } from "./session";
import { AgentsSlice } from "./slices/agents";
import { PagesSlice } from "./slices/pages";
import { SchedulesSlice } from "./slices/schedules";
import { SharingSlice } from "./slices/sharing";
import { type UiHeld, UiSlice } from "./slices/ui";
import { Speaker, VoiceMode } from "./speech";
import { type Place, here, placeHere, pushesFor, pushesOn, visiting } from "./servers";
import { BlobCache, credentials, endHere, heldSends, keptVoice, persistStorage, persistence, readHere, readLocal, writeLocal } from "./storage";
import { Subtitles } from "./subtitles";
import { VideoUploads } from "./upload";
import { type TransportModule, VoiceCall } from "./voice/call";
import { elevenLabs } from "./voice/elevenlabs";
import { testMs } from "./words";
import { ConnectionSlice, newBuild } from "./store/connection";
import { MediaAndVoiceSlice } from "./store/mediaAndVoice";
import { NavigationSlice, wayBack } from "./store/navigation";
import { PreferencesSlice } from "./store/preferences";
import { PresenceSlice } from "./store/presence";
import { ServersSlice } from "./store/servers";
import { SendingSlice } from "./store/sending";
import {
  ALERT_NOTICE_MS,
  type AlertNotice,
  type ChatCommands,
  type ChatMode,
  FOREGROUND_RECONNECT,
  type Focus,
  INSPECTOR_VIEWS,
  type Inspection,
  type InspectorView,
  type ListMove,
  type Listener,
  MESSAGE_NOTICE_MS,
  type NarrationPart,
  type Outgoing,
  PROJECT_LIMITS,
  type PageOrigin,
  type PageStateListener,
  type ProgressReply,
  REQUESTS,
  type ReplyTarget,
  type RequestOutcome,
  type Route,
  type RowSize,
  TERMINAL_PREFIX,
  type Toast,
  UNCONFIRMED,
  appLink,
  applyAccent,
  currentPath,
  networkInformation,
  parseRoute,
  readChatMode,
  routePath,
  uploadId,
  uploads,
} from "./store/types";

export {
  ALERT_NOTICE_MS,
  type AlertNotice,
  type ChatCommands,
  type ChatMode,
  type Focus,
  INSPECTOR_VIEWS,
  type Inspection,
  type InspectorView,
  MESSAGE_NOTICE_MS,
  type Outgoing,
  PROJECT_LIMITS,
  type PageOrigin,
  type PageStateListener,
  type ProgressReply,
  REQUESTS,
  type ReplyTarget,
  type RequestOutcome,
  type Route,
  type RowSize,
  TERMINAL_PREFIX,
  type Toast,
  UNCONFIRMED,
  appLink,
  applyAccent,
  newBuild,
  parseRoute,
  routePath,
  uploadId,
  uploads,
};

/** `refused` by the browser's push service, `none` in the browser, none on the `server`, or it `failed`, as `said`. */
export interface PushInPage {
  why: "refused" | "none" | "server" | "failed";
  said?: string;
}

export class AppStore {
  #state: chat.ChatState = chat.emptyState();
  /** The newest state its engine made: a step that failed, or a caller that lost one, can't leave the store behind. */
  get state(): chat.ChatState {
    return chat.newest(this.#state);
  }
  set state(state: chat.ChatState) {
    this.#state = state;
  }
  link: LinkState = { kind: "idle" };
  /** The host that answers but refuses this page's address, on a page at its own address. */
  shutOut: string | undefined;
  /** The link was online since it was made: a later failure is no refusal of this page. */
  wasOnline = false;
  /** How often in a row the server did not answer. */
  misses = 0;
  /** The list of servers is open. */
  choosing = false;
  /** A link about a server this page can't just open: one not paired with, or with a pairing code; `place` is it, once paired. */
  asking?: ServerLink & { place?: Place };
  /** Another server was chosen: what is unsent is being kept, then the page loads on it. */
  leaving = false;
  /** The sends this browser keeps apart from their chats (`heldSends`). @internal */
  recorded = new Set<string>();
  /** Tells the other tabs on this server which sends the owner discarded. @internal */
  discards = "BroadcastChannel" in globalThis ? new BroadcastChannel(`vendetta-discards${here && `.${here}`}`) : undefined;
  /** The device Vendetta knows this browser as: another pairing is another. @internal */
  device: string | undefined;
  /** This page's pairing ended, or it only made one: nothing more is saved here. @internal */
  over = false;
  /** What the server says of its workers: which of them its chats can reach. */
  endpoints?: Endpoints;
  /** Whether the server is a coordinator with workers. */
  coordinator = false;
  /** The worker the server is (`self_worker`). */
  pairedWorker?: string;
  server?: string;
  /** `web_base`: the paired server's own address, which its links name; this browser may reach it at another. */
  webBase?: string;
  hasCredentials = false;
  loaded = false;
  route: Route = parseRoute(location.hash);
  /** The addresses the shown screen was opened from, nearest first (`show`'s `fromHere`). */
  cameFrom: readonly string[] = wayBack();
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
  /** The chats read from the message log. */
  readonly log: LogReader = new LogReader(this);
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
  /** Chats whose draft is on its way to their queue, until Vendetta answers: the draft stays, and nothing else is sent from it. */
  queueing: ReadonlySet<string> = new Set();
  /**
   * Chats whose turn this device interrupted, with the newest message then: the
   * server adds nothing for an interrupt, so the chat marks it here until a newer message.
   */
  interrupted: ReadonlyMap<string, string> = new Map();
  /** Chats whose agents are being muted or unmuted, until Vendetta answers. */
  muting: ReadonlySet<string> = new Set();
  /** Managers whose team-update alerts are being set, until Vendetta answers. */
  teamUpdating: ReadonlySet<string> = new Set();
  /** The global Manager updates setting; unset until read. */
  managerUpdates?: boolean;
  /** Chats, or history entries without one by conversation key, being kept or no longer, until Vendetta answers. */
  keeping: ReadonlySet<string> = new Set();
  /** Chats whose waiting deletion is being taken back. */
  takingBack: ReadonlySet<string> = new Set();
  /** Chats and history entries being deleted, by chat or, without one, by conversation key. */
  deleting: ReadonlySet<string> = new Set();
  /** Chats currently moving to another computer, with their trouble and original computer. */
  movingChats: ReadonlyMap<string, { to: string; from?: string; state?: "waiting" | "moving"; waiting?: string; trouble?: string; busy?: boolean }> = new Map();
  movePollers: Map<string, ReturnType<typeof setTimeout>> = new Map();
  /** The id each new group's content was asked for by: the same again is one group, however often the answer is lost, its form is closed or its agents' titles change, and another is another. */
  groupIds: Map<string, string> = new Map();
  /** True once this connection's server refused `agents move` as unsupported. */
  moveUnsupported = false;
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
  /** An action the palette opens already asking, by its key: the Mark all as read key. */
  paletteArmed: string | undefined;
  /** Settings is recording a shortcut: no shortcut runs meanwhile. */
  recordingShortcut = false;
  /** The inspector's view beside a chat, kept across chats and reloads. */
  inspectorView: InspectorView | undefined = INSPECTOR_VIEWS.find((v) => v === readLocal<unknown>("inspectorView", null));
  /** The chat it was picked in: there it shows even with nothing in it. */
  inspectorViewIn?: string;
  /** When this device first saw each chat's turn run, for one whose start nobody else knows. */
  readonly runningSince = new Map<string, number>();
  /** The chat whose managers are being changed: its dialog outlives the row it opened from, which moves as they change. */
  editingManagers?: string;
  voiceMode?: VoiceMode;
  /** A voice call, where the server offers them (`features.voice_conversation`): voice mode then starts one. */
  voiceCall?: VoiceCall;
  voiceConversation = false;
  /** What waits to listen until it can start or its time is up: command mode, or a voice link's talk with a chat, the Master without one. */
  asked?: { command?: true; topic?: string; until: number; looking: ReturnType<typeof setInterval> };
  /** `features.worker_outdated`: the worker still runs a binary an install replaced, so the chats ask for a restart. */
  workerOutdated = false;
  /** The transport kinds a call offers, most preferred first; tests replace them. */
  voiceTransports: TransportModule[] = [elevenLabs()];
  /** Command mode: an open line to the Master on this device, since when, and the chat open beside it, by its ID. */
  command?: { since: number; lookingAt?: string };
  /** Where the owner was when command mode began: where ending it returns. */
  commandFrom?: Route;
  /** Command mode's cards, words, read-backs, and tick, while it is on. */
  commandLine?: CommandLine;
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
  drafts: Record<string, string> = readHere("drafts", {});
  /** What each chat's draft has attached, as the chat list names it ("2 attachments"); the attachments are on this device. */
  draftMedia: Record<string, string> = readHere("draftMedia", {});
  collapsed: string[] = readHere("collapsed", []);
  /** The chat list's folded project sections, by group: two projects may share a name. */
  collapsedProjects: string[] = readHere("collapsedProjects", []);
  /** Managers whose teams are folded beneath them on this device, by chat. */
  foldedTeams: string[] = readHere("foldedTeams", []);
  /** When this device last showed each chat and project page, the newest few: the jump dialog's order. */
  visits: Record<string, number> = readVisits(readHere("visits", {}));
  /** The agent's thinking shows in chats, styled apart; this device's choice. */
  showThinking: boolean = readLocal("showThinking", true);
  /** The tool calls agents made show in chats, between their responses; this device's choice. */
  showToolCalls: boolean = readLocal("showToolCalls", true);
  /** Code changes an agent makes while working show as collapsible diff cards; this device's choice. */
  showLiveDiffs: boolean = readLocal("showLiveDiffs", true);
  /** What every chat shows: only the conversation (reply), the owner's settings above (normal), or everything with each tool call open (all); this device's choice. */
  chatMode: ChatMode = readChatMode(readLocal<unknown>("chatMode", null));
  /** The Progress item the composer replies to, in its chat; one reference at a time, so a replied-to message clears it. */
  progressReply?: ProgressReply;
  /** Chats a project lists before "See all"; 0 lists them all. */
  projectLimit: number = readLocal("projectLimit", 5);
  /** The project list follows the screen: the project on screen opens in full, the rest fold, and home folds all. This device's choice. */
  followProjects: boolean = readLocal("followProjects", true);
  /**
   * The owner's hand on a project's fold while following the screen, good while the focus (the project on
   * screen, or none) stays as it was. Never stored.
   */
  projectOverride: { focus: string; open: Record<string, boolean> } = { focus: "", open: {} };
  /** Notifications are on for this browser: by push, or the page's own where no push comes. */
  pushEnabled: boolean = pushesOn();
  /** Why no notification can show here, as Settings says it. */
  pushProblem?: string;
  /**
   * Notifications are on and no push brings them, so the page shows them while it is open, and why.
   * Kept, so a load starts from the last answer: what was missed comes before this one's.
   */
  pushInPage?: PushInPage = pushesOn() ? (readLocal<PushInPage | null>("pushInPage", null) ?? undefined) : undefined;
  /** Agents' alerts sound as they arrive, even with notifications off; this browser's choice. */
  alertSounds: boolean = readLocal("alertSounds", true);
  readonly alerts = new AlertPlayer();
  /** Pages followed for their saved state (`watch`), by name: the blob watched, who hears each change, and the last value heard as JSON. */
  readonly pageWatch = new Map<string, { blob: string; listeners: Set<PageStateListener>; last?: string; on?: boolean }>();
  /** The page a link in a message opened, full size over whatever shows. */
  linkedPage?: OpenedPage;
  /** The reply a reference asked the open chat to show; the chat takes it once. */
  focus?: Focus;
  openingLink = false;
  appearance: "system" | "light" | "dark" = readLocal("appearance", "system");
  /** How tall the chat list's rows are, on this device. */
  rowSize: RowSize = readLocal("rowSize", "regular");
  /** The coordinator's workers with their OS and icon, as its last `workers` named them, kept between
   *  runs so icons draw before the first snapshot; none without one. */
  workerList: readonly WorkerAddress[] = readHere<WorkerAddress[]>("workerList", []);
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

  /** The pins dialog is open: from the palette, as from the chat list's menu once. */
  pinsOpen = false;
  /** How this device groups the chat list: by what needs the owner, or by project. */
  listBy: "state" | "project" = readLocal<string>("listBy", "state") === "project" ? "project" : "state";
  /** The list's sections the owner folded or opened by hand, by kind; the rest as the kit gives them. */
  sectionFolds: Partial<Record<SectionKind, boolean>> = readLocal("sectionFolds", {});
  /** Whether the Tasks screen shows its calendar instead of its list, remembered. */
  tasksCalendar = readLocal<boolean>("tasksCalendar", false);
  /** The newest draft put into a chat from outside its composer, which then shows it. */
  draftPut?: { key: string; n: number };
  /** The row a drag holds: its team folds and every row shows only its picture and title until the drop. */
  dragging: string | undefined = undefined;
  /** The app's color: a preset, the theme's own (`default`), or `custom`. */
  accent: string = readLocal("accent", "default");
  accentCustom: string = readLocal("accentCustom", "#3fb8af");
  /** The accent takes the colour of the project or team on screen; this browser's own, on until switched. */
  matchProjects: boolean = readLocal("matchProjects", true);
  /** Whether controls show their keys beside them, on a device with a keyboard. */
  shortcutHints: boolean = readLocal("shortcutHints", true);
  /** Set when a chat is opened from the Cmd+K palette so the sidebar scrolls its project header to the top. */
  jumped?: { topic: string; seq: number };
  /** The chat a page in the viewer shows beside it, or in its open sheet. */
  pageViewChat?: string;

  /** Bumped when the commands are dropped, so a list asked for before is not kept. */
  commandsGeneration = 0;
  /** When the projects' colours were last read. */
  colorsAt = 0;

  /** @internal */ listeners = new Set<Listener>();
  /** @internal */ session?: Session;
  /** @internal */ saveTimer?: ReturnType<typeof setTimeout>;
  /** @internal */ saveDeadline = Infinity;
  /** Requests waiting for their reply; `again`, one sent again once, under its own ID, should its connection drop first. @internal */
  requests = new Map<string, { resolve: (o: RequestOutcome) => void; timer: ReturnType<typeof setTimeout>; part?: (part: NarrationPart) => void; again?: { frame: Record<string, unknown>; sent: boolean; server?: string } }>();
  /** Tool call details cached in memory for the open chat only; never persisted. @internal */
  toolDetails = new Map<string, Wire.ToolDetail | null>();
  /** @internal */ toolDetailInFlight = new Map<string, Promise<Wire.ToolDetail | null>>();
  /** @internal */ toolDetailEpoch = 0;
  /** Sends on their way to a connection, their files read or going up: one that drops takes none of them. @internal */
  underWay = new Map<string, Promise<void>>();
  /** The chats whose waiting messages are going now, one after another. @internal */
  waitingChats = new Set<string | undefined>();
  /** Each chat's newest message being written to the connection: the next goes after it. */
  writing = new Map<string | undefined, Promise<unknown>>();
  /** Messages on their way as their chat was deleted, said and forgotten: the server's refusal says nothing more. */
  gone = new Set<string>();
  /** Pages' sends waiting for Vendetta to take them, by client ID. @internal */
  pageSends = new Map<string, { resolve: (o: RequestOutcome) => void; timer: ReturnType<typeof setTimeout> }>();
  /** @internal */ blobWaiters = new Map<string, ((url: string | undefined) => void)[]>();
  /** Each pending fetch's deadline: a reply lost to a reconnect fails it, never a later fetch of the same attachment. @internal */
  blobDeadlines = new Map<string, ReturnType<typeof setTimeout>>();
  /** Attachments a view gave up fetching: offered again after a pause, then on reconnect (or a new blob ID). @internal */
  unfetched = new kit.KitFetches(testMs("FETCH_AGAIN", 30_000));
  /** Each given-up attachment's pause before it is offered again. @internal */
  fetchLater = new Map<string, ReturnType<typeof setTimeout>>();
  /** How often each given-up attachment was offered again: a view showing it fetches once more when this grows. */
  readonly fetchRounds = new Map<string, number>();
  /** @internal */ localUploads = new Map<string, Outgoing[]>();
  /** The owner's voice notes kept in this browser until Vendetta accepts them, the newest 20 within 7 days. @internal */
  kept: KeptVoice[] = [];
  /** Kept notes are read from storage; until then nothing is written over them. @internal */
  keptReady = false;
  /** The voice limit last saved, so it is written only when it changes. @internal */
  voiceLimit = readHere<number | undefined>("voiceMaxSeconds", undefined);
  /** Failed messages being sent again, so a second click does not send them twice. @internal */
  retrying = new Set<string>();
  /** Callers waiting for the full state a refresh asked for. @internal */
  refreshing: ((ok: boolean) => void)[] = [];
  /** @internal */ refreshes = 0;
  /** @internal */ shown?: { state: chat.ChatState; resuming: ReadonlyMap<string, Resuming>; moves: readonly ListMove[]; view: chat.ChatState };
  /** Reorders and pins waiting on their replies, shown over the server's list meanwhile. @internal */
  moves: readonly ListMove[] = [];
  /** @internal */ historyRecheck?: ReturnType<typeof setTimeout>;
  /** @internal */ historyChanged?: ReturnType<typeof setTimeout>;
  /** @internal */ foreground = document.visibilityState === "visible" && document.hasFocus();
  /** @internal */ idle = false;
  /** @internal */ idleTimer?: ReturnType<typeof setTimeout>;
  /** @internal */ presenceTimer?: ReturnType<typeof setInterval>;
  /** The chat whose live reply text this tab wants while visible. @internal */
  liveTextTopic?: string;
  /** The chat `live_text` last asked this connection for. @internal */
  liveTextSent?: string;
  /** Per-topic revision and listeners for `reply_text` / `unlinked`, so only the open logged chat redraws. @internal */
  textRev = new Map<string, number>();
  /** @internal */ textListeners = new Map<string, Set<() => void>>();
  /** @internal */ pendingPush?: { target: webPush.PushTarget; from: string };
  /** @internal */ jumpSeq = 0;
  /** @internal */ focusMemo?: { view: chat.ChatState; topic?: string; project?: string; focus: { ids: ReadonlySet<string>; key: string } };
  /** The address `catchUpRoute` took up before its `hashchange`. @internal */
  caughtUp?: string;
  /** The network as last reported, so a change can tell what moved. @internal */
  networkPath?: NetworkPath;
  /** `read`s made while none could be sent, by chat, until the next connection takes them. @internal */
  unsentReads = new Map<string | null, { topic: string | null } & chat.ReadMark>();
  /** What modules outside the store keep of this pairing, forgotten as it ends. @internal */
  unpairHooks: (() => void)[] = [];
  /** When a frame that could not be read was last said to the owner. @internal */
  faultSaid = 0;
  /** When the server was last asked for everything again because of one, and the next time it is due. @internal */
  askedAgain = 0;
  /** The chats whose waiting messages were just refused, until they go again. @internal */
  restingChats = new Map<string, ReturnType<typeof setTimeout>>();
  /** @internal */ askAgainTimer?: ReturnType<typeof setTimeout>;

  constructor() {
    // "Desktop notifications" was a switch of its own: whoever had it on has the one switch on.
    if (readLocal("notifications", false)) {
      if (!readLocal<unknown>("webPush", false)) writeLocal("webPush", pushesFor()?.key ?? true);
      writeLocal("notifications", false);
      this.pushEnabled = pushesOn();
    }
    webPush.onOpen((target) => {
      window.focus();
      this.openPush(target);
    });
    webPush.onAsked((target, click) => this.showsPush(target, click));
    this.speaker.onChange = () => this.changed();
    this.alerts.listen();
    this.speaker.narrate = (text, part) => this.narrate(text, part);
    this.speaker.away = () => this.state.narrationAway;
    this.speaker.onAway = (message) => this.showToast(message, true);
    const stored = credentials.load();
    if (stored) {
      this.server = stored.server;
      this.hasCredentials = true;
      this.device = stored.device;
    }
    // Another tab ended this pairing: what this one shows goes with it, and is not kept again.
    const pairingEnded = () => {
      if (this.over || !this.hasCredentials || credentials.load()) return;
      this.over = true;
      endHere();
      location.reload();
    };
    window.addEventListener("storage", ({ key }) => {
      if (key === null || key === "vendetta.servers") pairingEnded();
      // Turned on or off in another tab: this one's notices follow.
      if (key === "vendetta.webPush") {
        this.pushEnabled = pushesOn();
        if (!this.pushEnabled) this.pushInPage = undefined;
        else void this.syncPush();
        this.changed();
      }
      if (key === "vendetta.pushInPage" && this.pushEnabled) {
        this.pushInPage = readLocal<PushInPage | null>("pushInPage", null) ?? undefined;
        this.changed();
      }
    });
    // A page the browser had set aside, and shows again, was not told.
    window.addEventListener("pageshow", pairingEnded);
    if (this.discards) this.discards.onmessage = ({ data }) => this.discarded(String(data));
    void keptVoice.load().then((saved) => {
      const known = new Set(this.kept.map((k) => k.clientId));
      this.kept = [...saved.filter((k) => !known.has(k.clientId)), ...this.kept];
      this.keptReady = true;
      // Bounded with the next one kept: which of them still wait is not known before the chats are read.
      void keptVoice.save(this.kept);
    });
    // Unsent attachments and kept voice notes live only here: ask the browser not to evict them.
    void persistStorage();
    void this.blobs.prune();
    void persistence.load().then((saved) => {
      const held = heldSends.load();
      if ((saved || Object.keys(held).length) && this.state.epoch === "") {
        // A send the page ended with goes again once Vendetta answers.
        this.loadHeld(held, saved ?? this.state);
        this.settleHeld();
      }
      this.loaded = true;
      this.changed();
      this.start();
      this.brokenLink();
      this.voiceLink();
      this.conversationLink();
      this.pushLink();
      if (this.hasCredentials) this.serverLink();
      if (this.route.kind === "command") this.enterCommand();
      const visit = visiting();
      if (visit) this.showToast(`Now on ${placeHere()?.name}, where the ${visit === "link" ? "link leads" : "notification came from"}`);
    });
    window.addEventListener("hashchange", () => {
      // A key took this address up already ([`catchUpRoute`]).
      const caught = this.caughtUp === location.hash;
      this.caughtUp = undefined;
      if (!caught && !this.leaving) this.followHash();
    });
    this.noteVisit();
    const updatePresence = () => this.setForeground(this.computeForeground());
    document.addEventListener("visibilitychange", updatePresence);
    document.addEventListener("visibilitychange", () => this.syncLiveText());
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
      this.startAsked();
    });
    window.addEventListener("focus", updatePresence);
    window.addEventListener("blur", updatePresence);
    const active = () => this.noteActivity();
    window.addEventListener("pointerdown", active, { passive: true });
    window.addEventListener("keydown", active);
    window.addEventListener("scroll", active, { passive: true, capture: true });
    window.addEventListener("online", () => this.pathChanged());
    window.addEventListener("offline", () => this.pathChanged());
    networkInformation()?.addEventListener?.("change", () => this.pathChanged(currentPath(), true));
    this.networkPath = currentPath();
    window.addEventListener("pagehide", () => {
      this.setForeground(false);
      this.flush();
    });
    if (this.foreground) this.syncForegroundTimers(true);
  }

  subscribe = (listener: Listener) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  liveTextVersion(topic: string): number {
    return this.textRev.get(topic) ?? 0;
  }

  subscribeLiveText(topic: string, listener: Listener): () => void {
    let set = this.textListeners.get(topic);
    if (!set) this.textListeners.set(topic, (set = new Set()));
    set.add(listener);
    return () => {
      set.delete(listener);
      if (!set.size) this.textListeners.delete(topic);
    };
  }

  /** Notifies only the open logged chat(s) whose written text changed, leaving the rest of the app untouched. @internal */
  notifyLiveText(topics: Iterable<string>) {
    for (const topic of topics) {
      this.textRev.set(topic, (this.textRev.get(topic) ?? 0) + 1);
      hear(this.textListeners.get(topic) ?? []);
    }
  }

  changed() {
    this.version++;
    hear(this.listeners);
  }
}

/** Tells every listener: one that throws costs neither the others nor what told them. */
function hear(listeners: Iterable<Listener>) {
  for (const listener of listeners) {
    try {
      listener();
    } catch (error) {
      const fault = { step: "listener", error };
      console.error(`Vendetta: a listener failed, ${faultName(fault)}${faultPlaces(fault)}`);
    }
  }
}

// Each domain's actions live in a slice file; the store is one object with all of them.
export interface AppStore
  extends AgentsSlice,
    PagesSlice,
    SchedulesSlice,
    SharingSlice,
    UiSlice,
    NavigationSlice,
    ConnectionSlice,
    SendingSlice,
    ServersSlice,
    PreferencesSlice,
    PresenceSlice,
    MediaAndVoiceSlice {}
for (const slice of [
  AgentsSlice,
  PagesSlice,
  SchedulesSlice,
  SharingSlice,
  UiSlice,
  NavigationSlice,
  ConnectionSlice,
  SendingSlice,
  ServersSlice,
  PreferencesSlice,
  PresenceSlice,
  MediaAndVoiceSlice,
]) {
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
