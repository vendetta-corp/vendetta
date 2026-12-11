// Pairing links, reconnect timing, and the agents tools' results.
import { type AgentSandbox, type AgentState, type Avatar, parseSandbox } from "./models";
import * as kit from "./rust";
import type * as Wire from "./wire";
import { type SharedFrom, groupTitle, parseShared } from "./sharing";
import { type ChatState, type Tree, arrangeTree } from "./chatState";

export interface PairingLink {
  url: string;
  code: string;
}

export function normalizeCode(code: string): string {
  return code.toUpperCase().replace(/[\s-]/g, "");
}

/** Only `wss://` endpoints are accepted, except plain `ws://` on this host for development. */
export function serverUrl(text: string): string | undefined {
  let value = text.trim();
  if (!value) return undefined;
  if (!value.includes("://")) value = "wss://" + value;
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return undefined;
  }
  const local = url.hostname === "localhost" || url.hostname === "127.0.0.1";
  if (url.protocol !== "wss:" && !(url.protocol === "ws:" && local)) return undefined;
  if (!url.hostname) return undefined;
  if (url.pathname === "" || url.pathname === "/") url.pathname = "/v1";
  return url.toString();
}

/** `vendetta://pair?url=wss://…&code=…`, as printed by `vendetta app pair`. */
export function parsePairingLink(text: string): PairingLink | undefined {
  const trimmed = text.trim();
  const match = /^vendetta:\/\/pair\?(.*)$/.exec(trimmed);
  if (!match) return undefined;
  const params = new URLSearchParams(match[1]);
  return pairing(params.get("url") ?? "", params.get("code") ?? "");
}

export function pairing(server: string, code: string): PairingLink | undefined {
  const url = serverUrl(server);
  const normalized = normalizeCode(code);
  return url && normalized.length === 20 ? { url, code: normalized } : undefined;
}

/** What the owner entered by hand: a whole pairing link in the code field (it carries its
 * server), else the code with the server typed under "Another server", else with `last`. */
export function enteredPairing(code: string, server: string, last: string | undefined): PairingLink | undefined {
  const link = parsePairingLink(code);
  if (link) return link;
  if (server.trim()) return pairing(server, code);
  return last ? pairing(last, code) : undefined;
}

/** The endpoint on this page's own origin, where the messaging plugin serves the app. */
export function sameOriginServer(location: Location): string {
  return `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/v1`;
}

/** Reconnect delays with jitter, reset after a stable connection. */
export class Backoff {
  static readonly steps = [0.5, 1, 2, 4, 8, 15, 30];
  attempt = 0;
  next(jitter = 0.8 + Math.random() * 0.4): number {
    const delay = Backoff.steps[Math.min(this.attempt, Backoff.steps.length - 1)] * jitter;
    this.attempt++;
    return delay;
  }
  reset() {
    this.attempt = 0;
  }
}

/**
 * A project an agent can start in: a record (`id`), one repository wherever its
 * checkouts are, with the places an agent of it can start on, the default first;
 * `cwd` is its checkout on its default place, as lists show and search it. A
 * sandbox project the records do not list yet has only its name and folder.
 */
export interface ProjectSession {
  name: string;
  cwd: string;
  /** Its record's id, which `create` takes as `project_id` and `project_set` as `id`. */
  id?: string;
  /** The record's colour, 0 to 11. */
  color?: number;
  /** Where an agent of it starts unless another place is picked. */
  defaultPlace?: string;
  places?: Wire.ProjectPlace[];
  /** Its checkouts and worktrees, by which its chats are grouped. */
  checkouts?: Wire.ProjectCheckout[];
  /** The built-in Chats project. */
  chats?: true;
}

/** The project records `agents projects` lists: Chats among them, then most recently used first. */
export function parseProjects(value: unknown): ProjectSession[] {
  const list = (value as Partial<Wire.ProjectChoices> | undefined)?.projects;
  if (!Array.isArray(list)) return [];
  return list.map((p) => {
    const home =
      p.places.find((x) => x.place === p.default_place)?.checkout ??
      p.checkouts.find((c) => c.place === p.default_place && !c.gone)?.path ??
      p.checkouts.find((c) => !c.gone)?.path ??
      "";
    // Chats names no folder: each chat there gets its own.
    return { name: p.name, cwd: p.chats ? "" : home, id: p.id, color: p.color, defaultPlace: p.default_place, places: p.places, checkouts: p.checkouts, ...(p.chats ? { chats: true as const } : {}) };
  });
}

