// The app's synchronized view of the server, merged into local history.
import {
  type AgentState,
  type Delivery,
  type Message,
  type ProjectGroup,
  type Topic,
  arr,
  bool,
  id,
  isBlank,
  num,
  numericId,
  obj,
  parseMessage,
  parseTopic,
  str,
  topicTitle,
} from "./models";
import { type TaskList, parseTaskList } from "./tasks";

export const ROOT_KEY = "";
export const MAX_MESSAGES = 1500;

export interface QueueItem {
  id: string;
  text: string;
}

/** An agent chat's messages waiting for the end of the agent's turn. */
export interface MessageQueue {
  topic: string;
  items: QueueItem[];
  /** The item handed to the agent whose turn is still going. */
  sending?: string;
  /** A refused message stopped the queue until the owner resumes it. */
  paused: boolean;
}

export function parseQueue(value: unknown): MessageQueue | undefined {
  const json = obj(value);
  const topic = str(json.topic);
  if (!topic) return undefined;
  return {
    topic,
    items: arr(json.items).flatMap((item) => {
      const i = obj(item);
      const itemId = str(i.id);
      const text = str(i.text);
      return itemId && text !== undefined ? [{ id: itemId, text }] : [];
    }),
    sending: str(json.sending),
    paused: bool(json.paused) ?? false,
  };
}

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
  device?: string;
  /** Messages queued per agent chat for after the agent's turn, as the server holds them. */
  queues: Record<string, MessageQueue>;
  /** Queued messages a server restart dropped before they were sent. */
  droppedQueues: Record<string, QueueItem[]>;
}

export function emptyState(): ChatState {
  return {
    epoch: "",
    seq: 0,
    groups: {},
    topics: {},
    messages: {},
    rootRead: 0,
    personalHub: false,
    narration: false,
    narrationRewrite: false,
    queues: {},
    droppedQueues: {},
  };
}

/** Saved state from an older version lacks newer fields; they start empty. */
export function restoreState(saved: unknown): ChatState {
  const state = { ...emptyState(), ...(obj(saved) as Partial<ChatState>) };
  const messages: Record<string, Message[]> = {};
  for (const [k, list] of Object.entries(state.messages)) {
    const kept = list.filter((m) => !deliveryFraming(m));
    if (kept.length) messages[k] = kept;
  }
  return { ...state, messages };
}

/** An owner prompt from transcript history still carrying the file delivery notes Muxscope adds for agents, as older servers sent it. */
export function deliveryFraming(message: Message): boolean {
  return !!message.history && message.from === "owner" && message.text.includes("Messaging photo delivered as a private local image file");
}

/** The reply to a schedule, task, agents, queue, or narration request. */
export interface RequestResult {
  request: string;
  ok: boolean;
  value: unknown;
  message?: string;
  /** The request reached Muxscope but nobody knows whether it took effect. */
  uncertain: boolean;
}

/** Side effects of applying a server frame, for the UI layer to act on. */
export type Effect =
  | { type: "paired"; device: string; token: string }
  | { type: "rejected"; code: string; message: string }
  | { type: "toast"; text: string }
  | { type: "sendFailed"; clientId: string; message: string }
  | { type: "sent"; clientId: string; id: string }
  | { type: "incoming"; message: Message }
  | { type: "blob"; id: string; mime: string; data: string; fileName?: string }
  | { type: "tasks"; list: TaskList }
  | { type: "requestFailed"; request: string; message: string }
  | { type: "result"; result: RequestResult }
  | { type: "pushRegistered" }
  | { type: "resynced" };

export const key = (topic?: string | null): string => topic ?? ROOT_KEY;

// The state is treated as immutable: every change returns new containers for
// what changed, so React can compare references.

