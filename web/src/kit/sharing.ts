// People, shares, container projects, jobs, and the Claude login: what the
// app wire says of them, parsed so a value this client cannot read is left out
// rather than guessed (docs/app-protocol.md, People through Claude login).
import { type AgentMachine, arr, num, obj, parseMachine, str } from "./models";
import type * as Wire from "./wire";

export type PeerState = Wire.PeerState;

/** Only whole container projects are shared, in full: shares carry no role or kind. */
export type SharedFrom = Wire.SharedFrom;
export type ShareTo = Wire.ShareTo;
export type Share = Wire.Share;
export type ReceivedShare = Wire.ReceivedShare;
export type Shares = Wire.Shares;
export type Person = Wire.Person;
export type Job = Wire.Job;
export type Instance = Wire.Instance;
export type Pairing = Wire.Pairing;
export type ContainerProject = Wire.ContainerProject;
export type InstanceCapability = Wire.InstanceCapability;
export type CapabilityName = Wire.CapabilityName;

const PEER_STATES: PeerState[] = ["linked", "unreachable", "squatted"];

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

/** A project group: its sharer and machine when it has them. */
export interface GroupInfo {
  id: string;
  name: string;
  sharedBy?: string;
  machine?: AgentMachine;
}

export function parseGroup(value: unknown): GroupInfo | undefined {
  const f = obj(value);
  const id = str(f.id);
  const name = str(f.name);
  if (id === undefined || name === undefined) return undefined;
  const sharedBy = str(f.shared_by);
  const machine = parseMachine(f.machine);
  return { id, name, ...(sharedBy ? { sharedBy } : {}), ...(machine ? { machine } : {}) };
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
    if (!id || !project || !by) return [];
    const group = str(s.group);
    return [{ id, project, ...(group ? { group } : {}), by, state: peerState(s.state) }];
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
    const pairing = parsePairing(j.pairing);
    // No instance: the admin's own machine. No step: starting.
    const instance = str(j.instance);
    const step = str(j.step);
    return [
      {
        id,
        kind: (str(j.kind) ?? "project_create") as Wire.JobKind,
        ...(instance ? { instance } : {}),
        target: str(j.target) ?? "",
        ...(step ? { step } : {}),
        steps,
        state,
        ...(error ? { error } : {}),
        started_ms: num(j.started_ms) ?? 0,
        ...(ended !== undefined ? { ended_ms: ended } : {}),
        ...(pairing ? { pairing } : {}),
      },
    ];
  });
}

export type StepState = "done" | "running" | "failed" | "waiting";

/**
 * Each step of a job with how far it got: those before `step` done, `step` itself as the job is, the rest waiting.
 * A job with no step yet is starting: every step waits.
 */
export function jobSteps(job: Job): { step: string; state: StepState }[] {
  const at = job.step ? job.steps.indexOf(job.step) : -1;
  return job.steps.map((step, index) => {
    if (job.state === "done") return { step, state: "done" };
    if (at < 0 || index > at) return { step, state: "waiting" };
    if (index < at) return { step, state: "done" };
    return { step, state: job.state === "failed" ? "failed" : "running" };
  });
}

/**
 * What people read for a step's name: the worker's instance and container
 * project steps (src/admin, src/machines/container.rs), and those older
 * versions or the mock name.
 */