/** One live or exited conversation from the TUI's activity history. */
export interface HistoryEntry {
  /** A handle valid until the server lists history again. */
  id: string;
  provider: string;
  project: string;
  title: string;
  state: AgentState;
  updatedMs: number;
  exited: boolean;
  /** Vendetta's identity for the conversation, which notification links hash. */
  conversationKey: string;
  /** The app chat of this conversation, when it has one. */
  topic?: string;
  /** Muted by the owner or its manager: History lists it below the rest, and searches rank it after them. */
  muted: boolean;
  /** The owner keeps the conversation: auto-delete never removes it. */
  kept: boolean;
  /** It goes once idle for the server's `ephemeral_after_ms`. */
  ephemeral: boolean;
  /** When auto-delete will remove this stopped conversation, or an ephemeral one while it stays idle. */
  deletesMs?: number;
  /** The project sandbox the agent runs in; absent for the host's own. */
  sandbox?: AgentSandbox;
  /** Another person shares this conversation. */
  shared?: SharedFrom;
  /** Its picture, as its chat's would be: the owner's, else the one drawn for it. */
  avatar?: Avatar;
}

/** A wire picture as the apps hold it: an emoji, or an image, drawn or set; nothing for neither. */
export function parseAvatar(avatar: Wire.Avatar | undefined): Avatar | undefined {
  if (avatar?.emoji) return { emoji: avatar.emoji };
  if (avatar?.image) return avatar.generated ? { image: avatar.image, generated: true } : { image: avatar.image };
  return undefined;
}

/**
 * A read asked with an `etag`: `{etag, value}`, or `{etag, unchanged: true}`
 * when the answer held is still current.
 */
export function tagged(value: unknown): { etag?: string; unchanged: boolean; value: unknown } {
  const read = (value ?? {}) as { etag?: unknown; unchanged?: unknown; value?: unknown };
  return { etag: typeof read.etag === "string" ? read.etag : undefined, unchanged: read.unchanged === true, value: read.value };
}

/** History as the server orders it: live first, running before the rest, then by recent activity. */
export function parseHistory(value: unknown): HistoryEntry[] {
  return ((value as { entries?: Wire.HistoryEntry[] }).entries ?? []).map((entry) => {
    const sandbox = parseSandbox(entry.sandbox);
    const shared = parseShared(entry.shared);
    const avatar = parseAvatar(entry.avatar);
    return {
      id: entry.id,
      provider: entry.provider,
      project: entry.project,
      title: entry.title,
      state: entry.state,
      updatedMs: entry.updated_ms,
      exited: entry.state === "exited",
      conversationKey: entry.conversation_key,
      topic: entry.topic,
      muted: entry.muted === true,
      kept: entry.kept === true,
      ephemeral: entry.ephemeral === true,
      ...((entry.ephemeral === true || (entry.state === "exited" && !entry.kept)) && typeof entry.deletes_ms === "number" ? { deletesMs: entry.deletes_ms } : {}),
      ...(sandbox ? { sandbox } : {}),
      ...(shared ? { shared } : {}),
      ...(avatar ? { avatar } : {}),
    };
  });
}

/** How long an agent's status has gone unreported, as its chat says it: "Status stale for 3h". */
export function staleFor(staleMs: number | undefined, now = Date.now()): string | undefined {
  return staleMs === undefined ? undefined : kit.wordsStaleFor(staleMs, now);
}

/** When a limited agent's usage limit resets, as its chat says it: "Resets in 2h 10m"; nothing without a time. */
export function limitResets(resetsMs: number | undefined, now = Date.now()): string | undefined {
  return resetsMs === undefined ? undefined : kit.wordsLimitResets(BigInt(Math.trunc(resetsMs)), BigInt(Math.trunc(now))) || undefined;
}

/** Background work keeping an ended turn running, as its chat says it: "Background · 2 jobs · 12m", since the turn ended. */
export function backgroundWords(jobs: number, sinceMs: number | undefined, now = Date.now()): string {
  return kit.wordsBackground(jobs, sinceMs, now);
}

/**
 * When auto-delete removes a stopped conversation, as its row says it: in days,
 * in hours under a day, in minutes under an hour; nothing without a time.
 */
export function deletesIn(deletesMs: number | undefined, now = Date.now()): string | undefined {
  return deletesMs === undefined ? undefined : kit.wordsDeletesIn(deletesMs, now);
}

/** A conversation resumed from this app, which reads as starting until the server shows it live. */
export interface Resuming {
  /** Its conversation key, or its history handle without one. */
  key: string;
  /** Its app chat, when it has one. */
  topic?: string;
  since: number;
}

/** How long a resume reads as starting without word from the server. */
export const RESUME_WAIT = 60_000;

export function resumeKey(entry: { conversationKey: string; id: string }): string {
  return entry.conversationKey || entry.id;
}

/**
 * Resumes still waiting: none whose chat or reported conversation is no longer
 * exited, and none older than a minute. The same map when none ended.
 */
export function stillResuming(
  resuming: ReadonlyMap<string, Resuming>,
  topics: ChatState["topics"],
  reported: { key: string; state: AgentState }[] = [],
  now = Date.now(),
): ReadonlyMap<string, Resuming> {
  if (!resuming.size) return resuming;
  const live = new Set(reported.filter((r) => r.state !== "exited").map((r) => r.key));
  const kept = [...resuming].filter(([key, r]) => now - r.since < RESUME_WAIT && !live.has(key) && !(r.topic && topics[r.topic] && topics[r.topic].state !== "exited"));
  return kept.length === resuming.size ? resuming : new Map(kept);
}

