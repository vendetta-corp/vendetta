// Where a project's agent starts (its places), in the kit's words (`launch`), asked once per
// project, then kept.
import * as kit from "./rust";
import type { ProjectSession } from "./support";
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
  /** The kind of the new run it makes, or of the run it was: its mark stands for it. */
  run: string | null;
  /** It can be its project's default. */
  can_be_default: boolean;
  glyph: "auto" | "sandbox" | "laptop" | "desktop";
}

/** The kinds of run as the kit words them; their marks stay here. */
export const runWords = (runs: readonly Wire.RunKind[] = []) => runs.map(({ kind, name }) => ({ kind, name }));

/** A place as a picker names it: a worker by its name, its sandbox "shop on vm"; `host` "This computer". */
export const placeTitle = (place: string): string => kit.launchPlaceTitle(place);

/** The places a project offers: Chats only those that do not refuse, every other project all. */
export const placesOf = (project: ProjectSession): Wire.ProjectPlace[] => (project.chats ? (project.places ?? []).filter((p) => !p.refused) : (project.places ?? []));

/** The place a launch on `chosen` runs on: that one when listed, else the default; none when the record lists none. */
export function placeOf(project: ProjectSession, chosen?: string): Wire.ProjectPlace | undefined {
  const places = placesOf(project);
  return (chosen ? places.find((p) => p.place === chosen) : undefined) ?? places.find((p) => p.place === project.defaultPlace) ?? places[0];
}

/** The project as the kit's `launch` takes it. */
const launchProject = (project: ProjectSession & { group?: string }) =>
  JSON.stringify({ name: project.name, cwd: project.cwd, record: project.id, group: project.group, default_place: project.defaultPlace ?? "", places: placesOf(project), runs: runWords(project.runs), chats: !!project.chats });

const views = new WeakMap<ProjectSession, PlaceView[]>();

/** The project's places as a picker lists them, in its order. */
export function placeViews(project: ProjectSession): PlaceView[] {
  let kept = views.get(project);
  if (!kept) views.set(project, (kept = JSON.parse(kit.launchPlaceViews(launchProject(project))) as PlaceView[]));
  return kept;
}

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
