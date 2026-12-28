// Project records, as `agents projects` lists them (docs/app-protocol.md, Agents): Chats, then
// each project new agents start in, most recently used first, with the places an agent of
// it can start on. acme-art.shop starts on gpu-rig by default, which clones it first;
// kernel-notes' default, mac-mini, cannot reach its remote; every project's mac-mini refuses.
// `/checkouts` puts two of vendetta's chats in its worktree, as the plugin's `checkout` says;
// `/auto-places` offers Auto; `/chats-places` gives Chats another worker's place, vm, and one that refuses; `/fleet-places`
// gives every other project the fleet's workers, mac (macOS, no checkout, so a start clones it
// there first) and edge, enrolled but not linked now, and its own sandbox, not made yet.
// `/runs` offers a new run in each, and in vendetta the one going.
import type { J } from "./base";
import { colorList, setColor } from "./colors";
import { RUN, RUN_KIND, makesRuns, relayed } from "./fleet";

interface Place {
  place: string;
  kind?: "host" | "sandbox" | "run";
  on?: string;
  os: string;
  tags: string[];
  checkout?: string;
  clonable: boolean;
  refused?: string;
  reason?: string;
}

interface Record_ {
  id: string;
  name: string;
  default_place: string;
  /** The owner set `default_place`. */
  pinned?: boolean;
  chats: boolean;
  places: Place[];
  checkouts: { place: string; path: string; name: string; gone: boolean }[];
}

const base = (path: string) => path.split("/").pop() ?? path;
const gpu: Place = { place: "gpu-rig", os: "linux", tags: ["gpu", "big"], clonable: true };
const mac: Place = { place: "mac-mini", os: "macos", tags: [], clonable: false, refused: "project_unreachable", reason: "forge.example does not answer from mac-mini" };

/** vendetta's worktree, where `/checkouts` puts some of its chats. */
export const WORKTREE = { place: "host", path: "/home/me/projects/vendetta-wt/places", name: "places", branch: "places" };
/** Its chats in the worktree once `/checkouts` is on. */
const IN_WORKTREE = new Set(["t1", "t3"]);

let records: Record_[] = [];
let worktreeChats = false;
/** Branches chats work on in worktrees of their own, by chat: the demo world's. */
let branches: Record<string, string> = {};

/** The records `projects` lists, each project's folder its checkout on this host. */
export function resetProjects(projects: { name: string; cwd: string; sandbox?: boolean }[]) {
  worktreeChats = false;
  auto = false;
  records = [
    { id: "chats", name: "Chats", default_place: "host", chats: true, places: [{ place: "host", os: "linux", tags: [], checkout: "/home/me/.local/share/vendetta/chats", clonable: false }], checkouts: [] },
    ...projects.map((p) => {
      const host: Place = { place: "host", os: "linux", tags: [], checkout: p.cwd, clonable: false };
      const record: Record_ = {
        id: `git:https://forge.example/me/${p.name}`,
        name: p.name,
        default_place: "host",
        chats: false,
        places: [host, gpu, mac],
        checkouts: [{ place: "host", path: p.cwd, name: base(p.cwd), gone: false }],
      };
      // A sandbox project starts in its sandbox, its checkout there.
      if (p.sandbox) Object.assign(record, { default_place: p.name, places: [{ place: p.name, kind: "sandbox", os: "linux", tags: [], checkout: p.cwd, clonable: false }], checkouts: [{ place: p.name, path: p.cwd, name: base(p.cwd), gone: false }] });
      if (p.name === "vendetta") record.checkouts.push({ place: WORKTREE.place, path: WORKTREE.path, name: WORKTREE.name, gone: false });
      if (p.name === "acme-art.shop") Object.assign(record, { default_place: "gpu-rig", places: [gpu, host, mac] });
      if (p.name === "kernel-notes") Object.assign(record, { default_place: "mac-mini", places: [mac, host, gpu] });
      return record;
    }),
  ];
}

/** `/chats-places`: Chats also lists another worker's, vm, and one that refuses, as a coordinator's fleet does. */
export function fleetChats() {
  const chats = records.find((r) => r.chats)!;
  chats.places.push({ place: "vm", os: "linux", tags: [], clonable: false }, { place: "mac-mini", os: "macos", tags: [], clonable: false, refused: "place_unknown", reason: "mac-mini is not linked" });
}

/** `/fleet-places`: every project but Chats also lists the fleet's other workers, as a worker linked to a coordinator does. */
export function fleetWorkers() {
  for (const record of records.filter((r) => !r.chats)) {
    record.places.push(
      { place: "mac", kind: "host", os: "macos", tags: [], clonable: true },
      { place: "edge", kind: "host", os: "linux", tags: [], clonable: false, refused: "worker_unreachable", reason: "Not linked to the coordinator now" },
      { place: record.name.replace(/\./g, "-"), kind: "sandbox", os: "linux", tags: [], clonable: true },
    );
  }
}

/** The place no computer is named, as a coordinator's worker offers it. */
const AUTO: Place = { place: "auto", kind: "host", os: "", tags: [], clonable: true };
let auto = false;

/** `/auto-places`: the coordinator picks the computer, always gpu-rig here, or vm for a chat, unless the owner set one. */
export function autoPlaces() {
  auto = true;
}

