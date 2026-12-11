// What a new agent starts with: its provider's model and effort, and the project it starts in.
import type { Topic } from "./models";
import { createArgs } from "./places";
import type { ProjectSession } from "./support";
import type * as Wire from "./wire";
import { CHATS } from "./constants";

/** A login provider; `native` is the harness's own `/login` or provider config (source `own` only). */
export type LoginProvider = Wire.LoginProvider | "native";
/** One login a new agent starts on: its provider and where it comes from (`agents create`'s `login`). */
export interface Login {
  provider: LoginProvider;
  source: Wire.LoginSource;
}
/** A login a harness can run on here, as its row names it. */
export interface OfferedLogin extends Login {
  label: string;
}
/** A model a picker offers, with the login it runs on (`login`), and the one source that has it, if only one does. */
export type LaunchModel = Wire.LaunchModel & { login?: LoginProvider; source?: Wire.LoginSource };
/** What a place denies of one harness: the harness itself (`reason`), some logins, and the login a start there takes instead. */
export interface PlacementEntry {
  reason?: string;
  logins?: (Login & { reason: string })[];
  default_login?: Login;
}
/** Per place, per harness, what is denied there: only places with something denied. */
export type Placement = Record<string, Record<string, PlacementEntry>>;

/** A launchable provider's choices, with its harness's efforts and whether a running agent of it changes them (`live`). */
export type LaunchProvider = Omit<Wire.LaunchProvider, "logins" | "models"> & { models: LaunchModel[]; logins?: OfferedLogin[]; default_login?: Login; efforts: string[]; live?: true };
export type LaunchOptions = Omit<Wire.LaunchOptions, "providers"> & { providers: LaunchProvider[]; placement?: Placement };

const strings = (value: unknown): string[] => (Array.isArray(value) ? value.filter((x): x is string => typeof x === "string" && x !== "") : []);
const optional = (value: unknown): string | undefined => (typeof value === "string" && value ? value : undefined);

/** A provider's suggested models, each by id and the name its picker shows (its id when it names none), and its login. */
function parseModels(value: unknown): LaunchModel[] {
  return (Array.isArray(value) ? value : []).flatMap((entry): LaunchModel[] => {
    const m = (entry ?? {}) as Record<string, unknown>;
    const id = optional(m.id);
    if (!id) return [];
    const login = isProvider(m.login) ? m.login : undefined;
    const source = isSource(m.source) ? m.source : undefined;
    return [{ id, name: optional(m.name) ?? id, ...(login ? { login } : {}), ...(source ? { source } : {}) }];
  });
}

/** Whether `provider` suggests model `id`. */
export function suggests(provider: LaunchProvider | undefined, id: string): boolean {
  return !!provider?.models.some((m) => m.id === id);
}

/** How `provider`'s picker names model `id`: its name when suggested, else the id as typed. */
export function modelName(provider: LaunchProvider | undefined, id: string): string {
  return provider?.models.find((m) => m.id === id)?.name ?? id;
}

const LOGIN_PROVIDERS: readonly string[] = ["claude", "codex", "google", "native"];
const isProvider = (value: unknown): value is LoginProvider => typeof value === "string" && LOGIN_PROVIDERS.includes(value);
const isSource = (value: unknown): value is Wire.LoginSource => value === "own" || value === "coordinator";

/** A login as the wire names it, if well-formed. */
function parseLogin(value: unknown): Login | undefined {
  const l = (value ?? {}) as Record<string, unknown>;
  return isProvider(l.provider) && isSource(l.source) ? { provider: l.provider, source: l.source } : undefined;
}

/** The logins a provider's agents can run on, keeping only well-formed ones. */
function parseLogins(value: unknown, harness: string): OfferedLogin[] {
  return (Array.isArray(value) ? value : []).flatMap((entry): OfferedLogin[] => {
    const login = parseLogin(entry);
    if (!login) return [];
    return [{ ...login, label: optional((entry as Record<string, unknown>).label) ?? loginLabel(login, harness) }];
  });
}

