// The servers this browser is paired with, and the one this page is on. A page at an address of its
// own (./apart.ts) keeps several, each with its own chats, drafts and unsent files; the owner chooses,
// and choosing loads the page again on that one's. A page a host serves has that host alone.
import { type UseStore, createStore } from "idb-keyval";
import type { PairingLink } from "../kit/support";
import { type ServerLink, hostOf, serverLink } from "../kit/serverLink";
import { apart } from "./apart";
import { dropLocal, hasRoom, readLocal, writeEntry, writeLocal } from "./local";

export interface StoredCredentials {
  server: string;
  token: string;
  device?: string;
}

/** One pairing. A coordinator's holds for its computers too, `used` being those chosen here. */
interface Pairing extends StoredCredentials {
  /** Names what the browser keeps of it; a computer known from its coordinator has its worker id. */
  key: string;
  /** Each as last known: one its coordinator lists no more, or without an address, is still the owner's to choose. */
  used?: Computer[];
}

/** A coordinator's computer, by its worker id. */
interface Computer {
  key: string;
  name: string;
  url: string;
}

/** A server the owner can choose: a pairing's own, or one of its coordinator's computers. */
export interface Place {
  key: string;
  name: string;
  url: string;
  /** The address a computer paired by itself gives as its own now: it may have moved from its port to a name. */
  now?: string;
  coordinator: boolean;
  /** The pairing it is reached with. */
  pairing: Pairing;
}

/** What the browser keeps for each server in IndexedDB. */
const STORES = [
  "vendetta-state",
  "vendetta-blobs",
  "vendetta-blob-index",
  "vendetta-outbox",
  "vendetta-drafts",
  "vendetta-marks",
  "vendetta-mark-files",
  "vendetta-kept-media",
  "vendetta-kept-media-index",
  "vendetta-subtitles",
] as const;

/** No server yet: the page pairs with one. */
const NEW = "new";
/** The chosen server's key, in localStorage for the next tab and in sessionStorage for this one, which another tab's choice never moves. */
const CHOSEN = "server";
/** In sessionStorage: what brought this tab to another server than the owner chose. */
const VISIT = "visit";
export type Visit = "notification" | "link";

const named = (key: string, name: string) => (key ? `${key}.${name}` : name);
const pairings = () => readLocal<Pairing[]>("servers", []);

function tabs(): Storage | undefined {
  try {
    return sessionStorage;
  } catch {
    return undefined;
  }
}

const hrefOf = (url: string) => {
  try {
    return new URL(url).href;
  } catch {
    return url;
  }
};

/** Every server the owner can choose, coordinators first, then by name. */
export function places(): Place[] {
  const paired = pairings();
  const own = new Set(paired.flatMap((pairing) => [pairing.key, hrefOf(pairing.server)]));
  const all = paired.flatMap((pairing): (Place & { rank: number })[] => {
    const saved = readLocal<string | null>(named(pairing.key, "endpoints"), null);
    const { listed = [], paired_worker } = JSON.parse(saved ?? "{}") as { listed?: { id: string; name: string; url?: string }[]; paired_worker?: string };
    const coordinator = (listed.length > 0 || !!pairing.used?.length) && !paired_worker;
    const self = listed.find((worker) => worker.id === paired_worker);
    const name = coordinator ? "Coordinator" : (self?.name ?? new URL(pairing.server).hostname);
    const now = listed.flatMap(({ id, name, url }): Computer[] => (url ? [{ key: id, name, url }] : []));
    const picked = pairing.used ?? [];
    const computers = coordinator ? [...now, ...picked.filter(({ key }) => !now.some((computer) => computer.key === key))] : [];
    // Of two coordinators, a computer is the one's that lists it now; listed by both, the one's it was chosen under.
    const rank = (key: string) => (now.some((computer) => computer.key === key) ? 2 : 0) + (picked.some((computer) => computer.key === key) ? 1 : 0);
    return [
      { key: pairing.key, name, url: pairing.server, now: self?.url, coordinator, pairing, rank: 3 },
      ...computers.filter(({ key, url }) => !own.has(key) && !own.has(hrefOf(url))).map((computer) => ({ ...computer, coordinator: false, pairing, rank: rank(computer.key) })),
    ];
  });
  const best = new Map<string, Place & { rank: number }>();
  for (const place of all) if (place.rank > (best.get(place.key)?.rank ?? -1)) best.set(place.key, place);
  return [...best.values()].map(({ rank: _, ...place }): Place => place).sort((a, b) => Number(b.coordinator) - Number(a.coordinator) || a.name.localeCompare(b.name));
}

