// The app's synchronized view of the server, merged into local history. The
// shared kit's chat engine (crates/kit/src/chat.rs) holds and changes it, as
// on iOS; this is the copy the views read, brought up to date from the
// engine's report of what each call changed.
import * as kit from "./rust";
import { type AgentState, type ChatRow, type Message, type ProjectGroup, type Resolution, type Topic, arr, bool, num, numericId, obj, parseRefusal, str, topicPlace } from "./models";
import { type Job, type Person, type Shares, groupTitle, parseJobs, parsePeople, parseShares, shownSandboxState } from "./sharing";
import { type TaskList, parseTaskList } from "./tasks";
import type * as Wire from "./wire";
import { foldText } from "./rust";
import { CHATS } from "./constants";

export const ROOT_KEY = "";

export type QueueItem = Wire.QueueItem;
/** An agent chat's messages waiting for the end of the agent's turn. */
export type MessageQueue = Wire.Queue;

export interface ChatState {
  epoch: string;
  seq: number;
  groups: Record<string, ProjectGroup>;
  topics: Record<string, Topic>;
  messages: Record<string, Message[]>;
  rootRead: number;
  personalHub: boolean;
  /** The server reads replies aloud with a voice service. */
  narration: boolean;
  /** The server rewrites replies for listening, so it wants them whole. */
  narrationRewrite: boolean;
  /** The server transcribes voice: without it, nothing records voice notes. */
  transcription: boolean;
  /** The most voice one send carries, in seconds, as the server last said. */
  voiceMaxSeconds?: number;
  /** The server's Web Push key (base64url), while it offers Web Push. */
  webPushKey?: string;
  /** This device's person is the admin: it manages people. */
  admin?: boolean;
  /** The people on this host, as the newest `people` event or list said. */
  people?: Person[];
  /** Shares given and received, as the newest `shares` event or list said. */
  shares?: Shares;
  /** Slow jobs (people and sandbox projects), as the newest `jobs` event said. */
  jobs?: Job[];
  device?: string;
  /** Messages queued per agent chat for after the agent's turn, as the server holds them. */
  queues: Record<string, MessageQueue>;
  /** Each chat's Progress, by topic, while its agent has a plan. */
  progress: Record<string, Wire.Progress>;
  /** Queued messages a server restart dropped before they were sent. */
  droppedQueues: Record<string, QueueItem[]>;
}

// MARK: The engine

/** Each state's engine; an engine changes only from the newest state it made. */
const engines = new WeakMap<ChatState, kit.ChatEngine>();
const heads = new WeakMap<kit.ChatEngine, ChatState>();

function engineOf(state: ChatState): kit.ChatEngine {
  const engine = engines.get(state);
  if (!engine || heads.get(engine) !== state) throw new Error("A chat state changes only from the newest copy its engine made");
  return engine;
}

function own(engine: kit.ChatEngine, state: ChatState): ChatState {
  engines.set(state, engine);
  heads.set(engine, state);
  return state;
}

interface Scalars {
  epoch: string;
  seq: number;
  rootRead: number;
  device?: string;
  personalHub: boolean;
  narration: boolean;
  narrationRewrite: boolean;
  transcription: boolean;
  voiceMaxSeconds?: number;
  webPushKey?: string;
  admin: boolean;
}

type KitEffect =
  | { kind: "pass" | "project_files"; index: number | null }
  | { kind: "paired"; device: string; token: string }
  | { kind: "connected" | "resynced" }
  | { kind: "sent"; clientId: string; id: string }
  | { kind: "send_failed"; clientId: string; message: string; reason?: string }
  | { kind: "incoming" | "alerted" | "get_message"; topic: string | null; id: string }
  | { kind: "older"; topic: string | null; id: string }
  | { kind: "unshared"; topic: string; project: string; by: string };

type ChatReport = { key: string; gone?: true; order?: string[]; changed: Message[]; updated?: number[]; appended?: number };

/** What one engine call changed, as `crates/kit/src/wasm_chat.rs` reports it. */
interface Report {
  effects: KitEffect[];
  scalars: Scalars;
  topics: Topic[];
  removedTopics: string[];
  groups?: ProjectGroup[];
  queues?: Record<string, MessageQueue>;
  progress?: Record<string, Wire.Progress>;
  dropped?: Record<string, QueueItem[]>;
  chats: ChatReport[];
  failed?: string[];
  upto?: number | null;
}

/** The copy with what the report says changed; the same copy when nothing did, and each untouched part the same object. */
function project(state: ChatState, report: Report): ChatState {
  const s = report.scalars;
  const scalars: Partial<ChatState> = {
    epoch: s.epoch,
    seq: s.seq,
    rootRead: s.rootRead,
    device: s.device ?? undefined,
    personalHub: s.personalHub,
    narration: s.narration,
    narrationRewrite: s.narrationRewrite,
    transcription: s.transcription,
    voiceMaxSeconds: s.voiceMaxSeconds ?? undefined,
    webPushKey: s.webPushKey ?? undefined,
    admin: s.admin,
  };
  const same =
    (Object.keys(scalars) as (keyof ChatState)[]).every((k) => state[k] === scalars[k]) &&
    !report.topics.length &&
    !report.removedTopics.length &&
    !report.groups &&
    !report.queues &&
    !report.progress &&
    !report.dropped &&
    !report.chats.length;
  if (same) return state;
  const next: ChatState = { ...state, ...scalars };
  if (report.topics.length || report.removedTopics.length) {
    next.topics = { ...state.topics };
    for (const topic of report.topics) next.topics[topic.id] = topic;
    for (const id of report.removedTopics) delete next.topics[id];
  }
  if (report.groups) next.groups = Object.fromEntries(report.groups.map((g) => [g.id, g]));
  if (report.queues) next.queues = report.queues;
  if (report.progress) next.progress = report.progress;
  if (report.dropped) next.droppedQueues = report.dropped;
  if (report.chats.length) {
    next.messages = { ...state.messages };
    for (const chat of report.chats) {
      if (chat.gone) {
        delete next.messages[chat.key];
        continue;
      }
      const old = state.messages[chat.key] ?? [];
      if (chat.order) {
        const byId = new Map(old.map((m) => [m.id, m]));
        for (const m of chat.changed) byId.set(m.id, m);
        next.messages[chat.key] = chat.order.map((id) => byId.get(id)!);
      } else {
        const list = old.slice();
        const updated = chat.updated ?? [];
        updated.forEach((index, i) => (list[index] = chat.changed[i]));
        for (let i = updated.length; i < chat.changed.length; i++) list.push(chat.changed[i]);
        next.messages[chat.key] = list;
      }
    }
  }
  return next;
}