/** What each place denies, keeping only well-formed entries. */
function parsePlacement(value: unknown): { placement: Placement } | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const placement: Placement = {};
  for (const [place, harnesses] of Object.entries(value as Record<string, unknown>)) {
    if (!harnesses || typeof harnesses !== "object" || Array.isArray(harnesses)) continue;
    const entries: Record<string, PlacementEntry> = {};
    for (const [harness, raw] of Object.entries(harnesses as Record<string, unknown>)) {
      const e = (raw ?? {}) as Record<string, unknown>;
      const reason = optional(e.reason);
      const logins = (Array.isArray(e.logins) ? e.logins : []).flatMap((l): (Login & { reason: string })[] => {
        const login = parseLogin(l);
        return login ? [{ ...login, reason: optional((l as Record<string, unknown>).reason) ?? "Not allowed there" }] : [];
      });
      const default_login = parseLogin(e.default_login);
      entries[harness] = { ...(reason ? { reason } : {}), ...(logins.length ? { logins } : {}), ...(default_login ? { default_login } : {}) };
    }
    placement[place] = entries;
  }
  return Object.keys(placement).length ? { placement } : undefined;
}

/** How a login provider reads: "Claude", "ChatGPT", "Google". */
export function loginName(provider: LoginProvider): string {
  return provider === "google" ? "Google" : provider === "codex" ? "ChatGPT" : provider === "native" ? "Its own" : "Claude";
}

/** Where a login comes from, as the apps say it. */
export function sourceName(source: Wire.LoginSource): string {
  return source === "coordinator" ? "Coordinator" : "This worker";
}

/** A login as the sheet's row names it: "Claude · This worker", "ChatGPT · Coordinator", "omp's own login". */
export function loginLabel(login: Login, harness: string): string {
  return login.provider === "native" ? `${harness}'s own login` : `${loginName(login.provider)} · ${sourceName(login.source)}`;
}

export const sameLogin = (a: Login | undefined, b: Login | undefined): boolean => !!a && !!b && a.provider === b.provider && a.source === b.source;

/** The models a picker offers on `login`: those it runs, and those tagged with no login. */
export function modelsOn(provider: LaunchProvider, login: Login | undefined): LaunchProvider {
  if (!login) return provider;
  return { ...provider, models: provider.models.filter((m) => (!m.login || m.login === login.provider) && (!m.source || m.source === login.source)) };
}

/** An agent's logins as `info` gives them: "Claude: Coordinator · ChatGPT: This worker". */
export function loginsLine(logins: readonly Wire.AgentLogin[] | undefined): string | undefined {
  if (!logins?.length) return undefined;
  return logins.map((login) => `${loginName(login.provider)}: ${sourceName(login.source)}`).join(" · ");
}

/** A model and effort as the wire carries them, keeping only the parts named. */
function parseChoice(value: unknown): Wire.LaunchChoice {
  const raw = (value ?? {}) as Record<string, unknown>;
  const model = optional(raw.model);
  const effort = optional(raw.effort);
  return { ...(model ? { model } : {}), ...(effort ? { effort } : {}) };
}

