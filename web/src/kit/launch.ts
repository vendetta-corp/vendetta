// What a new agent starts with: its provider's model and effort, and the project it starts in.
import { loginWords } from "./words";
import type { ProjectGroup, Topic } from "./models";
import * as kit from "./rust";
export { idleWords } from "./agentToasts";
import type { ProjectSession } from "./support";
import type * as Wire from "./wire";
import { CHATS } from "./constants";
import { groupTitle } from "./sharing";

/** One login a new agent starts on: its provider and where it comes from (`agents create`'s `login`). */
export type Login = Wire.AgentLogin;
type LaunchModel = Wire.LaunchModel;

/**
 * A launchable provider's choices, with its harness's efforts and whether a running agent of it changes them (`live`).
 * `dropped`: models an earlier list named and this one leaves out, for a pick made before.
 */
export type LaunchProvider = Wire.LaunchProvider & { efforts: string[]; live?: true; dropped?: LaunchModel[] };
export type LaunchOptions = Omit<Wire.LaunchOptions, "providers"> & { providers: LaunchProvider[] };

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
    return [{ id, name: optional(m.name) ?? id, ...(login ? { login } : {}), ...(source ? { source } : {}), ...(Array.isArray(m.efforts) ? { efforts: strings(m.efforts) } : {}) }];
  });
}

/** Whether `provider` suggests model `id`. */
export function suggests(provider: LaunchProvider | undefined, id: string): boolean {
  return !!provider?.models.some((m) => m.id === id);
}

/** How `provider`'s picker names model `id`, one an earlier list named by that name; any other, as typed. */
export function modelName(provider: LaunchProvider | undefined, id: string): string {
  return [...(provider?.models ?? []), ...(provider?.dropped ?? [])].find((m) => m.id === id)?.name ?? id;
}

/** `options`, still naming the models `before` named that they leave out. */
export function namingFrom(options: LaunchOptions, before: LaunchOptions | undefined): LaunchOptions {
  return {
    ...options,
    providers: options.providers.map((provider) => {
      const old = before?.providers.find((p) => p.provider === provider.provider);
      const dropped = [...(old?.models ?? []), ...(old?.dropped ?? [])].filter((m) => !suggests(provider, m.id));
      return dropped.length ? { ...provider, dropped } : provider;
    }),
  };
}

const LOGIN_PROVIDERS: readonly string[] = ["claude", "codex", "google", "native"];
const isProvider = (value: unknown): value is Wire.LoginProvider => typeof value === "string" && LOGIN_PROVIDERS.includes(value);
const isSource = (value: unknown): value is Wire.LoginSource => value === "own" || value === "coordinator";

/** A login as the wire names it, if well-formed. */
export function parseLogin(value: unknown): Login | undefined {
  const l = (value ?? {}) as Record<string, unknown>;
  return isProvider(l.provider) && isSource(l.source) ? { provider: l.provider, source: l.source } : undefined;
}

/** The logins a provider's agents can run on, keeping only well-formed ones. */
function parseLogins(value: unknown): Wire.LaunchLogin[] {
  return (Array.isArray(value) ? value : []).flatMap((entry): Wire.LaunchLogin[] => {
    const login = parseLogin(entry);
    const label = optional((entry as Record<string, unknown> | null)?.label);
    const signed_out = (entry as Record<string, unknown> | null)?.signed_out === true;
    return login && label ? [{ ...login, label, ...(signed_out ? { signed_out } : {}) }] : [];
  });
}