function call(state: ChatState, change: (engine: kit.ChatEngine) => string): [ChatState, Report] {
  const engine = engineOf(state);
  const report = JSON.parse(change(engine)) as Report;
  return [own(engine, project(state, report)), report];
}

export function emptyState(): ChatState {
  return own(new kit.ChatEngine(), {
    epoch: "",
    seq: 0,
    groups: {},
    topics: {},
    messages: {},
    rootRead: 0,
    personalHub: false,
    narration: false,
    narrationRewrite: false,
    transcription: false,
    admin: false,
    queues: {},
    progress: {},
    droppedQueues: {},
  });
}

// MARK: Saving

/** The saved state's format; a state saved in another one starts over from the server. */
export const STATE_VERSION = 3;

interface Saved {
  version: number;
  meta: string;
  chats: Record<string, string>;
  people?: Person[];
  shares?: Shares;
  jobs?: Job[];
}

/** Each chat's saved form, while its list is the same. */
const savedChats = new WeakMap<Message[], string>();

/** The state as saved: the engine's own form, each chat saved again only once it changed. */
export function saveState(state: ChatState): Saved {
  const engine = engineOf(state);
  const chats: Record<string, string> = {};
  for (const [k, list] of Object.entries(state.messages)) {
    let saved = savedChats.get(list);
    if (saved === undefined) {
      saved = engine.saveChat(k);
      savedChats.set(list, saved);
    }
    chats[k] = saved;
  }
  return { version: STATE_VERSION, meta: engine.saveMeta(), chats, people: state.people, shares: state.shares, jobs: state.jobs };
}

export function restoreState(value: unknown): ChatState {
  const saved = obj(value) as Partial<Saved>;
  const state = emptyState();
  if (saved.version !== STATE_VERSION || typeof saved.meta !== "string") return state;
  const engine = engineOf(state);
  if (!engine.loadMeta(saved.meta)) return state;
  for (const [k, chat] of Object.entries(obj(saved.chats))) if (typeof chat === "string") engine.loadChat(k, chat);
  const [restored] = call(state, (e) => e.everything());
  return own(engine, { ...restored, people: saved.people, shares: saved.shares, jobs: saved.jobs });
}

/** The reply to a schedule, task, agents, queue, narration, or page request. */
export interface RequestResult {
  request: string;
  ok: boolean;
  value: unknown;
  message?: string;
  /** The request reached Vendetta but nobody knows whether it took effect. */
  uncertain: boolean;
  /** The worker refused it for a project sandbox before anything reached it; `message` says why. */
  reason?: Wire.Refusal;
  /** Refused because too many requests already wait: it ran nothing, and a read may be asked again. */
  busy?: boolean;
}

/** Side effects of applying a server frame, for the UI layer to act on. */
export type Effect =
  | { type: "paired"; device: string; token: string }
  | { type: "rejected"; code: string; message: string }
  | { type: "toast"; text: string; warning?: true }
  | { type: "sendFailed"; clientId: string; message: string; reason?: Wire.Refusal }
  | { type: "sent"; clientId: string; id: string }
  | { type: "incoming"; message: Message }
  /** A live message or edit first brought an agent's alert, as a timer that rang. */
  | { type: "alerted"; message: Message }
  | { type: "blob"; id: string; mime: string; data: string; fileName?: string }
  | { type: "tasks"; list: TaskList }
  | { type: "requestFailed"; request: string; message: string }
  | { type: "result"; result: RequestResult }
  /** One piece of a narration's audio, as soon as the server has it, with the server's estimate of the whole reading's seconds at 1×. */
  | { type: "narrationPart"; request: string; index: number; mime: string; data: string; length?: number }
  | { type: "pushRegistered" }
  | { type: "webPushRegistered" }
  | { type: "webPushUnregistered" }
  | { type: "resynced" }
  /** A `progress` event did not apply to the held copy: ask for the message (`get_message`). */
  | { type: "getMessage"; topic?: string; id: string }
  /** Ask for a chat's messages before `before` (`older`): the owner scrolled up to the oldest held, or a snapshot left a gap the server fills. */
  | { type: "older"; topic?: string; before: string }
  /** A project sandbox changed state: the sandbox projects shown are read again. */
  | { type: "sandboxes" }
  /** A project record changed (its name, colour, default place, or checkouts): the projects are read again. */
  | { type: "projects" }
  | { type: "peopleOverview"; value: unknown };

export const key = (topic?: string | null): string => topic ?? ROOT_KEY;

// MARK: Frames