/** `agents options`, keeping only well-formed providers, with what `harnesses` say of each. */
export function parseLaunchOptions(value: unknown, harnesses: readonly Wire.Harness[] = []): LaunchOptions {
  const raw = (value ?? {}) as { default_provider?: unknown; ephemeral_after_ms?: unknown; providers?: unknown; project_teams?: unknown; placement?: unknown };
  const providers = (Array.isArray(raw.providers) ? raw.providers : []).flatMap((entry): LaunchProvider[] => {
    const p = (entry ?? {}) as Record<string, unknown>;
    if (typeof p.provider !== "string" || !p.provider) return [];
    const logins = parseLogins(p.logins, p.provider);
    const default_login = parseLogin(p.default_login);
    return [{ provider: p.provider, models: parseModels(p.models), efforts: [], team: parseChoice(p.team), ...(logins.length ? { logins } : {}), ...(default_login ? { default_login } : {}) }];
  });
  return withHarnesses(
    {
      default_provider: typeof raw.default_provider === "string" ? raw.default_provider : "",
      ephemeral_after_ms: typeof raw.ephemeral_after_ms === "number" ? raw.ephemeral_after_ms : 30 * 60 * 1000,
      providers,
      ...(parseProjectTeams(raw.project_teams) ?? {}),
      ...(parsePlacement(raw.placement) ?? {}),
    },
    harnesses,
  );
}

/** Each project's team settings where its workflows set other ones, keeping only well-formed entries. */
function parseProjectTeams(value: unknown): { project_teams: Record<string, Record<string, Wire.LaunchChoice>> } | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const project_teams: Record<string, Record<string, Wire.LaunchChoice>> = {};
  for (const [project, providers] of Object.entries(value as Record<string, unknown>)) {
    if (!providers || typeof providers !== "object" || Array.isArray(providers)) continue;
    const parsed: Record<string, Wire.LaunchChoice> = {};
    for (const [provider, choice] of Object.entries(providers as Record<string, unknown>)) parsed[provider] = parseChoice(choice);
    project_teams[project] = parsed;
  }
  return Object.keys(project_teams).length ? { project_teams } : undefined;
}

/** What a manager's agents of `provider` run on in `project` when its team chose nothing: that project's workflows' team settings. */
export function projectTeam(options: LaunchOptions | undefined, provider: LaunchProvider, project: string | undefined): Wire.LaunchChoice {
  return (project !== undefined && options?.project_teams?.[project]?.[provider.provider]) || provider.team;
}

/** Each provider's efforts and live changes, as its harness now says; none for a provider no harness has. */
export function withHarnesses(options: LaunchOptions, harnesses: readonly Wire.Harness[]): LaunchOptions {
  return {
    ...options,
    providers: options.providers.map(({ efforts: _efforts, live: _live, ...provider }) => {
      const harness = harnesses.find((h) => h.id === provider.provider);
      return { ...provider, efforts: harness?.efforts ?? [], ...(harness?.capabilities.includes("changes_model_live") ? { live: true as const } : {}) };
    }),
  };
}

/** The `harnesses` of a snapshot, welcome, or event, keeping only well-formed ones. */
export function parseHarnesses(value: unknown): Wire.Harness[] {
  return (Array.isArray(value) ? value : []).flatMap((entry): Wire.Harness[] => {
    const h = (entry ?? {}) as Record<string, unknown>;
    if (typeof h.id !== "string" || !h.id || typeof h.name !== "string") return [];
    const logo = (h.logo ?? undefined) as Record<string, unknown> | undefined;
    const parsedLogo =
      logo && typeof logo.svg === "string" && typeof logo.png === "string"
        ? { svg: logo.svg, png: logo.png, ...(optional(logo.svg_dark) ? { svg_dark: optional(logo.svg_dark) } : {}), ...(optional(logo.png_dark) ? { png_dark: optional(logo.png_dark) } : {}) }
        : undefined;
    return [{ id: h.id, name: h.name, ...(parsedLogo ? { logo: parsedLogo } : {}), capabilities: strings(h.capabilities), efforts: strings(h.efforts), launchable: h.launchable === true, running: h.running === true }];
  });
}

/** A provider's choices; the empty provider is the server's default one. */
export function providerChoices(options: LaunchOptions | undefined, provider: string): LaunchProvider | undefined {
  const name = provider || options?.default_provider;
  return options?.providers.find((p) => p.provider === name);
}

/** A model and effort chosen for a new agent; empty is the provider's own default. */
export interface Choice {
  model: string;
  effort: string;
}

