// People and what is shared with them, as `people_overview` gives it
// (docs/dev/plans/sharing.md, "App methods"): one read for every People screen,
// resolved sharing items with their sources, and the pickers' sources.
// Hand-written until crates/app-wire generates these.
import { arr, bool, obj, str } from "./models";
import { type Job, parseJobs } from "./sharing";

/** A store target: `everyone`, `person:NAME`, `project:NAME` (mine), `project:PERSON/NAME`. */
export type Target = string;
export const everyone: Target = "everyone";
export const personTarget = (name: string): Target => `person:${name}`;
export const projectTarget = (project: string, owner?: string): Target => (owner ? `project:${owner}/${project}` : `project:${project}`);

export type Kind = "claude" | "git" | "voice" | "skill" | "mcp" | "vault" | "item";
export type Source = "everyone" | "person" | "project";
export type ItemState = "ok" | "own" | "unavailable" | "gone";

/** One resolved entry of a Sharing list. */
export interface Item {
  what: string;
  kind: Kind;
  title: string;
  detail: string;
  /** Widest first. */
  sources: Source[];
  /** Set on the target this list belongs to: its switch turns it off. */
  here: boolean;
  state: ItemState;
  /** Running projects that take it at their next restart. */
  restart: string[];
}

export interface FixStep {
  label: string;
  detail?: string;
  url?: string;
  copy?: string;
}
export interface Fix {
  title: string;
  steps: FixStep[];
  note?: string;
}

export type AddressState = "live" | "fix" | "offline";
export type PersonStatus = "online" | "offline" | "setting_up" | "removing";

export interface PersonProject {
  name: string;
  /** Mine shared with them, else theirs. */
  mine: boolean;
  sharedWithMe: boolean;
  /** The share's id: received for theirs, given for mine. */
  share?: string;
  state: string;
}

export interface Person {
  name: string;
  display: string;
  status: PersonStatus;
  setup?: { job: string; step?: string; state: string; error?: string };
  outdated: boolean;
  master: boolean;
  masterOffConfirm: string;
  address: { state: AddressState; url: string };
  fix?: Fix;
  account?: string;
  line: string;
  projects: PersonProject[];
  projectSharing: Record<string, Item[]>;
  sharing: Item[];
}

export interface MyProject {
  name: string;
  container: boolean;
  state?: string;
  folder?: string;
  sharedWith: { person: string; display: string; share: string }[];
}

/** On a person's worker: what the admin gives them, read-only. */
export interface FromAdmin {
  name: string;
  display: string;
  sharing: Item[];
  projectSharing: Record<string, Item[]>;
}

export interface Overview {
  me: { name: string; display: string; admin: boolean; line: string; projects: MyProject[] };
  everyone?: { sharing: Item[]; line: string };
  people: Person[];
  /** My container projects' resolved lists. */
  projects: Record<string, Item[]>;
  available: { claude: boolean; git: boolean; voice: boolean; skills: boolean; passwords: boolean };
  admin?: FromAdmin;
  /** People's jobs, as `jobs` gives them. */
  jobs: Job[];
}

const KINDS: Kind[] = ["claude", "git", "voice", "skill", "mcp", "vault", "item"];
const SOURCES: Source[] = ["everyone", "person", "project"];
const ITEM_STATES: ItemState[] = ["ok", "own", "unavailable", "gone"];
const STATUSES: PersonStatus[] = ["online", "offline", "setting_up", "removing"];
const ADDRESS: AddressState[] = ["live", "fix", "offline"];

const strs = (value: unknown): string[] => arr(value).flatMap((v) => (typeof v === "string" ? [v] : []));

export function parseItems(value: unknown): Item[] {
  return arr(value).flatMap((v): Item[] => {
    const f = obj(v);
    const what = str(f.what);
    const kind = str(f.kind) as Kind;
    if (!what || !KINDS.includes(kind)) return [];
    const state = str(f.state) as ItemState;
    return [
      {
        what,
        kind,
        title: str(f.title) ?? what,
        detail: str(f.detail) ?? "",
        sources: strs(f.sources).filter((s): s is Source => SOURCES.includes(s as Source)),
        here: bool(f.here) ?? false,
        state: ITEM_STATES.includes(state) ? state : "ok",
        restart: strs(f.restart),
      },
    ];
  });
}

function parseLists(value: unknown): Record<string, Item[]> {
  return Object.fromEntries(Object.entries(obj(value)).map(([k, v]) => [k, parseItems(v)]));
}

function parseFix(value: unknown): Fix | undefined {
  const f = obj(value);
  const title = str(f.title);
  if (!title) return undefined;
  return {
    title,
    note: str(f.note),
    steps: arr(f.steps).flatMap((s): FixStep[] => {
      const g = obj(s);
      const label = str(g.label);
      return label ? [{ label, detail: str(g.detail), url: str(g.url), copy: str(g.copy) }] : [];
    }),
  };
}

