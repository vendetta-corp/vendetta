// Providers: what a person can connect or is given, drawn from a plugin page's
// `provider` node (docs/dev/plugin-ui-providers.md), and the admin's view of
// a person's providers in `instances`. Nothing here names a provider: labels,
// icons, statuses, flows, and actions all come from the data, and what this
// client does not know is skipped or shown plainly, never guessed.
import * as kit from "./rust";
import { arr, num, obj, str } from "./models";
import type * as Wire from "./wire";

/** A provider as `instances` lists it for a person: the admin's switches and their own status lines. */
export type Provider = Wire.Provider;
export type ProviderFlow = Wire.ProviderFlow;
export type ProviderItem = Wire.ProviderItem;

/** The fixed symbols every app draws; any other is drawn as `box`. */
export const PROVIDER_SYMBOLS = ["code", "git", "cloud", "key", "mic", "sparkles", "server", "person", "crown", "box"] as const;
export type ProviderSymbol = (typeof PROVIDER_SYMBOLS)[number];

/** Actions an `instances` provider may carry that this client knows; others are skipped. */
const INSTANCE_ACTIONS = ["share", "unshare"] as const;
/** A `provider` node's actions this client knows; others are skipped. */
export const NODE_ACTIONS = ["connect", "disconnect", "cancel", "submit"] as const;
export type NodeAction = (typeof NODE_ACTIONS)[number];
/** The buttons a provider's row may show, in this order. */
export type ButtonAction = "connect" | "disconnect" | "cancel";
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

function parseState(value: unknown): Wire.ProviderState {
  const s = obj(value);
  const flow = parseFlow(s.flow);
  const account = str(s.account);
  const detail = str(s.detail);
  return { status: str(s.status) ?? "", ...(account ? { account } : {}), ...(detail ? { detail } : {}), ...(flow ? { flow } : {}) };
}