export function apply(state: ChatState, frame: unknown): [ChatState, Effect[]] {
  const f = obj(frame);
  switch (str(f.type)) {
    case "paired": {
      const device = str(f.device);
      const token = str(f.token);
      if (!device || !token) return [state, []];
      return [{ ...state, device }, [{ type: "paired", device, token }]];
    }
    case "snapshot":
      return [applySnapshot(state, f), [{ type: "resynced" }]];
    case "welcome":
      return [
        {
          ...state,
          epoch: str(f.epoch) ?? state.epoch,
          device: str(f.device) ?? state.device,
          personalHub: bool(f.personal_hub) ?? state.personalHub,
          narration: bool(f.narration) ?? false,
          narrationRewrite: bool(f.narration_rewrite) ?? false,
        },
        [],
      ];
    case "error": {
      const code = str(f.code) ?? "error";
      const message = str(f.message) ?? "Request failed";
      const requestId = str(f.id);
      if (code === "request" && requestId) {
        // Refused before it ran: certainly not applied.
        return [state, [{ type: "result", result: { request: requestId, ok: false, message, value: null, uncertain: false } }]];
      }
      if (code === "request") return [state, [{ type: "requestFailed", request: str(f.request) ?? "", message }]];
      return [state, [{ type: "rejected", code, message }]];
    }
    case "sent": {
      const clientId = str(f.client_id);
      const messageId = id(f.id);
      if (!clientId || !messageId) return [state, []];
      return [confirmSent(state, clientId, messageId), [{ type: "sent", clientId, id: messageId }]];
    }
    case "send_failed": {
      const clientId = str(f.client_id);
      if (!clientId) return [state, []];
      const message = str(f.message) ?? "Not sent";
      return [
        updateLocal(state, clientId, (m) => ({ ...m, delivery: "failed", error: message })),
        [{ type: "sendFailed", clientId, message }],
      ];
    }
    case "toast": {
      const text = str(f.text);
      return [state, text ? [{ type: "toast", text }] : []];
    }
    case "blob": {
      const blobId = str(f.blob);
      const data = str(f.data);
      if (!blobId || data === undefined) return [state, []];
      return [state, [{ type: "blob", id: blobId, mime: str(f.mime) ?? "application/octet-stream", data, fileName: str(f.file_name) }]];
    }
    case "tasks": {
      // A reply has no seq; the server's change event does, and a replayed one is already applied.
      const seq = num(f.seq);
      if (seq !== undefined && seq <= state.seq) return [state, []];
      return [seq === undefined ? state : { ...state, seq }, [{ type: "tasks", list: parseTaskList(f) }]];
    }
    case "narration_result":
    case "queue_result":
    case "schedule_result":
    case "task_result":
    case "agents_result": {
      const request = str(f.request);
      if (!request) return [state, []];
      const type = str(f.type);
      const ok = type === "queue_result" ? true : bool(f.ok) === true;
      const whole = type === "narration_result" || type === "queue_result";
      return [
        state,
        [
          {
            type: "result",
            result: {
              request,
              ok,
              value: whole ? f : f.value ?? null,
              message: ok ? undefined : str(f.message) ?? "Request failed",
              uncertain: bool(f.uncertain) === true,
            },
          },
        ],
      ];
    }
    case "push_registered":
      return [state, [{ type: "pushRegistered" }]];
    case "pong":
      return [state, []];
    default: {
      const seq = num(f.seq);
      if (seq === undefined || seq <= state.seq) return [state, []];
      return applyEvent({ ...state, seq }, f);
    }
  }
}