export const STEP_LABEL: Record<string, string> = {
  // Adding a person (`instance add`).
  record: "Record them",
  user: "Make their Linux user",
  groups: "Add them to groups",
  home: "Make their home",
  subids: "Give them container IDs",
  linger: "Let their services run while logged out",
  copy: "Copy Muxscope to them",
  setup: "Set up their Muxscope",
  claude_socket: "Open their Claude login",
  worker: "Start their Muxscope",
  serve: "Serve their apps",
  // Updating a person.
  installed: "Check what is installed",
  // Removing a person.
  removing: "Mark them as leaving",
  processes: "Stop their processes",
  mounts: "Unmount their folders",
  files: "Remove their files",
  forget: "Forget it",
  folder: "Delete its folder",
  // A container project.
  config: "Configuration",
  image: "Build the machine image",
  clone: "Clone the repository",
  claude: "Connect its Claude login",
  create: "Create the machine",
  restart_enabled: "Start with the computer",
  shares: "End its shares",
  container: "Remove the container",
  volumes: "Remove its volumes",
  recreate: "Recreate the machine",
  // What a person takes from the admin.
  share: "Set up what they take from you",
  // Every job.
  ready: "Ready",
  // Older names.
  install: "Install Muxscope",
  service: "Start their Muxscope",
  login: "Claude login",
  stop: "Stop the machine",
  remove: "Remove",
  pair: "Pairing code",
};

/** Steps whose name means something else in one kind of job. */
const STEP_LABEL_BY_KIND: Partial<Record<Wire.JobKind, Record<string, string>>> = {
  project_create: { restart: "Start with the computer" },
  instance_update: { restart: "Restart their Muxscope" },
  instance_add: { restart: "Restart their Muxscope" },
  // Removing a person undoes what adding them did.
  instance_remove: {
    serve: "Stop serving their apps",
    linger: "Stop running their services while logged out",
    subids: "Take back their container IDs",
    user: "Remove their Linux user",
    home: "Remove their home",
    forget: "Forget them",
  },
  project_remove: { forget: "Forget the project" },
};

export const stepLabel = (step: string | undefined, kind?: Wire.JobKind): string =>
  step === undefined
    ? "Starting"
    : (kind && STEP_LABEL_BY_KIND[kind]?.[step]) ?? STEP_LABEL[step] ?? step.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());

export function parseInstances(value: unknown): Instance[] {
  return arr(obj(value).instances).flatMap((item): Instance[] => {
    const i = obj(item);
    const name = str(i.name);
    if (!name) return [];
    const uid = num(i.uid);
    return [
      {
        name,
        display_name: str(i.display_name) || name,
        ...(uid !== undefined ? { uid } : {}),
        port: num(i.port) ?? 0,
        web_url: str(i.web_url) ?? "",
        state: str(i.state) ?? "",
        worker_running: i.worker_running === true,
        endpoint_up: i.endpoint_up === true,
        current: i.current === true,
        link: peerState(i.link),
        projects: arr(i.projects).flatMap((p) => {
          const o = obj(p);
          const project = str(o.name);
          if (!project) return [];
          const machine = parseMachine(o.machine);
          return [{ name: project, ...(machine ? { machine } : {}) }];
        }),
        ...(parseAddress(i.address) ? { address: parseAddress(i.address) } : {}),
        capabilities: parseCapabilities(i.capabilities),
      },
    ];
  });
}

/** What a person can take from the admin, by name: one switch each. A name this client does not know is left out. */
export const CAPABILITY: Record<CapabilityName, { label: string; detail: string }> = {
  claude: { label: "Claude", detail: "Your Claude login, through the Claude proxy" },
  git: { label: "Git", detail: "Your git login for your git hosts" },
  voice: { label: "Voice", detail: "Your transcription and narration" },
};

/** An instance's `capabilities`, in the worker's order, known names only, each once. */
export function parseCapabilities(value: unknown): InstanceCapability[] {
  const seen = new Set<string>();
  return arr(value).flatMap((item): InstanceCapability[] => {
    const c = obj(item);
    const name = str(c.name);
    if (!name || !Object.hasOwn(CAPABILITY, name) || seen.has(name)) return [];
    seen.add(name);
    // Unsure reads as not yet: never claimed set up or given.
    return [{ name: name as CapabilityName, on: c.on === true, applied: c.applied === true, available: c.available === true }];
  });
}