/** Applies a frame from the server, as parsed, with its text when there is one. */
export function apply(state: ChatState, frame: unknown, text?: string): [ChatState, Effect[]] {
  const f = obj(frame);
  let [next, report] = call(state, (e) => e.apply(text ?? JSON.stringify(f)));
  const engine = engineOf(next);
  const events = str(f.type) === "events" ? arr(f.events).map(obj) : [];
  const effects: Effect[] = [];
  const message = (topic: string | null, id: string) => find(next, topic ?? undefined, id);
  for (const effect of report.effects) {
    switch (effect.kind) {
      case "pass": {
        const passed = framePassed(next, effect.index === null ? f : (events[effect.index] ?? {}));
        next = passed[0];
        effects.push(...passed[1]);
        break;
      }
      case "paired":
        effects.push({ type: "paired", device: effect.device, token: effect.token });
        break;
      case "resynced":
        effects.push({ type: "resynced" });
        break;
      case "sent":
        effects.push({ type: "sent", clientId: effect.clientId, id: effect.id });
        break;
      case "send_failed": {
        const failed = [f, ...events].find((e) => e.type === "send_failed" && e.client_id === effect.clientId);
        const reason = parseRefusal(failed?.reason);
        effects.push({ type: "sendFailed", clientId: effect.clientId, message: effect.message, ...(reason ? { reason } : {}) });
        break;
      }
      case "incoming":
      case "alerted": {
        const found = message(effect.topic, effect.id);
        if (found) effects.push({ type: effect.kind, message: found });
        break;
      }
      case "get_message":
        effects.push({ type: "getMessage", ...(effect.topic ? { topic: effect.topic } : {}), id: effect.id });
        break;
      case "older":
        effects.push(olderEffect(effect));
        break;
    }
  }
  return [own(engine, next), effects];
}

/** A frame or event the engine holds nothing of: the results, lists, and notices the app reads itself. */
function framePassed(state: ChatState, f: Record<string, unknown>): [ChatState, Effect[]] {
  const type = str(f.type);
  switch (type) {
    case "error": {
      const code = str(f.code) ?? "error";
      const message = str(f.message) ?? "Request failed";
      const requestId = str(f.id);
      if ((code === "request" || code === "busy") && requestId) {
        // Refused before it ran: certainly not applied.
        return [state, [{ type: "result", result: { request: requestId, ok: false, message, value: null, uncertain: false, ...(code === "busy" ? { busy: true } : {}) } }]];
      }
      if (code === "request") return [state, [{ type: "requestFailed", request: str(f.request) ?? "", message }]];
      return [state, [{ type: "rejected", code, message }]];
    }
    case "toast": {
      const text = str(f.text);
      // A warning: the press it answers did nothing, or its outcome is unknown.
      return [state, text ? [f.warning === true ? { type: "toast", text, warning: true } : { type: "toast", text }] : []];
    }
    case "blob": {
      const blobId = str(f.blob);
      const data = str(f.data);
      if (!blobId || data === undefined) return [state, []];
      return [state, [{ type: "blob", id: blobId, mime: str(f.mime) ?? "application/octet-stream", data, fileName: str(f.file_name) }]];
    }
    case "tasks":
      return [state, [{ type: "tasks", list: parseTaskList(f) }]];
    case "people":
      return [{ ...state, people: parsePeople(f) }, []];
    case "shares":
      return [{ ...state, shares: parseShares(f) }, []];
    case "jobs":
      return [{ ...state, jobs: parseJobs(f) }, []];
    case "sandboxes":
      return [state, [{ type: "sandboxes" }]];
    case "projects":
      return [state, [{ type: "projects" }]];
    case "people_overview":
      return [state, [{ type: "peopleOverview", value: f.value }]];
    case "narration_part": {
      const request = str(f.request);
      const index = num(f.index);
      const data = str(f.data);
      if (!request || index === undefined || data === undefined) return [state, []];
      const length = num(f.length);
      return [state, [{ type: "narrationPart", request, index, mime: str(f.mime) ?? "audio/mpeg", data, ...(length !== undefined && length > 0 ? { length } : {}) }]];
    }
    case "push_registered":
      return [state, [{ type: "pushRegistered" }]];
    case "web_push_registered":
      return [state, [{ type: "webPushRegistered" }]];
    case "web_push_unregistered":
      return [state, [{ type: "webPushUnregistered" }]];
  }
  if (!type?.endsWith("_result")) return [state, []];
  const request = str(f.request);
  if (!request) return [state, []];
  // A media grant's refusal says whether the copy is gone: the store reads the frame whole.
  const ok = type === "queue_result" || type === "media_result" ? true : bool(f.ok) === true;
  const whole = type === "narration_result" || type === "queue_result" || type === "media_result" || type === "transcribe_result";
  // A sandbox refusal never reached the sandbox: certainly not applied.
  const reason = ok ? undefined : parseRefusal(f.reason);
  const result: RequestResult = {
    request,
    ok,
    value: whole ? f : type === "page_result" ? (f.data ?? null) : (f.value ?? null),
    message: ok ? undefined : (str(f.message) ?? "Request failed"),
    uncertain: !reason && bool(f.uncertain) === true,
    ...(reason ? { reason } : {}),
  };
  return [state, [{ type: "result", result }]];
}

/** The state with the lists the app reads itself (people, shares, jobs) changed. */
export function withLists(state: ChatState, lists: Partial<Pick<ChatState, "people" | "shares" | "jobs">>): ChatState {
  return own(engineOf(state), { ...state, ...lists });
}

// MARK: Messages

/** Content keys of the messages held, each with its chat's conversation (its
 *  `fleet_key`, else its id), newest first: a snapshot leaves out transcript
 *  history the client already has, never the same text in another chat. */
export function knownKeys(state: ChatState, limit = 8000): string[] {
  const all = Object.values(state.messages).flat().sort((a, b) => b.ts - a.ts);
  return all
    .flatMap((m) => {
      const conversation = m.topic === undefined ? "" : (state.topics[m.topic]?.fleetKey ?? m.topic);
      return (m.same ?? []).map((key) => `${conversation}/${key}`);
    })
    .slice(0, limit);
}

export function find(state: ChatState, topic: string | undefined, messageId: string): Message | undefined {
  return state.messages[key(topic)]?.find((m) => m.id === messageId);
}

