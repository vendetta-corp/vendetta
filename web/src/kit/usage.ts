// What an agent's own records say about it: the model, how much of the context
// window the conversation fills, the session's tokens, and the plan's limits.
// The server reads them; the client only formats.
import { arr, bool, num, obj, str } from "./models";
import { knownHarnesses } from "./harnesses";
import * as kit from "./rust";
import type { AgentLogin } from "./wire";

export interface AgentModel {
  id: string;
  name: string;
  /** Who serves the model, when the harness serves several. */
  provider?: string;
  /** That vendor as people write it. */
  providerName?: string;
  effort?: string;
  detail?: string;
}

export interface ContextUse {
  used: number;
  window?: number;
}

export interface SessionUsage {
  input: number;
  /** Reasoning included. */
  output: number;
  cacheRead: number;
  cacheWrite: number;
  /** The part of `output` spent reasoning, when recorded. */
  reasoning?: number;
  costUsd?: number;
  responses: number;
}

export interface UsageLimit {
  name: string;
  /** The model or feature it applies to, when not to all use. */
  scope?: string;
  usedPercent: number;
  windowMinutes?: number;
  resetsAtMs?: number;
  asOfMs?: number;
}

export interface Credits {
  balance?: string;
  unlimited: boolean;
}

export interface AgentInfo {
  provider: string;
  /** Vendetta reads this provider's records. */
  supported: boolean;
  /** When the newest record read was written. */
  asOfMs?: number;
  model?: AgentModel;
  context?: ContextUse;
  session?: SessionUsage;
  limits: UsageLimit[];
  plan?: string;
  credits?: Credits;
  /** Where its running agent takes each login it uses. */
  logins?: AgentLogin[];
}

const count = (value: unknown): number | undefined => {
  const n = num(value);
  return n !== undefined && n >= 0 ? n : undefined;
};
const text = (value: unknown): string | undefined => str(value)?.trim() || undefined;
const instant = (value: unknown): number | undefined => {
  const n = num(value);
  return n !== undefined && n > 0 ? n : undefined;
};

function parseModel(value: unknown): AgentModel | undefined {
  const m = obj(value);
  const id = text(m.id);
  const name = text(m.name);
  if (!id && !name) return undefined;
  return {
    id: id ?? "",
    name: name ?? "",
    provider: text(m.provider),
    providerName: text(m.provider_name),
    effort: text(m.effort),
    detail: text(m.detail),
  };
}

function parseContext(value: unknown): ContextUse | undefined {
  const c = obj(value);
  const used = count(c.used);
  if (used === undefined) return undefined;
  const window = count(c.window);
  return { used, window: window ? window : undefined };
}

function parseSession(value: unknown): SessionUsage | undefined {
  const s = obj(value);
  if (!Object.keys(s).length) return undefined;
  return {
    input: count(s.input) ?? 0,
    output: count(s.output) ?? 0,
    cacheRead: count(s.cache_read) ?? 0,
    cacheWrite: count(s.cache_write) ?? 0,
    reasoning: count(s.reasoning),
    costUsd: count(s.cost_usd),
    responses: count(s.responses) ?? 0,
  };
}

function parseLimit(value: unknown): UsageLimit | undefined {
  const l = obj(value);
  const name = text(l.name);
  const used = num(l.used_percent);
  if (!name || used === undefined) return undefined;
  return { name, scope: text(l.scope), usedPercent: used, windowMinutes: count(l.window_minutes), resetsAtMs: instant(l.resets_at_ms), asOfMs: instant(l.as_of_ms) };
}

function parseCredits(value: unknown): Credits | undefined {
  const c = obj(value);
  const unlimited = bool(c.unlimited) === true;
  const balance = text(c.balance) ?? (num(c.balance) !== undefined ? String(num(c.balance)) : undefined);
  if (!unlimited && !balance) return undefined;
  return { balance, unlimited };
}

/** The `info` reply; anything without a provider is not one. */
export function parseAgentInfo(value: unknown): AgentInfo | undefined {
  const v = obj(value);
  const provider = text(v.provider);
  if (!provider) return undefined;
  return {
    provider,
    supported: bool(v.supported) !== false,
    asOfMs: instant(v.as_of_ms),
    model: parseModel(v.model),
    context: parseContext(v.context),
    session: parseSession(v.session),
    limits: arr(v.limits).flatMap((l) => parseLimit(l) ?? []),
    plan: text(v.plan),
    credits: parseCredits(v.credits),
    ...(parseLogins(v.logins) ?? {}),
  };
}

