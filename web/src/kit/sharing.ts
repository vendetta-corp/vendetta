// People, shares, sandbox projects, and jobs: what the app wire says of
// them, parsed so a value this client cannot read is left out rather than
// guessed (docs/app-protocol.md, People through Shares).
import * as kit from "./rust";
import { type AgentSandbox, arr, num, obj, str } from "./models";
import type * as Wire from "./wire";

export type PeerState = Wire.PeerState;

/** Only whole sandbox projects are shared, in full: shares carry no role or kind. */
export type SharedFrom = Wire.SharedFrom;
export type ShareTo = Wire.ShareTo;
export type Share = Wire.Share;
export type ReceivedShare = Wire.ReceivedShare;
export type Shares = Wire.Shares;
export type Person = Wire.Person;
/** A job; `title`, when the worker gives one, says what it does in place of its kind's words ("Turning the shared login on for Ana"). */
export type Job = Wire.Job;
export type Connect = Wire.Connect;
export type SandboxProject = Wire.SandboxProject;

const PEER_STATES: PeerState[] = ["linked", "unreachable"];

/** A link state this client does not know reads unreachable: never taken for one that takes input. */
const peerState = (value: unknown): PeerState => (PEER_STATES.includes(value as PeerState) ? (value as PeerState) : "unreachable");

/** A chat's or entry's `shared`: another person's, or none. */
export function parseShared(value: unknown): SharedFrom | undefined {
  if (value === undefined || value === null) return undefined;
  const f = obj(value);
  const by = str(f.by);
  if (!by) return undefined;
  return { by, state: peerState(f.state) };
}

/** A chat's `shares`: who this person shares its project with. */
export function parseShareTo(value: unknown): ShareTo[] {
  return arr(value).flatMap((item) => {
    const f = obj(item);
    const id = str(f.id);
    const name = str(f.name);
    return id && name ? [{ id, name }] : [];
  });
}

/**
 * What a project's list shows it as: a shared one is its own project, named
 * with its sharer, so it never merges with one of this person's of the same name.
 */
export function groupTitle(group: { name: string; sharedBy?: string }): string {
  return group.sharedBy ? `${group.name} · ${group.sharedBy}` : group.name;
}

export function parseShares(value: unknown): Shares {
  const f = obj(value);
  const given = arr(f.given).flatMap((item): Share[] => {
    const s = obj(item);
    const id = str(s.id);
    const project = str(s.project);
    const person = str(s.person);
    if (!id || !project || !person) return [];
    return [{ id, project, person, name: str(s.name) ?? person, created_ms: num(s.created_ms) ?? 0 }];
  });
  const received = arr(f.received).flatMap((item): ReceivedShare[] => {
    const s = obj(item);
    const id = str(s.id);
    const project = str(s.project);
    const by = str(s.by);
    const person = str(s.person);
    if (!id || !project || !by || !person) return [];
    const group = str(s.group);
    return [{ id, project, ...(group ? { group } : {}), by, person, state: peerState(s.state) }];
  });
  return { given, received };
}

export function parsePeople(value: unknown): Person[] {
  return arr(obj(value).people).flatMap((item) => {
    const p = obj(item);
    const name = str(p.name);
    if (!name) return [];
    return [{ name, display_name: str(p.display_name) || name, admin: p.admin === true, me: p.me === true, state: peerState(p.state) }];
  });
}

/** The people a share can name: everyone but this person. */
export const shareable = (people: Person[]): Person[] => people.filter((p) => !p.me);

const JOB_STATES: Wire.JobState[] = ["running", "done", "failed"];

export function parseJobs(value: unknown): Job[] {
  return arr(obj(value).jobs).flatMap((item): Job[] => {
    const j = obj(item);
    const id = str(j.id);
    const state = j.state as Wire.JobState;
    if (!id || !JOB_STATES.includes(state)) return [];
    const steps = arr(j.steps).filter((s): s is string => typeof s === "string");
    const error = str(j.error);
    const ended = num(j.ended_ms);
    // A done `people_add` carries the first connect card.
    const connect = parseConnect(j.connect);
    // No person: the admin's own sandbox. No step: starting.
    const person = str(j.person);
    const step = str(j.step);
    const labels = arr(j.labels).filter((s): s is string => typeof s === "string");
    const title = str(j.title);
    return [
      {
        id,
        kind: (str(j.kind) ?? "project_create") as Wire.JobKind,
        ...(title ? { title } : {}),
        ...(person ? { person } : {}),
        target: str(j.target) ?? "",
        ...(step ? { step } : {}),
        steps,
        labels,
        step_label: str(j.step_label) ?? "Starting",
        state,
        ...(error ? { error } : {}),
        started_ms: num(j.started_ms) ?? 0,
        ...(ended !== undefined ? { ended_ms: ended } : {}),
        ...(connect ? { connect } : {}),
      },
    ];
  });
}

export type StepState = "done" | "running" | "failed" | "waiting";

/**
 * Each step of a job, in the words the server sent, with how far it got: those before `step` done, `step` itself as the job is, the rest waiting.
 * A running job with no step yet is starting: every step waits; a failed one failed at its first.
 */
