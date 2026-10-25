// Pairing links, reconnect timing, and the agents tools' results.
import { type AgentState, agentState, arr, bool, num, obj, str, topicTitle } from "./models";
import type { Tree } from "./chatState";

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
export interface ProjectSession {
  id: string;
  name: string;
  cwd: string;
  attachedClients: number;
  activity?: number;
}

export function parseProjects(value: unknown): ProjectSession[] {
  return arr(obj(value).sessions).flatMap((item) => {
    const s = obj(item);
    const sessionId = str(s.id);
    const name = str(s.tmux_session_name);
    if (!sessionId || !name) return [];
    return [{ id: sessionId, name, cwd: str(s.cwd) ?? "", attachedClients: num(s.attached_clients) ?? 0, activity: num(s.activity) }];
  });
}

/** One live or exited conversation from the TUI's activity history. */
export interface HistoryEntry {
  /** A handle valid until the server lists history again. */
  id: string;
  provider: string;
  project: string;
  title: string;
  cwd: string;
  state: AgentState;
  updatedMs: number;
  exited: boolean;
  /** Muxscope's identity for the conversation, which notification links hash. */
  conversationKey: string;
  /** The app chat of this conversation, when it has one. */
  topic?: string;
}

/** Live first, running before the rest like the TUI's history, then exited newest first. */
export function parseHistory(value: unknown): HistoryEntry[] {
  const entries = arr(obj(value).entries).flatMap((item) => {
    const e = obj(item);
    const entryId = str(e.id);
    if (!entryId) return [];
    const provider = str(e.provider) ?? "";
    const exited = bool(e.exited) ?? false;
    const raw = str(e.state) ?? "";
    // Titles come from terminal titles: drop provider markers and glyphs.
    const clean = topicTitle({ id: entryId, name: str(e.title) ?? "", state: "unknown", master: false, read: 0, createdMs: 0 });
    return [
      {
        id: entryId,
        provider,
        project: str(e.project) || str(e.tmux_session) || "",
        title: clean || (provider ? provider[0].toUpperCase() + provider.slice(1) : "Agent"),
        cwd: str(e.cwd) ?? "",
        state: exited ? "exited" : raw === "input" ? "idle" : agentState(raw),
        updatedMs: num(e.updated_ms) ?? 0,
        exited,
        conversationKey: str(e.conversation_key) ?? "",
        topic: str(e.topic),
      } satisfies HistoryEntry,
    ];
  });
  return entries.sort((a, b) => {
    if (a.exited !== b.exited) return a.exited ? 1 : -1;
    if (!a.exited && (a.state === "running") !== (b.state === "running")) return a.state === "running" ? -1 : 1;
    return b.updatedMs - a.updatedMs;
  });
}

export function historyMatches(entry: HistoryEntry, query: string): boolean {
  const q = query.trim().toLowerCase();
  return !q || entry.title.toLowerCase().includes(q) || entry.project.toLowerCase().includes(q);
}

/** What a search looks through. */
export type SearchScope = "all" | "titles" | "messages";

/** Pinned projects and chats, in the owner's order. */
export interface Pins {
  projects: string[];
  chats: string[];
}

/** Pinned projects first in pin order, then the rest; inside each, pinned chats first in pin order. */
export function arrange(tree: Tree, pins: Pins): Tree {
  const rank = (id: string, order: string[]) => {
    const index = order.indexOf(id);
    return index < 0 ? Number.MAX_SAFE_INTEGER : index;
  };
  const sections = tree.sections.map((section) => {
    const pinned = section.topics.filter((t) => pins.chats.includes(t.id)).sort((a, b) => rank(a.id, pins.chats) - rank(b.id, pins.chats));
    return { ...section, topics: [...pinned, ...section.topics.filter((t) => !pins.chats.includes(t.id))] };
  });
  const top = sections.filter((s) => pins.projects.includes(s.title)).sort((a, b) => rank(a.title, pins.projects) - rank(b.title, pins.projects));
  return { master: tree.master, sections: [...top, ...sections.filter((s) => !pins.projects.includes(s.title))] };
}

/** Projects a new agent can start in, one per name, sorted. */
export function uniqueProjects(projects: ProjectSession[]): ProjectSession[] {
  const seen = new Set<string>();
  return projects
    .filter((p) => p.name && !seen.has(p.name) && seen.add(p.name))
    .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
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
