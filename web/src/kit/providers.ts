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

/** The fixed symbols every app draws; any other is drawn as `box`. */
export const PROVIDER_SYMBOLS = ["code", "git", "cloud", "key", "mic", "sparkles", "server", "person", "box"] as const;
export type ProviderSymbol = (typeof PROVIDER_SYMBOLS)[number];

/** Actions this client knows; others are skipped. */
export const PROVIDER_ACTIONS = ["connect", "disconnect", "cancel", "submit", "share", "unshare"] as const;
/** The buttons a provider's row may show, in this order. */
export const BUTTON_ACTIONS = ["connect", "disconnect", "cancel"] as const;
export type ButtonAction = (typeof BUTTON_ACTIONS)[number];
/** Flow kinds this client can walk through. */
export const FLOW_KINDS = ["device_code", "open_url", "secret"] as const;
/** Offer kinds this client knows; others are skipped. */
export const OFFER_KINDS = ["project_source", "git_host"] as const;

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

/** The flow to walk through while connecting; `unknown` for a kind this client cannot show. */
export function flowOf(provider: Provider): { kind: (typeof FLOW_KINDS)[number] | "unknown"; flow: ProviderFlow } | undefined {
  const flow = provider.state.flow;
  if (provider.state.status !== "connecting" || !flow || provider.origin !== "own") return undefined;
  return { kind: (FLOW_KINDS as readonly string[]).includes(flow.kind) ? (flow.kind as (typeof FLOW_KINDS)[number]) : "unknown", flow };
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

/** Time left on a code, as "m:ss"; "Expired" once it is gone. */
export function remaining(expiresMs: number, now = Date.now()): string {
  const left = Math.ceil((expiresMs - now) / 1000);
  if (left <= 0) return "Expired";
  const minutes = Math.floor(left / 60);
  const seconds = left % 60;
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}
