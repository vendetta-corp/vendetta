// A project's muxscope.toml: whether its folder is trusted, the agents it
// declares with their states, and what a trusted file added since, waiting for
// the owner's approval (docs/project-file.md).
import { MAX_TEAM_DEPTH } from "./chatState";
import { arr } from "./models";
import type * as Wire from "./wire";

export type ProjectFile = Wire.ProjectFile & Required<Pick<Wire.ProjectFile, "hash" | "agents" | "schedules" | "pending">>;
export type DeclaredAgent = Wire.DeclaredAgent;
export type DeclaredState = Wire.DeclaredState;
export type FileSchedule = Wire.FileSchedule;

/** `project_files`' `files`, as the reply and the event carry them, with the lists the wire leaves out when empty. */
export function parseProjectFiles(value: unknown): ProjectFile[] {
  return arr(value).map((entry) => {
    const file = entry as Wire.ProjectFile;
    return { ...file, hash: file.hash ?? "", agents: file.agents ?? [], schedules: file.schedules ?? [], pending: file.pending ?? [] };
  });
}

/** The project files of one project, by its name. */
export const filesOf = (files: readonly ProjectFile[] | undefined, project: string): ProjectFile[] => (files ?? []).filter((f) => f.project === project);

/** What a declared agent's state reads as. */
export const DECLARED_LABEL: Record<DeclaredState, string> = {
  running: "Running",
  starting: "Starting",
  waiting: "Waiting to start",
  paused: "Paused",
  failed: "Failed",
  superseded: "Superseded",
  awaiting_approval: "Awaiting approval",
  untrusted: "Untrusted",
};

/** A failure's reason in words; one this client does not know shows as the worker wrote it. */
export function reasonText(reason?: string): string | undefined {
  if (!reason) return undefined;
  if (reason === "crash_loop") return "kept exiting soon after starting";
  if (reason.startsWith("start_uncertain")) return `its start is uncertain${reason.length > "start_uncertain".length ? `: ${reason.slice("start_uncertain".length).replace(/^[:\s]+/, "")}` : ""}`;
  return reason;
}

/** Trust is offered only for an untrusted folder whose file checks; Untrust only for a trusted one (`trusted`). */
export const canTrust = (file: ProjectFile): boolean => file.trusted !== true && !file.error;

/** Start is offered while a declared agent is paused or failed. */
export const canStart = (agent: DeclaredAgent): boolean => agent.state === "paused" || agent.state === "failed";

/** Whether a declared agent waits for the owner's approval in its trusted file. */
export const awaitsApproval = (file: ProjectFile, agent: DeclaredAgent): boolean => agent.state === "awaiting_approval" || file.pending.some((p) => p.kind === "agent" && p.id === agent.id);

export interface DeclaredRow {
  agent: DeclaredAgent;
  /** How many declared managers above it it is listed beneath. */
  depth: number;
}

/**
 * A file's agents as a tree: each beneath its declared manager, at any depth up
 * to the team cap, in the file's order. An agent whose manager is not declared,
 * or in a loop, is listed at the top.
 */
export function declaredTree(agents: readonly DeclaredAgent[]): DeclaredRow[] {
  const byId = new Map(agents.map((a) => [a.id, a]));
  /** The manager it nests under, when that manager leads to a root without a loop. */
  const rooted = (agent: DeclaredAgent): boolean => {
    const seen = new Set([agent.id]);
    let at = agent.manager ? byId.get(agent.manager) : undefined;
    while (at) {
      if (seen.has(at.id)) return false;
      seen.add(at.id);
      at = at.manager ? byId.get(at.manager) : undefined;
    }
    return true;
  };
  const parent = (agent: DeclaredAgent) => (agent.manager && byId.has(agent.manager) && rooted(agent) ? agent.manager : undefined);
  const rows: DeclaredRow[] = [];
  const placed = new Set<string>();
  const visit = (agent: DeclaredAgent, depth: number) => {
    if (placed.has(agent.id)) return;
    placed.add(agent.id);
    rows.push({ agent, depth: Math.min(depth, MAX_TEAM_DEPTH) });
    for (const member of agents) if (parent(member) === agent.id) visit(member, depth + 1);
  };
  for (const agent of agents) if (!parent(agent)) visit(agent, 0);
  // Anything left sits in a loop: listed at the top, never lost.
  for (const agent of agents) visit(agent, 0);
  return rows;
}