/** A local placeholder for a message being sent. */
export function addOutgoing(
  state: ChatState,
  outgoing: { clientId: string; topic?: string; text: string; kind: Message["kind"]; blobs: Message["blobs"]; replyTo?: string; page?: string } & Pick<Message, "marks" | "marked" | "spoken" | "pageMarks" | "progressItem">,
): ChatState {
  const wire = {
    topic: outgoing.topic,
    ts: Date.now(),
    kind: outgoing.kind,
    text: outgoing.text,
    blobs: outgoing.blobs.map((b) => ({
      id: b.id,
      mime: b.mime,
      size: b.size,
      width: b.width,
      height: b.height,
      file_name: b.fileName,
      duration: b.duration,
      duration_ms: b.durationMs,
      frame_rate: b.frameRate,
      subtitles: b.subtitles,
    })),
    reply_to: outgoing.replyTo,
    ...(outgoing.progressItem ? { progress_item: outgoing.progressItem } : {}),
    page: outgoing.page || undefined,
    ...(outgoing.marks?.length ? { marks: outgoing.marks, marked: outgoing.marked ?? [] } : {}),
    ...(outgoing.spoken?.length ? { spoken: outgoing.spoken } : {}),
    ...(outgoing.pageMarks?.length ? { page_marks: outgoing.pageMarks } : {}),
  };
  return call(state, (e) => e.addOutgoing(outgoing.clientId, JSON.stringify(wire)))[0];
}

/** Removes messages the app presents elsewhere, such as a terminal snapshot shown in a sheet. */
export function removeWhere(state: ChatState, topic: string | undefined, matches: (m: Message) => boolean): ChatState {
  const ids = (state.messages[key(topic)] ?? []).filter(matches).map((m) => m.id);
  return ids.length ? call(state, (e) => e.remove(topic, ids))[0] : state;
}

/**
 * The owner's sends still waiting for Vendetta read as failed, "Not
 * confirmed": a dropped connection hears nothing more of them. Vendetta's
 * echo of one it had after all clears the failure. Sends still uploading
 * go on: their upload resumes on the next connection. With their client IDs.
 */
export function failUnconfirmed(state: ChatState, uploading: string[] = []): [ChatState, string[]] {
  const [next, report] = call(state, (e) => e.failUnconfirmed(uploading));
  return [next, report.failed ?? []];
}

/** The owner's message a send placed in the chat, until Vendetta confirms it. */
export function findLocal(state: ChatState, clientId: string): Message | undefined {
  for (const list of Object.values(state.messages)) {
    const found = list.find((m) => m.clientId === clientId && m.from === "owner");
    if (found) return found;
  }
  return undefined;
}

/** A failed message is only ever resent by the owner, never automatically. */
export function discard(state: ChatState, clientId: string): ChatState {
  return call(state, (e) => e.discard(clientId))[0];
}

/** Forgets the queued messages a server restart dropped from a chat. */
export function forgetDropped(state: ChatState, topic: string): ChatState {
  return call(state, (e) => e.forgetDropped(topic))[0];
}

// MARK: Reading

export function readMarker(state: ChatState, topic?: string): number {
  return topic ? (state.topics[topic]?.read ?? 0) : state.rootRead;
}

function olderEffect(effect: { topic: string | null; id: string }): Effect {
  return { type: "older", ...(effect.topic ? { topic: effect.topic } : {}), before: effect.id };
}

/** Asks for the chat's messages before the oldest held, as the owner scrolls up to it: an `older` effect when the server holds older ones and none are on their way. */
export function loadOlder(state: ChatState, topic: string | undefined): [ChatState, Effect[]] {
  const [next, report] = call(state, (e) => e.loadOlder(topic));
  const effects = report.effects.flatMap((effect) => (effect.kind === "older" ? [olderEffect(effect)] : []));
  return [next, effects];
}

/** The server holds older messages of the chat than those held. */
export function hasOlder(state: ChatState, topic: string | undefined): boolean {
  return engines.get(state)?.hasOlder(topic) ?? false;
}

/** The chat's older messages are on their way. */
export function loadingOlder(state: ChatState, topic: string | undefined): boolean {
  return engines.get(state)?.loadingOlder(topic) ?? false;
}

export function markRead(state: ChatState, topic: string | undefined, upto: number): ChatState {
  if (upto <= readMarker(state, topic)) return state;
  return call(state, (e) => e.markRead(topic, upto))[0];
}

/** Mark everything read and return the server marker to send, if it advanced. */
export function markAllRead(state: ChatState, topic?: string): [ChatState, number | undefined] {
  const [next, report] = call(state, (e) => e.markAllRead(topic));
  return [next, report.upto ?? undefined];
}

/** The marker that marks a chat read, when its newest agent message is past the current one (the engine's rule). */
export function unreadUpto(state: ChatState, topic?: string): number | undefined {
  const list = state.messages[key(topic)] ?? [];
  for (let i = list.length - 1; i >= 0; i--) {
    const m = list[i];
    if (m.from === "agent" && numericId(m) > 0) return numericId(m) > readMarker(state, topic) ? numericId(m) : undefined;
  }
  return undefined;
}

/**
 * The chats Mark as Read covers, each once, as the shared kit says: each of
 * `chats` with its team at any depth, wherever its members run, and each of
 * `projects` as entering it shows it, exited and muted chats included.
 */
export function readCovers(state: ChatState, chats: readonly string[] = [], projects: readonly string[] = []): string[] {
  return askReadCovers(state, { chats, projects });
}

/** What Mark all as read covers, each once, as the shared kit says: every chat, the Master first, then as home lists them with exited chats shown. */
export function readAll(state: ChatState): string[] {
  return askReadCovers(state, { all: true });
}

function askReadCovers(state: ChatState, targets: { chats?: readonly string[]; projects?: readonly string[]; all?: boolean }): string[] {
  const topics = Object.values(state.topics).sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  return JSON.parse(
    kit.treeReadCovers(
      JSON.stringify({
        topics: topics.map((t) => ({ id: t.id, title: t.title, state: t.state, group: t.group, master: t.master, managers: t.managers ?? [], activity: activity(state, t), declared: !!t.declared, start: !!t.start })),
        groups: Object.values(state.groups).map((g) => [g.id, groupTitle(g)]),
        ...targets,
      }),
    ),
  ) as string[];
}

