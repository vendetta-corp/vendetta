// Project records, as `agents projects` lists them (docs/app-protocol.md, Agents): Chats, then
// each project new agents start in, most recently used first, with the places an agent of
// it can start on. acme-art.shop starts on gpu-box by default, which clones it first;
// kernel-notes' default, mac-mini, cannot reach its remote; every project's mac-mini refuses.
// `/checkouts` puts two of vendetta's chats in its worktree, as the plugin's `checkout` says;
// `/chats-places` gives Chats another worker's place, vm, and one that refuses; `/fleet-places`
// gives every other project the fleet's workers, mac (macOS, no checkout, so a start clones it
// there first) and edge, enrolled but not linked now, and its own sandbox, not made yet.
import type { J } from "./base";
import { colorList, setColor } from "./colors";

interface Place {
  place: string;
  kind?: "host" | "sandbox";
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
  chats: boolean;
  places: Place[];
  checkouts: { place: string; path: string; name: string; gone: boolean }[];
}

const base = (path: string) => path.split("/").pop() ?? path;
const gpu: Place = { place: "gpu-box", os: "linux", tags: ["gpu", "big"], clonable: true };
const mac: Place = { place: "mac-mini", os: "macos", tags: [], clonable: false, refused: "project_unreachable", reason: "forge.example does not answer from mac-mini" };

/** vendetta's worktree, where `/checkouts` puts some of its chats. */
export const WORKTREE = { place: "host", path: "/home/me/projects/vendetta-wt/places", name: "places", branch: "places" };
/** Its chats in the worktree once `/checkouts` is on. */
const IN_WORKTREE = new Set(["t1", "t3"]);

let records: Record_[] = [];
let worktreeChats = false;

/** The records `projects` lists, each project's folder its checkout on this computer. */
export function resetProjects(projects: { name: string; cwd: string }[]) {
  worktreeChats = false;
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
      if (p.name === "vendetta") record.checkouts.push({ place: WORKTREE.place, path: WORKTREE.path, name: WORKTREE.name, gone: false });
      if (p.name === "acme-art.shop") Object.assign(record, { default_place: "gpu-box", places: [gpu, host, mac] });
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

/** `/checkouts`: some of vendetta's chats work in its worktree. */
export function setWorktreeChats(on: boolean) {
  worktreeChats = on;
}

/** `agents projects`' answer; `empty`, a fresh Vendetta with only Chats. */
export function projectChoices(empty: boolean): J {
  const shown = empty ? records.slice(0, 1) : records;
  const colors = new Map(colorList(shown.map((r) => r.name)).filter((c) => !c.person).map((c) => [c.project, c.color]));
  return { projects: shown.map((r) => ({ ...structuredClone(r), color: colors.get(r.name) ?? 0, agents: 0 })) };
}

export const recordById = (id: unknown) => records.find((r) => r.id === id);
export const recordNamed = (name: string) => records.find((r) => r.name === name);

/** Where `create` with `project_id` starts, or why it cannot. */
export function placeFor(record: Record_, place: unknown): { place?: Place; refusal?: string } {
  const named = typeof place === "string" ? place : record.default_place;
  const found = record.places.find((p) => p.place === named);
  if (!found) return { refusal: `place_unknown: no place is named ${named}` };
  if (found.refused) return { refusal: found.reason ?? found.refused };
  return { place: found };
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
  if (typeof args.default_place === "string") {
    const at = record.places.findIndex((p) => p.place === args.default_place);
    if (at < 0) return { error: `place_unknown: no place is named ${args.default_place}` };
    // The default leads the places.
    record.places.unshift(...record.places.splice(at, 1));
    record.default_place = args.default_place;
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

/** A chat's checkout, as the plugin gives it: its project's folder on main, or vendetta's worktree on its branch; the agent's folder its root. */
export function checkoutOf(topic: J, group?: J): J {
  const record = !group || group.shared_by || group.name === "Chats" ? undefined : recordNamed(group.name);
  const home = record?.checkouts[0];
  if (!home) return {};
  const checkout = worktreeChats && record.name === "vendetta" && IN_WORKTREE.has(topic.id) ? WORKTREE : home;
  const branch = "branch" in checkout ? checkout.branch : "main";
  return { checkout: { place: checkout.place, path: checkout.path, name: checkout.name, branch, cwd: checkout.path.replace(/^\/home\/me(?=\/|$)/, "~") } };
}