/** A row of a project's Agents: one of its chats, or a declared agent no chat shows yet. */
export type PlacedRow<R> = { kind: "chat"; row: R } | { kind: "declared"; file: ProjectFile; agent: DeclaredAgent; depth: number };

/**
 * The project's Agents with each declared agent no chat shows added as its
 * own row, in its declared manager's team, at any depth, as iOS's
 * `ProjectFiles.placing` does: beneath its manager's chat (after that chat's
 * team), or beneath another such row, or at the end. A chat shows an agent
 * when it carries the agent's declaration, or is the conversation history
 * names by its key (`chatOfKey`). Superseded agents are left out: their
 * conversation runs on as an ordinary chat.
 */
export function placeDeclared<R extends { topic: { id: string; declared?: { folder: string; id: string } }; depth: number }>(
  rows: readonly R[],
  files: readonly ProjectFile[],
  chatOfKey: ReadonlyMap<string, string> = new Map(),
  elsewhere: readonly { id: string; declared?: { folder: string; id: string } }[] = [],
): PlacedRow<R>[] {
  const out: PlacedRow<R>[] = rows.map((row) => ({ kind: "chat", row }));
  // The project's other chats, as its Exited, show their agents too: none of those gets a row of its own.
  const all = [...rows.map((r) => r.topic), ...elsewhere];
  const shown = new Set(all.map((t) => t.id));
  for (const file of files) {
    const chatOf = new Map<string, string>();
    for (const t of all) if (t.declared?.folder === file.folder) chatOf.set(t.declared.id, t.id);
    for (const agent of file.agents) {
      const topic = agent.conversation_key ? chatOfKey.get(agent.conversation_key) : undefined;
      if (!chatOf.has(agent.id) && topic && shown.has(topic)) chatOf.set(agent.id, topic);
    }
    const missing = file.agents.filter((a) => !chatOf.has(a.id) && a.state !== "superseded");
    if (!missing.length) continue;
    // Blocks: each missing agent whose manager is no missing agent, with its missing team beneath.
    const tree = declaredTree(missing);
    const blocks: DeclaredRow[][] = [];
    for (const entry of tree) {
      if (entry.depth === 0) blocks.push([entry]);
      else blocks[blocks.length - 1]?.push(entry);
    }
    for (const block of blocks) {
      const manager = block[0].agent.manager ? chatOf.get(block[0].agent.manager) : undefined;
      const at = manager ? out.findIndex((p) => p.kind === "chat" && p.row.topic.id === manager) : -1;
      if (at < 0) {
        for (const { agent, depth } of block) out.push({ kind: "declared", file, agent, depth });
        continue;
      }
      const base = (out[at] as { row: R }).row.depth;
      let end = at + 1;
      while (end < out.length && placedDepth(out[end]) > base) end++;
      out.splice(end, 0, ...block.map(({ agent, depth }) => ({ kind: "declared" as const, file, agent, depth: Math.min(base + 1 + depth, MAX_TEAM_DEPTH) })));
    }
  }
  return out;
}

const placedDepth = <R extends { depth: number }>(p: PlacedRow<R>): number => (p.kind === "chat" ? p.row.depth : p.depth);

const PROVIDERS: Record<string, string> = { claude: "Claude Code", codex: "Codex", omp: "omp", opencode: "OpenCode" };
const providerName = (provider: string) => PROVIDERS[provider] ?? provider;

