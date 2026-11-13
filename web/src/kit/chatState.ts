// The app's synchronized view of the server, merged into local history.
import * as kit from "./rust";
import {
  type Delivery,
  type Message,
  type ProjectGroup,
  type Topic,
  applyProgress,
  arr,
  bool,
  fromWire,
  fromWireTopic,
  id,
  isBlank,
  num,
  numericId,
  obj,
  parseRefusal,
  str,
} from "./models";
import type { Launch } from "./support";
import { type Job, type Person, type Shares, groupTitle, parseGroup, parseJobs, parsePeople, parseShares } from "./sharing";
import { type Provider, parseProviders } from "./providers";
import { isQuiet } from "./timers";
import { type TaskList, parseTaskList } from "./tasks";
import type * as Wire from "./wire";
import { foldText } from "./rust";

export const ROOT_KEY = "";
export const MAX_MESSAGES = 1500;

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
  /** The people on this computer, as the newest `people` event or list said. */
  people?: Person[];
  /** Shares given and received, as the newest `shares` event or list said. */
  shares?: Shares;
  /** Slow jobs (people and container projects), as the newest `jobs` event said. */
  jobs?: Job[];
  /** The providers layer's version (`features.providers`); without it the provider screens hide. */
  providersVersion?: number;
  /** What this person can connect or is given, as the newest `providers` event or list said. */
  providers?: Provider[];
  device?: string;
  /** Messages queued per agent chat for after the agent's turn, as the server holds them. */
  queues: Record<string, MessageQueue>;
  /** Queued messages a server restart dropped before they were sent. */
  droppedQueues: Record<string, QueueItem[]>;
  /**
   * Messages this connection asked for with `get_message`, by `fetchKey`, with
   * the `progress` events for each held until the copy arrives.
   */
  fetching?: Record<string, Wire.ProgressDelta[]>;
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
    transcription: false,
    queues: {},
    droppedQueues: {},
  };
}

/** The saved state's format; a state saved in another one starts over from the server. */
export const STATE_VERSION = 2;

export function restoreState(saved: unknown): ChatState {
  const state = obj(saved) as Partial<ChatState> & { version?: number };
  if (state.version !== STATE_VERSION) return emptyState();
  return { ...emptyState(), ...state };
}

/** The reply to a schedule, task, agents, queue, narration, or page request. */
export interface RequestResult {
  request: string;
  ok: boolean;
  value: unknown;
  message?: string;
  /** The request reached Muxscope but nobody knows whether it took effect. */
  uncertain: boolean;
  /** The worker refused it for a project machine before anything reached it; `message` says why. */
  reason?: Wire.Refusal;
  /** Refused because too many requests already wait: it ran nothing, and a read may be asked again. */
  busy?: boolean;
}

