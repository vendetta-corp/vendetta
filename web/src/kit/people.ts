// People and what is shared with them: `people_overview` as the People
// screens read it (docs/dev/plans/sharing.md, "App methods"), in the wire's
// types, with what a screen needs always there; and the pickers' sources.
import { arr, bool, obj, str } from "./models";
import { type Job, parseConnect, parseJobs } from "./sharing";
import type * as Wire from "./wire";

export { parseConnect };
export type Connect = Wire.Connect;
export type Item = Wire.SharingItem;
export type MyProject = Wire.MyProject;
export type SourceEntry = Wire.SourceItem;

/** A person as the screens read them: their lists, line, and address always set. */
export type Person = Wire.OverviewPerson & {
  address: Wire.Address;
  line: string;
  master_off_confirm: string;
  sharing: Item[];
  project_sharing: Record<string, Item[]>;
};

export type LoginSource = Wire.LoginSource;
export type Login = Wire.SharingLogin;

export type Overview = Omit<Wire.PeopleOverview, "people" | "projects" | "jobs" | "admin" | "host"> & {
  people: Person[];
  /** My sandbox projects' resolved lists. */
  projects: Record<string, Item[]>;
  jobs: Job[];
  admin?: Wire.AdminSharing & { project_sharing: Record<string, Item[]> };
  /** The agents this worker starts on its own host. */
  host?: { sharing: Item[] };
};

/** A store target: `everyone`, `host` (this worker's own agents), `person:NAME`, `project:NAME` (mine), `project:PERSON/NAME`. */
export type Target = string;
export const personTarget = (name: string): Target => `person:${name}`;
export const projectTarget = (project: string, owner?: string): Target => (owner ? `project:${owner}/${project}` : `project:${project}`);

const KINDS: Wire.SharingKind[] = ["claude", "codex", "agy", "git", "voice", "skill", "mcp", "tool", "vault", "item"];
const SOURCES: Wire.SharingSource[] = ["everyone", "person", "project"];
const ITEM_STATES: Wire.SharingState[] = ["ok", "own", "unavailable", "gone"];
const STATUSES: Wire.PersonStatus[] = ["online", "offline", "setting_up", "removing"];
const ADDRESS: Wire.AddressState[] = ["live", "fix", "offline"];
const SANDBOX_STATES: Wire.SandboxProjectState[] = ["running", "stopped", "unreachable", "unavailable", "absent", "updating", "starting"];
const SOURCE_STATES: Wire.SourceState[] = ["ok", "refused", "failed", "own", "locked"];
const JOB_STATES: Wire.JobState[] = ["running", "done", "failed"];
const LOGIN_SOURCES: LoginSource[] = ["own", "coordinator"];

const strs = (value: unknown): string[] => arr(value).flatMap((v) => (typeof v === "string" ? [v] : []));
const sources = (value: unknown): Wire.SharingSource[] => strs(value).filter((s): s is Wire.SharingSource => SOURCES.includes(s as Wire.SharingSource));
const one = <T extends string>(value: unknown, known: readonly T[], fallback: T): T => (known.includes(value as T) ? (value as T) : fallback);

/** A list's items; one this client cannot read is left out. */
export function parseItems(value: unknown): Item[] {
  return arr(value).flatMap((v): Item[] => {
    const f = obj(v);
    const what = str(f.what);
    const kind = str(f.kind) as Wire.SharingKind;
    if (!what || !KINDS.includes(kind)) return [];
    const detail = str(f.detail);
    const restart = strs(f.restart);
    const login = kind === "claude" ? parseLogin(f.login) : undefined;
    return [
      {
        what,
        kind,
        title: str(f.title) ?? what,
        ...(detail ? { detail } : {}),
        sources: sources(f.sources),
        here: bool(f.here) ?? false,
        state: one(f.state, ITEM_STATES, "ok"),
        ...(restart.length ? { restart } : {}),
        ...(f.always === true ? { always: true } : {}),
        ...(login ? { login } : {}),
      },
    ];
  });
}