function parsePerson(v: unknown): Person[] {
  const p = obj(v);
  const name = str(p.name);
  if (!name) return [];
  const status = str(p.status) as PersonStatus;
  const address = obj(p.address);
  const addressState = str(address.state) as AddressState;
  const setup = obj(p.setup);
  return [
    {
      name,
      display: str(p.display_name) ?? name,
      status: STATUSES.includes(status) ? status : "offline",
      setup: str(setup.job) ? { job: str(setup.job)!, step: str(setup.step), state: str(setup.state) ?? "running", error: str(setup.error) } : undefined,
      outdated: bool(p.outdated) ?? false,
      master: bool(p.master) ?? false,
      masterOffConfirm: str(p.master_off_confirm) ?? "Their Master stops until you turn it on again.",
      address: { state: ADDRESS.includes(addressState) ? addressState : "offline", url: str(address.url) ?? "" },
      fix: parseFix(p.fix),
      account: str(p.account),
      line: str(p.line) ?? "",
      projects: arr(p.projects).flatMap((x): PersonProject[] => {
        const g = obj(x);
        const n = str(g.name);
        if (!n) return [];
        return [{ name: n, mine: str(g.owner) === "me", sharedWithMe: bool(g.shared_with_me) ?? false, share: str(g.share), state: str(g.state) ?? "absent" }];
      }),
      projectSharing: parseLists(p.project_sharing),
      sharing: parseItems(p.sharing),
    },
  ];
}

export function parseOverview(value: unknown): Overview | undefined {
  const f = obj(value);
  const me = obj(f.me);
  const name = str(me.name);
  if (!name) return undefined;
  const everyoneField = obj(f.everyone);
  const available = obj(f.available);
  const admin = obj(f.admin);
  return {
    me: {
      name,
      display: str(me.display_name) ?? name,
      admin: bool(me.admin) ?? false,
      line: str(me.line) ?? "",
      projects: arr(me.projects).flatMap((x): MyProject[] => {
        const g = obj(x);
        const n = str(g.name);
        if (!n) return [];
        return [
          {
            name: n,
            container: bool(g.container) ?? false,
            state: str(g.state),
            folder: str(g.folder),
            sharedWith: arr(g.shared_with).flatMap((s) => {
              const h = obj(s);
              const person = str(h.person);
              return person ? [{ person, display: str(h.display_name) ?? person, share: str(h.share) ?? "" }] : [];
            }),
          },
        ];
      }),
    },
    everyone: f.everyone ? { sharing: parseItems(everyoneField.sharing), line: str(everyoneField.line) ?? "" } : undefined,
    people: arr(f.people).flatMap(parsePerson),
    projects: parseLists(f.projects),
    available: {
      claude: bool(available.claude) ?? false,
      git: bool(available.git) ?? false,
      voice: bool(available.voice) ?? false,
      skills: bool(available.skills) ?? false,
      passwords: bool(available.passwords) ?? false,
    },
    jobs: parseJobs({ jobs: f.jobs }),
    admin: str(admin.name) ? { name: str(admin.name)!, display: str(admin.display_name) ?? str(admin.name)!, sharing: parseItems(admin.sharing), projectSharing: parseLists(admin.project_sharing) } : undefined,
  };
}

// MARK: Pickers

export type PickerKind = "skill" | "mcp" | "pass";

export interface SourceEntry {
  what: string;
  title: string;
  detail: string;
  /** `ok`, `refused` (with `reason`), `failed`, `own`, `locked`. */
  state: string;
  reason?: string;
  on: boolean;
  sources: Source[];
}

export function parseSources(value: unknown): SourceEntry[] {
  return arr(obj(value).items).flatMap((v): SourceEntry[] => {
    const f = obj(v);
    const what = str(f.what);
    if (!what) return [];
    return [
      {
        what,
        title: str(f.title) ?? what,
        detail: str(f.detail) ?? "",
        state: str(f.state) ?? "ok",
        reason: str(f.reason),
        on: bool(f.on) ?? false,
        sources: strs(f.sources).filter((s): s is Source => SOURCES.includes(s as Source)),
      },
    ];
  });
}

// MARK: Words

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

/** Items a picker covers; passwords are whole vaults and single items. */
export function ofKind(items: Item[], kind: PickerKind): Item[] {
  return items.filter((i) => (kind === "pass" ? i.kind === "vault" || i.kind === "item" : i.kind === kind));
}

/** Where a dimmed item comes from: "From Everyone", "From Ana". */
export function fromWords(item: Item, owner?: string): string {
  const widest = item.sources[0];
  if (widest === "everyone") return "From Everyone";
  if (widest === "person") return `From ${owner ?? "their list"}`;
  return "On this project";
}

// MARK: Connect

export interface Connect {
  url: string;
  code: string;
  qr: string;
  expiresMs: number;
  invite: string;
  fallbackUrl?: string;
}

export function parseConnect(value: unknown): Connect | undefined {
  const f = obj(value);
  const code = str(f.code);
  const url = str(f.url);
  if (!code || !url) return undefined;
  return { url, code, qr: str(f.qr) ?? url, expiresMs: Number(f.expires_ms) || 0, invite: str(f.invite) ?? `Open ${url} and enter ${code}.`, fallbackUrl: str(f.fallback_url) };
}