/** The agent's live messages past the read marker, as the engine counts them. */
export function unread(state: ChatState, topic?: string): number {
  const read = readMarker(state, topic);
  const list = state.messages[key(topic)] ?? [];
  let count = 0;
  // Lists are in ID order: everything before the first read message is read.
  for (let i = list.length - 1; i >= 0; i--) {
    const m = list[i];
    const id = numericId(m);
    if (id > 0 && id <= read) break;
    // A Progress card or update, or a worker's note, counts as read.
    const progress = m.format === "progress_card" || m.format === "progress_update";
    if (m.from === "agent" && !m.history && !m.quiet && !progress && id > read) count++;
  }
  return count;
}

/** An exited agent's chat with unread messages the badge counts: listed with exited agents hidden until they are read, so a finished task's reply waits there. */
export function unreadExited(state: ChatState, topic: Topic): boolean {
  return topic.state === "exited" && !topic.muted && unread(state, topic.id) > 0;
}

/** Unread across agent chats and Master, but for muted ones; the root command chat is not shown. */
export function totalUnread(state: ChatState): number {
  return Object.values(state.topics).reduce((sum, t) => sum + (t.muted ? 0 : unread(state, t.id)), 0);
}

export function latest(state: ChatState, topic?: string): Message | undefined {
  const list = state.messages[key(topic)];
  return list?.[list.length - 1];
}

/** What a chat's row says under its title while its agent is in `agent`, from its newest message; none while it holds none. */
export function rowPreview(state: ChatState, topic: string | undefined, agent: AgentState): string | undefined {
  return engines.get(state)?.rowPreview(topic, agent);
}

/** A shown message's one-line preview, as a quote or a notification shows it. */
export function preview(state: ChatState, message: Message): string {
  return engines.get(state)?.preview(message.topic, message.id) ?? "";
}

/** The prose a message the chat shows reads aloud: a running turn's response without its tool lines while the chat hides them. */
export function spokenText(state: ChatState, message: Message, toolCalls = true): string {
  return engines.get(state)?.spokenText(message.topic, message.id, toolCalls) ?? "";
}

// MARK: What a chat draws

/** How a chat shows its messages. */
export interface RowsOptions {
  /** How many of the newest rows the window holds. */
  rows: number;
  showThinking: boolean;
  showToolCalls: boolean;
  /** Runs of in-between responses fold into one row; off while searching. */
  foldResponses: boolean;
  /** The chat's agent is running a turn. */
  running: boolean;
}

/** What a chat draws of its messages, as the kit works it out (`crates/kit/src/rows.rs`). */
export interface ChatRows {
  /** Where the window starts among the chat's messages. */
  start: number;
  /** Earlier messages exist: "Show earlier" shows. */
  earlier: boolean;
  /** The messages shown, in order; a question thread's carries its `questionRun` and `resolution`. */
  shown: Message[];
  rows: ChatRow[];
  /** The running turn's status and plan, for the working bar. */
  status?: Message;
  /** The shown messages an "Interrupted" mark goes under. */
  interrupted: Set<string>;
  /** The running turn's folded run's row; -1 for none. */
  working: number;
  /** Every message in the window a reply can quote: the shown ones and those inside question threads. */
  quotable: Message[];
}

type KitThread = { id: string; run: Message[]; ending: Resolution };

/** The shown messages with each question thread's run and ending on the message it stands in for. */
function threaded(shown: Message[], threads: KitThread[]): Message[] {
  if (!threads.length) return shown;
  const byId = new Map(threads.map((t) => [t.id, t]));
  return shown.map((m) => {
    const thread = byId.get(m.id);
    return thread ? { ...m, questionRun: thread.run, resolution: thread.ending } : m;
  });
}

const NO_ROWS: ChatRows = { start: 0, earlier: false, shown: [], rows: [], interrupted: new Set(), working: -1, quotable: [] };

/** What a chat draws: the window of its newest `options.rows` rows, each running turn's responses on their own, albums, question threads, folded runs, the running turn's status and working row, and where "Interrupted" marks go. */
export function rows(state: ChatState, topic: string | undefined, options: RowsOptions): ChatRows {
  const engine = engines.get(state);
  if (!engine) return NO_ROWS;
  const drawn = JSON.parse(engine.rows(topic, options.rows, options.showThinking, options.showToolCalls, options.foldResponses, options.running)) as {
    start: number;
    earlier: boolean;
    shown: Message[];
    rows: { id: string; folded: boolean; messages: number[] }[];
    status: Message | null;
    threads: KitThread[];
    interrupted: string[];
    working: number | null;
  };
  const shown = threaded(drawn.shown, drawn.threads);
  return {
    start: drawn.start,
    earlier: drawn.earlier,
    shown,
    rows: drawn.rows.map((row) => (row.folded ? { id: row.id, responses: row.messages.map((i) => shown[i]) } : { id: row.id, message: shown[row.messages[0]] })),
    status: drawn.status ?? undefined,
    interrupted: new Set(drawn.interrupted),
    working: drawn.working ?? -1,
    quotable: drawn.threads.length ? [...shown, ...drawn.threads.flatMap((t) => t.run)] : shown,
  };
}

/** How many rows a chat's messages from `from` on draw, as the window counts them. */
export function rowCount(state: ChatState, topic: string | undefined, from: number, options: Omit<RowsOptions, "rows" | "running">): number {
  return engines.get(state)?.rowCount(topic, Math.max(0, from), options.showThinking, options.showToolCalls, options.foldResponses) ?? 0;
}

/** A chat's newest `last` messages, each question's resolved menus as one message carrying its `questionRun` and `resolution`. */
export function questions(state: ChatState, topic: string | undefined, last: number): Message[] {
  const engine = engines.get(state);
  if (!engine) return [];
  const { shown, threads } = JSON.parse(engine.questions(topic, last)) as { shown: Message[]; threads: KitThread[] };
  return threaded(shown, threads);
}