function applySnapshot(state: ChatState, f: Record<string, unknown>): ChatState {
  const restarted = str(f.epoch) !== state.epoch;
  const queues: Record<string, MessageQueue> = {};
  for (const value of arr(f.queues)) {
    const queue = parseQueue(value);
    if (queue) queues[queue.topic] = queue;
  }
  const droppedQueues = { ...state.droppedQueues };
  if (restarted) {
    // Items the old server still held were never sent: it would have removed them.
    for (const [topic, old] of Object.entries(state.queues)) {
      if (old.items.length && !queues[topic]) droppedQueues[topic] = [...(droppedQueues[topic] ?? []), ...old.items];
    }
  }
  const groups: Record<string, ProjectGroup> = {};
  for (const group of arr(f.groups)) {
    const g = obj(group);
    const groupId = str(g.id);
    const name = str(g.name);
    if (groupId && name !== undefined) groups[groupId] = { id: groupId, name };
  }
  const topics: Record<string, Topic> = {};
  for (const value of arr(f.topics)) {
    const topic = parseTopic(value);
    if (!topic) continue;
    topic.read = Math.max(topic.read, state.topics[topic.id]?.read ?? 0);
    topics[topic.id] = topic;
  }
  // Topics missing from a snapshot were deleted on the server.
  const messages: Record<string, Message[]> = {};
  for (const [k, list] of Object.entries(state.messages)) {
    if (k === ROOT_KEY || topics[k]) messages[k] = list;
  }
  let next: ChatState = {
    ...state,
    queues,
    droppedQueues,
    epoch: str(f.epoch) ?? "",
    seq: num(f.seq) ?? 0,
    device: str(f.device) ?? state.device,
    personalHub: bool(f.personal_hub) ?? state.personalHub,
    narration: bool(f.narration) ?? false,
    narrationRewrite: bool(f.narration_rewrite) ?? false,
    groups,
    topics,
    messages,
    rootRead: Math.max(state.rootRead, Number(id(f.root_read) ?? "0") || 0),
  };
  for (const value of arr(f.messages)) {
    const message = parseMessage(value);
    if (message) next = upsert(next, message);
  }
  return next;
}

function applyEvent(state: ChatState, f: Record<string, unknown>): [ChatState, Effect[]] {
  switch (str(f.type)) {
    case "queue": {
      const queue = parseQueue(f);
      if (!queue) return [state, []];
      const queues = { ...state.queues };
      if (!queue.items.length && !queue.sending && !queue.paused) delete queues[queue.topic];
      else queues[queue.topic] = queue;
      return [{ ...state, queues }, []];
    }
    case "group": {
      const g = obj(f.group);
      const groupId = str(g.id);
      const name = str(g.name);
      if (!groupId || name === undefined) return [state, []];
      return [{ ...state, groups: { ...state.groups, [groupId]: { id: groupId, name } } }, []];
    }
    case "topic": {
      const topic = parseTopic(f.topic);
      if (!topic) return [state, []];
      topic.read = Math.max(topic.read, state.topics[topic.id]?.read ?? 0);
      return [{ ...state, topics: { ...state.topics, [topic.id]: topic } }, []];
    }
    case "topic_deleted": {
      const topicId = str(f.topic);
      if (!topicId) return [state, []];
      const topics = { ...state.topics };
      const messages = { ...state.messages };
      delete topics[topicId];
      delete messages[topicId];
      return [{ ...state, topics, messages }, []];
    }
    case "message": {
      const message = parseMessage(f.message);
      if (!message) return [state, []];
      const isNew = !find(state, message.topic, message.id);
      const next = upsert(state, message);
      if (message.from === "agent" && isNew && !isBlank(message) && !message.history) {
        return [next, [{ type: "incoming", message }]];
      }
      return [next, []];
    }
    case "edit": {
      const message = parseMessage(f.message);
      return [message ? upsert(state, message) : state, []];
    }
    case "buttons_cleared": {
      const messageId = id(f.id);
      if (!messageId) return [state, []];
      return [update(state, str(f.topic), messageId, (m) => ({ ...m, buttons: [] })), []];
    }
    case "outcome": {
      const messageId = id(f.id);
      const outcome = str(f.outcome);
      if (!messageId || (outcome !== "accepted" && outcome !== "rejected")) return [state, []];
      return [update(state, str(f.topic), messageId, (m) => ({ ...m, delivery: outcome })), []];
    }
    case "delivered": {
      const messageId = id(f.id);
      if (!messageId) return [state, []];
      const messages = { ...state.messages };
      for (const [k, list] of Object.entries(messages)) {
        const index = list.findIndex((m) => m.id === messageId);
        if (index < 0) continue;
        const m = list[index];
        if (m.delivery === "queued" || m.delivery === "sending") {
          const copy = list.slice();
          copy[index] = { ...m, delivery: "delivered" };
          messages[k] = copy;
        }
      }
      return [{ ...state, messages }, []];
    }
    case "read": {
      const upto = Number(id(f.upto));
      if (!Number.isFinite(upto)) return [state, []];
      return [markRead(state, str(f.topic), upto), []];
    }
    default:
      return [state, []];
  }
}

