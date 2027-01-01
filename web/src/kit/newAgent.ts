// A new agent's form through the kit (`crates/kit/src/new_agent.rs`): what it shows, refuses and sends for what
// was picked, and each project's row. Every decision is the kit's; here is only its reading.
import type { LaunchOptions, LaunchProject, Login, RowLogin, StartWith } from "./launch";
import { type PlaceView, placesOf, runWords } from "./places";
import * as kit from "./rust";
import type * as Wire from "./wire";

/** What the owner picked so far; a part left out is not picked. */
export interface Ask {
  project?: LaunchProject;
  /** Its chats run in a sandbox. */
  sandbox?: boolean;
  place?: string;
  /** The place picked, as the project last listed it. */
  seen?: Wire.ProjectPlace;
  /** The name typed for the new run the place makes. */
  runName?: string;
  /** The workers that are runs, by name. */
  runWorkers?: readonly string[];
  /** Empty is the server's default. */
  provider: string;
  /** The harness the login, model, effort and team were picked for. */
  pickedFor: string;
  login?: Login;
  pick: Wire.LaunchChoice;
  team: Wire.LaunchChoice;
  manager: boolean;
  /** It joins a manager's team, which chose these by harness. */
  inTeam?: Record<string, Wire.LaunchChoice>;
  /** What that team chose is not read yet. */
  teamUnread?: boolean;
  /** The owner's choice of headless (`true` = Headless, `false` = Regular); undefined takes the default. */
  headless?: boolean;
  /** The app's own computer by name. */
  own?: string;
}

/** The computer an agent starts on, in words, its sandbox there, and both as a screen reader says them. */
export interface HostWords {
  host: string;
  sandbox: string | null;
  said: string;
}

/** What `agents create` names of a form. */
export interface LaunchArgs {
  project?: string;
  cwd?: string;
  group?: string;
  project_id?: string;
  place?: string;
  provider?: string;
  model?: string;
  effort?: string;
  login?: Login;
  team?: Record<string, Wire.LaunchChoice>;
  placement?: "headless" | "tmux" | "terminal";
}

/** The form for what was picked. */
export interface NewAgentForm {
  place: PlaceView | null;
  /** The place picked is no longer listed: why, as a place's `refused`. */
  lost: Wire.ProjectRefusal | null;
  /** The place makes a new run: its name's field, and why the name typed cannot be one. */
  run: { label: string; placeholder: string; problem: string | null } | null;
  host: HostWords;
  sandbox: boolean;
  harnesses: { id: string; name: string; reason: string | null }[];
  provider: string;
  /** The harness it runs, the default by its id. */
  runs: string;
  logins: RowLogin[];
  login_dropped: boolean;
  /** The harness's models offered, by index. */
  models: number[];
  pick: { model: string | null; effort: string | null };
  team: { model: string | null; effort: string | null };
  /** What it starts with, and sends, for what is not picked, and the efforts of the model it starts with. */
  default: StartWith;
  efforts: string[];
  team_default: StartWith;
  team_efforts: string[];
  headless: { headless: boolean; note: string } | null;
  note: string;
  notes: string[];
  refused: string | null;
  create: LaunchArgs;
  settled: boolean;
}

/** A project's row: where it starts, and why it cannot be picked, or started by a tap. */
export interface ProjectRow {
  host: string;
  status: string | null;
  folder: string;
  line: string;
  no_pick: string | null;
  no_start: string | null;
}

/** Words the form's two layouts share. */
export const NEW_AGENT_WORDS = JSON.parse(kit.newAgentWords()) as { team_empty: string; default_place: string; to_master: string; to_master_said: string };

/** A value's JSON, made once per value. */
const made = new WeakMap<object, string>();
function json(value: object | undefined): string {
  if (!value) return "";
  let text = made.get(value);
  if (text === undefined) made.set(value, (text = JSON.stringify(value)));
  return text;
}

const projectOf = (p: LaunchProject, sandbox: boolean) => ({ name: p.name, cwd: p.cwd, record: p.id, group: p.group, by: p.by, default_place: p.defaultPlace ?? "", places: placesOf(p), runs: runWords(p.runs), chats: !!p.chats, sandbox, gone: !!p.gone, unshared: !!p.unshared });
const askOf = (ask: Ask) =>
  JSON.stringify({ project: ask.project && projectOf(ask.project, !!ask.sandbox), place: ask.place, seen: ask.seen, run_name: ask.runName, run_workers: ask.runWorkers, provider: ask.provider, picked_for: ask.pickedFor, login: ask.login, pick: ask.pick, team: ask.team, manager: ask.manager, in_team: ask.inTeam, team_unread: ask.teamUnread, headless: ask.headless, own: ask.own });

export function newAgentForm(ask: Ask, options: LaunchOptions | undefined, harnesses: Wire.Harness[]): NewAgentForm {
  const form = JSON.parse(kit.newAgentForm(askOf(ask), json(options), json(harnesses))) as Omit<NewAgentForm, "create"> & { create: string };
  return { ...form, create: JSON.parse(form.create) as LaunchArgs };
}

/** Each project's row for the harness picked, `provider`, and the one the form shows, in their order. */
export function projectRows(projects: readonly { project: LaunchProject; sandbox: boolean }[], ask: Pick<Ask, "provider" | "manager" | "own"> & { shown: string }, options: LaunchOptions | undefined, harnesses: Wire.Harness[]): ProjectRow[] {
  return JSON.parse(kit.newAgentRows(JSON.stringify(projects.map((p) => projectOf(p.project, p.sandbox))), JSON.stringify(ask), json(options), json(harnesses))) as ProjectRow[];
}