/** A Claude item's `login`; one naming a source this client does not know is left out, so no choice is offered. */
function parseLogin(value: unknown): Login | undefined {
  const f = obj(value);
  const known = (v: unknown) => LOGIN_SOURCES.includes(v as LoginSource);
  if (!known(f.uses) || !known(f.default)) return undefined;
  if (f.here !== undefined && f.here !== null && !known(f.here)) return undefined;
  return { uses: f.uses as LoginSource, ...(known(f.here) ? { here: f.here as LoginSource } : {}), default: f.default as LoginSource, choose: f.choose === true };
}

function parseLists(value: unknown): Record<string, Item[]> {
  return Object.fromEntries(Object.entries(obj(value)).map(([k, v]) => [k, parseItems(v)]));
}

function parseFix(value: unknown): Wire.AddressFix | undefined {
  const f = obj(value);
  const title = str(f.title);
  if (!title) return undefined;
  const note = str(f.note);
  return {
    title,
    ...(note ? { note } : {}),
    steps: arr(f.steps).flatMap((s): Wire.FixStep[] => {
      const g = obj(s);
      const label = str(g.label);
      if (!label) return [];
      const step: Wire.FixStep = { label };
      for (const key of ["detail", "url", "copy"] as const) {
        const text = str(g[key]);
        if (text) step[key] = text;
      }
      return [step];
    }),
  };
}

function parseSetup(value: unknown): Wire.PersonSetup | undefined {
  const f = obj(value);
  const job = str(f.job);
  if (!job) return undefined;
  const step = str(f.step);
  const error = str(f.error);
  return { job, ...(step ? { step } : {}), state: one(f.state, JOB_STATES, "running"), ...(error ? { error } : {}) };
}

function parsePerson(v: unknown): Person[] {
  const p = obj(v);
  const name = str(p.name);
  if (!name) return [];
  const address = obj(p.address);
  const setup = parseSetup(p.setup);
  const fix = parseFix(p.fix);
  const account = str(p.account);
  return [
    {
      name,
      display_name: str(p.display_name) ?? name,
      status: one(p.status, STATUSES, "offline"),
      ...(setup ? { setup } : {}),
      outdated: bool(p.outdated) ?? false,
      master: bool(p.master) ?? false,
      master_off_confirm: str(p.master_off_confirm) ?? "Their Master stops until you turn it on again.",
      address: { state: one(address.state, ADDRESS, "offline"), url: str(address.url) ?? "" },
      ...(fix ? { fix } : {}),
      ...(account ? { account } : {}),
      line: str(p.line) ?? "",
      projects: arr(p.projects).flatMap((x): Wire.PersonProject[] => {
        const g = obj(x);
        const n = str(g.name);
        const owner = str(g.owner);
        if (!n || !owner) return [];
        const share = str(g.share);
        return [{ name: n, owner, ...(bool(g.shared_with_me) ? { shared_with_me: true } : {}), ...(share ? { share } : {}), state: one(g.state, SANDBOX_STATES, "absent") }];
      }),
      project_sharing: parseLists(p.project_sharing),
      sharing: parseItems(p.sharing),
    },
  ];
}

function parseMyProject(x: unknown): MyProject[] {
  const g = obj(x);
  const name = str(g.name);
  if (!name) return [];
  const folder = str(g.folder);
  return [
    {
      name,
      sandbox: bool(g.sandbox) ?? false,
      ...(str(g.state) ? { state: one(g.state, SANDBOX_STATES, "absent") } : {}),
      ...(folder ? { folder } : {}),
      shared_with: arr(g.shared_with).flatMap((s): Wire.SharedWith[] => {
        const h = obj(s);
        const person = str(h.person);
        return person ? [{ person, display_name: str(h.display_name) ?? person, share: str(h.share) ?? "" }] : [];
      }),
    },
  ];
}