/** The server at `host`, of those the owner can choose: by the address it is reached at, else by the one it gives as its own. */
export function placeAt(host: string): Place | undefined {
  const all = places();
  return all.find((place) => hostOf(place.url) === host) ?? all.find((place) => place.now && hostOf(place.now) === host);
}

function chosen(): string {
  const tab = tabs()?.getItem(CHOSEN);
  if (tab === NEW) return NEW;
  const keys = places().map((place) => place.key);
  return [tab, readLocal<string | null>(CHOSEN, null)].find((key) => key && keys.includes(key)) ?? keys[0] ?? NEW;
}

/**
 * The server this page is on. A link to one this browser is paired with brings the tab to it, and leaves
 * its route in the address. Any other link waits for the owner: the store asks (`serverLink`), or the
 * pairing page is filled in from it.
 */
function start(link: ServerLink | undefined): string {
  const key = chosen();
  const place = link && !link.code ? placeAt(link.host) : undefined;
  if (place) {
    if (place.key !== key) {
      remember(place);
      setTab(VISIT, "link" satisfies Visit);
    }
    history.replaceState(null, "", location.pathname + link!.hash);
  } else if (link?.code && key === NEW) history.replaceState(null, "", location.pathname + link.at);
  return place?.key ?? key;
}

const link = apart ? serverLink(location.hash) : undefined;
/** The key of the server this page is on; empty on a page a host serves. */
export const here = apart ? start(link) : "";
if (here && here !== NEW) setTab(CHOSEN, here);
/** The server a link asks this pairing page to pair with; its code is no longer in the address. */
export const linked = here === NEW ? link : undefined;

/** The server this page is on; none while it pairs, nor on a page a host serves. */
export const placeHere = () => places().find((place) => place.key === here);

/** The pairing whose token this page holds: its computer may be another coordinator's by now. */
const pairedBy = placeHere()?.pairing.key;

/** A small value kept for this page's server alone. */
export const readHere = <T>(name: string, fallback: T): T => readLocal(named(here, name), fallback);
export const writeHere = (name: string, value: unknown) => writeLocal(named(here, name), value);
export const writeEntryHere = (name: string, key: string, value: unknown) => writeEntry(named(here, name), key, value);

/** The IndexedDB store `name` of this page's server. */
export const openStore = (name: (typeof STORES)[number], table: string): UseStore => createStore(here ? `${name}.${here}` : name, table);

/** Sets a value of this tab alone; false where the browser keeps none. */
function setTab(name: string, value: string): boolean {
  try {
    tabs()!.setItem(name, value);
    return true;
  } catch {
    return false;
  }
}

/** Puts this tab on a server, and unless it only visits it, the next tabs too. */
function setChosen(key: string, visit = false) {
  const kept = setTab(CHOSEN, key);
  if (key !== NEW && !(visit && kept)) writeLocal(CHOSEN, key);
}

/** What brought this load to a server the owner did not choose, said once. */
export function visiting(): Visit | undefined {
  const visit = tabs()?.getItem(VISIT) as Visit | null | undefined;
  tabs()?.removeItem(VISIT);
  return visit ?? undefined;
}

/** Keeps a coordinator's computer as one chosen here, for when its coordinator lists it no more. */
function remember({ key, name, url, pairing: { key: through } }: Place) {
  if (key === through) return;
  const others = (pairing: Pairing) => pairing.used?.filter((computer) => computer.key !== key) ?? [];
  writeLocal("servers", pairings().map((pairing) => ({ ...pairing, used: [...others(pairing), ...(pairing.key === through ? [{ key, name, url }] : [])] })));
}

/**
 * Loads the page again on `place`, at `hash`; without one, to pair with another server, `next` when the
 * owner pressed Pair for it already. A `visit`, as for a notification's chat, is this tab's alone: only
 * the owner's own choice is kept as one.
 */