export function activity(state: ChatState, topic: Topic): number {
  return latest(state, topic.id)?.ts ?? topic.createdMs;
}

// MARK: Tree and search

/** A chat as its section lists it: beneath its manager, or at the top level. */
export interface TreeRow {
  topic: Topic;
  /** 0 at the top level; beneath its manager, one more than the manager's row: the nearest row above it one level up. */
  depth: number;
  /**
   * The managers it is listed beneath, outermost first, one per level: the last is
   * the manager of this row. A member of several managers has a row beneath each.
   */
  above?: string[];
  /**
   * At the top of its own project, a member none of whose managers run there:
   * its oldest manager's chat, which the row's "Managed by" opens.
   */
  managedBy?: string;
  /** Beneath a manager in another project than its own: the row shows its project. */
  elsewhere?: boolean;
}

/** A row's marks, only those it has. */
function marksOf(row: TreeRow | undefined): Pick<TreeRow, "managedBy" | "elsewhere"> {
  return { ...(row?.managedBy ? { managedBy: row.managedBy } : {}), ...(row?.elsewhere ? { elsewhere: true } : {}) };
}

/** The rows with each one's `above` read from where it is listed: the rows above it, one level up each. */
export function placed(rows: readonly TreeRow[]): TreeRow[] {
  const chain: string[] = [];
  return rows.map((row) => {
    chain.length = Math.min(chain.length, row.depth);
    const above = chain.slice(0, row.depth);
    chain[row.depth] = row.topic.id;
    return { ...row, above };
  });
}

/** A key for a row, unique in its list though a member is listed beneath each of its managers. */
export function rowKey(row: TreeRow): string {
  return [...(row.above ?? []), row.topic.id].join("/");
}

export interface TreeSection {
  id: string;
  title: string;
  /** Its chats in list order, each manager's members right beneath it. */
  rows: TreeRow[];
  /** The same chats in the same order, without their depth. */
  topics: Topic[];
  /** The project's group: its sharer and sandbox. */
  group?: ProjectGroup;
  /** A sandbox project listed with no agents yet: how its sandbox is. */
  status?: ProjectStatus;
}

/** A sandbox project's state as home shows it: being made, failed to be made, or as it runs. */
export type ProjectStatus = Wire.SandboxState | "building" | "failed" | "starting";

const PROJECT_JOBS: ReadonlySet<string> = new Set(["project_create", "project_remove", "sandbox_recreate", "sandboxes_update"]);

/** Whose sandbox projects to reread: each project job that started or ended since `before`, by the person it ran for (undefined for one's own). */
export function changedProjectJobs(before: readonly Job[] | undefined, after: readonly Job[] | undefined): (string | undefined)[] {
  const was = new Map((before ?? []).map((j) => [j.id, j.state]));
  const ended = (after ?? []).filter((j) => PROJECT_JOBS.has(j.kind) && was.get(j.id) !== j.state);
  return [...new Set(ended.map((j) => j.person ?? ""))].map((i) => i || undefined);
}

/**
 * Home with every project of this person's that has no agents: their own
 * sandbox projects, with how each sandbox is, projects shared with them,
 * and every other project the app knows whose chats are all gone.
 * They follow the projects with agents, which keep their place; Chats, listed
 * even with no chat but the Master's, stays first.
 */
export function withProjects(tree: Tree, state: ChatState, sandboxes: readonly Wire.SandboxProject[], filter = ""): Tree {
  const query = filter.trim().toLowerCase();
  const shown = new Set(tree.sections.map((s) => s.title));
  const extra: TreeSection[] = [];
  const add = (section: TreeSection) => {
    if (shown.has(section.title) || (query && !section.title.toLowerCase().includes(query))) return;
    shown.add(section.title);
    extra.push(section);
  };
  // A shared project while its share lasts: a share that ended leaves its group behind.
  const received = new Set((state.shares?.received ?? []).map((r) => r.group).filter(Boolean));
  for (const group of Object.values(state.groups)) {
    if (group.sharedBy && received.has(group.id)) add({ id: group.id, title: groupTitle(group), rows: [], topics: [], group });
  }
  for (const project of sandboxes.filter((c) => c.name !== CHATS)) {
    const job = state.jobs?.find((j) => j.kind === "project_create" && !j.person && j.target === project.name);
    // The job is the word on it: done is ready even while the list, a moment behind, still says absent.
    // With no create running, one never finished: it failed, or a restart cut it off and the worker finishes it.
    // One being recreated reads updating, whatever the list says meanwhile.
    const listed = shownSandboxState(project, state.jobs);
    const status: ProjectStatus =
      job?.state === "running" ? "building" : listed !== "absent" ? listed : job?.state === "done" ? "running" : "failed";
    const group = Object.values(state.groups).find((g) => !g.sharedBy && g.name === project.name);
    const sandbox = status === "building" || status === "failed" || status === "starting" ? undefined : { name: project.name, state: status };
    add({ id: group?.id ?? `sandbox:${project.name}`, title: project.name, rows: [], topics: [], group: group ?? { id: `sandbox:${project.name}`, name: project.name, ...(sandbox ? { sandbox } : {}) }, status });
  }
  // A project of one's own whose chats are all gone, as auto-delete leaves it: still there to open, see its history, and start in.
  // A group any chat is in is no such project.
  const held = new Set(Object.values(state.topics).map((t) => t.group));
  const own = Object.values(state.groups).filter((g) => !g.sharedBy && g.name !== CHATS && !held.has(g.id));
  for (const group of own.sort((a, b) => a.name.localeCompare(b.name))) add({ id: group.id, title: groupTitle(group), rows: [], topics: [], group });
  // Chats is never hidden: with only the Master in it, or before anything ran there, it is listed empty, first.
  let chats: TreeSection[] = [];
  if (!shown.has(CHATS) && (!query || CHATS.toLowerCase().includes(query))) {
    const group = Object.values(state.groups).find((g) => !g.sharedBy && g.name === CHATS);
    chats = [{ id: group?.id ?? `project:${CHATS}`, title: CHATS, rows: [], topics: [], ...(group ? { group } : {}) }];
  }
  return extra.length || chats.length ? { ...tree, sections: [...chats, ...tree.sections, ...extra] } : tree;
}

