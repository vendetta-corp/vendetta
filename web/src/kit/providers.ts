// Providers (docs/app-protocol.md "Providers"): what a person can connect or is
// given, rendered from this data alone. Nothing here names a provider: labels,
// icons, statuses, flows, actions, and offers all come from the wire, and what
// this client does not know is skipped or shown plainly, never guessed.
import { arr, num, obj, str } from "./models";
import type * as Wire from "./wire";

export type Provider = Wire.Provider;
export type ProviderFlow = Wire.ProviderFlow;
export type ProviderOffer = Wire.ProviderOffer;
export type ProviderItem = Wire.ProviderItem;
/** A row beneath a provider (`items`): one thing it gives, with its own status and switch. */
export type ProviderEntry = Wire.ProviderEntry;

/** The fixed symbols every app draws; any other is drawn as `box`. */
export const PROVIDER_SYMBOLS = ["code", "git", "cloud", "key", "mic", "sparkles", "server", "person", "box"] as const;
export type ProviderSymbol = (typeof PROVIDER_SYMBOLS)[number];

/** Actions this client knows; others are skipped. */
export const PROVIDER_ACTIONS = ["connect", "disconnect", "cancel", "submit", "share", "unshare", "reload"] as const;
/** An item row's actions this client knows; others are skipped. */
export const ITEM_ACTIONS = ["share", "unshare", "share_all", "unshare_all"] as const;
/** The buttons a provider's row may show, in this order. */
export const BUTTON_ACTIONS = ["connect", "disconnect", "cancel"] as const;
export type ButtonAction = (typeof BUTTON_ACTIONS)[number];
const ID = /^[a-z][a-z0-9-]{0,31}$/;
/** A plugin's icon is at most 16 KiB; base64 makes that about 22,000 characters. */
const IMAGE_MAX = 22_000;
const IMAGE = /^data:image\/(png|svg\+xml)(;base64)?,/;

/** An icon to draw: one of the fixed symbols, or a small PNG or SVG data URL. */
export function parseIcon(value: unknown): Wire.ProviderIcon {
  const icon = obj(value);
  const image = str(icon.image);
  if (image && image.length <= IMAGE_MAX && IMAGE.test(image)) return { image };
  return { symbol: iconSymbol(str(icon.symbol)) };
}

export function iconSymbol(symbol: string | undefined): ProviderSymbol {
  return (PROVIDER_SYMBOLS as readonly string[]).includes(symbol ?? "") ? (symbol as ProviderSymbol) : "box";
}

function parseFlow(value: unknown): ProviderFlow | undefined {
  const f = obj(value);
  const kind = str(f.kind);
  if (!kind) return undefined;
  const text = (key: "code" | "url" | "label" | "placeholder" | "help_url") => {
    const v = str(f[key]);
    return v ? { [key]: v } : {};
  };
  const expires = num(f.expires_ms);
  return { kind, ...text("code"), ...text("url"), ...(expires !== undefined ? { expires_ms: expires } : {}), ...text("label"), ...text("placeholder"), ...text("help_url") };
}

function parseOffer(value: unknown): ProviderOffer | undefined {
  const o = obj(value);
  const kind = str(o.kind);
  if (kind === "project_source") {
    const label = str(o.label);
    return label ? { kind, label } : undefined;
  }
  if (kind === "git_host") return { kind, hosts: arr(o.hosts).flatMap((h) => (str(h) ? [str(h)!] : [])) };
  return undefined;
}