/** A running agent's logins, keeping only well-formed ones. */
function parseLogins(value: unknown): { logins: AgentLogin[] } | undefined {
  const logins = arr(value).flatMap((entry): AgentLogin[] => {
    const l = obj(entry);
    const provider = str(l.provider);
    const source = str(l.source);
    if ((provider !== "claude" && provider !== "codex" && provider !== "google") || (source !== "own" && source !== "coordinator")) return [];
    return [{ provider, source }];
  });
  return logins.length ? { logins } : undefined;
}

// MARK: Formatting

const SCALES: [number, string][] = [
  [1e9, "B"],
  [1e6, "M"],
  [1e3, "k"],
];

/** A token count, briefly: 340, 12.3k, 713k, 4.5M. Never rounds up past what was used. */
export function tokens(n: number): string {
  const whole = Math.max(0, Math.floor(n));
  for (const [scale, unit] of SCALES) {
    if (whole < scale) continue;
    // Tenths below 100 of a unit, whole units above; integer arithmetic keeps 2.3M from reading 2.2M.
    const tenths = Math.floor((whole * 10) / scale);
    if (tenths >= 1000) return `${Math.floor(whole / scale)}${unit}`;
    return `${Math.floor(tenths / 10)}${tenths % 10 ? `.${tenths % 10}` : ""}${unit}`;
  }
  return String(whole);
}

/** Whole percent of `used` in `window`. */
export function percentOf(used: number, window: number): number {
  return window > 0 ? Math.round((used / window) * 100) : 0;
}

export type Fill = "low" | "mid" | "high";

/** How full a gauge reads: under 60% low, under 85% mid, else high. */
export function fill(percent: number): Fill {
  return percent < 60 ? "low" : percent < 85 ? "mid" : "high";
}

/** The context gauge's line: "713k of 1M tokens · 71%", or what is known of it. */
export function contextLine(context?: ContextUse): string {
  if (!context) return "Not recorded";
  if (!context.window) return `${tokens(context.used)} tokens in context`;
  return `${tokens(context.used)} of ${tokens(context.window)} tokens · ${percentOf(context.used, context.window)}%`;
}

/** When a limit's window starts over: "resets in 2h 14m", or "resets now" once it has. */
export function resetsIn(atMs: number, now = Date.now()): string {
  const left = kit.wordsCountdown(atMs, now);
  return left === "now" ? "resets now" : `resets in ${left}`;
}

/** How long ago something was recorded: "just now", "5 min ago", "3 hours ago", "2 days ago". */
export function recordedAgo(atMs: number, now = Date.now()): string {
  const minutes = Math.floor(Math.max(0, now - atMs) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return hours === 1 ? "1 hour ago" : `${hours} hours ago`;
  const days = Math.floor(hours / 24);
  return days === 1 ? "1 day ago" : `${days} days ago`;
}

/** When the client read the figures it shows, to the second: "14:32:05". */
export function readTime(atMs: number, zone?: string): string {
  return new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23", timeZone: zone }).format(atMs);
}

/** A plan as a product name: "max 20x" reads "Max 20x", "pro" reads "Pro". */
export function planName(plan: string): string {
  return kit.wordsPlanName(plan);
}

/** A harness's declared name; an id no harness has as itself. */
export function providerName(provider: string): string {
  return kit.wordsProviderName(knownHarnesses(), provider.trim());
}

/** Who serves the model, as the harness names its vendor; else the
 * declared name of the harness whose usage it is. */
export function modelProvider(info: AgentInfo): string {
  return info.model?.providerName ?? providerName(info.provider);
}

/** A limit in a few letters, by its window: "5h", "wk", "day". */
export function shortLimit(limit: UsageLimit): string {
  const minutes = limit.windowMinutes;
  if (!minutes) return limit.name;
  if (minutes === 10_080) return "wk";
  if (minutes === 1440) return "day";
  if (minutes < 60) return `${minutes}m`;
  if (minutes < 1440) return `${Math.round(minutes / 60)}h`;
  return `${Math.round(minutes / 1440)}d`;
}

/** A limit's label: "Weekly · Opus". */
export function limitLabel(limit: UsageLimit): string {
  return limit.scope ? `${limit.name} · ${limit.scope}` : limit.name;
}

/** Dollars: "$1.23", and "<$0.01" for less than a cent that is not nothing. */
export function dollars(usd: number): string {
  if (usd > 0 && usd < 0.005) return "<$0.01";
  return new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).format(usd);
}

/** A whole count with grouping: 3,848. */
export function whole(n: number): string {
  return new Intl.NumberFormat("en-US").format(Math.round(n));
}