export interface Tree {
  master?: Topic;
  sections: TreeSection[];
}

/** Whether a list has no agents to show: no Master, and no section but an empty Chats. */
export function noAgents(tree: Tree): boolean {
  return !tree.master && tree.sections.every((s) => s.title === CHATS && !s.topics.length);
}

/** A section listing these rows. */
export function withRows<S extends TreeSection>(section: S, rows: TreeRow[]): S {
  return { ...section, rows, topics: rows.map((row) => row.topic) };
}

/** The deepest a member is listed beneath its managers; one deeper starts again at the top level, with its member tag. */
export const MAX_TEAM_DEPTH = 8;

/** Rows split into blocks, each starting at a row no deeper than the first's, with every row nested beneath it. */
export function subtrees(rows: readonly TreeRow[]): TreeRow[][] {
  const blocks: TreeRow[][] = [];
  const top = rows.length ? Math.min(...rows.map((row) => row.depth)) : 0;
  for (const row of rows) {
    const last = blocks[blocks.length - 1];
    if (row.depth > top && last) last.push(row);
    else blocks.push([row]);
  }
  return blocks;
}

/** A section's rows in teams: each top-level row with every row nested beneath it, at any depth. */
export function teams(rows: TreeRow[]): TreeRow[][] {
  return subtrees(rows);
}

/** Only these rows, a member whose manager is left out listed at the top level with its own members beneath it. */
export function keepRows(rows: TreeRow[], keep: (topic: Topic) => boolean): TreeRow[] {
  /** By level, the row last met there: whether it was kept, and at what depth. */
  const stack: ({ depth: number } | undefined)[] = [];
  const kept: TreeRow[] = [];
  for (const row of rows) {
    stack.length = row.depth;
    if (!keep(row.topic)) {
      stack[row.depth] = undefined;
      continue;
    }
    const parent = row.depth > 0 ? stack[row.depth - 1] : undefined;
    const depth = parent ? parent.depth + 1 : 0;
    stack[row.depth] = { depth };
    kept.push(depth === row.depth ? row : { ...row, depth });
  }
  return placed(kept);
}


/**
 * Chats by project, as the shared kit builds them (iOS's rules). A member is
 * listed beneath its manager, wherever it runs, down to `MAX_TEAM_DEPTH`;
 * deeper ones at that level. Without `exited`, chats of exited agents are left
 * out, and projects with only those. `starting` chats the server still lists as
 * exited read as starting; with `project`, only that project's chats and their
 * teams, wherever those run.
 */
export function tree(state: ChatState, filter = "", exited = true, options: { starting?: Iterable<string>; project?: string } = {}): Tree {
  const topics = Object.values(state.topics);
  const starting = new Set(options.starting ?? []);
  const shown = topics.map((t) => (t.state === "exited" && starting.has(t.id) ? { ...t, state: "starting" as const } : t));
  const built = JSON.parse(
    kit.treeBuild(
      JSON.stringify({
        topics: topics.map((t) => ({ id: t.id, title: t.title, state: t.state, group: t.group, master: t.master, managers: t.managers ?? [], activity: activity(state, t), declared: !!t.declared, start: !!t.start, unread: unreadExited(state, t), place: topicPlace(t)?.full ?? "" })),
        groups: Object.values(state.groups).map((g) => [g.id, groupTitle(g)]),
        filter,
        exited,
        starting: [...starting],
        project: options.project ?? null,
      }),
    ),
  ) as { master: number | null; sections: { id: string; title: string; rows: [number, number, { managedBy?: number; elsewhere?: boolean }?][] }[] };
  const sections = built.sections.map((section) =>
    withRows(
      { id: section.id, title: section.title, rows: [], topics: [], ...(state.groups[section.id] ? { group: state.groups[section.id] } : {}) },
      placed(
        section.rows.map(([topic, depth, marks]) => ({
          topic: shown[topic],
          depth,
          ...marksOf({ topic: shown[topic], depth, managedBy: marks?.managedBy === undefined ? undefined : shown[marks.managedBy]?.id, elsewhere: marks?.elsewhere }),
        })),
      ),
    ),
  );
  return { master: built.master === null ? undefined : shown[built.master], sections };
}

/** Rows as the kit reads them: `[topic, depth, …]` by index into `topics`. */
export function kitRows(rows: readonly TreeRow[]): { flat: Uint32Array; topics: Topic[] } {
  const flat = new Uint32Array(rows.length * 2);
  rows.forEach((row, i) => {
    flat[2 * i] = i;
    flat[2 * i + 1] = row.depth;
  });
  return { flat, topics: rows.map((row) => row.topic) };
}

/** Rows back from the kit, each with the marks of `source`'s row at its topic index: the rows that went in. */
function fromKitRows(pairs: ArrayLike<number> | [number, number][], topics: Topic[], source: readonly TreeRow[]): TreeRow[] {
  const row = (topic: number, depth: number): TreeRow => ({ topic: topics[topic], depth, ...marksOf(source[topic]) });
  if (Array.isArray(pairs) && Array.isArray(pairs[0])) return placed((pairs as [number, number][]).map(([topic, depth]) => row(topic, depth)));
  const flat = pairs as ArrayLike<number>;
  const rows: TreeRow[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) rows.push(row(flat[i], flat[i + 1]));
  return placed(rows);
}

/** The rows whose names hold the query, as a project's page searches them: a manager that matches keeps its team, one that does not stays above its members that match. */
export function matchingRows(rows: readonly TreeRow[], query: string): TreeRow[] {
  if (!query.trim()) return [...rows];
  const { flat, topics } = kitRows(rows);
  return fromKitRows(kit.treeMatching(flat, topics.map((t) => t.title), query), topics, rows);
}

