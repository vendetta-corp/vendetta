// Where a project's agent starts (its places), and its chats by checkout, as iOS words and groups them.
import type { TreeRow } from "./chatState";
import type { ProjectSession } from "./support";
import type * as Wire from "./wire";

/** The worker's own place. */
export const HOST = "host";

/** A place as a picker names it: a worker by its name, its machine "box on vm"; `host` only reaches an app paired with a worker directly. */
export function placeTitle(place: string): string {
  if (place === HOST) return "This computer";
  const at = place.indexOf("/");
  return at < 0 ? place : `${place.slice(at + 1)} on ${place.slice(0, at)}`;
}

/** A project's sandbox, not a computer. */
export const isSandbox = (place: Wire.ProjectPlace): boolean => place.kind === "sandbox";

/** A sandbox not made yet: a start there makes it first. */
export const isNewSandbox = (place: Wire.ProjectPlace): boolean => isSandbox(place) && !place.checkout;

/** Its name in a picker: a computer by `placeTitle`, a sandbox by its own name, or one not made yet as "New sandbox for vendetta". */
export function placeName(place: Wire.ProjectPlace, project: string): string {
  if (!isSandbox(place)) return placeTitle(place.place);
  if (isNewSandbox(place)) return `New sandbox for ${project}`;
  return place.place.split("/").pop() ?? place.place;
}

/** The new chat's place chip: "On This computer", "In sandbox vendetta", "In a new sandbox". */
export function placeChip(place: Wire.ProjectPlace, project: string): string {
  if (!isSandbox(place)) return `On ${placeTitle(place.place)}`;
  return isNewSandbox(place) ? "In a new sandbox" : `In sandbox ${placeName(place, project)}`;
}

/** The computer a sandbox is on: "this computer", or its worker's name. */
export const placeComputer = (place: Wire.ProjectPlace): string => place.on ?? "this computer";

/** Where a sandbox is, then its system and tags, as one line: "Linux · gpu, big", "Sandbox on mac · Linux", "On this computer · Linux". */
export function placeDetail(place: Wire.ProjectPlace): string {
  const os = place.os === "linux" ? "Linux" : place.os === "macos" ? "macOS" : place.os;
  const at = !isSandbox(place) ? "" : isNewSandbox(place) ? `On ${placeComputer(place)}` : `Sandbox on ${placeComputer(place)}`;
  return [at, os, place.tags.join(", ")].filter(Boolean).join(" · ");
}

/** The places as a picker groups them: computers, then sandboxes, each in the order given. */
export function placeGroups(places: readonly Wire.ProjectPlace[]): { computers: Wire.ProjectPlace[]; sandboxes: Wire.ProjectPlace[] } {
  return { computers: places.filter((p) => !isSandbox(p)), sandboxes: places.filter(isSandbox) };
}

/** Whether an agent can start there. */
export const placeStarts = (place: Wire.ProjectPlace): boolean => !place.refused && (!!place.checkout || place.clonable);

/** Whether an agent of a project, Chats when `chats`, can start there: a Chats place does unless it refuses. */
export const startsThere = (place: Wire.ProjectPlace, chats: boolean): boolean => (chats ? !place.refused : placeStarts(place));

/** The places a project offers: Chats only those that do not refuse, every other project all. */
export const placesOf = (project: ProjectSession): Wire.ProjectPlace[] => (project.chats ? (project.places ?? []).filter((p) => !p.refused) : (project.places ?? []));

const home = (path: string) => path.replace(/^\/(?:home|Users)\/[^/]+(?=\/|$)/, "~");

/** What a start there does, or why it cannot. */
export function placeStatus(place: Wire.ProjectPlace): string {
  if (place.checkout && !place.refused) return `In ${home(place.checkout)}`;
  if (place.clonable && !place.refused) return isSandbox(place) ? "Made first, with its own clone" : "Clones it there first";
  const reason = place.reason?.trim();
  if (reason) return reason;
  switch (place.refused) {
    case "project_no_checkout":
      return "No checkout there, and it cannot be cloned";
    case "project_unreachable":
      return "Its remote does not answer from there";
    case "worker_unreachable":
      return "Not reachable now";
    case "place_unknown":
      return "No such place";
    case "project_unknown":
      return "No such project";
    default:
      return "No checkout there";
  }
}

/** What starting a project's agent there does, under the new chat's place: its checkout, a clone first, a new sandbox first, or why it cannot. */
export function placeNote(place: Wire.ProjectPlace, project: string, chats: boolean): string {
  if (!startsThere(place, chats)) return `Can't start here: ${statusThere(place, chats)}`;
  if (chats) return statusThere(place, chats);
  if (isNewSandbox(place)) return `Makes a sandbox for ${project} on ${placeComputer(place)} first`;
  return place.checkout ? statusThere(place, chats) : `Clones ${project} there first`;
}

