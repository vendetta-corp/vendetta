// Shared types, route parsing/formatting, constants, and network helpers for AppStore.
import * as kit from "../../kit/rust";
import { type AlertSound } from "../../kit/alerts";
import { type Message } from "../../kit/models";
import { readable } from "../../kit/serverLink";
import { pageLink } from "../../kit/ui";
import type * as Wire from "../../kit/wire";
import { type NetworkPath } from "../session";
import { blobToBase64 } from "../storage";
import { uploads as uploaded } from "../upload";

export const FETCH_PREFIX = "fetch:";
/** What a request without a reply says, and how long a fetch waits (the kit's `requests`). */
export const REQUESTS = JSON.parse(kit.requestWords()) as { offline: string; timedOut: string; dropped: string; againOnce: string; againTwice: string; fetchTimeoutMs: number };

/** How long, in seconds, what stops or starts an agent is waited for: past what the server gives
 *  it, as a sandbox that starts for one takes minutes. */
export const RUN_WAIT = 200;

/** Hears a page's new saved value. */
export type PageStateListener = (value: unknown) => void;

export type Route =
  | { kind: "home" }
  /** Home as a screen of its own, where a narrow window starts on the chat list. */
  | { kind: "overview" }
  | { kind: "topic"; topic?: string }
  | { kind: "notices"; focus?: string }
  | { kind: "project"; project: string }
  | { kind: "tasks"; project?: string; task?: string }
  | { kind: "schedules"; project?: string }
  | { kind: "schedule"; id: string; project?: string }
  | { kind: "plugin"; plugin: string; page: string; section?: string }
  | { kind: "history" }
  /** A chat read from the message log: its computer's worker, empty for one with no coordinator, and its ID there. */
  | { kind: "log"; worker: string; chat: string }
  | { kind: "settings"; section?: "shortcuts" }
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
      return route.topic ? `topic/${encodeURIComponent(route.topic)}` : "notices";
    case "notices":
      return route.focus ? `notices/${encodeURIComponent(route.focus)}` : "notices";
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
    case "plugin":
      return `p/${encodeURIComponent(route.plugin)}/${encodeURIComponent(route.page)}${route.section ? `/${encodeURIComponent(route.section)}` : ""}`;
    case "log":
      return `log/${encodeURIComponent(route.worker)}/${encodeURIComponent(route.chat)}`;
    case "page_view":
      // `view/PAGE`, with its chat when messaging named one: `view/PAGE/TOPIC`.
      return `${route.preview ? "preview" : "view"}/${encodeURIComponent(route.page)}${route.topic ? `/${encodeURIComponent(route.topic)}` : ""}`;
    default:
      return route.kind;
  }
}