/** One provider, or nothing when it has no usable id or name. */
export function parseProvider(value: unknown): Provider | undefined {
  const p = obj(value);
  const id = str(p.id);
  const name = str(p.name);
  if (!id || !ID.test(id) || !name) return undefined;
  const s = obj(p.state);
  const flow = parseFlow(s.flow);
  const account = str(s.account);
  const detail = str(s.detail);
  const description = str(p.description);
  const actions = [...new Set(arr(p.actions).flatMap((a) => (str(a) && (PROVIDER_ACTIONS as readonly string[]).includes(str(a)!) ? [str(a)!] : [])))];
  const offers = arr(p.offers).flatMap((o) => {
    const offer = parseOffer(o);
    return offer ? [offer] : [];
  });
  const items = Array.isArray(p.items) ? parseEntries(p.items) : undefined;
  return {
    id,
    name,
    ...(description ? { description } : {}),
    icon: parseIcon(p.icon),
    // Any origin but "own" is read as given: never a button it may not mean.
    origin: str(p.origin) === "own" ? "own" : "admin",
    state: { status: str(s.status) ?? "", ...(account ? { account } : {}), ...(detail ? { detail } : {}), ...(flow ? { flow } : {}) },
    actions,
    offers,
    ...(items ? { items } : {}),
  };
}

/** A provider's rows, each id once, in the worker's order; a row with no id, title, or status is left out. */
export function parseEntries(value: unknown): ProviderEntry[] {
  const seen = new Set<string>();
  return arr(value).flatMap((item): ProviderEntry[] => {
    const i = obj(item);
    const id = str(i.id);
    const title = str(i.title);
    const status = str(i.status);
    if (!id || !title || !status || seen.has(id)) return [];
    seen.add(id);
    const subtitle = str(i.subtitle);
    const detail = str(i.detail);
    const actions = [...new Set(arr(i.actions).flatMap((a) => (str(a) && (ITEM_ACTIONS as readonly string[]).includes(str(a)!) ? [str(a)!] : [])))];
    return [{ id, title, ...(subtitle ? { subtitle } : {}), status, ...(detail ? { detail } : {}), everyone: i.everyone === true, reload: i.reload === true, actions }];
  });
}

/** What a row's status reads; one this client does not know reads as its detail. */
const ENTRY_STATUS: Record<string, string> = {
  shared: "Shared",
  off: "Off",
  unavailable: "Unavailable",
  own: "Theirs wins",
};

/** A row's status line and tone: a known status's words, or an unknown one's own detail (none without one). */
export function entryStatus(entry: ProviderEntry): { text?: string; tone: StatusTone; known: boolean } {
  const known = ENTRY_STATUS[entry.status];
  const tone: StatusTone = entry.status === "shared" ? "live" : "muted";
  if (known) return { text: entry.everyone && entry.status === "shared" ? "Shared with everyone" : known, tone, known: true };
  return { text: entry.detail, tone, known: false };
}

/** A row's switch: shown with `share`/`unshare` (or while shared with everyone), on when picked, locked while everyone has it. */
export function entrySwitch(entry: ProviderEntry): { on: boolean; locked: boolean } | undefined {
  const share = entry.actions.includes("share");
  const unshare = entry.actions.includes("unshare");
  if (!share && !unshare && !entry.everyone) return undefined;
  return { on: entry.everyone === true || unshare, locked: entry.everyone === true };
}

/** "Share with everyone": on with `unshare_all`, off with `share_all`, none with neither. */
export function entryEveryone(entry: ProviderEntry): { on: boolean } | undefined {
  if (entry.actions.includes("unshare_all")) return { on: true };
  if (entry.actions.includes("share_all")) return { on: false };
  return undefined;
}

/** Whether turning it on takes a reload to reach running conversations, as the row says. */
export const needsReload = (entry: ProviderEntry): boolean => entry.reload === true;

/** Rows grouped by `subtitle` in first-seen order, those matching `query` (title, detail, or group) only. */
export function entryGroups(entries: readonly ProviderEntry[], query = ""): { title: string; entries: ProviderEntry[] }[] {
  const q = query.trim().toLowerCase();
  const groups = new Map<string, ProviderEntry[]>();
  for (const e of entries) {
    const title = e.subtitle ?? "";
    if (q && ![e.title, e.detail ?? "", title].some((t) => t.toLowerCase().includes(q))) continue;
    groups.set(title, [...(groups.get(title) ?? []), e]);
  }
  return [...groups].map(([title, entries]) => ({ title, entries }));
}