/** Side effects of applying a server frame, for the UI layer to act on. */
export type Effect =
  | { type: "paired"; device: string; token: string }
  | { type: "rejected"; code: string; message: string }
  | { type: "toast"; text: string }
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
  /** The Claude login's report changed: ask again. */
  | { type: "claudeLogin" }
  /** A project machine changed state: the container projects shown are read again. */
  | { type: "machines" };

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
      // A new connection: requests the old one made get no answer.
      return [{ ...applySnapshot(state, f), fetching: {} }, [{ type: "resynced" }]];
    case "welcome": {
      const welcome = f as unknown as Wire.Welcome;
      return [{ ...state, epoch: welcome.epoch, device: welcome.device, ...features(welcome.features), fetching: {} }, []];
    }
    case "message_copy":
      return [applyCopy(state, f as unknown as Wire.MessageCopy), []];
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
      const reason = parseRefusal(f.reason);
      return [
        updateLocal(state, clientId, (m) => ({ ...m, delivery: "failed", error: message, ...(reason ? { refusal: reason } : {}) })),
        [{ type: "sendFailed", clientId, message, ...(reason ? { reason } : {}) }],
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
    case "narration_part": {
      const request = str(f.request);
      const index = num(f.index);
      const data = str(f.data);
      if (!request || index === undefined || data === undefined) return [state, []];
      const length = num(f.length);
      return [state, [{ type: "narrationPart", request, index, mime: str(f.mime) ?? "audio/mpeg", data, ...(length !== undefined && length > 0 ? { length } : {}) }]];
    }
    case "narration_result":
    case "media_result":
    case "queue_result":
    case "schedule_result":
    case "task_result":
    case "agents_result":
    case "page_result":
    case "timer_result":
    case "people_result":
    case "projects_result":
    case "shares_result":
    case "jobs_result":
    case "providers_result":
    case "claude_login_result": {
      const request = str(f.request);
      if (!request) return [state, []];
      const type = str(f.type);
      // A media grant's refusal says whether the copy is gone: the store reads the frame whole.
      const ok = type === "queue_result" || type === "media_result" ? true : bool(f.ok) === true;
      const whole = type === "narration_result" || type === "queue_result" || type === "media_result";
      // A machine refusal never reached the machine: certainly not applied.
      const reason = ok ? undefined : parseRefusal(f.reason);
      return [
        state,
        [
          {
            type: "result",
            result: {
              request,
              ok,
              value: whole ? f : type === "page_result" ? f.data ?? null : f.value ?? null,
              message: ok ? undefined : str(f.message) ?? "Request failed",
              uncertain: !reason && bool(f.uncertain) === true,
              ...(reason ? { reason } : {}),
            },
          },
        ],
      ];
    }
    case "push_registered":
      return [state, [{ type: "pushRegistered" }]];
    case "web_push_registered":
      return [state, [{ type: "webPushRegistered" }]];
    case "web_push_unregistered":
      return [state, [{ type: "webPushUnregistered" }]];
    case "pong":
      return [state, []];
    case "events": {
      // Several events at once, such as the missed ones after a reconnect.
      let next = state;
      const effects: Effect[] = [];
      for (const event of arr(f.events)) {
        const [after, more] = apply(next, event);
        next = after;
        effects.push(...more);
      }
      const seq = num(f.seq);
      return [seq === undefined || seq <= next.seq ? next : { ...next, seq }, effects];
    }
    default: {
      const seq = num(f.seq);
      if (seq === undefined || seq <= state.seq) return [state, []];
      return applyEvent({ ...state, seq }, f);
    }
  }
}

function features(features: Wire.Features) {
  return {
    personalHub: features.personal_hub,
    narration: features.narration,
    narrationRewrite: features.narration_rewrite,
    // Unsaid, voice is off, as on iOS.
    transcription: features.transcription === true,
    voiceMaxSeconds: features.voice_max_seconds,
    webPushKey: features.web_push_key,
    admin: features.admin === true,
    providersVersion: typeof features.providers === "number" && features.providers > 0 ? features.providers : undefined,
  };
}

function applySnapshot(state: ChatState, f: Record<string, unknown>): ChatState {
  const snapshot = f as unknown as Wire.Snapshot;
  const restarted = snapshot.epoch !== state.epoch;
  const queues: Record<string, MessageQueue> = {};
  for (const queue of snapshot.queues) queues[queue.topic] = queue;
  const droppedQueues = { ...state.droppedQueues };
  if (restarted) {
    // Items the old server still held were never sent: it would have removed them.
    for (const [topic, old] of Object.entries(state.queues)) {
      if (old.items.length && !queues[topic]) droppedQueues[topic] = [...(droppedQueues[topic] ?? []), ...old.items];
    }
  }
  const groups: Record<string, ProjectGroup> = {};
  for (const value of snapshot.groups) {
    const group = parseGroup(value);
    if (group) groups[group.id] = group;
  }
  const topics: Record<string, Topic> = {};
  for (const value of snapshot.topics) {
    const topic = fromWireTopic(value);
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
    epoch: snapshot.epoch,
    seq: snapshot.seq,
    device: snapshot.device,
    ...features(snapshot.features),
    groups,
    topics,
    messages,
    rootRead: Math.max(state.rootRead, Number(snapshot.root_read) || 0),
  };
  for (const message of snapshot.messages) next = upsert(next, fromWire(message));
  return next;
}

const fetchKey = (topic: string | undefined, id: string) => `${key(topic)}\n${id}`;