/**
 * What still applies after switching providers: a suggested model the new one
 * suggests too, and an effort it takes. A typed model is the old provider's.
 */
export function keepChoice(choice: Choice, from: LaunchProvider | undefined, to: LaunchProvider | undefined): Choice {
  if (from?.provider === to?.provider) return choice;
  return {
    model: choice.model && suggests(to, choice.model) ? choice.model : "",
    effort: choice.effort && to?.efforts.includes(choice.effort) ? choice.effort : "",
  };
}

/** Why the server would refuse a typed model, as it checks one; nothing when it would take it. */
export function modelProblem(model: string): string | undefined {
  const name = model.trim();
  if (!name) return undefined;
  if (name.length > 256) return "A model name is at most 256 characters.";
  if (/\s/.test(name)) return "A model name is one word.";
  if (name.startsWith("-")) return "A model name cannot start with -.";
  return undefined;
}

/** The `create` arguments for a choice: only what was chosen. */
export function choiceArgs(choice: Choice): { model?: string; effort?: string } {
  const model = choice.model.trim();
  return { ...(model ? { model } : {}), ...(choice.effort ? { effort: choice.effort } : {}) };
}

/** A choice left to the fallback, labelled with what that is when there is one: "Default (high)". */
export function defaultLabel(fallback: string | undefined): string {
  return fallback ? `Default (${fallback})` : "Default";
}

/**
 * The `create` argument for a new manager's team: the provider's choice with only
 * the parts set, or nothing when both are left to the config.
 */
export function teamArg(provider: string | undefined, choice: Choice): Record<string, Wire.LaunchChoice> | undefined {
  const set = choiceArgs(choice);
  return provider && (set.model || set.effort) ? { [provider]: set } : undefined;
}

/** `agents team_choices` and `set_team_choice` replies: each provider's choice; nothing when the reply has no choices. */
export function parseTeamChoices(value: unknown): Record<string, Wire.LaunchChoice> | undefined {
  const raw = (value ?? {}) as { choices?: unknown };
  if (!raw.choices || typeof raw.choices !== "object" || Array.isArray(raw.choices)) return undefined;
  const choices: Record<string, Wire.LaunchChoice> = {};
  for (const [provider, entry] of Object.entries(raw.choices)) {
    const choice = parseChoice(entry);
    if (provider && (choice.model || choice.effort)) choices[provider] = choice;
  }
  return choices;
}

/** A provider's chosen model and effort for a manager's team, empty where left to the config. */
export function teamChoice(choices: Record<string, Wire.LaunchChoice> | undefined, provider: string): Choice {
  const choice = choices?.[provider];
  return { model: choice?.model ?? "", effort: choice?.effort ?? "" };
}

/** Whether two choices send the same. */
export function sameChoice(a: Choice, b: Choice): boolean {
  return a.model.trim() === b.model.trim() && a.effort === b.effort;
}

/** `set_team_choice` for a chat's manager: the provider's whole pair, a part left out going back to the config. */
export function teamChoiceArgs(topic: string, provider: string, choice: Choice): { topic: string; provider: string; model?: string; effort?: string } {
  return { topic, provider, ...choiceArgs(choice) };
}

/**
 * Whether a chat's agent takes another model or effort now: it runs here, not
 * on a sandbox or another person's share, and its provider changes them live.
 */
export function choiceOffered(topic: Pick<Topic, "state" | "shared" | "sandbox"> | undefined, choices: LaunchProvider | undefined): boolean {
  return !!topic && topic.state !== "exited" && !topic.shared && !topic.sandbox && choices?.live === true;
}

/** `agents set_choice`'s reply; nothing when it cannot be read. */
export function parseChoiceChange(value: unknown): Wire.AgentChoiceChange | undefined {
  const raw = (value ?? {}) as Record<string, unknown>;
  if (typeof raw.queued !== "boolean" || typeof raw.saved !== "boolean") return undefined;
  const model = optional(raw.model);
  const effort = optional(raw.effort);
  return { ...(model ? { model } : {}), ...(effort ? { effort } : {}), queued: raw.queued, saved: raw.saved };
}