/** One provider of `instances`, or nothing when it has no usable id or name. */
export function parseProvider(value: unknown): Provider | undefined {
  const p = obj(value);
  const id = str(p.id);
  const name = str(p.name);
  if (!id || !ID.test(id) || !name) return undefined;
  const description = str(p.description);
  const actions = [...new Set(arr(p.actions).flatMap((a) => (str(a) && (INSTANCE_ACTIONS as readonly string[]).includes(str(a)!) ? [str(a)!] : [])))];
  return {
    id,
    name,
    ...(description ? { description } : {}),
    icon: parseIcon(p.icon),
    // Any origin but "own" is read as given: never a button it may not mean.
    origin: str(p.origin) === "own" ? "own" : "admin",
    state: parseState(p.state),
    actions,
    ...(str(p.confirm_off) ? { confirm_off: str(p.confirm_off) } : {}),
  };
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

// MARK: The `provider` element

/** A read-only row beneath a provider (`items`), opened on its own screen. */
export interface ProviderRow {
  id: string;
  title: string;
  subtitle?: string;
  status: string;
  detail?: string;
}

/** A `provider` node as Connections draws it; `item` is the action's index in the node's `actions`. */
export interface ProviderNode {
  name: string;
  description?: string;
  icon: Wire.ProviderIcon;
  origin: "own" | "admin";
  state: Wire.ProviderState;
  actions: { id: NodeAction; item: number }[];
  items?: ProviderRow[];
}

/** A page's `provider` node, or nothing when it has no name. */
export function parseProviderNode(value: unknown): ProviderNode | undefined {
  const p = obj(value);
  const name = str(p.name);
  if (!name) return undefined;
  const description = str(p.description);
  const seen = new Set<string>();
  const actions = arr(p.actions).flatMap((a, item): ProviderNode["actions"] => {
    const id = str(obj(a).id);
    if (!id || !(NODE_ACTIONS as readonly string[]).includes(id) || seen.has(id) || !obj(a).on) return [];
    seen.add(id);
    return [{ id: id as NodeAction, item }];
  });
  const items = Array.isArray(p.items) ? parseRows(p.items) : undefined;
  return {
    name,
    ...(description ? { description } : {}),
    icon: parseIcon(p.icon),
    origin: str(p.origin) === "own" ? "own" : "admin",
    state: parseState(p.state),
    actions,
    ...(items ? { items } : {}),
  };
}

/** A provider's rows, each id once, in the plugin's order; a row with no id, title, or status is left out. */
export function parseRows(value: unknown): ProviderRow[] {
  const seen = new Set<string>();
  return arr(value).flatMap((item): ProviderRow[] => {
    const i = obj(item);
    const id = str(i.id);
    const title = str(i.title);
    const status = str(i.status);
    if (!id || !title || !status || seen.has(id)) return [];
    seen.add(id);
    const subtitle = str(i.subtitle);
    const detail = str(i.detail);
    return [{ id, title, ...(subtitle ? { subtitle } : {}), status, ...(detail ? { detail } : {}) }];
  });
}

/** A row's status line and tone: a known status's words, or an unknown one's own detail ("Unavailable" without one). */
export function entryStatus(entry: Pick<ProviderRow, "status" | "detail">): { text?: string; tone: StatusTone; known: boolean } {
  const known = kit.providerEntryStatus(entry.status);
  const tone: StatusTone = entry.status === "shared" ? "live" : "muted";
  return known !== undefined ? { text: known, tone, known: true } : { text: kit.providerEntryDetail(entry.status, entry.detail ?? undefined), tone, known: false };
}

/** Rows grouped by `subtitle` in first-seen order, those matching `query` (title, detail, or group, ignoring case and diacritics) only. */
export function entryGroups<T extends ProviderRow>(entries: readonly T[], query = ""): { title: string; entries: T[] }[] {
  const of = kit.providerEntryGroups(entries.map((e) => e.title), entries.map((e) => e.subtitle ?? ""), entries.map((e) => e.detail ?? ""), query);
  const groups: { title: string; entries: T[] }[] = [];
  entries.forEach((entry, i) => {
    if (of[i] < 0) return;
    (groups[of[i]] ??= { title: entry.subtitle ?? "", entries: [] }).entries.push(entry);
  });
  return groups;
}

/** Rows past this many get a search box. */
export const SEARCH_AFTER = 8;

/** What a provider's row says of it: its status, its account, and the provider's own words. */
export function statusLine(provider: { state: Wire.ProviderState }): string {
  const { status, account, detail } = provider.state;
  return kit.providerStatusLine(status, account ?? undefined, detail ?? undefined);
}

export type StatusTone = "live" | "alarm" | "muted";

export function statusTone(provider: { state: Wire.ProviderState }): StatusTone {
  const status = provider.state.status;
  if (status === "connected" || status === "shared") return "live";
  if (status === "error") return "alarm";
  return "muted";
}

/** A person's own provider on the admin's People screen: "Name: connected as account". */
export function ownLine(provider: Pick<Provider, "name" | "state">): string {
  const { status, account, detail } = provider.state;
  return kit.providerPersonLine(provider.name, status, account ?? undefined, detail ?? undefined);
}

/** The buttons beside a provider: connect, disconnect, and cancel, a flow shown carrying its own Cancel; the admin's have none. */
export function buttons(provider: ProviderNode): ButtonAction[] {
  return kit.providerButtons(
    provider.origin,
    provider.actions.map((a) => a.id),
    flowOf(provider) !== undefined,
  ) as ButtonAction[];
}

/** How to connect while `connecting`, as the iOS Kit's `ProviderFlow`. A known kind missing
 * what it needs, or a kind this client does not know, is `unknown`: "Update the app to connect this". */
export type ConnectFlow =
  | { kind: "device_code"; code: string; url: URL; expiresMs?: number }
  | { kind: "open_url"; url: URL; expiresMs?: number }
  | { kind: "secret"; label: string; placeholder?: string; helpUrl?: URL }
  | { kind: "unknown" };


const LOOPBACK = /^(localhost|127(\.\d{1,3}){3}|\[::1\])$/i;

/** Only https addresses, or http on this computer, are opened: a plugin's data names no other. */
export function flowUrl(text: string | undefined): URL | undefined {
  if (!text) return undefined;
  try {
    const url = new URL(text);
    return url.protocol === "https:" || (url.protocol === "http:" && LOOPBACK.test(url.hostname)) ? url : undefined;
  } catch {
    return undefined;
  }
}

export function connectFlow(flow: ProviderFlow): ConnectFlow {
  const [kind, code, url, label, placeholder, help] = kit.providerFlow(flow.kind, flow.code ?? undefined, flow.url ?? undefined, flow.label ?? undefined, flow.placeholder ?? undefined, flow.help_url ?? undefined);
  const expires = flow.expires_ms != null ? { expiresMs: flow.expires_ms } : {};
  const link = flowUrl(url);
  const helpUrl = flowUrl(help);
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
export function flowOf(provider: { state: Wire.ProviderState }): ConnectFlow | undefined {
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

/** A `new_project` source's answer: its items, each with an id, a title, and something to clone, and where to go on. */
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