/** Rows past this many get a search box. */
export const SEARCH_AFTER = 8;

/** What a reload's answer says, in one line: "2 reloaded · 1 reloads when idle". */
export function reloadSummary(value: unknown): string {
  const v = obj(value);
  // A share with `reload` answers per person (`reloads`); `reload` answers one.
  const answers = Array.isArray(v.reloads) ? arr(v.reloads).map(obj) : [v];
  const counts = new Map<string, number>();
  let failed = 0;
  for (const a of answers) {
    if (str(a.error)) failed += 1;
    for (const s of arr(a.sessions)) {
      const state = str(obj(s).state) ?? "unknown";
      counts.set(state, (counts.get(state) ?? 0) + 1);
    }
  }
  const words: Record<string, (n: number) => string> = {
    reloaded: (n) => `${n} reloaded`,
    pending: (n) => `${n} ${n === 1 ? "reloads" : "reload"} when idle`,
    by_hand: (n) => `${n} started by hand, told to restart`,
    uncertain: (n) => `${n} uncertain`,
    failed: (n) => `${n} failed`,
  };
  const parts = [...counts].map(([state, n]) => (words[state] ?? ((m: number) => `${m} ${state.replace(/_/g, " ")}`))(n));
  if (failed) parts.push(failed === 1 ? "1 person not reached" : `${failed} people not reached`);
  return parts.length ? parts.join(" · ") : "No running conversation needed a reload";
}

/** A list of providers, each id once, in the worker's order. */
export function parseProviderList(value: unknown): Provider[] {
  const seen = new Set<string>();
  return arr(value).flatMap((item) => {
    const p = parseProvider(item);
    if (!p || seen.has(p.id)) return [];
    seen.add(p.id);
    return [p];
  });
}

/** `list`'s value or the `providers` event. */
export function parseProviders(value: unknown): Wire.Providers | undefined {
  const v = obj(value);
  if (!Array.isArray(v.providers)) return undefined;
  return { version: num(v.version) ?? 1, providers: parseProviderList(v.providers) };
}

const KNOWN_STATUS: Record<string, string> = {
  not_connected: "Not connected",
  connecting: "Connecting",
  connected: "Connected",
  error: "Something went wrong",
  shared: "Shared with you",
  off: "Off",
  unavailable: "Unavailable",
};

/** What a provider's row says of it: its status, its account, and the provider's own words. */
export function statusLine(provider: Provider): string {
  const { status, account, detail } = provider.state;
  if (status === "connected") {
    const base = account ? `Connected as ${account}` : "Connected";
    return detail ? `${base} · ${detail}` : base;
  }
  if (status === "not_connected" || status === "connecting") return detail ? `${KNOWN_STATUS[status]} · ${detail}` : KNOWN_STATUS[status];
  // The rest say it in their own words when they have them.
  return detail ?? KNOWN_STATUS[status] ?? "Unavailable";
}

export type StatusTone = "live" | "alarm" | "muted";

export function statusTone(provider: Provider): StatusTone {
  const status = provider.state.status;
  if (status === "connected" || status === "shared") return "live";
  if (status === "error") return "alarm";
  return "muted";
}

/** A person's own provider on the admin's People screen: "Name: connected as account". */
export function ownLine(provider: Provider): string {
  const { status, account } = provider.state;
  const known = KNOWN_STATUS[status];
  if (status === "connected") return `${provider.name}: ${account ? `connected as ${account}` : "connected"}`;
  const text = known && status !== "error" ? known.toLowerCase() : provider.state.detail ?? known?.toLowerCase() ?? "unavailable";
  return `${provider.name}: ${text}`;
}

/** The buttons a provider shows now: its known actions this client has a button for; a given provider has none. */
export function buttons(provider: Provider): ButtonAction[] {
  if (provider.origin !== "own") return [];
  return BUTTON_ACTIONS.filter((a) => provider.actions.includes(a));
}