/** What the owner is told once the agent took a change, or will once its turn ends. */
export function choiceSummary(change: Wire.AgentChoiceChange, provider?: LaunchProvider): string {
  const pair = [change.model && modelName(provider, change.model), change.effort && `${change.effort} effort`].filter(Boolean).join(", ");
  return change.queued ? `Switches to ${pair} when this turn ends` : `Now on ${pair}`;
}

/** A folder as the owner reads it: the home folder as `~`. */
export function shortPath(path: string): string {
  return path.replace(/^\/(?:home|Users)\/[^/]+(?=\/|$)/, "~");
}

/**
 * The projects matching a search, best first: a name starting with it, then a
 * name containing it, then a folder containing it, each in the server's order
 * (most recently used first). Every project, in that order, without a search.
 */
export function rankProjects<P extends ProjectSession>(projects: readonly P[], query: string): P[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...projects];
  const tiers: P[][] = [[], [], []];
  for (const project of projects) {
    const name = project.name.toLowerCase();
    if (name.startsWith(q)) tiers[0].push(project);
    else if (name.includes(q)) tiers[1].push(project);
    else if (project.cwd.toLowerCase().includes(q) || shortPath(project.cwd).toLowerCase().includes(q)) tiers[2].push(project);
  }
  return tiers.flat();
}

/**
 * The projects a new agent can start in: Chats first, then the server's, then
 * the person's own sandbox projects it does not list yet, as a fresh
 * Vendetta has none of the first until an agent starts in one. One being made
 * is not ready to.
 */
export function launchProjects(
  all: readonly ProjectSession[],
  sandboxes: readonly Wire.SandboxProject[],
  received: readonly Wire.ReceivedShare[] = [],
  jobs: readonly Wire.Job[] = [],
): LaunchProject[] {
  // Chats is offered once, as its record: each chat there gets a new folder the worker makes.
  const chats: LaunchProject = { ...(all.find((p) => p.chats) ?? CHATS_PROJECT), chats: true };
  const projects = all.filter((p) => !p.chats && p.name !== CHATS);
  const listed = new Set(projects.map((p) => p.name));
  // A create job that is done made it, though the list a moment behind still says absent.
  const made = (name: string) => jobs.find((j) => j.kind === "project_create" && !j.person && j.target === name)?.state === "done";
  const ready = sandboxes.filter((c) => (c.state !== "absent" || made(c.name)) && c.repo && !listed.has(c.name) && c.name !== CHATS);
  // Projects others share with this person, agents or not, while their Vendetta is linked:
  // an agent there starts at the sharer's, named by the project's group here.
  const shared = received.filter((r): r is Wire.ReceivedShare & { group: string } => !!r.group && r.state === "linked");
  return [chats, ...projects, ...ready.map((c) => ({ name: c.name, cwd: c.repo })), ...shared.map((r) => ({ name: r.project, cwd: "", group: r.group, by: r.by }))];
}

/** Chats as a new agent's project: no folder of its own to name. */
export const CHATS_PROJECT: LaunchProject = { name: CHATS, cwd: "", chats: true };

/** What a project list says under Chats, where a folder would be. */
export const CHATS_NOTE = "A new folder for each chat";

/**
 * Where `agents create` starts an agent in a project: Chats sends no project
 * and no folder, so the worker starts it in a new folder there; a record its
 * id, and `place` when not its default; a shared one its name and its group.
 */
export function launchWhere(p: LaunchProject, place?: string): { project?: string; cwd?: string; group?: string; project_id?: string; place?: string } {
  if (p.group) return { project: p.name, cwd: p.cwd, group: p.group };
  return createArgs(p, place);
}