export function jobSteps(job: Job): { step: string; label: string; state: StepState }[] {
  const read = kit.sharingJobSteps(job.steps, job.labels ?? [], job.step ?? undefined, job.state);
  return job.steps.map((step, i) => ({ step, label: read[2 * i], state: read[2 * i + 1] as StepState }));
}

/**
 * The sandbox's error worth showing beside its state, as iOS's `shownError`:
 * any state's, but none while a start or stop settles, and none for a link
 * that merely ended ("channel closed"), which "Not reachable" already says.
 */
export function sandboxError(project: Pick<SandboxProject, "error" | "state">, settling: boolean): string | undefined {
  return settling ? undefined : kit.sandboxShownError(project.state, project.error?.trim() || undefined, undefined);
}

/** What a job does, as its row says: its own title ("Turning the shared login on for Ana"), else its kind's words ("Adding ana", "Updating everyone"), as iOS's `WireJob.title`. */
export function jobTitle(job: Pick<Job, "kind" | "target" | "title">): string {
  return job.title || kit.sharingJobTitle(job.kind, job.target);
}

/** The People screen's In progress: every person's add, update, or removal still running or failed, from any device, newest first. */
const PEOPLE_JOBS: string[] = ["people_add", "people_update", "people_remove"];
export function peopleJobs(jobs: readonly Job[] | undefined): Job[] {
  return (jobs ?? []).filter((j) => PEOPLE_JOBS.includes(j.kind) && (j.state === "running" || j.state === "failed")).sort((a, b) => b.started_ms - a.started_ms);
}


/** `people connect`'s answer, and a done add's: the address, a code, its QR, the invite. */
export function parseConnect(value: unknown): Connect | undefined {
  const f = obj(value);
  const code = str(f.code);
  const url = str(f.url);
  if (!code || !url) return undefined;
  const fallback = str(f.fallback_url);
  return { url, code, qr: str(f.qr) ?? url, expires_ms: num(f.expires_ms) ?? 0, invite: str(f.invite) ?? `Open ${url} and enter ${code}.`, ...(fallback ? { fallback_url: fallback } : {}) };
}

const SANDBOX_STATES: Wire.SandboxProjectState[] = ["running", "stopped", "unreachable", "unavailable", "absent", "updating", "starting"];
const ORIGINS: Wire.SandboxOrigin[] = ["existing", "new", "clone", "attached"];

export function parseSandboxProjects(value: unknown): SandboxProject[] {
  return arr(obj(value).projects).flatMap((item): SandboxProject[] => {
    const p = obj(item);
    const name = str(p.name);
    if (!name) return [];
    const state = SANDBOX_STATES.includes(p.state as Wire.SandboxProjectState) ? (p.state as Wire.SandboxProjectState) : "unreachable";
    const unfetched = arr(p.unfetched).filter((b): b is string => typeof b === "string");
    const shares = parseShareTo(p.shares);
    const error = str(p.error);
    const host = str(p.host);
    const memory = str(p.memory);
    return [
      {
        name,
        state,
        repo: str(p.repo) ?? "",
        origin: ORIGINS.includes(p.origin as Wire.SandboxOrigin) ? (p.origin as Wire.SandboxOrigin) : "existing",
        image_current: p.image_current !== false,
        agents: num(p.agents) ?? 0,
        ...(memory ? { memory } : {}),
        ...(unfetched.length ? { unfetched } : {}),
        ...(shares.length ? { shares } : {}),
        ...(error ? { error } : {}),
        ...(host ? { host } : {}),
      },
    ];
  });
}

export type SandboxHost = Wire.SandboxHost;

/** `projects list`'s `hosts`: where a new sandbox project can run besides this host; none for a person. */
export function parseSandboxHosts(value: unknown): SandboxHost[] {
  return arr(obj(value).hosts).flatMap((item): SandboxHost[] => {
    const b = obj(item);
    const name = str(b.name);
    if (!name) return [];
    const tags = arr(b.tags).filter((t): t is string => typeof t === "string" && !!t);
    return [{ name, ...(tags.length ? { tags } : {}) }];
  });
}

/**
 * A sandbox project's state as shown: `updating` while the list says so or
 * a recreate of it runs (the list meanwhile reads absent or unavailable, as its
 * sandbox is made again), else the listed state.
 */
export function shownSandboxState(project: Pick<SandboxProject, "name" | "state">, jobs: readonly Job[] | undefined, instance?: string): Wire.SandboxProjectState {
  if (project.state === "updating") return "updating";
  const recreating = (jobs ?? []).some((j) => j.kind === "sandbox_recreate" && j.state === "running" && j.target === project.name && (j.person ?? "") === (instance ?? ""));
  return recreating ? "updating" : project.state;
}

/** A removal plan: what the worker will do, in lines to show, and the token `remove` takes. */
export interface RemovalPlan {
  plan: unknown;
  lines: string[];
  /** What would be lost, said plainly before Remove; also among `lines`. */
  warnings: string[];
  /** A sandbox project's own folder, and whether keeping it is the person's choice (one they brought). */
  folder?: string;
  folderOptional: boolean;
  deleteFolder: boolean;
}

