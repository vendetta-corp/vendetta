// The servers this browser is paired with, and the one this page is on, each with its own chats, drafts
// and unsent files; the owner chooses, and choosing loads the page again on that one's.
import { type UseStore, createStore } from "idb-keyval";
import type { PairingLink } from "../kit/support";
import { type ServerLink, hostOf, serverLink } from "../kit/serverLink";
import { dropLocal, hasRoom, localNames, readLocal, writeEntry, writeLocal } from "./local";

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

/** What is kept of one server is named by its key and a dot, which the names of what is kept for all of them never have. */
const named = (key: string, name: string) => `${key}.${name}`;
const pairings = () => readLocal<Pairing[]>("servers", []);

function tabs(): Storage | undefined {
  try {
    return sessionStorage;
  } catch {
    return undefined;
  }
}

/** What the browser knows of a pairing's computers; a coordinator's are the owner's to choose too. */
function fleetOf(pairing: Pairing) {
  const saved = readLocal<string | null>(named(pairing.key, "endpoints"), null);
  const { listed = [], paired_worker } = JSON.parse(saved ?? "{}") as { listed?: { id: string; name: string; url?: string }[]; paired_worker?: string };
  return { listed, self: paired_worker, coordinator: (listed.length > 0 || !!pairing.used?.length) && !paired_worker };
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
    const { listed, self, coordinator } = fleetOf(pairing);
    const name = coordinator ? "Coordinator" : (listed.find((worker) => worker.id === self)?.name ?? new URL(pairing.server).hostname);
    const now = listed.flatMap(({ id, name, url }): Computer[] => (url ? [{ key: id, name, url }] : []));
    const picked = pairing.used ?? [];
    const computers = coordinator ? [...now, ...picked.filter(({ key }) => !now.some((computer) => computer.key === key))] : [];
    // Of two coordinators, a computer is the one's that lists it now; listed by both, the one's it was chosen under.
    const rank = (key: string) => (now.some((computer) => computer.key === key) ? 2 : 0) + (picked.some((computer) => computer.key === key) ? 1 : 0);
    return [
      { key: pairing.key, name, url: pairing.server, coordinator, pairing, rank: 3 },
      ...computers.filter(({ key, url }) => !own.has(key) && !own.has(hrefOf(url))).map((computer) => ({ ...computer, coordinator: false, pairing, rank: rank(computer.key) })),
    ];
  });
  const best = new Map<string, Place & { rank: number }>();
  for (const place of all) if (place.rank > (best.get(place.key)?.rank ?? -1)) best.set(place.key, place);
  return [...best.values()].map(({ rank: _, ...place }): Place => place).sort((a, b) => Number(b.coordinator) - Number(a.coordinator) || a.name.localeCompare(b.name));
}

