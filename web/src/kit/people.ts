// People and what is shared with them, as the People screens read it: one
// overview per screen, sharing items with where each comes from, and the
// pickers' sources.
import { arr, bool, num, obj, str } from "./models";

/** Who a share is on: everyone, a person, or a project (mine, or a person's). */
export type Target = { kind: "everyone" } | { kind: "person"; person: string } | { kind: "project"; project: string; owner?: string };

/** What is shared: `claude`, `git`, `voice`, `skill:NAME`, `mcp:NAME`, `vault:REF`, `item:REF`. */
export type What = string;
export type Kind = "claude" | "git" | "voice" | "skill" | "mcp" | "vault" | "item";

/** Where a resolved item comes from. */
export type Source = "everyone" | "person" | "project";

export interface SharedItem {
  what: What;
  label: string;
  from: Source;
}

export type AddressState = "live" | "fix" | "offline";
export interface FixStep {
  label: string;
  detail?: string;
  url?: string;
  copy?: string;
}
export interface Address {
  state: AddressState;
  url: string;
  steps: FixStep[];
  note?: string;
}

export type PersonStatus = "online" | "offline" | "starting";

export interface PersonProject {
  name: string;
  /** Whose it is: theirs, or mine. */
  mine: boolean;
  /** Shared across: theirs with me, or mine with them. */
  shared: boolean;
}

export interface OverviewPerson {
  name: string;
  display: string;
  status: PersonStatus;
  outdated: boolean;
  github?: string;
  master: boolean;
  address: Address;
  projects: PersonProject[];
  sharing: SharedItem[];
}

export interface ProjectInfo {
  name: string;
  /** The person who made it; none for mine. */
  owner?: string;
  container: boolean;
  /** Mine: the people it is shared with. */
  sharedWith: string[];
  /** Resolved: Everyone's and its owner's (dimmed on screen), then its own. */
  sharing: SharedItem[];
}

export interface Overview {
  admin: boolean;
  me: { name: string; display: string };
  everyone: SharedItem[];
  people: OverviewPerson[];
  projects: ProjectInfo[];
}

const SOURCES: Source[] = ["everyone", "person", "project"];
const STATUSES: PersonStatus[] = ["online", "offline", "starting"];
const ADDRESS: AddressState[] = ["live", "fix", "offline"];

export function kindOf(what: What): Kind {
  const i = what.indexOf(":");
  return (i < 0 ? what : what.slice(0, i)) as Kind;
}
export function nameOf(what: What): string {
  const i = what.indexOf(":");
  return i < 0 ? what : what.slice(i + 1);
}

function parseItems(value: unknown): SharedItem[] {
  return arr(value).flatMap((v): SharedItem[] => {
    const f = obj(v);
    const what = str(f.what);
    const from = str(f.from) as Source;
    if (!what || !SOURCES.includes(from)) return [];
    return [{ what, label: str(f.label) ?? nameOf(what), from }];
  });
}

function parseAddress(value: unknown): Address {
  const f = obj(value);
  const state = str(f.state) as AddressState;
  return {
    state: ADDRESS.includes(state) ? state : "offline",
    url: str(f.url) ?? "",
    note: str(f.note),
    steps: arr(f.steps).flatMap((s): FixStep[] => {
      const g = obj(s);
      const label = str(g.label);
      return label ? [{ label, detail: str(g.detail), url: str(g.url), copy: str(g.copy) }] : [];
    }),
  };
}

export function parseOverview(value: unknown): Overview | undefined {
  const f = obj(value);
  const me = obj(f.me);
  const name = str(me.name);
  if (!name) return undefined;
  return {
    admin: bool(f.admin) ?? false,
    me: { name, display: str(me.display_name) ?? name },
    everyone: parseItems(obj(f.everyone).sharing),
    people: arr(f.people).flatMap((v): OverviewPerson[] => {
      const p = obj(v);
      const pname = str(p.name);
      if (!pname) return [];
      const status = str(p.status) as PersonStatus;
      return [
        {
          name: pname,
          display: str(p.display_name) ?? pname,
          status: STATUSES.includes(status) ? status : "offline",
          outdated: bool(p.outdated) ?? false,
          github: str(p.github),
          master: bool(p.master) ?? false,
          address: parseAddress(p.address),
          projects: arr(p.projects).flatMap((x): PersonProject[] => {
            const g = obj(x);
            const n = str(g.name);
            return n ? [{ name: n, mine: str(g.owner) === "me", shared: bool(g.shared) ?? false }] : [];
          }),
          sharing: parseItems(p.sharing),
        },
      ];
    }),
    projects: arr(f.projects).flatMap((v): ProjectInfo[] => {
      const p = obj(v);
      const n = str(p.name);
      if (!n) return [];
      return [{ name: n, owner: str(p.owner), container: bool(p.container) ?? false, sharedWith: arr(p.shared_with).flatMap((s) => (str(s) ? [str(s)!] : [])), sharing: parseItems(p.sharing) }];
    }),
  };
}

// MARK: Pickers

export type PickerKind = "skill" | "mcp" | "pass";

export interface SourceEntry {
  what: What;
  label: string;
  detail?: string;
  /** Why it can't be shared; it shows unticked and greyed. */
  refused?: string;
  /** The person has one of the same name, which wins. */
  clash?: string;
  /** A vault's item count. */
  count?: number;
}

export function parseSources(value: unknown): SourceEntry[] {
  return arr(obj(value).items).flatMap((v): SourceEntry[] => {
    const f = obj(v);
    const what = str(f.what);
    if (!what) return [];
    return [{ what, label: str(f.label) ?? nameOf(what), detail: str(f.detail), refused: str(f.refused), clash: str(f.clash), count: num(f.count) }];
  });
}

// MARK: Words

export function targetArg(t: Target): Record<string, unknown> {
  if (t.kind === "everyone") return { everyone: true };
  if (t.kind === "person") return { person: t.person };
  return t.owner ? { project: t.project, owner: t.owner } : { project: t.project };
}

export const BASICS = ["claude", "git", "voice"] as const;

const BASIC_LABEL: Record<string, string> = { claude: "Claude", git: "Git", voice: "Voice" };

/** One line of what someone gets: "Claude · Git · Voice · 3 more". */
export function summary(items: SharedItem[]): string {
  const basics = BASICS.filter((b) => items.some((i) => i.what === b)).map((b) => BASIC_LABEL[b]);
  const rest = items.filter((i) => !(BASICS as readonly string[]).includes(i.what));
  if (!basics.length && !rest.length) return "Nothing shared";
  if (!basics.length) return rest.length <= 2 ? rest.map((r) => r.label).join(" · ") : `${rest[0].label} · ${rest.length - 1} more`;
  if (!rest.length) return basics.join(" · ");
  if (rest.length === 1 && basics.length < 3) return [...basics, rest[0].label].join(" · ");
  return `${basics.join(" · ")} · ${rest.length} more`;
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

/** Items of a kind in a resolved list; passwords are vaults and single items both. */
export function ofKind(items: SharedItem[], kind: PickerKind): SharedItem[] {
  return items.filter((i) => (kind === "pass" ? kindOf(i.what) === "vault" || kindOf(i.what) === "item" : kindOf(i.what) === kind));
}
