// The engine lifecycle, state projection, view copies, and persistence for ChatState.
import { type Fault, faultName, faultPlaces } from "../faults";
import * as kit from "../rust";
import { type Message, type ProjectGroup, type Topic, obj } from "../models";
import { groupTitle } from "../sharing";
import type * as Wire from "../wire";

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
  /** When the computer running narration is off (e.g. "Voice runs on NAME, which is off"). */
  narrationAway?: string;
  /** The server rewrites replies for listening, so it wants them whole. */
  narrationRewrite: boolean;
  /** The server transcribes voice: without it, nothing records voice notes. */
  transcription: boolean;
  /** When the computer running transcription is off. */
  transcriptionAway?: string;
  /** The most voice one send carries, in seconds, as the server last said. */
  voiceMaxSeconds?: number;
  /** The server's Web Push key (base64url), while it offers Web Push. */
  webPushKey?: string;
  /** This device's person is the admin: it manages people. */
  admin?: boolean;
  /** The server's `agents restart` takes `headless` (`true` without a terminal, `false` in one). */
  restartHeadless: boolean;
  restartLogin: boolean;
  /** The owner can make group chats. */
  groupChats: boolean;
  device?: string;
  /** Messages queued per agent chat for after the agent's turn, as the server holds them. */
  queues: Record<string, MessageQueue>;
  /** Each chat's Progress, by topic, while its agent has a plan. */
  progress: Record<string, Wire.Progress>;
  /** The chat list in the server's order (docs/app-protocol.md, Chat list), shown as given. */
  list: Wire.ChatList;
  /** The owner's pins: agents as topic IDs in the order pinned, projects by name in pin order. */
  pinned: Pinned;
}

/** The owner's pins, from the snapshot and the `pinned` event. */
export interface Pinned {
  agents: string[];
  projects: string[];
}

// MARK: The engine

/** Each state's engine; an engine changes only from the newest state it made. */
const engines = new WeakMap<ChatState, kit.ChatEngine>();
const heads = new WeakMap<kit.ChatEngine, ChatState>();

export function engineOf(state: ChatState): kit.ChatEngine {
  const engine = engines.get(state);
  if (!engine || heads.get(engine) !== state) throw new Error("A chat state changes only from the newest copy its engine made");
  return engine;
}

/** The newest state of its engine: `state` itself, unless a caller lost what came after it. */
export function newest(state: ChatState): ChatState {
  const engine = engines.get(state);
  return (engine && heads.get(engine)) ?? state;
}

/** The engine a state reads from, for the kit's readers of the chat (voice mode). */
export function engineReading(state: ChatState): kit.ChatEngine | undefined {
  return engines.get(state);
}

export function own(engine: kit.ChatEngine, state: ChatState): ChatState {
  engines.set(state, engine);
  heads.set(engine, state);
  return state;
}

export function shareEngine(from: ChatState, to: ChatState) {
  const engine = engines.get(from);
  if (engine) engines.set(to, engine);
}

interface Scalars {
  epoch: string;
  seq: number;
  rootRead: number;
  device?: string;
  personalHub: boolean;
  narration: boolean;
  narrationAway: string | null;
  narrationRewrite: boolean;
  transcription: boolean;
  transcriptionAway: string | null;
  voiceMaxSeconds?: number;
  webPushKey?: string;
  admin: boolean;
  restartHeadless: boolean;
  restartLogin: boolean;
  /** The owner can make group chats. */
  groupChats: boolean;
}

export type KitEffect =
  | { kind: "pass" | "project_files"; index: number | null }
  | { kind: "paired"; device: string; token: string }
  | { kind: "connected" | "resynced" }
  | { kind: "sent"; clientId: string; id: string }
  | { kind: "send_failed"; clientId: string; message: string; reason?: string }
  | { kind: "send_again"; topic: string; afterMs: number }
  | { kind: "incoming" | "alerted" | "get_message"; topic: string | null; id: string }
  | { kind: "older"; topic: string | null; id: string }
  | { kind: "unshared"; topic: string; project: string; by: string }
  | { kind: "tasks"; index: number | null }
  | { kind: "rejected"; code: string; message: string }
  | { kind: "toast"; text: string; warning: boolean }
  | { kind: "blob"; id: string; mime: string; data: string; fileName: string | null }
  | { kind: "request_failed"; request: string; message: string }
  | { kind: "result"; request: string; ok: boolean; message: string | null; uncertain: boolean; busy: boolean; reason: string | null; value: unknown }
  | { kind: "narration_part"; request: string; index: number; mime: string; data: string; length: number | null }
  | { kind: "push_registered" | "web_push_registered" | "web_push_unregistered" | "projects" };