/** How to connect while `connecting`, as the iOS Kit's `ProviderFlow`. A known kind missing
 * what it needs, or a kind this client does not know, is `unknown`: "Update the app to connect this". */
export type ConnectFlow =
  | { kind: "device_code"; code: string; url: URL; expiresMs?: number }
  | { kind: "open_url"; url: URL; expiresMs?: number }
  | { kind: "secret"; label: string; placeholder?: string; helpUrl?: URL }
  | { kind: "unknown" };

export const UPDATE_NOTE = "Update the app to connect this";

/** Only web addresses are opened: a provider's data names no other scheme. */
export function webUrl(text: string | undefined): URL | undefined {
  if (!text) return undefined;
  try {
    const url = new URL(text);
    return url.protocol === "https:" || url.protocol === "http:" ? url : undefined;
  } catch {
    return undefined;
  }
}

export function connectFlow(flow: ProviderFlow): ConnectFlow {
  const url = webUrl(flow.url);
  const expires = flow.expires_ms !== undefined ? { expiresMs: flow.expires_ms } : {};
  switch (flow.kind) {
    case "device_code":
      return flow.code && url ? { kind: "device_code", code: flow.code, url, ...expires } : { kind: "unknown" };
    case "open_url":
      return url ? { kind: "open_url", url, ...expires } : { kind: "unknown" };
    case "secret": {
      const help = webUrl(flow.help_url);
      return { kind: "secret", label: flow.label || "Secret", ...(flow.placeholder ? { placeholder: flow.placeholder } : {}), ...(help ? { helpUrl: help } : {}) };
    }
    default:
      return { kind: "unknown" };
  }
}

/** The flow to walk through while connecting: only one's own provider, only while connecting. */
export function flowOf(provider: Provider): ConnectFlow | undefined {
  const flow = provider.state.flow;
  if (provider.state.status !== "connecting" || !flow || provider.origin !== "own") return undefined;
  return connectFlow(flow);
}

/** "Expires in 9 min" from now; "Expired" once past; nothing without an expiry. */
export function expiry(flow: ConnectFlow, now = Date.now()): string | undefined {
  const ms = flow.kind === "device_code" || flow.kind === "open_url" ? flow.expiresMs : undefined;
  if (ms === undefined) return undefined;
  const seconds = ms / 1000 - now / 1000;
  if (seconds <= 0) return "Expired";
  if (seconds < 60) return `Expires in ${Math.ceil(seconds)} s`;
  return `Expires in ${Math.ceil(seconds / 60)} min`;
}

/** Whether the admin's switch shows for it, and where: on when it is shared. */
export function isSwitch(provider: Provider): boolean {
  return provider.actions.includes("share") || provider.actions.includes("unshare");
}

/** One New project entry per connected provider that offers a project source. */
export function projectSources(providers: readonly Provider[]): { provider: string; label: string }[] {
  return providers.flatMap((p) => {
    if (p.origin !== "own" || p.state.status !== "connected") return [];
    const offer = p.offers.find((o) => o.kind === "project_source");
    return offer?.label ? [{ provider: p.id, label: offer.label }] : [];
  });
}

/** A project source's items: each with an id, a title, and something to clone. */
export function parseProviderItems(value: unknown): { items: ProviderItem[]; cursor?: string } {
  const v = obj(value);
  const seen = new Set<string>();
  const items = arr(v.items).flatMap((item): ProviderItem[] => {
    const i = obj(item);
    const id = str(i.id);
    const title = str(i.title);
    const clone = str(i.clone_url);
    if (!id || !title || !clone || seen.has(id)) return [];
    seen.add(id);
    const subtitle = str(i.subtitle);
    const updated = num(i.updated_ms);
    return [{ id, title, clone_url: clone, ...(subtitle ? { subtitle } : {}), ...(i.private === true ? { private: true } : {}), ...(updated !== undefined ? { updated_ms: updated } : {}) }];
  });
  const cursor = str(v.cursor);
  return { items, ...(cursor ? { cursor } : {}) };
}