export function choose(place?: Place, { hash = "#/", visit, next }: { hash?: string; visit?: Visit; next?: PairingLink } = {}) {
  if (place) remember(place);
  setChosen(place?.key ?? NEW, !!visit);
  if (visit) setTab(VISIT, visit);
  if (next) setTab(NEXT, JSON.stringify(next));
  history.replaceState(null, "", location.pathname + hash);
  location.reload();
}

/** In sessionStorage: the server and code Pair was pressed for, until the page has loaded with a policy that names it. */
const NEXT = "pairing";

/** Loads the page again to pair with `target`; false where this tab can't keep it. */
export function pairNext(target: PairingLink): boolean {
  if (!setTab(NEXT, JSON.stringify(target))) return false;
  location.reload();
  return true;
}

/** What this page was loaded to pair with; `take` forgets it, as a code is spent once. */
export function nextPairing(take = false): PairingLink | undefined {
  const saved = tabs()?.getItem(NEXT);
  if (take) tabs()?.removeItem(NEXT);
  return saved ? (JSON.parse(saved) as PairingLink) : undefined;
}

/** The servers this page may reach: those it is paired with, and the one it pairs with. None are named while it holds no token. */
export function reach(): string[] | undefined {
  const all = places().map((place) => place.url);
  const next = here === NEW ? nextPairing()?.url : undefined;
  return all.length ? [...all, ...(next ? [next] : [])] : undefined;
}

/** The server to go back to from pairing with another: the one last chosen. */
export function lastPlace(): Place | undefined {
  const all = places();
  return all.find((place) => place.key === readLocal(CHOSEN, null)) ?? all[0];
}

/** The server whose pushes this browser takes, one at a time as its subscription is for one server's key. */
export const pushPlace = (): Place | undefined => places().find((place) => place.key === readLocal<unknown>("webPush", false));

/** The server that pushes for this page's: its coordinator, whichever of its computers the page is on. */
export const pushesFor = (): Place | undefined => places().find((place) => place.key === pairedBy);

/** Whether this browser takes the pushes of this page's server, or of its coordinator. */
export const pushesOn = (): boolean => (apart ? !!placeHere() && pushPlace()?.key === pushesFor()?.key : readLocal<unknown>("webPush", false) === true);

/** Whether this page is on the server the pushes come from: elsewhere the same ids name other chats. */
export const pushesFromHere = (): boolean => !apart || pushPlace()?.key === here;

export const credentials = {
  load(): StoredCredentials | null {
    if (!apart) return readLocal<StoredCredentials | null>("credentials", null);
    const place = placeHere();
    return place ? { server: place.url, token: place.pairing.token, device: place.pairing.device } : null;
  },
  /** Whether this browser has room for one more pairing. */
  room: () => !apart || hasRoom(),
  /** Keeps a new pairing, and chooses it. One with a server known here goes on with what was kept of it. */
  save(value: StoredCredentials) {
    if (!apart) return writeLocal("credentials", value);
    const key = places().find((place) => hrefOf(place.url) === hrefOf(value.server))?.key ?? placeAt(hostOf(value.server) ?? "")?.key ?? crypto.randomUUID();
    const used = pairings().find((pairing) => pairing.key === key)?.used;
    writeLocal("servers", [...pairings().filter((pairing) => pairing.key !== key), { key, ...value, ...(used ? { used } : {}) }]);
    setChosen(key);
  },
  /** Ends this page's pairing, and forgets all that was kept with it. */
  clear() {
    if (!apart) return writeLocal("credentials", null);
    dropLocal(named(NEW, ""));
    tabs()?.removeItem(NEXT);
    const pairing = pairings().find((pairing) => pairing.key === pairedBy);
    if (!pairing) return;
    const left = pairings().filter((other) => other.key !== pairing.key);
    writeLocal("servers", left);
    const still = new Set(places().map((place) => place.key));
    for (const key of new Set([pairing.key, here, ...(pairing.used ?? []).map(({ key }) => key)])) {
      // Another pairing reaches it too; but this page forgets its own.
      if (key !== here && still.has(key)) continue;
      dropLocal(named(key, ""));
      // This page's own are open, and emptied as it unpairs.
      if (key !== here) for (const store of STORES) globalThis.indexedDB?.deleteDatabase(`${store}.${key}`);
    }
    tabs()?.removeItem(CHOSEN);
  },
};