export function parseOverview(value: unknown): Overview | undefined {
  const f = obj(value);
  const me = obj(f.me);
  const name = str(me.name);
  if (!name) return undefined;
  const everyone = obj(f.everyone);
  const available = obj(f.available);
  const admin = obj(f.admin);
  const adminName = str(admin.name);
  const host = obj(f.host);
  return {
    me: { name, display_name: str(me.display_name) ?? name, admin: bool(me.admin) ?? false, line: str(me.line) ?? "", projects: arr(me.projects).flatMap(parseMyProject) },
    ...(f.everyone ? { everyone: { sharing: parseItems(everyone.sharing), line: str(everyone.line) ?? "" } } : {}),
    ...(f.host ? { host: { sharing: parseItems(host.sharing) } } : {}),
    people: arr(f.people).flatMap(parsePerson),
    projects: parseLists(f.projects),
    ...(f.available
      ? { available: { claude: bool(available.claude) ?? false, git: bool(available.git) ?? false, voice: bool(available.voice) ?? false, skills: bool(available.skills) ?? false, passwords: bool(available.passwords) ?? false } }
      : {}),
    jobs: parseJobs({ jobs: f.jobs }),
    ...(adminName ? { admin: { name: adminName, display_name: str(admin.display_name) ?? adminName, sharing: parseItems(admin.sharing), project_sharing: parseLists(admin.project_sharing) } } : {}),
  };
}

// MARK: Pickers

export type PickerKind = "skill" | "mcp" | "pass";

/** `sharing sources`' items, or `sharing search`'s (which are all `ok`). */
export function parseSources(value: unknown): SourceEntry[] {
  return arr(obj(value).items).flatMap((v): SourceEntry[] => {
    const f = obj(v);
    const what = str(f.what);
    if (!what) return [];
    const detail = str(f.detail);
    const reason = str(f.reason);
    return [{ what, title: str(f.title) ?? what, ...(detail ? { detail } : {}), state: one(f.state, SOURCE_STATES, "ok"), ...(reason ? { reason } : {}), on: bool(f.on) ?? false, sources: sources(f.sources) }];
  });
}

// MARK: Claude's login source

/** "This worker" or "Coordinator". */
export const loginTitle = (source: LoginSource): string => (source === "own" ? "This worker" : "Coordinator");

/** The source menu's label: the one chosen here, else "Default · This worker". */
export const loginShown = (login: Login): string => (login.here ? loginTitle(login.here) : `Default · ${loginTitle(login.uses)}`);

/** The menu's default entry: "Default (Coordinator)". */
export const loginDefaultTitle = (login: Login): string => `Default (${loginTitle(login.default)})`;

/** Claude's source choice, when there is one to make. */
export const loginChoice = (item: Item | undefined): Login | undefined => (item?.kind === "claude" && item.login?.choose ? item.login : undefined);

/** The item a basic row shows: Claude from any source (`claude@own`) is Claude's. */
export const basicItem = (items: Item[], kind: "claude" | "codex" | "agy" | "git" | "voice"): Item | undefined => items.find((i) => (kind === "claude" ? i.kind === "claude" : i.what === kind));

// MARK: Words

/** An address as the screens show it: no scheme, no trailing slash. Copy takes the full URL. */
export function shownAddress(url: string): string {
  return url.replace(/^https?:\/\//, "").replace(/\/$/, "");
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

/** Items a picker covers; passwords are whole vaults and single items. */
export function ofKind(items: Item[], kind: PickerKind): Item[] {
  return items.filter((i) => (kind === "pass" ? i.kind === "vault" || i.kind === "item" : kind === "mcp" ? i.kind === "mcp" || i.kind === "tool" : i.kind === kind));
}

/** The worker's tool picker for `target` (src/tools/page.rs): Everyone, a person, or one of my projects; a person's project has none. */
export function toolsPage(target: Target): string | undefined {
  if (target === "everyone") return "tools-_everyone";
  if (target.startsWith("person:")) return `tools-${target.slice(7)}`;
  if (target.startsWith("project:") && !target.slice(8).includes("/")) return `tools-_project-${target.slice(8)}`;
  return undefined;
}