// MARK: Messages

export function find(state: ChatState, topic: string | undefined, messageId: string): Message | undefined {
  return state.messages[key(topic)]?.find((m) => m.id === messageId);
}

function update(state: ChatState, topic: string | undefined, messageId: string, change: (m: Message) => Message): ChatState {
  const k = key(topic);
  const list = state.messages[k];
  const index = list?.findIndex((m) => m.id === messageId) ?? -1;
  if (!list || index < 0) return state;
  const copy = list.slice();
  copy[index] = change(copy[index]);
  return { ...state, messages: { ...state.messages, [k]: copy } };
}

function updateLocal(state: ChatState, clientId: string, change: (m: Message) => Message): ChatState {
  for (const [k, list] of Object.entries(state.messages)) {
    const index = list.findIndex((m) => m.clientId === clientId && m.from === "owner");
    if (index >= 0) {
      const copy = list.slice();
      copy[index] = change(copy[index]);
      return { ...state, messages: { ...state.messages, [k]: copy } };
    }
  }
  return state;
}

/** The agent's transcript records a voice note as the text it was transcribed to, and each response of a progress message on its own. */
function sameContent(a: Message, b: Message): boolean {
  if (a.from !== b.from) return false;
  const other = shown(b);
  return shown(a).some((text) => other.includes(text));
}

function shown(message: Message): string[] {
  if (message.format !== "progress") return [spoken(message)];
  return message.text
    .split("\u2029")
    .map((part) => part.trim())
    .filter(Boolean);
}

function spoken(message: Message): string {
  return (message.kind === "voice" ? (message.transcript ?? message.text) : message.text).trim();
}

function sortKey(message: Message): number {
  const n = numericId(message);
  return n > 0 ? n : Math.max(message.ts, 0) * 1000 + 999;
}

const RANK: Record<string, number> = {
  none: 0,
  sending: 1,
  queued: 2,
  delivered: 3,
  failed: 4,
  accepted: 5,
  rejected: 5,
};

function later(left?: Delivery, right?: Delivery): Delivery | undefined {
  return RANK[left ?? "none"] >= RANK[right ?? "none"] ? left : right;
}

/** Insert or replace by ID; owner echoes replace their local placeholder. */
export function upsert(state: ChatState, incoming: Message): ChatState {
  const k = key(incoming.topic);
  let list = (state.messages[k] ?? []).slice();
  let message = incoming;
  const messages = { ...state.messages };
  // Nothing to show; an edit that empties a message removes it.
  if (isBlank(message)) {
    list = list.filter((m) => m.id !== message.id);
    if (list.length) messages[k] = list;
    else delete messages[k];
    return { ...state, messages };
  }
  if (deliveryFraming(message)) return state;
  // Transcript history and live delivery can carry the same message.
  if (message.history) {
    if (list.some((m) => !m.history && sameContent(m, message))) {
      // A corrected copy of a history message that matches a live one also retires the earlier copy.
      if (!list.some((m) => m.id === message.id && m.history)) return state;
      list = list.filter((m) => !(m.id === message.id && m.history));
      if (list.length) messages[k] = list;
      else delete messages[k];
      return { ...state, messages };
    }
  } else {
    list = list.filter((m) => !(m.history && sameContent(m, message)));
  }
  const index = list.findIndex((m) => m.id === message.id);
  if (index >= 0) {
    if (message.from === "owner") message = { ...message, delivery: later(list[index].delivery, message.delivery) };
    list[index] = message;
  } else {
    const local = message.from === "owner" && message.clientId ? list.findIndex((m) => m.clientId === message.clientId && m.from === "owner") : -1;
    if (local >= 0) {
      message = { ...message, delivery: later(list[local].delivery, message.delivery) };
      list.splice(local, 1);
    }
    list.push(message);
  }
  list.sort((a, b) => sortKey(a) - sortKey(b));
  if (list.length > MAX_MESSAGES) list = list.slice(list.length - MAX_MESSAGES);
  messages[k] = list;
  return { ...state, messages };
}

