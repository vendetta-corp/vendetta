// Pairing links, reconnect timing, and the agents tools' results.
import { type AgentMachine, type AgentState, arr, obj, parseMachine, str } from "./models";
import type * as Wire from "./wire";
import { type SharedFrom, parseShared } from "./sharing";
import { type ChatState, type Tree, type TreeRow, subtrees, withRows } from "./chatState";

export interface PairingLink {
  url: string;
  code: string;
}

export function normalizeCode(code: string): string {
  return code.toUpperCase().replace(/[\s-]/g, "");
}

/** Only `wss://` endpoints are accepted, except plain `ws://` on this machine for development. */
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

/** `muxscope://pair?url=wss://…&code=…`, as printed by `muxscope-messaging app pair`. */
export function parsePairingLink(text: string): PairingLink | undefined {
  const trimmed = text.trim();
  const match = /^muxscope:\/\/pair\?(.*)$/.exec(trimmed);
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

/** A real tmux project session an agent can start in. */
export type ProjectSession = Wire.Project;

/** Projects a new agent can start in, one per name, most recently used first, as the server lists them. */
export function parseProjects(value: unknown): ProjectSession[] {
  return (value as { sessions?: Wire.Project[] }).sessions ?? [];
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
  /** Muxscope's identity for the conversation, which notification links hash. */
  conversationKey: string;
  /** The app chat of this conversation, when it has one. */
  topic?: string;
  /** The owner keeps the conversation: auto-delete never removes it. */
  kept: boolean;
  /** When auto-delete will remove this stopped conversation; only while it would. */
  deletesMs?: number;
  /** The project machine the agent runs in; absent for the computer's own. */
  machine?: AgentMachine;
  /** Another person shares this conversation. */
  shared?: SharedFrom;
}

/** History as the server orders it: live first, running before the rest, then by recent activity. */
export function parseHistory(value: unknown): HistoryEntry[] {
  return ((value as { entries?: Wire.HistoryEntry[] }).entries ?? []).map((entry) => {
    const machine = parseMachine(entry.machine);
    const shared = parseShared(entry.shared);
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
      kept: entry.kept === true,
      ...(entry.state === "exited" && !entry.kept && typeof entry.deletes_ms === "number" ? { deletesMs: entry.deletes_ms } : {}),
      ...(machine ? { machine } : {}),
      ...(shared ? { shared } : {}),
    };
  });
}

/**
 * When auto-delete removes a stopped conversation, as its row says it: in days,
 * in hours under a day, in minutes under an hour; nothing without a time.
 */
export function deletesIn(deletesMs: number | undefined, now = Date.now()): string | undefined {
  if (deletesMs === undefined) return undefined;
  const minutes = Math.floor((deletesMs - now) / 60_000);
  if (minutes < 1) return "Deletes soon";
  if (minutes < 60) return `Deletes in ${minutes}m`;
  if (minutes < 1440) return `Deletes in ${Math.floor(minutes / 60)}h`;
  return `Deletes in ${Math.floor(minutes / 1440)}d`;
}

/** What deleting an exited conversation removes; `plan` goes back unchanged once the owner confirms. */
export interface DeletionPlan {
  plan: string;
  title: string;
  /** Each Telegram topic, Discord channel, and app chat it deletes. */
  topics: { platform: string; name: string }[];
}

/** A plan whose topics cannot all be read is no plan: unknown is not none. */
export function parseDeletionPlan(value: unknown): DeletionPlan | undefined {
  const fields = obj(value);
  const plan = str(fields.plan);
  if (!plan || !Array.isArray(fields.topics)) return undefined;
  const topics = arr(fields.topics).map((topic) => ({ platform: str(obj(topic).platform), name: str(obj(topic).name) }));
  if (topics.some((t) => t.platform === undefined || t.name === undefined)) return undefined;
  return { plan, title: str(fields.title) ?? "", topics: topics as DeletionPlan["topics"] };
}

const PLACES: Record<string, string> = { telegram: "Telegram topic", discord: "Discord channel", app: "App chat" };