/** `/runs`: every project but Chats offers a new run, which `peak-coach` cannot start for `reason`; vendetta lists the one going. */
export function offerRuns(reason: string) {
  for (const record of records.filter((r) => !r.chats)) {
    if (record.name === "vendetta") record.places.push({ place: RUN.name, kind: "host", os: "linux", tags: [], checkout: "/home/runner/work/vendetta/vendetta", clonable: false });
    record.places.push({ place: RUN_KIND.kind, kind: "run", os: "", tags: [], ...(record.name === "peak-coach" ? { clonable: false, reason } : { clonable: true }) });
  }
}

/** `/checkouts`: some of vendetta's chats work in its worktree. */
export function setWorktreeChats(on: boolean) {
  worktreeChats = on;
}

/** Each of these chats works on its branch, in a worktree of its own. */
export function setBranches(next: Record<string, string>) {
  branches = next;
}

/** `agents projects`' answer; `empty`, a fresh Vendetta with only Chats. */
export function projectChoices(empty: boolean): J {
  const shown = empty ? records.slice(0, 1) : records;
  const colors = new Map(colorList(shown.map((r) => r.name)).filter((c) => !c.person).map((c) => [c.project, c.color]));
  const own = relayed();
  const named = <P extends { place: string; kind?: string; on?: string }>(p: P): P => (!own ? p : p.place === "host" ? { ...p, place: own } : p.kind === "sandbox" ? { ...p, on: p.on ?? own } : p.kind === "run" ? { ...p, place: `${own}/${p.place}`, on: own } : p);
  return {
    projects: shown.map((r) => {
      const { places, checkouts, default_place, ...rest } = structuredClone(r);
      return { ...rest, ...(auto ? { auto: AUTO } : {}), default_place: named({ place: default_place }).place, places: places.map(named), checkouts: checkouts.map(named), color: colors.get(r.name) ?? 0, agents: 0 };
    }),
    ...(makesRuns() ? { runs: [RUN_KIND] } : {}),
  };
}

export const recordById = (id: unknown) => records.find((r) => r.id === id);
export const recordNamed = (name: string) => records.find((r) => r.name === name);

/** A place as the records keep it: a coordinator's app names its own worker's by that worker. */
const ownPlace = (place: string) => (place === relayed() ? "host" : place.replace(new RegExp(`^${relayed()}/(?=${RUN_KIND.kind}(-|$))`), ""));

/** Where `create` with `project_id` starts, or why it cannot. */
export function placeFor(record: Record_, place: unknown): { place?: Place; /** The new run's name, where one is typed. */ run?: string; refusal?: string } {
  const named = place === AUTO.place && auto ? (record.chats ? "vm" : gpu.place) : typeof place === "string" ? ownPlace(place) : record.default_place;
  const listed = record.places.find((p) => p.place === named);
  const found = listed ?? record.places.find((p) => p.kind === "run" && named.startsWith(`${p.place}-`));
  if (!found) return { refusal: `place_unknown: no place is named ${named}` };
  if (found.refused) return { refusal: found.reason ?? found.refused };
  if (found.kind === "run" && !found.clonable) return { refusal: found.reason };
  return { place: found, ...(found !== listed ? { run: named } : {}) };
}

/** Where a start on `place` says it goes, as the server names it: nowhere for this computer's own. */
export function startsAt(place: Place): { place: string } | undefined {
  if (place.place === "host") return undefined;
  const on = place.on ?? relayed();
  return { place: place.kind === "sandbox" && on ? `${on}/${place.place}` : place.place };
}

/** `project_set`: each field given, as the worker checks it; the old name when it was renamed. */
export function projectSet(args: J): { error?: string; renamed?: { from: string; to: string } } {
  const record = recordById(args.id);
  if (!record) return { error: "project_unknown: no project has that id" };
  const from = record.name;
  if (typeof args.name === "string") {
    if (records.some((r) => r.name === args.name && r !== record)) return { error: `A project is already named ${args.name}` };
    record.name = args.name;
  }
  if (args.default_place === AUTO.place) record.pinned = false;
  else if (typeof args.default_place === "string") {
    args = { ...args, default_place: ownPlace(args.default_place) };
    const at = record.places.findIndex((p) => p.place === args.default_place);
    if (at < 0) return { error: `place_unknown: no place is named ${args.default_place}` };
    // The default leads the places.
    record.places.unshift(...record.places.splice(at, 1));
    record.default_place = args.default_place;
    record.pinned = true;
  }
  if (record.name !== from) {
    const kept = colorList([from]).find((c) => c.project === from && !c.person)?.color;
    if (kept !== undefined) setColor(record.name, kept);
  }
  if (Number.isInteger(args.color)) setColor(record.name, args.color);
  return record.name === from ? {} : { renamed: { from, to: record.name } };
}

/** A group as the plugin sends it: its record's id, for one of one's own. */
export function withProjectId(group: J): J {
  const record = group.shared_by ? undefined : recordNamed(group.name);
  return record ? { ...group, project_id: record.id } : group;
}

/** A chat's checkout, as the plugin gives it: its project's folder on main, or a worktree on its branch; the agent's folder its root. */
export function checkoutOf(topic: J, group?: J): J {
  const record = !group || group.shared_by || group.name === "Chats" ? undefined : recordNamed(group.name);
  const home = record?.checkouts[0];
  if (!home) return {};
  const own = branches[topic.id];
  const checkout = own ? { ...home, path: `${home.path}-wt/${own}`, name: own, branch: own } : worktreeChats && record.name === "vendetta" && IN_WORKTREE.has(topic.id) ? WORKTREE : home;
  const branch = "branch" in checkout ? checkout.branch : "main";
  return { checkout: { place: checkout.place, path: checkout.path, name: checkout.name, branch, cwd: checkout.path.replace(/^\/home\/me(?=\/|$)/, "~") } };
}
