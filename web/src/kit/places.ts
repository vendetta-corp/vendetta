// Where a project's agent starts (its places), in the kit's words (`launch`): each place's view
// is asked of the kit once per place and project, then kept.
import * as kit from "./rust";
import { type ProjectSession, isNewRun } from "./support";
import type * as Wire from "./wire";

/** The worker's own place. */
export const HOST = "host";

/** The computer Vendetta runs on, where nothing names it. */
export const THIS_COMPUTER = kit.launchPlaceTitle(HOST);

/** A place as a picker and the new chat show it. */
export interface PlaceView {
  place: string;
  title: string;
  name: string;
  /** The computer it is on by its worker's name; null for the one Vendetta runs on. */
  host: string | null;
  /** The sandbox beside it: "shop", "new sandbox". */
  sandbox_name: string | null;
  detail: string;
  note: string;
  status: string;
  starts: boolean;
  sandbox: boolean;
  new_sandbox: boolean;
  /** The kind of the new run it makes. */
  run: string | null;
  glyph: "sandbox" | "run" | "laptop" | "desktop";
}

const views = new WeakMap<Wire.ProjectPlace, Map<string, PlaceView>>();

/** The kinds of run as the kit words them; their marks stay here. */
export const runWords = (runs: readonly Wire.RunKind[] = []) => runs.map(({ kind, name }) => ({ kind, name }));

/** `place` for an agent of `project`, Chats when `chats`; `runs` names the kinds of run. */
export function placeView(place: Wire.ProjectPlace, project = "", chats = false, runs?: readonly Wire.RunKind[]): PlaceView {
  let kept = views.get(place);
  if (!kept) views.set(place, (kept = new Map()));
  const words = isNewRun(place) ? JSON.stringify(runWords(runs)) : "[]";
  const key = `${chats ? 1 : 0}${words}${project}`;
  let view = kept.get(key);
  if (!view) {
    view = JSON.parse(kit.launchPlaceView(JSON.stringify(place), project, chats, words) ?? "null") as PlaceView;
    kept.set(key, view);
  }
  return view;
}

/** A place as a picker names it: a worker by its name, its sandbox "shop on vm"; `host` "This computer". */
export const placeTitle = (place: string): string => kit.launchPlaceTitle(place);

/** A project's sandbox, not a host. */
export const isSandbox = (place: Wire.ProjectPlace): boolean => place.kind === "sandbox";

export const placeName = (place: Wire.ProjectPlace, project: string, runs?: readonly Wire.RunKind[]): string => placeView(place, project, false, runs).name;
export const placeDetail = (place: Wire.ProjectPlace): string => placeView(place).detail;

/** The places as a picker groups them: hosts, a new run after them, then sandboxes, each in the order given. */
export function placeGroups(places: readonly Wire.ProjectPlace[]): { hosts: Wire.ProjectPlace[]; sandboxes: Wire.ProjectPlace[] } {
  return { hosts: [...places.filter((p) => !isSandbox(p) && !isNewRun(p)), ...places.filter(isNewRun)], sandboxes: places.filter(isSandbox) };
}

/** Whether an agent of a project, Chats when `chats`, can start there. */
export const startsThere = (place: Wire.ProjectPlace, chats: boolean): boolean => placeView(place, "", chats).starts;

/** The places a project offers: Chats only those that do not refuse, every other project all. */
export const placesOf = (project: ProjectSession): Wire.ProjectPlace[] => (project.chats ? (project.places ?? []).filter((p) => !p.refused) : (project.places ?? []));

/** What a start there does for a project, Chats when `chats`, or why it cannot. */
export const statusThere = (place: Wire.ProjectPlace, chats: boolean): string => placeView(place, "", chats).status;

/** The place a launch on `chosen` runs on: that one when listed, else the default; none when the record lists none. */
export function placeOf(project: ProjectSession, chosen?: string): Wire.ProjectPlace | undefined {
  const places = placesOf(project);
  return (chosen ? places.find((p) => p.place === chosen) : undefined) ?? places.find((p) => p.place === project.defaultPlace) ?? places[0];
}

/** The project as the kit's `launch` takes it. */
const launchProject = (project: ProjectSession & { group?: string }) =>
  JSON.stringify({ name: project.name, cwd: project.cwd, record: project.id, group: project.group, default_place: project.defaultPlace ?? "", places: placesOf(project), chats: !!project.chats });

/** Whether a new agent of the project picks a place: one's own record, or Chats, with more than one. */
export const picksPlace = (project: ProjectSession & { group?: string }): boolean => kit.launchPlaceChoice(launchProject(project))[1] === 1;

/** Whether starting here asks where: one's own record with more than one place; elsewhere a tap starts it at once, Chats on its default (the new chat picks another). */
export const offersPlaces = (project: ProjectSession & { group?: string }): boolean => kit.launchPlaceChoice(launchProject(project))[0] === 1;

/** The place of the project a chat runs on, by its worker (`own`: the one the app talks to) and sandbox; none when it has none there. */
export function placeOfChat(project: ProjectSession, chat: { worker?: { id: string; name: string }; own: boolean; sandbox?: string }): Wire.ProjectPlace | undefined {
  const places = placesOf(project);
  const place = kit.placementOfChat(JSON.stringify(places), JSON.stringify({ worker: chat.worker?.id, name: chat.worker?.name, own: chat.own, sandbox: chat.sandbox }));
  return places.find((p) => p.place === place);
}
