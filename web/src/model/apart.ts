// The page at an address of its own, served by no host (`vendetta-web`, crates/web): a kept copy of
// the app opens while that server is off, and the page reaches only the hosts it is paired with.
import policyText from "../../policy.txt?raw";
import { credentials, readLocal } from "./storage";

/** Whether the page has an address of its own; `vendetta-web` says so in the page it serves. */
export const apart = globalThis.document?.documentElement?.dataset?.apart !== undefined;

/** The service worker's script, beside the page; only a page apart has it keep a copy of the app. */
export const WORKER = apart ? "./sw.js?keep" : "./sw.js";

/** A host's socket and web origins, as a policy names them; none for what is no plain host. */
export function origins(server: string): string[] {
  try {
    const { protocol, host } = new URL(server);
    if (!/^wss?:$/.test(protocol) || !host || /[*;,\s]/.test(host)) return [];
    return [`${protocol}//${host}`, `${protocol === "wss:" ? "https" : "http"}://${host}`];
  } catch {
    return [];
  }
}

/** What of the page's policy names its hosts, naming only `servers`. */
export function policyFor(servers: readonly string[]): string {
  const hosts = [...new Set(servers.flatMap(origins))].join(" ");
  const directives = policyText.trim().split(";").filter((directive) => directive.includes("{workers}"));
  return directives.map((directive) => directive.trim().replace("{workers}", hosts)).join("; ");
}

/**
 * The servers a page paired with `server` may connect to: it, and the workers it falls back to, as
 * the saved `Endpoints` have them. No list of workers the server sends: a worker's own names no address.
 */
export function serversOf(server: string, endpoints: string | null): string[] {
  const { listed = [] } = JSON.parse(endpoints ?? "{}") as { listed?: { url?: string }[] };
  return [server, ...listed.flatMap((worker) => worker.url ?? [])];
}

let allowed: Set<string> | undefined;

/**
 * The served policy lets the page reach any host; from here on it reaches the paired one and that
 * one's workers alone, so nothing that gets into the page can send its token elsewhere. A policy
 * only ever narrows: another host takes a reload. An unpaired page may reach any, to pair.
 */
export function narrow() {
  const paired = credentials.load();
  if (!apart || !paired) return;
  const servers = serversOf(paired.server, readLocal<string | null>("endpoints", null));
  const meta = document.createElement("meta");
  meta.httpEquiv = "Content-Security-Policy";
  meta.content = policyFor(servers);
  document.head.append(meta);
  allowed = new Set(servers.flatMap(origins));
}

/** Whether the page as loaded may reach `server`. */
export function reachable(server: string): boolean {
  return !allowed || origins(server).every((origin) => allowed!.has(origin));
}

/** Whether a reload lets a page paired with `paired` reach `server`: not when the browser could not save its address. */
export function reloadReaches(paired: string, server: string): boolean {
  return serversOf(paired, readLocal<string | null>("endpoints", null)).includes(server);
}

/**
 * Whether a host's app answers at `server`, by its icon: of a socket the host refused, the browser
 * tells the page only that it failed, as for a host that is off.
 */
export function answers(server: string): Promise<boolean> {
  const web = origins(server)[1];
  if (!web) return Promise.resolve(false);
  return new Promise((resolve) => {
    const icon = new Image();
    icon.onload = () => resolve(true);
    icon.onerror = () => resolve(false);
    icon.src = `${web}/icon-180.png?${Date.now()}`;
  });
}

/** Has the service worker keep a copy of the app, and look for a newer one. */
export function keepCopy() {
  if (apart) void navigator.serviceWorker?.register(WORKER, { scope: "./" }).catch((error) => console.warn("Vendetta: no copy of the app is kept", error));
}