/** What a deletion removes, as its confirmation lists it. */
export function deletionTargets(plan: DeletionPlan): string[] {
  if (!plan.topics.length) return ["No chats or topics"];
  return plan.topics.map((t) => `${PLACES[t.platform] ?? t.platform} “${t.name}”`);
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
 * A history entry as shown: an exited one whose chat has come back takes the
 * chat's state, and one being resumed reads as starting.
 */
export function shownEntry(entry: HistoryEntry, resuming: ReadonlyMap<string, Resuming>, topics: ChatState["topics"]): HistoryEntry {
  const chat = entry.topic ? topics[entry.topic] : undefined;
  // The chat's topic events are newer than the history read: keeping and the machine follow them.
  const kept = chat ? withMachine(withKeep(entry, chat), chat) : entry;
  if (!entry.exited) return kept;
  if (chat && chat.state !== "exited") return live(kept, chat.state);
  return resuming.has(resumeKey(entry)) ? live(kept, "starting") : kept;
}

function withKeep(entry: HistoryEntry, chat: { kept: boolean; deletesMs?: number }): HistoryEntry {
  if (entry.kept === chat.kept && entry.deletesMs === chat.deletesMs) return entry;
  const { deletesMs: _, ...rest } = entry;
  return { ...rest, kept: chat.kept, ...(chat.deletesMs !== undefined ? { deletesMs: chat.deletesMs } : {}) };
}

function withMachine(entry: HistoryEntry, chat: { machine?: AgentMachine }): HistoryEntry {
  if (entry.machine?.name === chat.machine?.name && entry.machine?.state === chat.machine?.state) return entry;
  const { machine: _, ...rest } = entry;
  return chat.machine ? { ...rest, machine: chat.machine } : rest;
}

/** An entry no longer exited, which auto-delete leaves alone. */
function live(entry: HistoryEntry, state: AgentState): HistoryEntry {
  const { deletesMs: _, ...rest } = entry;
  return { ...rest, state, exited: false };
}

/** An agent started from this app whose chat has not appeared yet. */
export interface Launch {
  id: string;
  project: string;
  provider?: string;
  since: number;
  /** The chats there were when it started; a new one in its project is its own. */
  known: string[];
  /** A manager, which Muxscope answers for only once it has its brief. */
  manager?: true;
  /** When it stops showing without its chat, if not two minutes after `since`. */
  until?: number;
  /** The chat on screen when it started ("" for the root chat), if one was. */
  from?: string;
  /** The owner has opened another chat since: its own chat no longer opens once it appears. */
  moved?: true;
}

/** How long a started agent shows without its chat. */
export const LAUNCH_WAIT = 120_000;

/** A launch and the chat that turned out to be its own. */
export interface Claim {
  launch: Launch;
  topic: string;
}

/**
 * Launches still waiting for their chats, and those whose chats appeared: each
 * new chat in a project ends the oldest launch there, and two minutes (or a
 * launch's own `until`) end any. The same `pending` list when none ended.
 */
export function claimLaunches(launches: Launch[], state: Pick<ChatState, "groups" | "topics">, now = Date.now()): { pending: Launch[]; claims: Claim[] } {
  if (!launches.length) return { pending: launches, claims: [] };
  const claims: Claim[] = [];
  const kept: Launch[] = [];
  for (const launch of [...launches].sort((a, b) => a.since - b.since)) {
    if (now >= (launch.until ?? launch.since + LAUNCH_WAIT)) continue;
    const chat = Object.values(state.topics).find(
      (t) => !t.master && t.group && state.groups[t.group]?.name === launch.project && !launch.known.includes(t.id) && !claims.some((c) => c.topic === t.id),
    );
    if (chat) claims.push({ launch, topic: chat.id });
    else kept.push(launch);
  }
  if (kept.length === launches.length) return { pending: launches, claims };
  const claimed = claims.map((c) => c.topic);
  return { pending: kept.map((launch) => (claimed.length ? { ...launch, known: [...launch.known, ...claimed] } : launch)), claims };
}

/** Launches still waiting for their chats; see `claimLaunches`. */
export function pendingLaunches(launches: Launch[], state: Pick<ChatState, "groups" | "topics">, now = Date.now()): Launch[] {
  return claimLaunches(launches, state, now).pending;
}

/**
 * The chat to open once launches are claimed: the newest started from here
 * whose owner has not opened another chat since.
 */
export function launchedChat(claims: Claim[]): string | undefined {
  return claims.filter((c) => !c.launch.moved).sort((a, b) => b.launch.since - a.launch.since)[0]?.topic;
}

/**
 * Launches as the owner opens a chat (`chat`: a topic, "" for the root chat, or
 * undefined for a screen that is no chat): any other chat than the one a launch
 * started from means the owner moved on. The same list when none changed.
 */
export function launchesSeeing(launches: Launch[], chat: string | undefined): Launch[] {
  if (chat === undefined || !launches.some((l) => !l.moved && l.from !== chat)) return launches;
  return launches.map((l) => (l.moved || l.from === chat ? l : { ...l, moved: true }));
}

/** The tree with each launch in its project's section; a project without a section gets one, first. */
export function withLaunches(tree: Tree, launches: Launch[]): Tree {
  if (!launches.length) return tree;
  const of = (project: string) => launches.filter((l) => l.project === project);
  const sections = tree.sections.map((section) => (of(section.title).length ? { ...section, launches: of(section.title) } : section));
  const fresh = [...new Set(launches.map((l) => l.project))].filter((project) => !tree.sections.some((s) => s.title === project));
  return { ...tree, sections: [...fresh.map((project) => ({ id: `launch:${project}`, title: project, rows: [], topics: [], launches: of(project) })), ...sections] };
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
  const rank = (id: string, order: string[]) => {
    const index = order.indexOf(id);
    return index < 0 ? Number.MAX_SAFE_INTEGER : index;
  };
  /** Stable: unpinned ones keep their order. */
  const pinnedFirst = <T>(list: T[], at: (item: T) => number) => list.map((item, index) => ({ item, index, at: at(item) })).sort((a, b) => a.at - b.at || a.index - b.index).map((x) => x.item);
  /** Blocks of rows, each a row with its team, pinned first by their earliest pinned chat; each team ordered the same way within. */
  const order = (rows: TreeRow[]): TreeRow[] => {
    const blocks = subtrees(rows).map(([lead, ...members]) => [lead, ...order(members)]);
    return pinnedFirst(blocks, (block) => Math.min(...block.map((row) => rank(row.topic.id, pins.chats)))).flat();
  };
  const sections = tree.sections.map((section) => withRows(section, order(section.rows)));
  const top = sections.filter((s) => pins.projects.includes(s.title)).sort((a, b) => rank(a.title, pins.projects) - rank(b.title, pins.projects));
  return { master: tree.master, sections: [...top, ...sections.filter((s) => !pins.projects.includes(s.title))] };
}

export const LAUNCHABLE_PROVIDERS = ["claude", "codex", "omp", "opencode"];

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