/** A `progress` event: applied to the copy at its `base`, ignored when the copy has it, else held while the message is asked for. */
function applyDelta(state: ChatState, delta: Wire.ProgressDelta): [ChatState, Effect[]] {
  const k = fetchKey(delta.topic, delta.id);
  const held = state.fetching?.[k];
  if (held) return [{ ...state, fetching: { ...state.fetching, [k]: [...held, delta] } }, []];
  const message = find(state, delta.topic, delta.id);
  const rev = message?.rev ?? 0;
  if (message && rev === delta.base) return [update(state, delta.topic, delta.id, (m) => applyProgress(m, delta)), []];
  if (message && delta.rev <= rev) return [state, []];
  return [
    { ...state, fetching: { ...state.fetching, [k]: [delta] } },
    [{ type: "getMessage", ...(delta.topic ? { topic: delta.topic } : {}), id: delta.id }],
  ];
}

/** The answer to `get_message`: the copy, then the held events that build on it. */
function applyCopy(state: ChatState, copy: Wire.MessageCopy): ChatState {
  const k = fetchKey(copy.topic, copy.id);
  const held = state.fetching?.[k] ?? [];
  const fetching = { ...state.fetching };
  delete fetching[k];
  let next: ChatState = { ...state, fetching };
  if (copy.message) {
    const message = fromWire(copy.message);
    const current = find(next, copy.topic, copy.id);
    if (!current || (message.rev ?? 0) >= (current.rev ?? 0)) next = upsert(next, message);
  }
  for (const delta of held) {
    const current = find(next, delta.topic, delta.id);
    if (current && (current.rev ?? 0) === delta.base) next = update(next, delta.topic, delta.id, (m) => applyProgress(m, delta));
  }
  return next;
}