/** A local placeholder for a message being sent. */
export function addOutgoing(
  state: ChatState,
  outgoing: { clientId: string; topic?: string; text: string; kind: Message["kind"]; blobs: Message["blobs"]; replyTo?: string },
): ChatState {
  return upsert(state, {
    id: `local-${outgoing.clientId}`,
    topic: outgoing.topic,
    from: "owner",
    ts: Date.now(),
    kind: outgoing.kind,
    text: outgoing.text,
    format: "plain",
    bold: [],
    buttons: [],
    replyPrompt: false,
    replyTo: outgoing.replyTo,
    blobs: outgoing.blobs,
    clientId: outgoing.clientId,
    delivery: "sending",
  });
}

function confirmSent(state: ChatState, clientId: string, messageId: string): ChatState {
  for (const [k, list] of Object.entries(state.messages)) {
    const index = list.findIndex((m) => m.clientId === clientId && m.from === "owner");
    if (index < 0) continue;
    if (list.some((m) => m.id === messageId && m.clientId !== clientId)) return state;
    const copy = list.slice();
    const m = copy[index];
    copy[index] = { ...m, id: m.id.startsWith("local-") ? messageId : m.id, delivery: later(m.delivery, "queued") };
    copy.sort((a, b) => sortKey(a) - sortKey(b));
    return { ...state, messages: { ...state.messages, [k]: copy } };
  }
  return state;
}

/** Removes messages the app presents elsewhere, such as a terminal snapshot shown in a sheet. */
export function removeWhere(state: ChatState, topic: string | undefined, matches: (m: Message) => boolean): ChatState {
  const k = key(topic);
  const list = state.messages[k];
  if (!list?.some(matches)) return state;
  const messages = { ...state.messages };
  const kept = list.filter((m) => !matches(m));
  if (kept.length) messages[k] = kept;
  else delete messages[k];
  return { ...state, messages };
}

/** A failed message is only ever resent by the owner, never automatically. */
export function discard(state: ChatState, clientId: string): ChatState {
  const messages: Record<string, Message[]> = {};
  for (const [k, list] of Object.entries(state.messages)) {
    messages[k] = list.filter((m) => !(m.clientId === clientId && m.delivery === "failed"));
  }
  return { ...state, messages };
}

// MARK: Reading

export function readMarker(state: ChatState, topic?: string): number {
  return topic ? state.topics[topic]?.read ?? 0 : state.rootRead;
}

export function markRead(state: ChatState, topic: string | undefined, upto: number): ChatState {
  if (topic) {
    const current = state.topics[topic];
    if (current && upto > current.read) return { ...state, topics: { ...state.topics, [topic]: { ...current, read: upto } } };
    return state;
  }
  return upto > state.rootRead ? { ...state, rootRead: upto } : state;
}

/** Mark everything read and return the server marker to send, if it advanced. */
export function markAllRead(state: ChatState, topic?: string): [ChatState, number | undefined] {
  const list = state.messages[key(topic)] ?? [];
  let newest: Message | undefined;
  for (let i = list.length - 1; i >= 0; i--) {
    if (list[i].from === "agent" && numericId(list[i]) > 0) {
      newest = list[i];
      break;
    }
  }
  if (!newest || numericId(newest) <= readMarker(state, topic)) return [state, undefined];
  return [markRead(state, topic, numericId(newest)), numericId(newest)];
}