/** What a capability's row says beneath its name: why it may not do what the switch says. */
export function capabilityNote(capability: InstanceCapability): string | undefined {
  if (!capability.available) return "Not set up on your side";
  if (!capability.applied) return "Pending update";
  return undefined;
}

/** An instance's tailnet address from the Tailscale plugin, when it runs. */
function parseAddress(value: unknown): Wire.InstanceAddress | undefined {
  const a = obj(value);
  const state = str(a.state);
  const note = str(a.note);
  if (!state || !note) return undefined;
  const optional = (key: "service" | "web_url" | "port_web_url" | "service_web_url" | "policy") => {
    const text = str(a[key]);
    return text ? { [key]: text } : {};
  };
  return { state, note, ...optional("service"), ...optional("web_url"), ...optional("port_web_url"), ...optional("service_web_url"), ...optional("policy") };
}

export function parsePairing(value: unknown): Pairing | undefined {
  const f = obj(value);
  const code = str(f.code);
  if (!code) return undefined;
  return { code, qr: str(f.qr) ?? "", web_url: str(f.web_url) ?? "", expires_ms: num(f.expires_ms) ?? 0 };
}

const CONTAINER_STATES: Wire.ContainerState[] = ["running", "stopped", "unreachable", "unavailable", "absent"];
const ORIGINS: Wire.ContainerOrigin[] = ["existing", "new", "clone"];

export function parseContainerProjects(value: unknown): ContainerProject[] {
  return arr(obj(value).projects).flatMap((item): ContainerProject[] => {
    const p = obj(item);
    const name = str(p.name);
    if (!name) return [];
    const state = CONTAINER_STATES.includes(p.state as Wire.ContainerState) ? (p.state as Wire.ContainerState) : "unreachable";
    const unfetched = arr(p.unfetched).filter((b): b is string => typeof b === "string");
    const shares = parseShareTo(p.shares);
    const error = str(p.error);
    return [
      {
        name,
        state,
        repo: str(p.repo) ?? "",
        origin: ORIGINS.includes(p.origin as Wire.ContainerOrigin) ? (p.origin as Wire.ContainerOrigin) : "existing",
        image_current: p.image_current !== false,
        memory: str(p.memory) ?? "",
        agents: num(p.agents) ?? 0,
        ...(unfetched.length ? { unfetched } : {}),
        ...(shares.length ? { shares } : {}),
        ...(error ? { error } : {}),
      },
    ];
  });
}