function applyEvent(state: ChatState, f: Record<string, unknown>): [ChatState, Effect[]] {
  switch (str(f.type)) {
    case "progress":
      return applyDelta(state, f as unknown as Wire.ProgressDelta);
    case "queue": {
      const queue = f as unknown as Wire.Queue;
      const queues = { ...state.queues };
      if (!queue.items.length && !queue.sending && !queue.paused) delete queues[queue.topic];
      else queues[queue.topic] = queue;
      return [{ ...state, queues }, []];
    }
    case "group": {
      const group = parseGroup(f.group);
      if (!group) return [state, []];
      return [{ ...state, groups: { ...state.groups, [group.id]: group } }, []];
    }
    case "people":
      return [{ ...state, people: parsePeople(f) }, []];
    case "shares":
      return [{ ...state, shares: parseShares(f) }, []];
    case "jobs":
      return [{ ...state, jobs: parseJobs(f) }, []];
    case "providers": {
      const providers = parseProviders(f);
      return [providers ? { ...state, providers: providers.providers } : state, []];
    }
    case "features":
      // What the server can do changed while connected, such as a person's
      // voice coming from the admin.
      if (!f.features || typeof f.features !== "object") return [state, []];
      return [{ ...state, ...features(f.features as unknown as Wire.Features) }, []];
    case "claude_login":
      return [state, [{ type: "claudeLogin" }]];
    case "machines":
      return [state, [{ type: "machines" }]];
    case "topic": {
      const topic = fromWireTopic(f.topic as unknown as Wire.Topic);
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
      const message = fromWire(f.message as unknown as Wire.Message);
      const previous = find(state, message.topic, message.id);
      const next = upsert(state, message);
      const effects: Effect[] = [];
      // A timer counts as news only once it rings.
      if (message.from === "agent" && !previous && !isBlank(message) && !message.history && !isQuiet(message.timer)) effects.push({ type: "incoming", message });
      if (bringsAlert(previous, message)) effects.push({ type: "alerted", message });
      return [next, effects];
    }
    case "messages": {
      // A revived conversation's transcript, all at once; never incoming.
      let next = state;
      for (const message of Array.isArray(f.messages) ? (f.messages as unknown as Wire.Message[]) : []) next = upsert(next, fromWire(message));
      return [next, []];
    }
    case "edit": {
      const message = fromWire(f.message as unknown as Wire.Message);
      const previous = find(state, message.topic, message.id);
      return [upsert(state, message), bringsAlert(previous, message) ? [{ type: "alerted", message }] : []];
    }
    case "buttons_cleared": {
      const messageId = id(f.id);
      if (!messageId) return [state, []];
      // A question menu that loses its buttons takes no more answers.
      return [update(state, str(f.topic), messageId, (m) => ({ ...m, buttons: [], ...(m.question ? { question: { ...m.question, resolved: true } } : {}) })), []];
    }
    case "outcome": {
      const messageId = id(f.id);
      const outcome = str(f.outcome);
      if (!messageId || (outcome !== "accepted" && outcome !== "rejected")) return [state, []];
      // A refusal's reason follows in a second `outcome`; one without it keeps what was said, and any other outcome drops it.
      const reason = outcome === "rejected" ? str(f.reason) : undefined;
      return [
        update(state, str(f.topic), messageId, ({ reason: kept, ...m }) => {
          const why = outcome === "rejected" ? (reason ?? kept) : undefined;
          return { ...m, delivery: outcome, ...(why ? { reason: why } : {}) };
        }),
        [],
      ];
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

/** An agent's alert this live message or edit brings for the first time, as when a timer rings. */
function bringsAlert(previous: Message | undefined, message: Message): boolean {
  return message.from === "agent" && !!message.alert && !message.history && !previous?.alert;
}

/** Content keys of the messages held, newest first: a snapshot leaves out
 *  transcript history the client already has. */
export function knownKeys(state: ChatState, limit = 8000): string[] {
  const all = Object.values(state.messages).flat().sort((a, b) => b.ts - a.ts);
  return all.flatMap((m) => m.same ?? []).slice(0, limit);
}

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

/** The server's content keys say when transcript history repeats a live message. */
function sameContent(a: Message, b: Message): boolean {
  return !!a.same?.some((k) => b.same?.includes(k));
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
    if (message.from === "owner") {
      const delivery = later(list[index].delivery, message.delivery);
      // An edit that leaves it refused keeps why, unless it says anew.
      const reason = delivery === "rejected" ? (message.reason ?? list[index].reason) : undefined;
      const { reason: _, ...rest } = message;
      message = { ...rest, delivery, ...(reason ? { reason } : {}) };
    }
    list[index] = message;
  } else {
    const local = message.from === "owner" && message.clientId ? list.findIndex((m) => m.clientId === message.clientId && m.from === "owner") : -1;
    if (local >= 0) {
      // A send that read as failed, as when the connection dropped before Muxscope confirmed it, reached it after all.
      const mine = list[local].delivery;
      message = { ...message, delivery: mine === "failed" ? message.delivery : later(mine, message.delivery) };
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
  outgoing: { clientId: string; topic?: string; text: string; kind: Message["kind"]; blobs: Message["blobs"]; replyTo?: string; page?: string } & Pick<Message, "marks" | "marked" | "spoken">,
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
    ...(outgoing.page ? { page: outgoing.page } : {}),
    ...(outgoing.marks?.length ? { marks: outgoing.marks, marked: outgoing.marked ?? [] } : {}),
    ...(outgoing.spoken?.length ? { spoken: outgoing.spoken } : {}),
  });
}

function confirmSent(state: ChatState, clientId: string, messageId: string): ChatState {
  for (const [k, list] of Object.entries(state.messages)) {
    const index = list.findIndex((m) => m.clientId === clientId && m.from === "owner");
    if (index < 0) continue;
    if (list.some((m) => m.id === messageId && m.clientId !== clientId)) return state;
    const copy = list.slice();
    const { error: _, refusal: __, ...m } = copy[index];
    copy[index] = { ...m, id: m.id.startsWith("local-") ? messageId : m.id, delivery: m.delivery === "failed" ? "queued" : later(m.delivery, "queued") };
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

/** The client IDs of the owner's messages still waiting for Muxscope to confirm them. */
export function unconfirmed(state: ChatState): string[] {
  return Object.values(state.messages).flatMap((list) => list.flatMap((m) => (m.from === "owner" && m.delivery === "sending" && m.clientId ? [m.clientId] : [])));
}

/** The owner's message a send placed in the chat, until Muxscope confirms it. */
export function findLocal(state: ChatState, clientId: string): Message | undefined {
  for (const list of Object.values(state.messages)) {
    const found = list.find((m) => m.clientId === clientId && m.from === "owner");
    if (found) return found;
  }
  return undefined;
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
  return (state.messages[key(topic)] ?? []).filter((m) => m.from === "agent" && !m.history && !isQuiet(m.timer) && numericId(m) > read).length;
}

/** Unread across agent chats and Master, but for muted ones; the root command chat is not shown. */
export function totalUnread(state: ChatState): number {
  return Object.values(state.topics).reduce((sum, t) => sum + (t.muted ? 0 : unread(state, t.id)), 0);
}

export function latest(state: ChatState, topic?: string): Message | undefined {
  const list = state.messages[key(topic)];
  return list?.[list.length - 1];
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
}

export interface TreeSection {
  id: string;
  title: string;
  /** Its chats in list order, each manager's members right beneath it. */
  rows: TreeRow[];
  /** The same chats in the same order, without their depth. */
  topics: Topic[];
  /** Agents started from this app whose chats have not appeared yet. */
  launches?: Launch[];
  /** The project's group: its sharer and machine. */
  group?: ProjectGroup;
  /** A container project listed with no agents yet: how its machine is. */
  status?: ProjectStatus;
}

/** A container project's machine as home shows it: being made, failed to be made, or as it runs. */
export type ProjectStatus = Wire.MachineState | "building" | "failed";

const PROJECT_JOBS: ReadonlySet<string> = new Set(["project_create", "project_remove", "machine_recreate"]);

/** Whose container projects to reread: each project job that started or ended since `before`, by its instance (undefined for one's own). */
export function changedProjectJobs(before: readonly Job[] | undefined, after: readonly Job[] | undefined): (string | undefined)[] {
  const was = new Map((before ?? []).map((j) => [j.id, j.state]));
  const ended = (after ?? []).filter((j) => PROJECT_JOBS.has(j.kind) && was.get(j.id) !== j.state);
  return [...new Set(ended.map((j) => j.instance ?? ""))].map((i) => i || undefined);
}

/**
 * Home with every project of this person's that has no agents yet: their own
 * container projects, with how each machine is, and projects shared with them.
 * They follow the projects with agents, which keep their place.
 */
export function withProjects(tree: Tree, state: ChatState, containers: readonly Wire.ContainerProject[], filter = ""): Tree {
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
  for (const project of containers) {
    const job = state.jobs?.find((j) => j.kind === "project_create" && !j.instance && j.target === project.name);
    // The job is the word on it: done is ready even while the list, a moment behind, still says absent.
    // With no create running, one never finished: it failed, or a restart cut it off and the worker finishes it.
    const status: ProjectStatus =
      job?.state === "running" ? "building" : project.state !== "absent" ? project.state : job?.state === "done" ? "running" : "failed";
    const group = Object.values(state.groups).find((g) => !g.sharedBy && g.name === project.name);
    const machine = status === "building" || status === "failed" ? undefined : { name: project.name, state: status };
    add({ id: group?.id ?? `container:${project.name}`, title: project.name, rows: [], topics: [], group: group ?? { id: `container:${project.name}`, name: project.name, ...(machine ? { machine } : {}) }, status });
  }
  return extra.length ? { ...tree, sections: [...tree.sections, ...extra] } : tree;
}

export interface Tree {
  master?: Topic;
  sections: TreeSection[];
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
  const depths = new Map<string, number>();
  const kept: TreeRow[] = [];
  for (const row of rows) {
    if (!keep(row.topic)) continue;
    const above = row.depth > 0 ? depths.get(row.topic.managedBy ?? "") : undefined;
    const depth = above === undefined ? 0 : above + 1;
    depths.set(row.topic.id, depth);
    kept.push(depth === row.depth ? row : { ...row, depth });
  }
  return kept;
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
        topics: topics.map((t) => ({ id: t.id, title: t.title, state: t.state, group: t.group, master: t.master, managedBy: t.managedBy, activity: activity(state, t), declared: !!t.declared })),
        groups: Object.values(state.groups).map((g) => [g.id, groupTitle(g)]),
        filter,
        exited,
        starting: [...starting],
        project: options.project ?? null,
      }),
    ),
  ) as { master: number | null; sections: { id: string; title: string; rows: [number, number][] }[] };
  const sections = built.sections.map((section) =>
    withRows(
      { id: section.id, title: section.title, rows: [], topics: [], ...(state.groups[section.id] ? { group: state.groups[section.id] } : {}) },
      section.rows.map(([topic, depth]) => ({ topic: shown[topic], depth })),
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

function fromKitRows(pairs: ArrayLike<number> | [number, number][], topics: Topic[]): TreeRow[] {
  if (Array.isArray(pairs) && Array.isArray(pairs[0])) return (pairs as [number, number][]).map(([topic, depth]) => ({ topic: topics[topic], depth }));
  const flat = pairs as ArrayLike<number>;
  const rows: TreeRow[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) rows.push({ topic: topics[flat[i]], depth: flat[i + 1] });
  return rows;
}

/** The rows whose names hold the query, as a project's page searches them: a manager that matches keeps its team, one that does not stays above its members that match. */
export function matchingRows(rows: readonly TreeRow[], query: string): TreeRow[] {
  if (!query.trim()) return [...rows];
  const { flat, topics } = kitRows(rows);
  return fromKitRows(kit.treeMatching(flat, topics.map((t) => t.title), query), topics);
}

/** A project page's teams: those with anyone still running or declared by a file, then those that ended, each team whole. */
export function liveAndEnded(rows: readonly TreeRow[]): { live: TreeRow[]; ended: TreeRow[] } {
  const { flat, topics } = kitRows(rows);
  const split = JSON.parse(kit.treeLiveAndEnded(flat, Uint8Array.from(topics.map((t) => (t.state !== "exited" || !!t.declared ? 1 : 0))))) as { live: [number, number][]; ended: [number, number][] };
  return { live: fromKitRows(split.live, topics), ended: fromKitRows(split.ended, topics) };
}

/** Pinned projects first in pin order, then the rest; inside each, pinned chats first in pin order, and so in each team. */
export function arrangeTree(tree: Tree, pins: { projects: string[]; chats: string[] }): Tree {
  const topics: Topic[] = [];
  const sections = tree.sections.map((section) => ({
    id: section.id,
    title: section.title,
    rows: section.rows.map((row) => [topics.push(row.topic) - 1, row.depth]),
  }));
  const arranged = JSON.parse(kit.treeArrange(JSON.stringify({ sections, ids: topics.map((t) => t.id), projects: pins.projects, chats: pins.chats }))) as { id: string; rows: [number, number][] }[];
  const byId = new Map(tree.sections.map((section) => [section.id, section]));
  return { master: tree.master, sections: arranged.map((section) => withRows(byId.get(section.id)!, fromKitRows(section.rows, topics))) };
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
  hits.sort((a, b) => b.message.ts - a.message.ts);
  return hits.slice(0, options.limit ?? 50);
}

export function displayName(state: ChatState, topic?: string): string {
  return (topic && state.topics[topic]?.title) || "Muxscope";
}

/** The chats a Simple project shows before "Show N more". */
export const SIMPLE_SHOWN = 6;

/**
 * A project's chats as Simple mode lists them: no teams, every chat on its
 * own, newest activity first, whether its agent runs or not. `shown` holds
 * every chat that works or needs the owner, then the newest others up to
 * `limit`; `hidden` the rest, for "Show N more".
 */
export function simpleChats(state: ChatState, section: TreeSection): { shown: Topic[]; hidden: Topic[] } {
  const rows = section.rows.filter((row) => !row.topic.master);
  const { flat, topics } = kitRows(rows);
  const read = JSON.parse(kit.treeSimple(flat, Float64Array.from(topics.map((t) => activity(state, t))), topics.map((t) => t.state), false)) as { chats: number[]; shown: boolean[] };
  const chats = read.chats.map((i) => topics[i]);
  return { shown: chats.filter((_, i) => read.shown[i]), hidden: chats.filter((_, i) => !read.shown[i]) };
}