export function parsePlan(value: unknown): RemovalPlan | undefined {
  const f = obj(value);
  if (f.plan === undefined || f.plan === null) return undefined;
  const strings = (list: unknown) => arr(list).filter((l): l is string => typeof l === "string");
  const folder = str(f.folder);
  return {
    plan: f.plan,
    lines: strings(f.lines),
    warnings: strings(f.warnings),
    ...(folder ? { folder } : {}),
    folderOptional: f.folder_optional === true,
    deleteFolder: f.delete_folder === true,
  };
}

/** Token counts as people read them: 950, 12.3k, 1.2M. */
export function tokens(n: number): string {
  return kit.wordsTokens(n);
}

// MARK: What a share allows

/** Something done to a chat that a share may or may not allow (docs/protocol.md). */
export type ChatAction = "send" | "answer" | "interrupt" | "commands" | "photo" | "resume" | "create" | "stop" | "delete" | "rename" | "keep" | "team" | "approve" | "mute" | "share";

/**
 * Whether this person may do it in a chat: everything in their own; in a shared
 * project what a share gives, never the sharer's stop, delete, or sandbox, and
 * nothing that writes while the sharer is out of reach. Their mute is theirs.
 */
export function allows(shared: SharedFrom | undefined, action: ChatAction): boolean {
  return kit.sharingAllows(shared ? shared.state === "linked" : undefined, action);
}

/** Why a shared chat takes no input, as the composer's place says it; none when it does. */
export function inputBlocked(shared: SharedFrom | undefined): string | undefined {
  return shared && kit.sharingComposerNote(shared.by, shared.state === "linked");
}

/** Only a sandbox project of this person's own can be shared. */
export function canShare(item: { sandbox?: AgentSandbox; shared?: SharedFrom; sharedBy?: string } | undefined): boolean {
  return !!item?.sandbox && !item.shared && !item.sharedBy;
}


/** "Shared with Ana", "Shared with Ana and Ben", "Shared with Ana, Ben, and Cy", "Shared with Ana, Ben, and 2 others". */
export function sharedWith(shares: ShareTo[] | undefined): string | undefined {
  return kit.sharedWith((shares ?? []).map((s) => s.name));
}

/**
 * The sandbox name a typed project name becomes, as the worker folds it
 * (`vendetta_protocol::sandbox_name`): lowercase ASCII letters, digits, `_`,
 * `.`, and `-` kept; every run of anything else, spaces included, one `-`;
 * trimmed of separators at either end; at most 63. `undefined` when nothing
 * usable is left. `fixtures/sandbox-names.json` holds the cases all three share.
 */
export function sandboxName(typed: string): string | undefined {
  return kit.sandboxName(typed);
}

/** The project a clone URL names, as `git clone` would: its last part without `.git`. */
export function cloneName(url: string): string {
  return kit.cloneName(url);
}

/** A folder's last part, as an existing project's sandbox is named from it. */
export function folderName(path: string): string {
  return kit.sandboxFolderName(path.trim());
}

/** Names `vendetta instance add` takes: a lowercase letter, then lowercase letters, digits, dashes, and underscores, at most 32. */
export function validPersonName(name: string): boolean {
  return kit.instanceNameProblem(name) === undefined;
}

/** Display names: 1–40 characters, no newline, quote, or control character. */
export function validDisplayName(name: string): boolean {
  return kit.displayNameProblem(name) === undefined;
}

/** How long until a time ahead: "in 5 h", "in 12 min", "in 2 days"; a time passed reads "now". */
export function until(ms: number, now = Date.now()): string {
  const minutes = Math.round((ms - now) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `in ${minutes} min`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `in ${hours} h`;
  return `in ${Math.round(hours / 24)} days`;
}

/** A received share that went: whose, and which project, for the toast that says so. */
export interface EndedShare {
  id: string;
  by: string;
  what: string;
}

/** The received shares in `before` that `after` no longer lists, but for those this person left. */
export function endedShares(before: ReceivedShare[] | undefined, after: ReceivedShare[], left: ReadonlySet<string>): EndedShare[] {
  const still = new Set(after.map((s) => s.id));
  return (before ?? []).filter((s) => !still.has(s.id) && !left.has(s.id)).map((s) => ({ id: s.id, by: s.by, what: s.project }));
}

/** What the toast says. */
export const endedText = (ended: { by: string; what: string }): string => `${ended.by} stopped sharing ${ended.what} with you.`;

/** Whether Vendetta's own toast says what one of these already said: a share of theirs ended. */
export function repeatsEnded(text: string, recent: { by: string }[]): boolean {
  return recent.some((r) => text.startsWith(`${r.by} stopped sharing `));
}

/**
 * What a failed job means, in a sentence for Simple mode; its log stays
 * behind Details. Only a project's creation has more than a generic one.
 */
export function plainJobFailure(kind: string, error = ""): string {
  return kit.sharingPlainJobFailure(kind, error);
}