/** What each place denies, keeping only well-formed entries. */
function parsePlacement(value: unknown): { placement: NonNullable<Wire.LaunchOptions["placement"]> } | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const placement: NonNullable<Wire.LaunchOptions["placement"]> = {};
  for (const [place, harnesses] of Object.entries(value as Record<string, unknown>)) {
    if (!harnesses || typeof harnesses !== "object" || Array.isArray(harnesses)) continue;
    const entries: Record<string, Wire.PlacementVerdict> = {};
    for (const [harness, raw] of Object.entries(harnesses as Record<string, unknown>)) {
      const e = (raw ?? {}) as Record<string, unknown>;
      const reason = optional(e.reason);
      const logins = (Array.isArray(e.logins) ? e.logins : []).flatMap((l): Wire.DeniedLogin[] => {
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

/** Per place, per harness that can run headless there, whether headless is the default. */
function parseHeadless(value: unknown): { headless: NonNullable<Wire.LaunchOptions["headless"]> } | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const headless: NonNullable<Wire.LaunchOptions["headless"]> = {};
  for (const [place, harnesses] of Object.entries(value as Record<string, unknown>)) {
    if (!harnesses || typeof harnesses !== "object" || Array.isArray(harnesses)) continue;
    const entries: Record<string, boolean> = {};
    for (const [harness, raw] of Object.entries(harnesses as Record<string, unknown>)) {
      if (typeof raw === "boolean") entries[harness] = raw;
    }
    if (Object.keys(entries).length) headless[place] = entries;
  }
  return Object.keys(headless).length ? { headless } : undefined;
}

/** Per place, per harness that says so, what it starts with when nothing is picked. */
function parseDefaults(value: unknown): { defaults: NonNullable<Wire.LaunchOptions["defaults"]> } | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const defaults: NonNullable<Wire.LaunchOptions["defaults"]> = {};
  for (const [place, harnesses] of Object.entries(value as Record<string, unknown>)) {
    if (!harnesses || typeof harnesses !== "object" || Array.isArray(harnesses)) continue;
    const said: Record<string, Wire.StartDefault[]> = {};
    for (const [harness, list] of Object.entries(harnesses as Record<string, unknown>)) said[harness] = (Array.isArray(list) ? list : []).map(parseDefault);
    defaults[place] = said;
  }
  return Object.keys(defaults).length ? { defaults } : undefined;
}

function parseDefault(value: unknown): Wire.StartDefault {
  const raw = (value ?? {}) as Record<string, unknown>;
  const [folder, model, name, effort] = [raw.folder, raw.model, raw.name, raw.effort].map(optional);
  const login = parseLogin(raw.login);
  const efforts = Object.fromEntries(Object.entries(raw.efforts && typeof raw.efforts === "object" ? raw.efforts : {}).filter((e): e is [string, string] => !!optional(e[1])));
  return { ...(folder ? { folder } : {}), ...(login ? { login } : {}), ...(model ? { model } : {}), ...(name ? { name } : {}), ...(effort ? { effort } : {}), ...(Object.keys(efforts).length ? { efforts } : {}) };
}

/** Whether `provider` can run headless on `worker` (or `"host"` when unset), per `launch_options.headless`. */
export function canHeadlessOn(
  options: LaunchOptions | undefined,
  worker: string | undefined,
  own: string | undefined,
  provider: string | undefined,
): boolean {
  if (!provider || !options?.headless) return false;
  const place = worker || "host";
  const map =
    options.headless[place] ??
    (own && place === own ? options.headless.host : undefined) ??
    (place === "host" && own ? options.headless[own] : undefined);
  return map ? provider in map : false;
}

export const sameLogin = (a: Login | undefined, b: Login | undefined): boolean => !!a && !!b && a.provider === b.provider && a.source === b.source;

/** A login as a picker lists it, one that cannot be picked with why. */
export interface RowLogin extends Login {
  label: string;
  allowed: boolean;
  reason: string | null;
  selected: boolean;
}

/** The logins a running agent can go on with, the one it runs on selected; empty until that is known, or with no other. */
export function runningLogins(
  options: LaunchOptions | undefined,
  agent: { provider: string; worker?: string; own?: string; login?: Login; logins?: readonly Login[]; host?: string },
): RowLogin[] {
  return options ? (JSON.parse(kit.runningLogins(JSON.stringify(options), JSON.stringify(agent))) as RowLogin[]) : [];
}

/** An agent's logins as `info` gives them, on `host`: "Claude on the coordinator · Codex on desk". */
export function loginsLine(logins: readonly Wire.AgentLogin[] | undefined, host?: string): string | undefined {
  return logins?.length ? logins.map((login) => loginWords(login, host)).join(" · ") : undefined;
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
  const raw = (value ?? {}) as { default_provider?: unknown; ephemeral_after_ms?: unknown; providers?: unknown; project_teams?: unknown; placement?: unknown; headless?: unknown; defaults?: unknown };
  const providers = (Array.isArray(raw.providers) ? raw.providers : []).flatMap((entry): LaunchProvider[] => {
    const p = (entry ?? {}) as Record<string, unknown>;
    if (typeof p.provider !== "string" || !p.provider) return [];
    const logins = parseLogins(p.logins);
    const default_login = parseLogin(p.default_login);
    return [{ provider: p.provider, models: parseModels(p.models), efforts: [], team: parseChoice(p.team), logins, ...(default_login ? { default_login } : {}) }];
  });
  return withHarnesses(
    {
      default_provider: typeof raw.default_provider === "string" ? raw.default_provider : "",
      ephemeral_after_ms: typeof raw.ephemeral_after_ms === "number" ? raw.ephemeral_after_ms : 30 * 60 * 1000,
      providers,
      ...(parseProjectTeams(raw.project_teams) ?? {}),
      ...(parsePlacement(raw.placement) ?? {}),
      ...(parseHeadless(raw.headless) ?? {}),
      ...(parseDefaults(raw.defaults) ?? {}),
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

/** What a start names where nothing is picked: a model, none for a harness that lists none, in words too, and an effort, none where it takes none. */
export interface StartWith {
  model: string | null;
  model_label: string;
  effort: string | null;
}

/** What `provider` offers beside `model`, on the app's `own` computer; for a manager's team, in the project `team` names, empty for none. */
export function launchOffer(options: LaunchOptions | undefined, harnesses: readonly Wire.Harness[], provider: string, { model, team, own }: { model?: string; team?: string; own?: string }): { default: StartWith; efforts: string[] } {
  return JSON.parse(kit.launchOffer(JSON.stringify(options ?? null), JSON.stringify(harnesses), provider, model, team, own)) as { default: StartWith; efforts: string[] };
}

/** Whether the options are worth asking again now `before` became `harnesses`: one that only now runs had not said what it starts with. */
export const defaultsMissing = (options: LaunchOptions | undefined, before: readonly Wire.Harness[], harnesses: readonly Wire.Harness[], own?: string): boolean =>
  !!options && kit.launchDefaultsMissing(JSON.stringify(options), JSON.stringify(before), JSON.stringify(harnesses), own);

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

/** Why the server would refuse a typed model, as it checks one; nothing when it would take it. */
export const modelProblem = (model: string): string | undefined => kit.launchModelProblem(model);

/** The `create` arguments for a choice: only what was chosen. */
export function choiceArgs(choice: Choice): { model?: string; effort?: string } {
  const model = choice.model.trim();
  return { ...(model ? { model } : {}), ...(choice.effort ? { effort: choice.effort } : {}) };
}

/** A choice left to the fallback, labelled with what that is when there is one: "Default (high)". */
export const defaultLabel = (fallback: string | undefined): string => kit.launchDefaultLabel(fallback || undefined);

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

/** Whether a chat's agent could take another model or effort: it runs here, not on a sandbox or another person's share. */
export function choicePossible(topic: Pick<Topic, "state" | "shared" | "sandbox"> | undefined): boolean {
  return !!topic && topic.state !== "exited" && !topic.shared && !topic.sandbox;
}

/** Whether it takes one now: its provider changes them live too. */
export function choiceOffered(topic: Pick<Topic, "state" | "shared" | "sandbox"> | undefined, choices: LaunchProvider | undefined): boolean {
  return choicePossible(topic) && choices?.live === true;
}

/** `agents set_choice`'s reply; nothing when it cannot be read. */
export function parseChoiceChange(value: unknown): Wire.AgentChoiceChange | undefined {
  const raw = (value ?? {}) as Record<string, unknown>;
  if (typeof raw.queued !== "boolean" || typeof raw.saved !== "boolean") return undefined;
  const model = optional(raw.model);
  const effort = optional(raw.effort);
  return { ...(model ? { model } : {}), ...(effort ? { effort } : {}), queued: raw.queued, saved: raw.saved, ...(raw.switching === true ? { switching: true } : {}) };
}

/** What the owner is told once the agent took a change, or will once its turn ends. */
export function choiceSummary(change: Wire.AgentChoiceChange, provider?: LaunchProvider): string {
  return kit.launchChoiceSummary(change.model && modelName(provider, change.model), change.effort, change.queued);
}

/** A folder as the owner reads it: the home folder as `~`. */
export const shortPath = (path: string): string => kit.launchShortPath(path);

/**
 * The projects matching a search, best first: a name starting with it, then a
 * name containing it, then a folder containing it, each in the server's order
 * (most recently used first). Every project, in that order, without a search.
 */
export function rankProjects<P extends ProjectSession>(projects: readonly P[], query: string): P[] {
  return [...kit.launchSearch(JSON.stringify(projects.map((p: LaunchProject) => [launchTitle(p), p.cwd])), query)].map((i) => projects[i]);
}

/** The projects a new agent can start in: Chats first, then the server's, then those others share. */
export function launchProjects(all: readonly ProjectSession[], shared: readonly SharedProject[] = []): LaunchProject[] {
  // Chats is offered once, as its record: each chat there gets a new folder the worker makes.
  const chats: LaunchProject = { ...(all.find((p) => p.chats) ?? CHATS_PROJECT), chats: true };
  const projects = all.filter((p) => !p.chats && p.name !== CHATS);
  // An agent in a project another person shares starts at the sharer's, named by the project's group here.
  return [chats, ...projects, ...shared.map((g) => ({ name: g.name, cwd: "", group: g.id, by: g.sharedBy }))];
}

/** A project another person shares whose Vendetta is linked, as its group names it. */
export interface SharedProject {
  id: string;
  name: string;
  sharedBy: string;
}

/** The projects others share with this person while their Vendetta is linked, as each group says. */
export function sharedProjects(groups: Readonly<Record<string, ProjectGroup>>): SharedProject[] {
  return Object.values(groups).flatMap((g) => (g.sharedBy && g.sharedState === "linked" ? [{ id: g.id, name: g.name, sharedBy: g.sharedBy }] : []));
}

/** Chats as a new agent's project: no folder of its own to name. */
export const CHATS_PROJECT: LaunchProject = { name: CHATS, cwd: "", chats: true };

/** A project a new agent can start in; one another person shares names its `group` here and who shares it; `chats` is Chats. */
export type LaunchProject = ProjectSession & { group?: string; by?: string; chats?: true; /** Picked, and no longer listed since. */ gone?: true; /** Its sharer shares it no more. */ unshared?: boolean };

/** A project's key among those offered: a shared one may have an own one's name. */
export const launchKey = (p: LaunchProject) => p.group ?? p.name;

/** Its title, as lists and routes name it: a shared one's says its sharer. */
export const launchTitle = (p: LaunchProject) => groupTitle({ name: p.name, sharedBy: p.by });

/**
 * Where a new or resumed agent starts: in a sandbox project's
 * sandbox; in the project, for a person who uses Vendetta only through its apps;
 * or, for the admin's own projects, in the project's Agents window on the host.
 */
export type LaunchPlace = "sandbox" | "app" | "terminal";

export function launchPlace(admin: boolean | undefined, sandbox: boolean): LaunchPlace {
  return sandbox ? "sandbox" : admin ? "terminal" : "app";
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
  if (from !== undefined) return projects.find((p) => launchTitle(p) === from);
  return projects.find((p) => p.chats) ?? projects.find((p) => !p.by) ?? projects[0];
}

/** What Delete asks of these chats, by title: "Delete Release?", and what goes and what stays. */
export function deletionWords(titles: readonly string[]): { question: string; message: string } {
  return JSON.parse(kit.launchDeletionWords(JSON.stringify(titles))) as { question: string; message: string };
}
