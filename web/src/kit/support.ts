// Pairing links, reconnect timing, and the agents tools' results.
import { arr, bool, num, obj, str } from "./models";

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
  id: string;
  provider: string;
  project: string;
  tab: string;
  title: string;
  cwd: string;
  state: string;
  activity?: string;
  detail: string;
  updatedMs: number;
  exited: boolean;
  resumed: boolean;
  sessionId: string;
  conversationKey?: string;
  /** The app chat of this conversation, when it has one. */
  topic?: string;
}

export function parseHistory(value: unknown): HistoryEntry[] {
  return arr(obj(value).entries).flatMap((item) => {
    const e = obj(item);
    const entryId = str(e.id);
    if (!entryId) return [];
    return [
      {
        id: entryId,
        provider: str(e.provider) ?? "",
        project: str(e.project) ?? str(e.tmux_session) ?? "",
        tab: str(e.tab) ?? "",
        title: str(e.title) ?? "",
        cwd: str(e.cwd) ?? "",
        state: str(e.state) ?? "unknown",
        activity: str(e.activity),
        detail: str(e.detail) ?? "",
        updatedMs: num(e.updated_ms) ?? 0,
        exited: bool(e.exited) ?? false,
        resumed: bool(e.resumed) ?? false,
        sessionId: str(e.session_id) ?? "",
        conversationKey: str(e.conversation_key),
        topic: str(e.topic),
      },
    ];
  });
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
