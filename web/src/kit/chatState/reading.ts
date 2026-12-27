// Read markers, loading older history, and unread counts.
import * as kit from "../rust";
import { type ChatState, call, engineReading, sectionTitle } from "./engine";
import { type Effect, olderEffect } from "./frames";

export function readMarker(state: ChatState, topic?: string): number {
  return topic ? (state.topics[topic]?.read ?? 0) : state.rootRead;
}

/** Asks for the chat's messages before the oldest held, as the owner scrolls up to it: an `older` effect when the server holds older ones and none are on their way. */
export function loadOlder(state: ChatState, topic: string | undefined): [ChatState, Effect[]] {
  const [next, report] = call(state, (e) => e.loadOlder(topic));
  const effects = report.effects.flatMap((effect) => (effect.kind === "older" ? [olderEffect(effect)] : []));
  return [next, effects];
}

/** The server holds older messages of the chat than those held. */
export function hasOlder(state: ChatState, topic: string | undefined): boolean {
  return engineReading(state)?.hasOlder(topic) ?? false;
}

/** The chat's older messages are on their way. */
export function loadingOlder(state: ChatState, topic: string | undefined): boolean {
  return engineReading(state)?.loadingOlder(topic) ?? false;
}

export function markRead(state: ChatState, topic: string | undefined, upto: number): ChatState {
  if (upto <= readMarker(state, topic)) return state;
  return call(state, (e) => e.markRead(topic, upto))[0];
}

/** How far a chat was read, as a `read` request says it: the newest live message, and the newest row of a chat of the message log. */
export interface ReadMark {
  upto?: string;
  n?: number;
  log_chat?: string;
}

/** Mark everything read and return the marker to send, if it advanced; `all`: also what this browser has yet to show of a chat of the message log. */
export function markAllRead(state: ChatState, topic?: string, all = false): [ChatState, ReadMark | undefined] {
  const [next, { upto, n, logChat }] = call(state, (e) => e.markAllRead(topic, all));
  const mark = { ...(upto ? { upto: String(upto) } : {}), ...(n ? { n, log_chat: logChat } : {}) };
  return [next, upto || n ? mark : undefined];
}

/** The marker that marks a chat read, when its newest agent message is past the current one (the engine's rule). */
export function unreadUpto(state: ChatState, topic?: string): number | undefined {
  return engineReading(state)?.unreadUpto(topic) ?? undefined;
}

/** The chats Mark as read would mark, as the engine says: of `among`, or every chat. */
export function markable(state: ChatState, among?: readonly string[]): string[] {
  return engineReading(state)?.markable(among ? [...among] : undefined) ?? [];
}

/**
 * The chats Mark as read covers, each once, as the shared kit says: each of
 * `chats` with its team at any depth, wherever its members run, and each of
 * `projects` as entering it shows it, exited and muted chats included.
 */
export function readCovers(state: ChatState, chats: readonly string[] = [], projects: readonly string[] = []): string[] {
  const names = new Set(projects);
  const ids = (state.list.sections ?? []).filter((section) => names.has(sectionTitle(state, section))).map((section) => section.id);
  // A chat no longer listed has nothing to mark.
  return kit.listReadCovers(JSON.stringify({ list: state.list, chats, projects: ids })).filter((id) => !!state.topics[id]);
}

/** What Mark all as read covers, each once, as the shared kit says: the Master, every row in list order, then any chat in no row. */
export function readAll(state: ChatState): string[] {
  return kit.listReadAll(JSON.stringify({ list: state.list, everyone: Object.keys(state.topics).sort() }));
}

/** Each state's counts, asked of its engine once. */
const unreadOf = new WeakMap<ChatState, Record<string, number>>();

/** Every chat with unread messages and how many: one call per state, however many rows read it. */
export function unreadCounts(state: ChatState): Record<string, number> {
  let counts = unreadOf.get(state);
  if (!counts) {
    const engine = engineReading(state);
    counts = engine ? (JSON.parse(engine.unreadCounts()) as Record<string, number>) : {};
    unreadOf.set(state, counts);
  }
  return counts;
}

/** The agent's live messages past the read marker, as the engine counts them; a listed chat's read from the state's counts. */
export function unread(state: ChatState, topic?: string): number {
  if (topic !== undefined && state.topics[topic]) return unreadCounts(state)[topic] ?? 0;
  return engineReading(state)?.unread(topic) ?? 0;
}

/** Unread across agent chats and Master, as the kit counts it (a muted chat counts only what needs the owner); the root command chat is not shown. */
export function totalUnread(state: ChatState): number {
  return engineReading(state)?.totalUnread() ?? 0;
}
