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