/** The server reached at `host`, of those the owner can choose. */
export function placeAt(host: string): Place | undefined {
  return places().find((place) => hostOf(place.url) === host);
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

const link = serverLink(globalThis.location?.hash ?? "");
/** The key of the server this page is on. */
export const here = start(link);
if (here !== NEW) setTab(CHOSEN, here);
/** The server a link asks this pairing page to pair with; its code is no longer in the address. */
export const linked = here === NEW ? link : undefined;

/** The server this page is on; none while it pairs. */
export const placeHere = () => places().find((place) => place.key === here);

/** The pairing whose token this page holds: its computer may be another coordinator's by now. */
const pairedBy = placeHere()?.pairing.key;

/** Whether this page's pairing ended: it keeps nothing more of its server. */
let ended = false;

/** A small value kept for this page's server alone. */
export const readHere = <T>(name: string, fallback: T): T => readLocal(named(here, name), fallback);
export const writeHere = (name: string, value: unknown) => {
  if (!ended) writeLocal(named(here, name), value);
};
/** The names of this server's values that start with `start`. */
export const namesHere = (start: string): string[] => localNames(named(here, start)).map((name) => name.slice(named(here, "").length));
export const writeEntryHere = (name: string, key: string, value: unknown) => {
  if (!ended) writeEntry(named(here, name), key, value);
};

/** The IndexedDB store `name` of this page's server. */
export const openStore = (name: (typeof STORES)[number], table: string): UseStore => createStore(`${name}.${here}`, table);

/** Forgets, by their key, the stores of a server no page is on. */
const deleteStores = (key: string) => STORES.forEach((store) => globalThis.indexedDB?.deleteDatabase(`${store}.${key}`));

/** Forgets what is kept of servers this browser is no longer paired with, as when a tab closed while it unpaired. */
function sweep() {
  // Read after the names it is held against, as another tab may just have paired.
  const paired = (): Set<string> | undefined => {
    const all = readLocal<Pairing[] | null>("servers", null);
    // Without a list to go by, nothing is known to be over.
    if (!Array.isArray(all)) return undefined;
    // Every computer a pairing has, even one `places` lists under another key.
    return new Set([NEW, ...all.flatMap((pairing) => {
      const { listed, coordinator } = fleetOf(pairing);
      return [pairing.key, ...(pairing.used ?? []).map(({ key }) => key), ...(coordinator ? listed.map(({ id }) => id) : [])];
    })]);
  };
  const names = localNames("").filter((name) => name.includes("."));
  const keys = paired();
  if (!keys) return;
  const over = new Set(names.map((name) => name.slice(0, name.indexOf("."))).filter((key) => !keys.has(key)));
  for (const key of over) {
    dropLocal(named(key, ""));
    // This page's own are open: one opened after its deletion is asked for would wait for the page's end.
    if (key !== here) deleteStores(key);
  }
  // Those of which nothing else is left, where the browser lists them.
  void globalThis.indexedDB?.databases?.().then((kept) => {
    const keys = paired()?.add(here);
    if (!keys) return;
    const ours = kept.map(({ name = "" }) => name).filter((name) => STORES.some((store) => name.startsWith(`${store}.`)));
    for (const key of new Set(ours.map((name) => name.slice(name.indexOf(".") + 1)))) if (!keys.has(key)) deleteStores(key);
  }).catch(() => {});
}
{
  // A coordinator's computer this page is on without having been chosen is the owner's to go back to as well.
  const place = placeHere();
  if (place && !pairings().some((pairing) => pairing.used?.some(({ key }) => key === here))) remember(place);
}
sweep();

/** This page's pairing ended in another tab: nothing more is kept here, and what was goes. */
export function endHere() {
  ended = true;
  sweep();
}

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
export const pushesOn = (): boolean => !!placeHere() && pushPlace()?.key === pushesFor()?.key;

/** Whether this page is on the server the pushes come from: elsewhere the same ids name other chats. */
export const pushesFromHere = (): boolean => pushPlace()?.key === here;

export const credentials = {
  load(): StoredCredentials | null {
    const place = placeHere();
    return place ? { server: place.url, token: place.pairing.token, device: place.pairing.device } : null;
  },
  /** Whether this browser has room for one more pairing. */
  room: hasRoom,
  /** Keeps a new pairing, and chooses it. One with a server known here goes on with what was kept of it. */
  save(value: StoredCredentials) {
    const key = places().find((place) => hrefOf(place.url) === hrefOf(value.server))?.key ?? placeAt(hostOf(value.server) ?? "")?.key ?? crypto.randomUUID();
    const used = pairings().find((pairing) => pairing.key === key)?.used;
    writeLocal("servers", [...pairings().filter((pairing) => pairing.key !== key), { key, ...value, ...(used ? { used } : {}) }]);
    setChosen(key);
  },
  /** Ends this page's pairing, and forgets all that was kept with it. */
  clear() {
    // First, which also makes room for the list of those left.
    ended = true;
    dropLocal(named(here, ""));
    dropLocal(named(NEW, ""));
    tabs()?.removeItem(NEXT);
    const pairing = pairings().find((pairing) => pairing.key === pairedBy);
    if (!pairing) return;
    writeLocal("servers", pairings().filter((other) => other.key !== pairing.key));
    // What another pairing reaches too stays the owner's to choose, under that one now.
    const were = [pairing.key, ...(pairing.used ?? []).map(({ key }) => key)];
    for (const place of places()) if (were.includes(place.key)) remember(place);
    sweep();
    tabs()?.removeItem(CHOSEN);
  },
};
