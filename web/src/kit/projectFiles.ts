// A project's muxscope.toml: whether its folder is trusted, the agents it
// declares with their states, and what a trusted file added since, waiting for
// the owner's approval (docs/project-file.md).
import { MAX_TEAM_DEPTH } from "./chatState";
import { arr, obj, str } from "./models";
import type * as Wire from "./wire";

export type ProjectFile = Wire.ProjectFile & { hash: string; agents: DeclaredAgent[]; schedules: string[]; pending: Wire.PendingItem[] };
export type DeclaredAgent = Wire.DeclaredAgent;
export type DeclaredState = Wire.DeclaredState;

const FILE_STATES: Wire.ProjectFileState[] = ["untrusted", "invalid", "missing", "trusted"];
const AGENT_STATES: DeclaredState[] = ["running", "starting", "waiting", "paused", "failed", "superseded", "awaiting_approval", "untrusted"];

/** `project_files`' `files`, as the reply and the event carry them; anything unreadable is left out. */
export function parseProjectFiles(value: unknown): ProjectFile[] {
  return arr(value).flatMap((entry): ProjectFile[] => {
    const f = obj(entry);
    const folder = str(f.folder);
    const state = f.state as Wire.ProjectFileState;
    if (!folder || !FILE_STATES.includes(state)) return [];
    const agents = arr(f.agents).flatMap((raw): DeclaredAgent[] => {
      const a = obj(raw);
      const id = str(a.id);
      // A state this client does not know reads as waiting: never running, never startable.
      const agentState = AGENT_STATES.includes(a.state as DeclaredState) ? (a.state as DeclaredState) : "waiting";
      if (!id) return [];
      const name = str(a.name);
      const reason = str(a.reason);
      const key = str(a.conversation_key);
      const manager = str(a.manager);
      return [{ id, state: agentState, ...(name ? { name } : {}), ...(reason ? { reason } : {}), ...(key ? { conversation_key: key } : {}), ...(manager ? { manager } : {}) }];
    });
    const pending = arr(f.pending).flatMap((raw): Wire.PendingItem[] => {
      const p = obj(raw);
      const kind = str(p.kind);
      const id = str(p.id);
      return kind && id ? [{ kind, id }] : [];
    });
    const error = str(f.error);
    return [
      {
        folder,
        project: str(f.project) ?? folder.split("/").filter(Boolean).at(-1) ?? folder,
        hash: str(f.hash) ?? "",
        state,
        ...(error ? { error } : {}),
        agents,
        schedules: arr(f.schedules).flatMap((s) => (typeof s === "string" ? [s] : [])),
        pending,
      },
    ];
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

/** Whether a refusal says the file changed since the owner was shown it. */
export const changedRefusal = (message: string): boolean => /(^|\b)changed:/.test(message);