/** What starting a declared agent starts, in one line: "Lead (lead): Claude Code, opus, medium effort, manages a team, in Lead's team". */
export function agentLine(agent: DeclaredAgent, agents: readonly DeclaredAgent[] = []): string {
  const manager = agent.manager ? agents.find((a) => a.id === agent.manager) : undefined;
  const parts = [providerName(agent.provider), agent.model, agent.effort && `${agent.effort} effort`, agent.manages && "manages a team", agent.manager && `in ${manager?.name ?? agent.manager}’s team`];
  return `Agent ${agent.name ?? agent.id}${agent.name && agent.name !== agent.id ? ` (${agent.id})` : ""}: ${parts.filter(Boolean).join(", ")}`;
}

/** When a file schedule runs and what it starts, in one line: "Schedule nightly-review: cron 0 3 * * * (Europe/Athens), prompts lead". */
export function scheduleLine(schedule: FileSchedule): string {
  const when = schedule.cron ? `cron ${schedule.cron}${schedule.timezone ? ` (${schedule.timezone})` : ""}` : schedule.at ? `once at ${schedule.at}` : "on demand";
  const what = schedule.agent ? `prompts ${schedule.agent}` : `${schedule.reuse ? "the same" : "a new"} ${providerName(schedule.provider)} agent each run${schedule.cwd ? ` in ${schedule.cwd}` : ""}`;
  return `Schedule ${schedule.id}: ${when}, ${what}`;
}

/** What approving a pending item starts, from the detail it carries. */
export function pendingLine(item: Wire.PendingItem, agents: readonly DeclaredAgent[] = []): string {
  if (item.agent) return agentLine(item.agent, agents);
  if (item.schedule) return scheduleLine(item.schedule);
  return `${item.kind === "agent" ? "Agent" : "Schedule"} ${item.id}`;
}

/** Whether a refusal says the file changed since the owner was shown it. */
export const changedRefusal = (message: string): boolean => /(^|\b)changed:/.test(message);

/** A file's state in a word or two, as its section's header shows it. */
export const FILE_LABEL: Record<ProjectFile["state"], string> = { untrusted: "Waiting for trust", invalid: "Invalid", missing: "Missing", trusted: "Trusted" };

/** A file's state as its section shows it, folded or not: "Trusted · 2 awaiting approval". */
export function fileStateLine(file: ProjectFile): string {
  const pending = pendingCount(file);
  return pending ? `${fileState(file)} · ${pending}` : fileState(file);
}

/** A file's state alone: an untrusted one that does not check reads as both. */
export const fileState = (file: ProjectFile): string => (file.state === "untrusted" && file.error ? "Untrusted, invalid" : FILE_LABEL[file.state]);

/** "2 awaiting approval", or nothing when the file added nothing since it was trusted. */
export const pendingCount = (file: ProjectFile): string | undefined => (file.pending.length ? `${file.pending.length} awaiting approval` : undefined);

/** Whether a file waits on the owner: trust, a fix, or approving what it added. A missing one does not. */
export const fileNeedsOwner = (file: ProjectFile): boolean => file.state === "untrusted" || !!file.error || file.pending.length > 0;

/** Whether its section shows folded: the owner's choice for the folder, else folded unless it waits on the owner. */
export const fileFolded = (file: ProjectFile, chosen: Readonly<Record<string, boolean>>): boolean => chosen[file.folder] ?? !fileNeedsOwner(file);

const WEEKDAY_NAMES = ["Sundays", "Mondays", "Tuesdays", "Wednesdays", "Thursdays", "Fridays", "Saturdays"];
const MONTH_NAMES = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

const ordinal = (n: number) => `${n}${n % 100 >= 11 && n % 100 <= 13 ? "th" : ["th", "st", "nd", "rd"][n % 10] ?? "th"}`;
const isNumber = (field: string) => /^\d+$/.test(field);