export function unread(state: ChatState, topic?: string): number {
  const read = readMarker(state, topic);
  return (state.messages[key(topic)] ?? []).filter((m) => m.from === "agent" && !m.history && numericId(m) > read).length;
}

/** Unread across agent chats and Master; the root command chat is not shown. */
export function totalUnread(state: ChatState): number {
  return Object.keys(state.topics).reduce((sum, t) => sum + unread(state, t), 0);
}

export function latest(state: ChatState, topic?: string): Message | undefined {
  const list = state.messages[key(topic)];
  return list?.[list.length - 1];
}

export function activity(state: ChatState, topic: Topic): number {
  return latest(state, topic.id)?.ts ?? topic.createdMs;
}

// MARK: Tree and search

export interface TreeSection {
  id: string;
  title: string;
  topics: Topic[];
}

export interface Tree {
  master?: Topic;
  sections: TreeSection[];
}

const PRIORITY: Record<AgentState, number> = { approval: 0, question: 1, running: 2, idle: 3, unknown: 4, exited: 5 };

/** Chats by project. Without `exited`, chats of exited agents are left out, and so are projects that only have those. */
export function tree(state: ChatState, filter = "", exited = true): Tree {
  const query = filter.trim().toLowerCase();
  const visible = Object.values(state.topics).filter(
    (topic) =>
      (exited || topic.state !== "exited" || topic.master) &&
      (!query ||
      topic.name.toLowerCase().includes(query) ||
      (topic.group ? state.groups[topic.group]?.name.toLowerCase().includes(query) ?? false : false)),
  );
  const masters = visible.filter((t) => t.master);
  const master = masters.reduce<Topic | undefined>((best, t) => (!best || activity(state, t) > activity(state, best) ? t : best), undefined);
  const byGroup = new Map<string, Topic[]>();
  for (const topic of visible) {
    if (topic.master) continue;
    const g = topic.group ?? "";
    byGroup.set(g, [...(byGroup.get(g) ?? []), topic]);
  }
  const sections: TreeSection[] = [...byGroup.entries()].map(([group, topics]) => ({
    id: group || "ungrouped",
    title: state.groups[group]?.name ?? "Other",
    topics: topics.sort((left, right) => {
      const lp = PRIORITY[left.state];
      const rp = PRIORITY[right.state];
      if (lp !== rp) return lp - rp;
      const la = activity(state, left);
      const ra = activity(state, right);
      if (la !== ra) return ra - la;
      return left.id < right.id ? -1 : 1;
    }),
  }));
  sections.sort((left, right) => {
    const la = Math.max(0, ...left.topics.map((t) => activity(state, t)));
    const ra = Math.max(0, ...right.topics.map((t) => activity(state, t)));
    if (la !== ra) return ra - la;
    return left.title.localeCompare(right.title);
  });
  return { master, sections };
}

export interface SearchHit {
  topic?: string;
  message: Message;
}

function fold(text: string): string {
  return text.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();
}

/** Messages whose text or transcript contains the query, newest first. */
export function search(state: ChatState, query: string, options: { topic?: string | null; limit?: number } = {}): SearchHit[] {
  const q = fold(query.trim());
  if (q.length < 2) return [];
  const hits: SearchHit[] = [];
  for (const [k, list] of Object.entries(state.messages)) {
    if (k !== ROOT_KEY && !state.topics[k]) continue;
    if (options.topic !== undefined && k !== key(options.topic)) continue;
    for (const message of list) {
      if (fold(message.text + "\n" + (message.transcript ?? "")).includes(q)) hits.push({ topic: k || undefined, message });
    }
  }
  hits.sort((a, b) => b.message.ts - a.message.ts);
  return hits.slice(0, options.limit ?? 50);
}

export function displayName(state: ChatState, topic?: string): string {
  const value = topic ? state.topics[topic] : undefined;
  if (!value) return "Muxscope";
  return topicTitle(value, value.group ? state.groups[value.group]?.name : undefined);
}