/** A removal plan: what the worker will do, in lines to show, and the token `remove` takes. */
export interface RemovalPlan {
  plan: unknown;
  lines: string[];
  /** What would be lost, said plainly before Remove; also among `lines`. */
  warnings: string[];
  /** A container project's own folder, and whether keeping it is the person's choice (one they brought). */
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

/** The Claude proxy's source: the owner's own login, never a token. */
export interface LoginSource {
  present: boolean;
  expires_ms?: number;
  refreshed_ms?: number;
  refresh: "ok" | "running" | "failed" | null;
}

export type LoginTargetState = "waiting" | "ready" | "active" | "refused" | "error";

/** One instance or machine whose Claude goes through the proxy. */
export interface LoginTarget {
  id: string;
  kind: "instance" | "machine";
  /** The person, or none for the admin's own machines. */
  instance?: string;
  machine?: string;
  state: LoginTargetState;
  last_used_ms?: number;
  requests: number;
  input_tokens: number;
  output_tokens: number;
  error?: string;
}

/** The proxy's latest report (`claude_login`); `source` none while it is unavailable. */
export interface ClaudeLogin {
  source?: LoginSource;
  targets: LoginTarget[];
  unavailable: boolean;
}

const LOGIN_STATES: LoginTargetState[] = ["waiting", "ready", "active", "refused", "error"];
const REFRESH = ["ok", "running", "failed"] as const;

/** The Claude login's report; a token, were one ever sent, is never read. */
export function parseClaudeLogin(value: unknown): ClaudeLogin | undefined {
  const f = obj(value);
  if (!("source" in f) && !("targets" in f)) return undefined;
  const src = f.source === null || f.source === undefined ? undefined : obj(f.source);
  const source: LoginSource | undefined = src
    ? {
        present: src.present === true,
        ...(num(src.expires_ms) !== undefined ? { expires_ms: num(src.expires_ms) } : {}),
        ...(num(src.refreshed_ms) !== undefined ? { refreshed_ms: num(src.refreshed_ms) } : {}),
        refresh: (REFRESH as readonly unknown[]).includes(src.refresh) ? (src.refresh as LoginSource["refresh"]) : null,
      }
    : undefined;
  const targets = arr(f.targets).flatMap((item): LoginTarget[] => {
    const t = obj(item);
    const id = str(t.id);
    if (!id) return [];
    const state = LOGIN_STATES.includes(t.state as LoginTargetState) ? (t.state as LoginTargetState) : "error";
    const instance = str(t.instance);
    const machine = str(t.machine);
    const used = num(t.last_used_ms);
    const error = str(t.error);
    return [
      {
        id,
        kind: t.kind === "instance" ? "instance" : "machine",
        ...(instance ? { instance } : {}),
        ...(machine ? { machine } : {}),
        state,
        ...(used !== undefined ? { last_used_ms: used } : {}),
        requests: num(t.requests) ?? 0,
        input_tokens: num(t.input_tokens) ?? 0,
        output_tokens: num(t.output_tokens) ?? 0,
        ...(error ? { error } : {}),
      },
    ];
  });
  return { ...(source ? { source } : {}), targets, unavailable: !source && f.plugin === "unavailable" };
}

/** A target's name for people: "Ana", "groceries", "Ana / recipes". */
export function targetName(target: LoginTarget, displayOf: (name: string) => string = (n) => n): string {
  const person = target.instance ? displayOf(target.instance) : undefined;
  if (target.kind === "instance") return person ?? target.id;
  return person ? `${person} / ${target.machine ?? target.id}` : target.machine ?? target.id;
}

/** Token counts as people read them: 950, 31k, 1.2M. */
export function tokens(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${Math.round(n / 1000)}k`;
  return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
}

// MARK: What a share allows

/** Something done to a chat that a share may or may not allow (docs/protocol.md). */
export type ChatAction = "send" | "answer" | "interrupt" | "commands" | "photo" | "resume" | "create" | "stop" | "delete" | "rename" | "keep" | "team" | "approve" | "mute" | "share";

/** What a shared project lets the person do: prompt, answer, interrupt, resume, start agents; and mute for themselves. */
const SHARED: ReadonlySet<ChatAction> = new Set(["send", "answer", "interrupt", "commands", "photo", "resume", "create", "mute"]);

/**
 * Whether this person may do it in a chat: everything in their own; in a shared
 * project what a share gives, never the sharer's stop, delete, or machine, and
 * nothing that writes while the sharer is out of reach. Their mute is theirs.
 */
export function allows(shared: SharedFrom | undefined, action: ChatAction): boolean {
  if (!shared) return true;
  if (action === "mute") return true;
  if (shared.state !== "linked") return false;
  return SHARED.has(action);
}

/** Why a shared chat takes no input, as the composer's place says it; none when it does. */
export function inputBlocked(shared: SharedFrom | undefined): string | undefined {
  if (!shared || shared.state === "linked") return undefined;
  return `${shared.by}’s Muxscope is not reachable.`;
}

/** Only a container project of this person's own can be shared. */
export function canShare(item: { machine?: AgentMachine; shared?: SharedFrom; sharedBy?: string } | undefined): boolean {
  return !!item?.machine && !item.shared && !item.sharedBy;
}

export const ONLY_CONTAINERS = "Only container projects can be shared.";

/** "Shared with Ana", "Shared with Ana and Ben", "Shared with Ana and 2 others". */
export function sharedWith(shares: ShareTo[] | undefined): string | undefined {
  const names = [...new Set((shares ?? []).map((s) => s.name))];
  if (!names.length) return undefined;
  if (names.length === 1) return `Shared with ${names[0]}`;
  if (names.length === 2) return `Shared with ${names[0]} and ${names[1]}`;
  return `Shared with ${names[0]} and ${names.length - 1} others`;
}

/** A refusal reason's sentence when the worker's own message is missing. */
export const REFUSAL_TEXT: Partial<Record<Wire.Refusal, string>> = {
  machine_busy: "Their machine is busy with other requests. Nothing was sent; try again in a moment.",
  share_none: "This isn’t shared with you.",
  sharer_only: "Only the person who shares this project can do that.",
  share_revoked: "This share ended.",
  peer_unreachable: "Their Muxscope is not reachable.",
  peer_unsupported: "That can’t be done across a share.",
  not_container: ONLY_CONTAINERS,
  not_git: "That folder isn’t a git repository.",
  sudo_password: "Run `muxscope instance add NAME` in a terminal once: sudo needs a password here.",
  admin_only: "Only the admin can do that.",
};

/**
 * The machine name a typed project name becomes, as the worker folds it
 * (`muxscope_protocol::machine_name`): lowercase ASCII letters, digits, `_`,
 * `.`, and `-` kept; every run of anything else, spaces included, one `-`;
 * trimmed of separators at either end; at most 63. `undefined` when nothing
 * usable is left. `fixtures/machine-names.json` holds the cases all three share.
 */
export function machineName(typed: string): string | undefined {
  let folded = "";
  for (const ch of typed) {
    const c = ch >= "A" && ch <= "Z" ? ch.toLowerCase() : ch;
    if (/^[a-z0-9_.-]$/.test(c)) folded += c;
    else if (!folded.endsWith("-")) folded += "-";
  }
  const name = folded.replace(/^[_.-]+|[_.-]+$/g, "").slice(0, 63).replace(/[_.-]+$/, "");
  return /^[a-z0-9][a-z0-9_.-]{0,62}$/.test(name) ? name : undefined;
}

/** The project a clone URL names, as `git clone` would: its last part without `.git`. */
export function cloneName(url: string): string {
  const last = url.trim().replace(/\/+$/, "").split(/[/:]/).pop() ?? "";
  return last.replace(/\.git$/, "");
}

/** A folder's last part, as an existing project's machine is named from it. */
export function folderName(path: string): string {
  return path.trim().replace(/\/+$/, "").split("/").pop() ?? "";
}

/** Instance names `muxscope instance add` takes: a Linux user name. */
export function validPersonName(name: string): boolean {
  return /^[a-z_][a-z0-9_-]{0,31}$/.test(name);
}

/** Display names: 1–40 characters, no newline, quote, or control character. */
export function validDisplayName(name: string): boolean {
  // biome-ignore lint: control characters are what is refused
  return name.length >= 1 && name.length <= 40 && !/["\u0000-\u001f\u007f]/.test(name);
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

/** Whether Muxscope's own toast says what one of these already said: a share of theirs ended. */
export function repeatsEnded(text: string, recent: { by: string }[]): boolean {
  return recent.some((r) => text.startsWith(`${r.by} stopped sharing `));
}

/**
 * What a failed job means, in a sentence for Simple mode; its log stays
 * behind Details. Only a project's creation has more than a generic one.
 */
export function plainJobFailure(kind: string, error = ""): string {
  if (kind !== "project_create") return "That didn't work.";
  if (/not found|could not read Username|Authentication failed|\b40[13]\b/i.test(error)) return "That repository wasn't found, or you can't reach it.";
  if (/already exists/i.test(error)) return "A project with that name already exists.";
  if (/No space left/i.test(error)) return "This computer is out of disk space.";
  return "Making the project didn't work.";
}