/** What a start there does for a project, Chats when `chats`, or why it cannot. */
export const statusThere = (place: Wire.ProjectPlace, chats: boolean): string => (chats && !place.refused && !place.checkout ? "Its own Chats" : placeStatus(place));

/** The place a launch on `chosen` runs on: that one when listed, else the default; none when the record lists none. */
export function placeOf(project: ProjectSession, chosen?: string): Wire.ProjectPlace | undefined {
  const places = placesOf(project);
  return (chosen ? places.find((p) => p.place === chosen) : undefined) ?? places.find((p) => p.place === project.defaultPlace) ?? places[0];
}

/** Whether starting here asks where: one's own record with more than one place; with one, a tap starts it at once. */
export const offersPlaces = (project: ProjectSession & { group?: string }): boolean => !project.group && !!project.id && placesOf(project).length > 1;

/** The place a new agent of the project shows it starts on: none for a shared project, one with no record, or Chats with only this computer's. */
export const shownPlace = (project: (ProjectSession & { group?: string }) | undefined, chosen?: string): Wire.ProjectPlace | undefined =>
  project && !project.group && (project.chats ? placesOf(project).length > 1 : !!project.places?.length) ? placeOf(project, chosen) : undefined;

/**
 * What `create` names for an agent: Chats its id and place when on another worker, else nothing; a record its id, and the
 * place away from its default; a project with no record its name and folder.
 */
export function createArgs(project: ProjectSession, chosen?: string): { project?: string; cwd?: string; project_id?: string; place?: string } {
  if (project.chats) {
    // No place, or this computer, is this worker's own Chats.
    const place = placeOf(project, chosen)?.place;
    return place && place !== HOST ? { project_id: project.id ?? "chats", place } : {};
  }
  if (!project.id) return { project: project.name, cwd: project.cwd };
  const place = chosen && chosen !== project.defaultPlace && project.places?.some((p) => p.place === chosen) ? chosen : undefined;
  return { project_id: project.id, ...(place ? { place } : {}) };
}

/**
 * Where a chat's agent works, as its row shows it: its folder, cut to its head and last folder so a
 * narrow row cuts the head from its start, and its branch, never cut. None with no checkout, or one
 * naming neither.
 */
export function rowWhere(checkout: Wire.TopicCheckout | undefined): { head: string; last: string; branch?: string } | undefined {
  if (!checkout || (!checkout.cwd && !checkout.branch)) return undefined;
  const cwd = (checkout.cwd ?? "").replace(/(?<=.)\/+$/, "");
  const cut = cwd.length > 1 ? cwd.lastIndexOf("/", cwd.length - 2) + 1 : 0;
  return { head: cwd.slice(0, cut), last: cwd.slice(cut), ...(checkout.branch ? { branch: checkout.branch } : {}) };
}

/** A project's chats in one checkout or worktree, as its list groups them. */
export interface CheckoutGroup {
  /** Its place and path; empty for chats that name none. */
  id: string;
  /**
   * Its heading: its branch, or with none its folder, the folder after a branch another group has
   * too, and its place away from this computer; none when the project shows one group.
   */
  title?: string;
  rows: TreeRow[];
}

/**
 * `rows` (a list's flat rows, each team's members after their head) by their
 * head's checkout, each group where its first head is. All in one checkout,
 * or none naming one, is a single group with no heading.
 */
export function checkoutGroups(rows: readonly TreeRow[]): CheckoutGroup[] {
  const groups: (CheckoutGroup & { name: string; branch?: string; place?: string })[] = [];
  let current: (typeof groups)[number] | undefined;
  for (const row of rows) {
    if (row.depth === 0 || !current) {
      const checkout = row.topic.checkout;
      const id = checkout ? `${checkout.place}\u0000${checkout.path}` : "";
      current = groups.find((g) => g.id === id);
      if (!current) {
        current = { id, name: checkout?.name ?? "Other", branch: checkout?.branch || undefined, place: checkout && checkout.place !== HOST ? checkout.place : undefined, rows: [] };
        groups.push(current);
      }
      // A later chat may know the branch its first did not.
      current.branch ??= row.topic.checkout?.branch || undefined;
    }
    current.rows.push(row);
  }
  if (groups.length <= 1) return groups.map((g) => ({ id: g.id, rows: g.rows }));
  const shared = (branch: string) => groups.filter((g) => g.branch === branch).length > 1;
  return groups.map((g) => {
    const name = g.branch ? (shared(g.branch) ? `${g.branch} · ${g.name}` : g.branch) : g.name;
    return { id: g.id, title: g.place ? `${name} · ${g.place}` : name, rows: g.rows };
  });
}