/** Routes an app link names: `vendetta://<route>` as iOS takes them, and items; the kit allows no message a link that does more than open one. */
const LINK_ROUTES = new Set(["topic", "root", "notices", "project", "tasks", "task", "schedules", "schedule", "settings", "overview", "shortcuts"]);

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
  if (!readable(hash)) return { kind: "home" };
  const [head, ...rest] = hash.replace(/^#\/?/, "").split("/");
  const tail = decodeURIComponent(rest.join("/"));
  switch (head) {
    case "topic":
      return tail ? { kind: "topic", topic: tail } : { kind: "home" };
    case "root":
      return { kind: "notices" };
    case "notices":
      return rest[0] ? { kind: "notices", focus: decodeURIComponent(rest[0]) } : { kind: "notices" };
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
    case "p":
      // A plugin's page: `p/<plugin>/<page>[/<section>]`.
      return rest[0] && rest[1]
        ? { kind: "plugin", plugin: decodeURIComponent(rest[0]), page: decodeURIComponent(rest[1]), ...(rest[2] ? { section: decodeURIComponent(rest[2]) } : {}) }
        : { kind: "home" };
    case "view":
    case "preview":
      // A pages-folder page in the viewer: `view/<page>`, or `preview/<page>` with sending and saving off.
      return rest[0] ? { kind: "page_view", page: decodeURIComponent(rest[0]), ...(head === "preview" ? { preview: true } : {}), ...(rest[1] ? { topic: decodeURIComponent(rest[1]) } : {}) } : { kind: "home" };
    case "overview":
      return { kind: "overview" };
    case "history":
      return { kind: "history" };
    case "log":
      return rest[1] ? { kind: "log", worker: decodeURIComponent(rest[0]), chat: decodeURIComponent(rest[1]) } : { kind: "home" };
    case "command":
      return { kind: "command" };
    case "settings":
      return { kind: "settings" };
    case "shortcuts":
      return { kind: "settings", section: "shortcuts" };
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

/** Why a message with too much inline does not go. */
export const INLINE_FULL = "A message's photos, voice notes and files up to 20 MB take 32 MB together at most.";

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

/** The Progress item a reply goes to: its chat, its plan's and its own `id`, and its text for the quote. */
export interface ProgressReply {
  topic: string;
  plan: string;
  item: string;
  text: string;
}

/** What an owner message replies to: a message's ID, or a Progress item. */
export type ReplyTarget = string | Pick<ProgressReply, "plan" | "item" | "text">;

/** The page a message is sent from: its blob, and its title for the chat. */
export interface PageOrigin {
  blob: string;
  title: string;
}

/** A narration's piece of audio, base64, with the server's estimate of the whole reading's seconds. */
export type NarrationPart = { index: number; mime: string; data: string; length?: number };

/** How much of a chat shows: Reply, Normal or All. */
export type ChatMode = "reply" | "normal" | "all";
/** The chat list's row size: Regular is the default look. */
export type RowSize = "compact" | "regular" | "large";

export function readChatMode(value: unknown): ChatMode {
  return value === "reply" || value === "all" ? value : "normal";
}

/** The tab the inspector beside a chat shows. */
export type InspectorView = "changes" | "plan" | "terminal" | "team" | "usage";
export const INSPECTOR_VIEWS: readonly InspectorView[] = ["changes", "plan", "terminal", "team", "usage"];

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
  list?: import("../../kit/commands").CommandList;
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
export const FOREGROUND_RECONNECT = 5;

/** `navigator.connection`, where the browser has it (Chromium). */
export function networkInformation(): (EventTarget & { type?: string }) | undefined {
  return typeof navigator === "undefined" ? undefined : (navigator as { connection?: EventTarget & { type?: string } }).connection;
}

/** The network now: online or not, and the kind of link as the browser says it. */
export function currentPath(): NetworkPath {
  const connection = networkInformation();
  return { online: typeof navigator === "undefined" || navigator.onLine !== false, via: connection?.type ?? "" };
}

/** A send whose connection dropped before Vendetta confirmed it: shown failed, to send again by hand. */
export const UNCONFIRMED = "Not confirmed";
/** Why a send whose chat the server just started without did not go. */
/** Why a message whose attachment changed or went since does not go. */
export const UNREADABLE = "Its attachment can't be read.";

/** The press that takes a waiting prompt back before the agent has it. */
export const CANCEL_WAITING = "n:cancel";

export const CHAT_AWAY = "Its chat was away. Not sent.";

/** A send's uploads' IDs, from its client ID, so sending it again finds what Vendetta holds (1 to 64 characters). */
export const uploadId = (clientId: string, index: number) => `${clientId}-${index}`;

/** What a page hears of its send when nothing confirmed it. */
export const PAGE_SEND_DROPPED = "The connection dropped before Vendetta replied; check the chat before sending again.";

/** Why a failed send of a page's marks does not go again from its chat. */
export const PAGE_MARKS_AGAIN = "Send the marks again from their page.";

export type Listener = () => void;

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
export function pagesOpen(): Element[] {
  return typeof document.querySelectorAll === "function" ? [...document.querySelectorAll("dialog.dialog--page[open]")] : [];
}

/** Whether something hides the page: a dialog, a photo or its editor. */
export const pageCovered = (): boolean => !!document.querySelector("dialog[open], [aria-modal='true']");

/** How long the alert banner shows, as iOS shows it. */
export const ALERT_NOTICE_MS = 8000;
/** How long a message for another chat shows in the page. */
export const MESSAGE_NOTICE_MS = 5000;

let toastSeq = 0;
let inspectionSeq = 0;
let focusSeq = 0;

export const nextToastId = () => ++toastSeq;
export const nextInspectionId = () => ++inspectionSeq;
export const nextFocusId = () => ++focusSeq;

/** What a reference asked a chat to show: one reply, by its anchor, or else the chat's end. */
export interface Focus {
  token: number;
  topic: string;
  anchor?: string;
}

/** The choices for how many chats a project lists before "See all"; 0 lists them all. */
export const PROJECT_LIMITS = [1, 2, 3, 5, 8, 10, 15, 20, 0];

/** A change the owner made to the chat list, shown over the server's until its reply. */
export type ListMove = (list: Wire.ChatList) => Wire.ChatList;