/**
 * Whether a chat appeared, went, or changed state: a turn's start or end, a
 * question, an exit. History orders and dates its conversations by that
 * activity, and the app hears of it only through chat events, so a history
 * held is read again. Chats the engine left as they were are skipped.
 */
export function historyMoved(before: ChatState["topics"], after: ChatState["topics"]): boolean {
  if (before === after) return false;
  for (const [id, topic] of Object.entries(after)) {
    const was = before[id];
    if (was !== topic && was?.state !== topic.state) return true;
  }
  for (const id of Object.keys(before)) if (!(id in after)) return true;
  return false;
}

/**
 * A history entry as shown: an exited one whose chat has come back takes the
 * chat's state, and one being resumed reads as starting.
 */
export function shownEntry(entry: HistoryEntry, resuming: ReadonlyMap<string, Resuming>, topics: ChatState["topics"]): HistoryEntry {
  const chat = entry.topic ? topics[entry.topic] : undefined;
  // The chat's topic events are newer than the history read: keeping and the sandbox follow them.
  const kept = chat ? withMute(withSandbox(withKeep(entry, chat), chat), chat) : entry;
  if (!entry.exited) return kept;
  if (chat && chat.state !== "exited") return live(kept, chat.state);
  return resuming.has(resumeKey(entry)) ? live(kept, "starting") : kept;
}

function withKeep(entry: HistoryEntry, chat: { kept: boolean; ephemeral: boolean; deletesMs?: number }): HistoryEntry {
  if (entry.kept === chat.kept && entry.ephemeral === chat.ephemeral && entry.deletesMs === chat.deletesMs) return entry;
  const { deletesMs: _, ...rest } = entry;
  return { ...rest, kept: chat.kept, ephemeral: chat.ephemeral, ...(chat.deletesMs !== undefined ? { deletesMs: chat.deletesMs } : {}) };
}

/** The chat's mute, newer than the history read. */
function withMute(entry: HistoryEntry, chat: { muted?: boolean }): HistoryEntry {
  const muted = !!chat.muted;
  return entry.muted === muted ? entry : { ...entry, muted };
}

/** History's sections: the unmuted, live then exited, and the muted below them, each in the order given. */
export function historySections<T extends { exited: boolean; muted: boolean }>(entries: readonly T[]): { live: T[]; exited: T[]; muted: T[] } {
  return { live: entries.filter((e) => !e.muted && !e.exited), exited: entries.filter((e) => !e.muted && e.exited), muted: entries.filter((e) => e.muted) };
}

/** `entries` with the muted after the rest, each keeping its order, as the kit ranks searches. */
export function unmutedFirst<T extends { muted?: boolean }>(entries: readonly T[]): T[] {
  return [...kit.unmutedFirst(Uint8Array.from(entries, (e) => (e.muted ? 1 : 0)))].map((i) => entries[i]);
}

function withSandbox(entry: HistoryEntry, chat: { sandbox?: AgentSandbox }): HistoryEntry {
  if (entry.sandbox?.name === chat.sandbox?.name && entry.sandbox?.state === chat.sandbox?.state) return entry;
  const { sandbox: _, ...rest } = entry;
  return chat.sandbox ? { ...rest, sandbox: chat.sandbox } : rest;
}

/** An entry no longer exited, which auto-delete leaves alone. */
function live(entry: HistoryEntry, state: AgentState): HistoryEntry {
  const { deletesMs: _, ...rest } = entry;
  return { ...rest, state, exited: false };
}

/** The project an entry runs in, as home titles its section: a shared one with its sharer. */
export function entryProject(entry: Pick<HistoryEntry, "project" | "shared">): string {
  return groupTitle({ name: entry.project, sharedBy: entry.shared?.by });
}

export function historyMatches(entry: HistoryEntry, query: string): boolean {
  const q = query.trim().toLowerCase();
  return !q || entry.title.toLowerCase().includes(q) || entry.project.toLowerCase().includes(q);
}

/** Pinned projects and chats, in the owner's order. */
export interface Pins {
  projects: string[];
  chats: string[];
}

/**
 * Pinned projects first in pin order, then the rest; inside each, pinned chats first
 * in pin order. A team moves as one, as early as its first pinned chat, with its
 * pinned members first beneath its manager.
 */
export function arrange(tree: Tree, pins: Pins): Tree {
  return arrangeTree(tree, pins);
}

/** Stable FNV-1a hash, for avatar hues that stay the same across launches. */
export function fnv(text: string): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash;
}

export function initials(name: string): string {
  const words = name.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  const letters = words.slice(0, 2).map((w) => Array.from(w)[0].toUpperCase());
  return letters.length ? letters.join("") : "?";
}

/** A notification's name for a conversation: the first 32 hex digits of SHA-256 over its key. */
export async function conversationHash(key: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(key));
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0"))
    .join("")
    .slice(0, 32);
}