/** A project page's teams: those with anyone still running or declared by a file, then those that ended, each team whole. */
export function liveAndEnded(rows: readonly TreeRow[]): { live: TreeRow[]; ended: TreeRow[] } {
  const { flat, topics } = kitRows(rows);
  const split = JSON.parse(kit.treeLiveAndEnded(flat, Uint8Array.from(topics.map((t) => (t.state !== "exited" || !!t.declared || !!t.start ? 1 : 0))))) as { live: [number, number][]; ended: [number, number][] };
  return { live: fromKitRows(split.live, topics, rows), ended: fromKitRows(split.ended, topics, rows) };
}

/** Pinned projects first in pin order, then the rest; inside each, pinned chats first in pin order, and so in each team. */
export function arrangeTree(tree: Tree, pins: { projects: string[]; chats: string[] }): Tree {
  const topics: Topic[] = [];
  const source: TreeRow[] = [];
  const sections = tree.sections.map((section) => ({
    id: section.id,
    title: section.title,
    rows: section.rows.map((row) => {
      source.push(row);
      return [topics.push(row.topic) - 1, row.depth];
    }),
  }));
  const arranged = JSON.parse(kit.treeArrange(JSON.stringify({ sections, ids: topics.map((t) => t.id), projects: pins.projects, chats: pins.chats }))) as { id: string; rows: [number, number][] }[];
  const byId = new Map(tree.sections.map((section) => [section.id, section]));
  return { master: tree.master, sections: arranged.map((section) => withRows(byId.get(section.id)!, fromKitRows(section.rows, topics, source))) };
}

/** The state with these chats read as starting, as while their conversations resume; the same state when none changes. */
export function starting(state: ChatState, topics: Iterable<string>): ChatState {
  let changed: Record<string, Topic> | undefined;
  for (const id of topics) {
    const topic = state.topics[id];
    if (!topic || topic.state === "starting") continue;
    changed ??= { ...state.topics };
    changed[id] = { ...topic, state: "starting" };
  }
  return changed ? { ...state, topics: changed } : state;
}

export interface SearchHit {
  topic?: string;
  message: Message;
}

/** Text as a search compares it, ignoring case and diacritics, from the shared kit; text with nothing that folds further is only lowercased, without crossing into it. */
export function fold(text: string): string {
  return FOLDS.test(text) ? foldText(text) : text.toLowerCase();
}

/**
 * A character `fold` may change by more than lowercasing: anything but ASCII,
 * dashes and quotes, arrows, box drawing and symbols, and emoji. Variation
 * selectors are marks, which folding drops.
 */
const FOLDS = /[^\x00-\x7f\u00a0\u00d7\u2010-\u2027\u2030-\u205e\u2190-\u2199\u2500-\u27bf\u{1f300}-\u{1faff}]/u;

/** Whether each message has a character that folds further, as searches learn it. */
const folding = new WeakMap<Message, boolean>();

function folds(message: Message): boolean {
  let known = folding.get(message);
  if (known === undefined) {
    known = FOLDS.test(message.text) || !!message.responses?.some((r) => FOLDS.test(r)) || FOLDS.test(message.transcript ?? "");
    folding.set(message, known);
  }
  return known;
}

/**
 * Messages whose text, responses, or transcript contain the query, ignoring case
 * and diacritics, newest first. An ASCII query is found in place, case-insensitively;
 * text is folded only for other queries, or when it has characters that may fold into one.
 */
export function search(state: ChatState, query: string, options: { topic?: string | null; limit?: number } = {}): SearchHit[] {
  const q = fold(query.trim());
  if (q.length < 2) return [];
  const inPlace = /^[\x00-\x7f]*$/.test(q) ? new RegExp(q.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i") : undefined;
  const hits: SearchHit[] = [];
  for (const [k, list] of Object.entries(state.messages)) {
    if (k !== ROOT_KEY && !state.topics[k]) continue;
    if (options.topic !== undefined && k !== key(options.topic)) continue;
    for (const message of list) {
      const folded = !inPlace || folds(message);
      const has = (text: string) => !!inPlace?.test(text) || (folded && fold(text).includes(q));
      if (has(message.text) || message.responses?.some(has) || (message.transcript ? has(message.transcript) : false)) {
        hits.push({ topic: k || undefined, message });
      }
    }
  }
  // Unmuted chats' first, each newest first (the kit's order).
  const muted = Uint8Array.from(hits, (h) => (h.topic && state.topics[h.topic]?.muted ? 1 : 0));
  const order = kit.rankHits(Float64Array.from(hits, (h) => h.message.ts), muted, options.limit ?? 50);
  return [...order].map((i) => hits[i]);
}

export function displayName(state: ChatState, topic?: string): string {
  return (topic && state.topics[topic]?.title) || "Vendetta";
}

/**
 * A project's chats as Simple mode lists them: no teams, every chat on its
 * own, newest activity first, whether its agent runs or not. `shown` holds
 * every chat that works or needs the owner, then the newest others up to
 * `limit`; `hidden` the rest, for "Show N more".
 */
export function simpleChats(state: ChatState, section: TreeSection): { shown: Topic[]; hidden: Topic[] } {
  // Each chat by one index, though listed beneath several managers, so it shows once.
  const rows = section.rows.filter((row) => !row.topic.master);
  const topics = [...new Map(rows.map((row) => [row.topic.id, row.topic])).values()];
  const index = new Map(topics.map((t, i) => [t.id, i]));
  const flat = Uint32Array.from(rows.flatMap((row) => [index.get(row.topic.id)!, row.depth]));
  const read = JSON.parse(kit.treeSimple(flat, Float64Array.from(topics.map((t) => activity(state, t))), topics.map((t) => t.state), false)) as { chats: number[]; shown: boolean[] };
  const chats = read.chats.map((i) => topics[i]);
  return { shown: chats.filter((_, i) => read.shown[i]), hidden: chats.filter((_, i) => !read.shown[i]) };
}
