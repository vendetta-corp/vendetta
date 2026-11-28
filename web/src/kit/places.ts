// Where a project's agent starts (its places), and its chats by checkout, as iOS words and groups them.
import type { TreeRow } from "./chatState";
import type { ProjectSession } from "./support";
import type * as Wire from "./wire";

/** The worker's own place. */
export const HOST = "host";

/** A place as a picker names it. */
export const placeTitle = (place: string): string => (place === HOST ? "This computer" : place);

/** Its system and tags, as one line: "Linux · gpu, big". */
export function placeDetail(place: Wire.ProjectPlace): string {
  const os = place.os === "linux" ? "Linux" : place.os === "macos" ? "macOS" : place.os;
  return [os, place.tags.join(", ")].filter(Boolean).join(" · ");
}

/** Whether an agent can start there. */
export const placeStarts = (place: Wire.ProjectPlace): boolean => !place.refused && (!!place.checkout || place.clonable);

const home = (path: string) => path.replace(/^\/(?:home|Users)\/[^/]+(?=\/|$)/, "~");

/** What a start there does, or why it cannot. */
export function placeStatus(place: Wire.ProjectPlace): string {
  if (place.checkout && !place.refused) return `In ${home(place.checkout)}`;
  if (place.clonable && !place.refused) return "Clones it there first";
  const reason = place.reason?.trim();
  if (reason) return reason;
  switch (place.refused) {
    case "project_no_checkout":
      return "No checkout there, and it cannot be cloned";
    case "project_unreachable":
      return "Its remote does not answer from there";
    case "place_unknown":
      return "No such place";
    case "project_unknown":
      return "No such project";
    default:
      return "No checkout there";
  }
}

/** The place a launch on `chosen` runs on: that one when listed, else the default; none when the record lists none. */
export function placeOf(project: ProjectSession, chosen?: string): Wire.ProjectPlace | undefined {
  const places = project.places ?? [];
  return (chosen ? places.find((p) => p.place === chosen) : undefined) ?? places.find((p) => p.place === project.defaultPlace) ?? places[0];
}

/** Whether starting here asks where: one's own record with more than one place; with one, a tap starts it at once. */
export const offersPlaces = (project: ProjectSession & { group?: string }): boolean => !project.chats && !project.group && !!project.id && (project.places?.length ?? 0) > 1;

/**
 * What `create` names for an agent: Chats nothing; a record its id, and the
 * place away from its default; a project with no record its name and folder.
 */
export function createArgs(project: ProjectSession, chosen?: string): { project?: string; cwd?: string; project_id?: string; place?: string } {
  if (project.chats) return {};
  if (!project.id) return { project: project.name, cwd: project.cwd };
  const place = chosen && chosen !== project.defaultPlace && project.places?.some((p) => p.place === chosen) ? chosen : undefined;
  return { project_id: project.id, ...(place ? { place } : {}) };
}

/** A project's chats in one checkout or worktree, as its list groups them. */
export interface CheckoutGroup {
  /** Its place and path; empty for chats that name none. */
  id: string;
  /** Its heading, the folder and its place away from this computer; none when the project shows one group. */
  title?: string;
  rows: TreeRow[];
}

/**
 * `rows` (a list's flat rows, each team's members after their head) by their
 * head's checkout, each group where its first head is. All in one checkout,
 * or none naming one, is a single group with no heading.
 */
export function checkoutGroups(rows: readonly TreeRow[]): CheckoutGroup[] {
  const groups: (CheckoutGroup & { name: string; place?: string })[] = [];
  let current: (typeof groups)[number] | undefined;
  for (const row of rows) {
    if (row.depth === 0 || !current) {
      const checkout = row.topic.checkout;
      const id = checkout ? `${checkout.place}\u0000${checkout.path}` : "";
      current = groups.find((g) => g.id === id);
      if (!current) {
        current = { id, name: checkout?.name ?? "Other", place: checkout && checkout.place !== HOST ? checkout.place : undefined, rows: [] };
        groups.push(current);
      }
    }
    current.rows.push(row);
  }
  if (groups.length <= 1) return groups.map((g) => ({ id: g.id, rows: g.rows }));
  return groups.map((g) => ({ id: g.id, title: g.place ? `${g.name} · ${g.place}` : g.name, rows: g.rows }));
}