/** A project a new agent can start in; one another person shares names its `group` here and who shares it; `chats` is Chats. */
export type LaunchProject = ProjectSession & { group?: string; by?: string; chats?: true };

/** A project's key among those offered: a shared one may have an own one's name. */
export const launchKey = (p: LaunchProject) => p.group ?? p.name;

/**
 * Where a new or resumed agent starts, for saying so: in a sandbox project's
 * sandbox; in the project, for a person who uses Vendetta only through its apps;
 * or, for the admin's own projects, in the project's Agents window on the host.
 */
export type LaunchPlace = "sandbox" | "app" | "terminal";

export function launchPlace(admin: boolean | undefined, sandbox: boolean): LaunchPlace {
  return sandbox ? "sandbox" : admin ? "terminal" : "app";
}

/** The harnesses a new agent can run: the server's launch options, else the `launchable` harnesses. */
export function launchableProviders(options: LaunchOptions | undefined, harnesses: readonly Wire.Harness[]): string[] {
  return options ? options.providers.map((p) => p.provider) : harnesses.filter((h) => h.launchable).map((h) => h.id);
}

/** The harnesses a project sandbox runs: those with `sandboxes`. */
export function sandboxProviders(harnesses: readonly Wire.Harness[]): string[] {
  return harnesses.filter((h) => h.capabilities.includes("sandboxes")).map((h) => h.id);
}

/** The harness a launch in a project sandbox names, as the worker picks one: the chosen one when sandboxes run it, else the default when they do, else Claude, else the first they run; none when they run none. */
export function sandboxProvider(harnesses: readonly Wire.Harness[], chosen: string, fallback: string | undefined): string | undefined {
  const ids = sandboxProviders(harnesses);
  if (ids.includes(chosen)) return chosen;
  if (fallback && ids.includes(fallback)) return fallback;
  return ids.includes("claude") ? "claude" : ids[0];
}

/** What a sandbox's project says while a harness sandboxes do not run is picked: its names and "only". */
export function sandboxOnlyWords(harnesses: readonly Wire.Harness[]): string {
  const names = harnesses.filter((h) => h.capabilities.includes("sandboxes")).map((h) => h.name);
  return names.length ? `${names.join(", ")} only` : "No agents";
}

/** What a new agent's dialog says about where it starts. */
export function launchNote(place: LaunchPlace, manager: boolean): string {
  if (place === "sandbox") return manager ? "The manager starts in the project’s sandbox and runs its team there." : "It starts in the project’s sandbox.";
  if (place === "app") return manager ? "The manager starts in the project and runs its team there." : "It starts in the project.";
  return `${manager ? "Managers open in the project’s Agents window and run their team from there." : "New agents open in the project’s Agents window."} Approvals still need you at the terminal.`;
}

/** What resuming a conversation says it does. */
export function resumeNote(place: LaunchPlace, project: string): string {
  return place === "terminal" ? `Restores the conversation in a new pane of ${project || "its project"}'s Agents window.` : `Resumes the conversation in ${project || "its project"}.`;
}

/**
 * The project a new chat starts in: the one it was opened from, else Chats.
 * Opened from a project it cannot start in, none: the owner picks, rather than starting elsewhere.
 */
export function defaultProject(projects: readonly LaunchProject[], from?: string): LaunchProject | undefined {
  if (from !== undefined) return projects.find((p) => p.name === from);
  return projects.find((p) => p.chats) ?? projects.find((p) => !p.by) ?? projects[0];
}

/** "30 min", "2 h", "1 d": how long an ephemeral chat may stay idle. */
export function idleWords(ms: number): string {
  const minutes = Math.round(ms / 60_000);
  if (minutes < 60) return `${Math.max(1, minutes)} min`;
  const hours = minutes / 60;
  if (hours < 24) return `${Number.isInteger(hours) ? hours : hours.toFixed(1)} h`;
  return `${Math.round(hours / 24)} d`;
}
