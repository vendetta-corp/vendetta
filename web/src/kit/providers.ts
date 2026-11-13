// Providers (docs/app-protocol.md "Providers"): what a person can connect or is
// given, rendered from this data alone. Nothing here names a provider: labels,
// icons, statuses, flows, actions, and offers all come from the wire, and what
// this client does not know is skipped or shown plainly, never guessed.
import * as kit from "./rust";
import { arr, num, obj, str } from "./models";
import type * as Wire from "./wire";

export type Provider = Wire.Provider;
export type ProviderFlow = Wire.ProviderFlow;
export type ProviderOffer = Wire.ProviderOffer;
export type ProviderItem = Wire.ProviderItem;
/** A row beneath a provider (`items`): one thing it gives, with its own status and switch. */
export type ProviderEntry = Wire.ProviderEntry;

/** The fixed symbols every app draws; any other is drawn as `box`. */
export const PROVIDER_SYMBOLS = ["code", "git", "cloud", "key", "mic", "sparkles", "server", "person", "crown", "box"] as const;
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

/** A row's status line and tone: a known status's words, or an unknown one's own detail ("Unavailable" without one). */
export function entryStatus(entry: ProviderEntry): { text?: string; tone: StatusTone; known: boolean } {
  const known = kit.providerEntryStatus(entry.status);
  const tone: StatusTone = entry.status === "shared" ? "live" : "muted";
  return known !== undefined ? { text: known, tone, known: true } : { text: kit.providerEntryDetail(entry.status, entry.detail ?? undefined), tone, known: false };
}

/** A row's switch: shown with `share`/`unshare` (or while shared with everyone), on when picked, locked while everyone has it. */
export function entrySwitch(entry: ProviderEntry): { on: boolean; locked: boolean } | undefined {
  const on = kit.providerEntrySwitch(entry.actions, entry.everyone === true);
  return on === undefined ? undefined : { on, locked: entry.everyone === true };
}

/** "Share with everyone": on with `unshare_all`, off with `share_all`, none with neither. */
export function entryEveryone(entry: ProviderEntry): { on: boolean } | undefined {
  const on = kit.providerEntryEveryone(entry.actions);
  return on === undefined ? undefined : { on };
}

/** Whether turning it on takes a reload to reach running conversations, as the row says. */
export const needsReload = (entry: ProviderEntry): boolean => entry.reload === true;

/** Rows grouped by `subtitle` in first-seen order, those matching `query` (title, detail, or group, ignoring case and diacritics) only. */
export function entryGroups(entries: readonly ProviderEntry[], query = ""): { title: string; entries: ProviderEntry[] }[] {
  const of = kit.providerEntryGroups(entries.map((e) => e.title), entries.map((e) => e.subtitle ?? ""), entries.map((e) => e.detail ?? ""), query);
  const groups: { title: string; entries: ProviderEntry[] }[] = [];
  entries.forEach((entry, i) => {
    if (of[i] < 0) return;
    (groups[of[i]] ??= { title: entry.subtitle ?? "", entries: [] }).entries.push(entry);
  });
  return groups;
}

/** Rows past this many get a search box. */
export const SEARCH_AFTER = 8;

/** What a reload's answer says, in one line: "2 reloaded · 1 reloads when idle". */
export function reloadSummary(value: unknown): string {
  const v = obj(value);
  // A share with `reload` answers per person (`reloads`); `reload` answers one.
  const answers = Array.isArray(v.reloads) ? arr(v.reloads).map(obj) : [v];
  return kit.providerReloadSummary(answers.flatMap((a) => arr(a.sessions).map((s) => str(obj(s).state) ?? "")));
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

/** What a provider's row says of it: its status, its account, and the provider's own words. */
export function statusLine(provider: Provider): string {
  const { status, account, detail } = provider.state;
  return kit.providerStatusLine(status, account ?? undefined, detail ?? undefined);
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
  const { status, account, detail } = provider.state;
  return kit.providerPersonLine(provider.name, status, account ?? undefined, detail ?? undefined);
}

/** The buttons beside a provider: connect, disconnect, and cancel, a flow shown carrying its own Cancel; the admin's have none. */
export function buttons(provider: Provider): ButtonAction[] {
  return kit.providerButtons(provider.origin, provider.actions, flowOf(provider) !== undefined) as ButtonAction[];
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
  const [kind, code, url, label, placeholder, help] = kit.providerFlow(flow.kind, flow.code ?? undefined, flow.url ?? undefined, flow.label ?? undefined, flow.placeholder ?? undefined, flow.help_url ?? undefined);
  const expires = flow.expires_ms != null ? { expiresMs: flow.expires_ms } : {};
  const link = webUrl(url);
  const helpUrl = webUrl(help);
  switch (kind) {
    case "device_code":
      return link ? { kind, code, url: link, ...expires } : { kind: "unknown" };
    case "open_url":
      return link ? { kind, url: link, ...expires } : { kind: "unknown" };
    case "secret":
      return { kind, label, ...(placeholder ? { placeholder } : {}), ...(helpUrl ? { helpUrl } : {}) };
    default:
      return { kind: "unknown" };
  }
}

/** The flow to walk through while connecting. */
export function flowOf(provider: Provider): ConnectFlow | undefined {
  const flow = provider.state.flow;
  if (provider.state.status !== "connecting" || !flow) return undefined;
  return connectFlow(flow);
}

/** "Expires in 9 min" from now; "Expired" once past; nothing without an expiry. */
export function expiry(flow: ConnectFlow, now = Date.now()): string | undefined {
  const ms = flow.kind === "device_code" || flow.kind === "open_url" ? flow.expiresMs : undefined;
  return kit.providerExpiry(ms, now);
}

/** Whether the admin's switch shows for it, and where: on when it is shared. */
export function isSwitch(provider: Provider): boolean {
  return kit.providerSwitchOn(provider.actions, provider.state.status) !== undefined;
}

/** One New project entry per connected provider that offers a project source: its label, else the provider's name. */
export function projectSources(providers: readonly Provider[]): { provider: string; label: string }[] {
  return providers.flatMap((p) => {
    const label = kit.providerProjectSource(p.state.status, p.name, p.offers.map((o) => o.kind), p.offers.map((o) => o.label ?? ""));
    return label === undefined ? [] : [{ provider: p.id, label }];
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