type ChatReport = { key: string; gone?: true; order?: string[]; changed: Message[]; updated?: number[]; appended?: number };

/** What one engine call changed, as `crates/kit/src/wasm_chat.rs` reports it. */
export interface Report {
  effects: KitEffect[];
  scalars: Scalars;
  topics: Topic[];
  removedTopics: string[];
  groups?: ProjectGroup[];
  queues?: Record<string, MessageQueue>;
  progress?: Record<string, Wire.Progress>;
  list?: Wire.ChatList;
  pinned?: Pinned;
  chats: ChatReport[];
  failed?: string[];
  upto?: number | null;
  n?: number;
  logChat?: string;
  /** Why the report, or its use, was lost: the state was read whole instead, and without the report its effects are unknown. */
  lost?: Fault;
}

/** The engine can't be read any more: nothing goes on from its states. */
export class EngineLost extends Error {
  override name = "EngineLost";
  constructor(readonly fault: Fault) {
    super("The chat engine can't be read");
  }
}

/** The copy with what the report says changed; the same copy when nothing did, and each untouched part the same object. */
function project(state: ChatState, report: Report, chats = report.chats): ChatState {
  const s = report.scalars;
  const scalars: Partial<ChatState> = {
    epoch: s.epoch,
    seq: s.seq,
    rootRead: s.rootRead,
    device: s.device ?? undefined,
    personalHub: s.personalHub,
    narration: s.narration,
    narrationAway: s.narrationAway ?? undefined,
    narrationRewrite: s.narrationRewrite,
    transcription: s.transcription,
    transcriptionAway: s.transcriptionAway ?? undefined,
    voiceMaxSeconds: s.voiceMaxSeconds ?? undefined,
    webPushKey: s.webPushKey ?? undefined,
    admin: s.admin,
    restartHeadless: s.restartHeadless,
    restartLogin: s.restartLogin,
    groupChats: s.groupChats,
  };
  const same =
    (Object.keys(scalars) as (keyof ChatState)[]).every((k) => state[k] === scalars[k]) &&
    !report.topics.length &&
    !report.removedTopics.length &&
    !report.groups &&
    !report.queues &&
    !report.progress &&
    !report.list &&
    !report.pinned &&
    !chats.length;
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
  if (report.list) next.list = report.list;
  if (report.pinned) next.pinned = report.pinned;
  if (chats.length) {
    next.messages = { ...state.messages };
    for (const chat of chats) {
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

/** Everything the engine holds, as its newest state. */
function whole(engine: kit.ChatEngine): [ChatState, Report] {
  const report = JSON.parse(engine.everything()) as Report;
  return [own(engine, project(blank(), report)), report];
}

/**
 * Changes the engine and takes what it reports; the state returned is always its newest. A report that
 * can't be used is `lost`, and the state read whole. Throws `EngineLost` when that can't be done either.
 * `live`: a chat whose messages are as they were keeps its list, though it is to be drawn anew.
 */
export function take(state: ChatState, change: (engine: kit.ChatEngine) => string, live = false): [ChatState, Report] {
  const engine = engineOf(state);
  let step = "engine";
  let report: Report | undefined;
  try {
    const json = change(engine);
    step = "report";
    report = JSON.parse(json) as Report;
    step = "state";
    const chats = live ? report.chats.filter((c) => (c.gone ? c.key in state.messages : c.order || c.changed.length)) : report.chats;
    return [own(engine, project(state, report, chats)), report];
  } catch (error) {
    const lost = { step, error, lost: true };
    try {
      const [next, all] = whole(engine);
      return [next, { ...(report ?? all), lost }];
    } catch {
      throw new EngineLost(lost);
    }
  }
}

/** `take`, for a change made here: a lost report is said in the console. */
export function call(state: ChatState, change: (engine: kit.ChatEngine) => string): [ChatState, Report] {
  const [next, report] = take(state, change);
  if (report.lost) console.error(`Vendetta: a change's report was lost, ${faultName(report.lost)}${faultPlaces(report.lost)}`);
  return [next, report];
}

const blank = (): ChatState => ({
  epoch: "",
  seq: 0,
  groups: {},
  topics: {},
  messages: {},
  rootRead: 0,
  personalHub: false,
  narration: false,
  narrationAway: undefined,
  narrationRewrite: false,
  transcription: false,
  transcriptionAway: undefined,
  admin: false,
  restartHeadless: false,
  restartLogin: false,
  groupChats: false,
  queues: {},
  progress: {},
  list: {},
  pinned: { agents: [], projects: [] },
});

export const emptyState = (): ChatState => own(new kit.ChatEngine(), blank());

// MARK: Saving

/** The saved state's format; a state saved in another one starts over from the server. */
export const STATE_VERSION = 3;

interface Saved {
  version: number;
  meta: string;
  chats: Record<string, string>;
}

/** Each chat's saved form, while its list is the same. */
const savedChats = new WeakMap<Message[], string>();

/** The engine's metadata as saved JSON. */
export function saveMeta(state: ChatState): string {
  return engineOf(state).saveMeta();
}

/** One chat's messages as saved JSON, memoized while its `Message[]` reference is unchanged. */
export function saveChat(state: ChatState, key: string, list: Message[] | undefined = state.messages[key]): string {
  if (!list) return "[]";
  let saved = savedChats.get(list);
  if (saved === undefined) {
    saved = engineOf(state).saveChat(key);
    savedChats.set(list, saved);
  }
  return saved;
}

/** Whether every metadata field on `a` and `b` is identical by value (scalars) or reference (objects). */
export function sameMeta(a: ChatState, b: ChatState): boolean {
  return (
    a.epoch === b.epoch &&
    a.seq === b.seq &&
    a.rootRead === b.rootRead &&
    a.device === b.device &&
    a.personalHub === b.personalHub &&
    a.narration === b.narration &&
    a.narrationAway === b.narrationAway &&
    a.narrationRewrite === b.narrationRewrite &&
    a.transcription === b.transcription &&
    a.transcriptionAway === b.transcriptionAway &&
    a.voiceMaxSeconds === b.voiceMaxSeconds &&
    a.webPushKey === b.webPushKey &&
    a.admin === b.admin &&
    a.restartHeadless === b.restartHeadless &&
    a.restartLogin === b.restartLogin &&
    a.groupChats === b.groupChats &&
    a.groups === b.groups &&
    a.topics === b.topics &&
    a.queues === b.queues &&
    a.progress === b.progress &&
    a.list === b.list &&
    a.pinned === b.pinned
  );
}

/** The state as saved: the engine's own form, each chat saved again only once it changed. */
export function saveState(state: ChatState): Saved {
  const chats: Record<string, string> = {};
  for (const [k, list] of Object.entries(state.messages)) chats[k] = saveChat(state, k, list);
  return { version: STATE_VERSION, meta: saveMeta(state), chats };
}

/** Restores a saved state, or undefined when the version or metadata cannot be read. */
export function tryRestoreState(value: unknown): ChatState | undefined {
  const saved = obj(value) as Partial<Saved>;
  if (saved.version !== STATE_VERSION || typeof saved.meta !== "string") return undefined;
  const engine = new kit.ChatEngine();
  if (!engine.loadMeta(saved.meta)) return undefined;
  for (const [k, chat] of Object.entries(obj(saved.chats))) if (typeof chat === "string") engine.loadChat(k, chat);
  return whole(engine)[0];
}

export function restoreState(value: unknown): ChatState {
  return tryRestoreState(value) ?? emptyState();
}

export const key = (topic?: string | null): string => topic ?? ROOT_KEY;

/**
 * A copy for views with some parts shown otherwise (a list moved ahead of the server, chats read as
 * starting): it reads its state's engine, as the engine's own queries (unread, search) answer it, and
 * never changes it.
 */
export function viewing(state: ChatState, parts: Partial<Pick<ChatState, "list" | "topics">>): ChatState {
  const view = { ...state, ...parts };
  shareEngine(state, view);
  return view;
}

/** The state with the lists the app changes itself ahead of the server (the list, the pins) changed. */
export function withLists(state: ChatState, lists: Partial<Pick<ChatState, "list" | "pinned">>): ChatState {
  return own(engineOf(state), { ...state, ...lists });
}

/** A section's title as the web shows it: a project shared with this person names its sharer. */
export function sectionTitle(state: ChatState, section: Wire.ListSection): string {
  const group = state.groups[section.id];
  return group ? groupTitle(group) : section.title;
}