/** A cron's day-of-week field in words, for single days, lists, and ranges: "Mondays", "Weekdays", "Mondays and Thursdays". */
function weekdays(field: string): string | undefined {
  const days = new Set<number>();
  for (const part of field.split(",")) {
    const range = /^(\d)(?:-(\d))?$/.exec(part);
    if (!range) return undefined;
    const from = Number(range[1]);
    const to = range[2] === undefined ? from : Number(range[2]);
    if (from > 7 || to > 7 || to < from) return undefined;
    for (let d = from; d <= to; d++) days.add(d % 7);
  }
  const sorted = [...days].sort((a, b) => ((a + 6) % 7) - ((b + 6) % 7));
  if (sorted.length === 7) return "Daily";
  if (sorted.length === 5 && [1, 2, 3, 4, 5].every((d) => days.has(d))) return "Weekdays";
  if (sorted.length === 2 && days.has(0) && days.has(6)) return "Weekends";
  const names = sorted.map((d) => WEEKDAY_NAMES[d]);
  return names.length === 1 ? names[0] : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/** A five-field cron in words for the common patterns ("Daily at 10:30", "Every 15 minutes"); others as "On cron". */
export function cronInWords(cron: string): string {
  const fields = cron.trim().split(/\s+/);
  if (fields.length !== 5) return "On cron";
  const [minute, hour, day, month, weekday] = fields;
  const step = /^\*\/(\d+)$/;
  if (hour === "*" && day === "*" && month === "*" && weekday === "*") {
    if (minute === "*") return "Every minute";
    const every = step.exec(minute);
    if (every) return every[1] === "1" ? "Every minute" : `Every ${every[1]} minutes`;
    if (isNumber(minute)) return Number(minute) === 0 ? "Hourly" : `Hourly at :${minute.padStart(2, "0")}`;
    return "On cron";
  }
  if (!isNumber(minute)) return "On cron";
  const everyHours = step.exec(hour);
  if (everyHours && day === "*" && month === "*" && weekday === "*") return `Every ${everyHours[1]} hours at :${minute.padStart(2, "0")}`;
  if (!isNumber(hour)) return "On cron";
  const time = `${hour.padStart(2, "0")}:${minute.padStart(2, "0")}`;
  if (day === "*" && month === "*") {
    const days = weekday === "*" ? "Daily" : weekdays(weekday);
    return days ? `${days} at ${time}` : "On cron";
  }
  if (isNumber(day) && weekday === "*") {
    if (month === "*") return `Monthly on the ${ordinal(Number(day))} at ${time}`;
    if (isNumber(month) && Number(month) >= 1 && Number(month) <= 12) return `Yearly on ${MONTH_NAMES[Number(month) - 1]} ${Number(day)} at ${time}`;
  }
  return "On cron";
}

/**
 * When a file schedule runs, in words with its raw timing: "Daily at 10:30,
 * Europe/Athens (30 10 * * *)". A cron without a timezone runs in UTC, and says so.
 */
export function scheduleWhen(schedule: FileSchedule): string {
  if (schedule.cron) return `${cronInWords(schedule.cron)}, ${schedule.timezone ?? "UTC (no timezone given)"} (${schedule.cron})`;
  if (schedule.at) return `Once at ${schedule.at}${schedule.timezone ? `, ${schedule.timezone}` : ""}`;
  return "On demand: run now and webhooks only";
}

/** What a file schedule starts each run: "Prompts declared agent lead", or "A new Codex agent each run". */
export function scheduleTarget(schedule: FileSchedule): string {
  if (schedule.agent) return `Prompts declared agent ${schedule.agent}, while it runs`;
  return schedule.reuse ? `${providerName(schedule.provider)}, the same conversation each run` : `A new ${providerName(schedule.provider)} agent each run`;
}

/** A declared agent's provider, model, and effort in one line: "Claude Code · opus · medium effort". */
export const agentSetup = (agent: DeclaredAgent): string => [providerName(agent.provider), agent.model, agent.effort && `${agent.effort} effort`].filter(Boolean).join(" · ");
