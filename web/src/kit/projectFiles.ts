// A project's vendetta.toml: whether its folder is trusted, the agents it
// declares with their states, and what a trusted file added since, waiting for
// the owner's approval (docs/project-file.md).
import { arr, type AgentState } from "./models";
import { nameMatches } from "./projects";
import { knownHarnesses } from "./harnesses";
import * as kit from "./rust";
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
export const DECLARED_LABEL = Object.fromEntries(
  (["running", "starting", "waiting", "paused", "idle_stopped", "failed", "superseded", "awaiting_approval", "untrusted"] as DeclaredState[]).map((state) => [state, kit.declaredWords(JSON.stringify({ id: "", state, provider: "" }))[1]]),
) as Record<DeclaredState, string>;

/** A failure's reason in words; one this client does not know shows as the worker wrote it. */
export function reasonText(reason?: string): string | undefined {
  return reason ? kit.declaredWords(JSON.stringify({ id: "", state: "failed", provider: "", reason }))[2].replace(/^Failed · /, "") : undefined;
}

/** Trust is offered only for an untrusted folder whose file checks; Untrust only for a trusted one (`trusted`). */
export const canTrust = (file: ProjectFile): boolean => file.trusted !== true && !file.error;

/** Start is offered while a declared agent is paused, idle-stopped, or failed. */
export const canStart = (agent: DeclaredAgent): boolean => agent.state === "paused" || agent.state === "idle_stopped" || agent.state === "failed";

/** Whether a declared agent waits for the owner's approval in its trusted file. */
export const awaitsApproval = (file: ProjectFile, agent: DeclaredAgent): boolean => agent.state === "awaiting_approval" || file.pending.some((p) => p.kind === "agent" && p.id === agent.id);

/** A row of a project's Agents: one of its chats, or a declared agent no chat shows yet. */
export type PlacedRow<R> = { kind: "chat"; row: R } | { kind: "declared"; file: ProjectFile; agent: DeclaredAgent; depth: number };

type Declares = { id: string; declared?: { folder: string; id: string } };
type KitPlaced = { kind: "chat"; index: number } | { kind: "declared"; file: number; agent: number; depth: number };

/**
 * The project's Agents with each declared agent no chat shows added as its
 * own row in its declared manager's team, as the kit places them
 * (`declared::place`). A chat shows an agent when it carries the agent's
 * declaration, or is the conversation history names by its key
 * (`chatOfKey`); `elsewhere` are the project's other chats, as its Exited.
 */
export function placeDeclared<R extends { topic: Declares; depth: number }>(
  rows: readonly R[],
  files: readonly ProjectFile[],
  chatOfKey: ReadonlyMap<string, string> = new Map(),
  elsewhere: readonly Declares[] = [],
): PlacedRow<R>[] {
  if (!files.some((f) => f.agents.length)) return rows.map((row) => ({ kind: "chat", row }));
  const chat = (t: Declares, depth = 0) => ({ id: t.id, folder: t.declared?.folder, declared: t.declared?.id, depth });
  const placed = JSON.parse(
    kit.placeDeclared(
      JSON.stringify({
        rows: rows.map((r) => chat(r.topic, r.depth)),
        files: files.map((f) => ({ folder: f.folder, agents: f.agents.map((a) => ({ id: a.id, manager: a.manager, conversation_key: a.conversation_key, superseded: a.state === "superseded", manages: a.manages })) })),
        keys: Object.fromEntries(chatOfKey),
        elsewhere: elsewhere.map((t) => chat(t)),
      }),
    ),
  ) as KitPlaced[];
  return placed.map((p) => (p.kind === "chat" ? { kind: "chat", row: rows[p.index] } : { kind: "declared", file: files[p.file], agent: files[p.file].agents[p.agent], depth: p.depth }));
}

/** What stands for a declared agent no chat shows, its place in the file: the ID of its folded team. */
export const placeholderId = (file: Pick<ProjectFile, "folder">, agent: Pick<DeclaredAgent, "id">): string => `declared:${file.folder}#${agent.id}`;

/** What folding a team reads of a placed row. */
export function placedTopic<R extends { topic: { id: string; state: AgentState } }>(p: PlacedRow<R>): { id: string; state: AgentState } {
  if (p.kind === "chat") return p.row.topic;
  const state = p.agent.state === "running" ? "running" : p.agent.state === "starting" || p.agent.state === "waiting" ? "starting" : "exited";
  return { id: placeholderId(p.file, p.agent), state };
}

/**
 * The rows a project's search keeps: those whose name, or whose ID in the project's file, holds
 * `query`, each with the team beneath it and the managers above it (docs/app-protocol.md, Chat list).
 */
export function searchPlaced<R extends { topic: Declares & { title: string }; depth: number }>(rows: readonly PlacedRow<R>[], query: string): PlacedRow<R>[] {
  if (!query.trim()) return [...rows];
  const depth = (p: PlacedRow<R>) => (p.kind === "chat" ? p.row.depth : p.depth);
  const names = (p: PlacedRow<R>) => (p.kind === "chat" ? [p.row.topic.title, p.row.topic.declared?.id] : [p.agent.name, p.agent.id]);
  const kept = new Set<number>();
  // The rows above the one read, by depth.
  let above: number[] = [];
  // The depth of the match whose team is being read.
  let team: number | undefined;
  rows.forEach((p, at) => {
    const level = depth(p);
    above = above.filter((i) => depth(rows[i]) < level);
    if (team !== undefined && level <= team) team = undefined;
    if (team === undefined && names(p).some((name) => name !== undefined && nameMatches(name, query))) {
      team = level;
      for (const i of above) kept.add(i);
    }
    if (team !== undefined) kept.add(at);
    above.push(at);
  });
  return rows.filter((_, at) => kept.has(at));
}

/** What starting a declared agent starts, in one line: "Agent Lead: lumen · large · manages a team · in Boss's team". */
export function agentLine(agent: DeclaredAgent, agents: readonly DeclaredAgent[] = []): string {
  const view = fileView({ folder: "", project: "", hash: "", state: "trusted", trusted: true, agents: [...agents.filter((a) => a.id !== agent.id), agent], schedules: [], pending: [] });
  return `Agent ${kit.declaredWords(JSON.stringify(agent))[0]}: ${view?.agents.at(-1)?.run ?? ""}`;
}

/** When a file schedule runs and what it starts, in one line: "Schedule nightly-review: cron 0 3 * * * (Europe/Athens) · prompts lead". */
export function scheduleLine(schedule: FileSchedule): string {
  return `Schedule ${schedule.id}: ${kit.fileScheduleWords(knownHarnesses(), JSON.stringify(schedule))[0]}`;
}

/** What approving a pending item starts, from the detail it carries. */
export function pendingLine(item: Wire.PendingItem, agents: readonly DeclaredAgent[] = []): string {
  const view = fileView({ folder: "", project: "", hash: "", state: "trusted", trusted: true, agents: [...agents], schedules: [], pending: [item] });
  return view?.pending[0]?.summary ?? `${item.kind} ${item.id}`;
}

/** What both apps show of a file, worked out by the kit. */
export interface FileView {
  state_line: string;
  state_label: string;
  note: string;
  need?: "trust" | "invalid" | "approval";
  can_trust: boolean;
  can_untrust: boolean;
  needs_owner: boolean;
  trust_summary: string[];
  agents: { title: string; label: string; detail: string; setup: string; run: string; startable: boolean }[];
  schedules: { run: string; when: string; target: string }[];
  pending: { key: string; label: string; run: string; summary: string }[];
}

/** Worked out once per file. */
const views = new WeakMap<object, FileView | undefined>();

export function fileView(file: ProjectFile): FileView | undefined {
  if (views.has(file)) return views.get(file);
  const json = kit.fileView(knownHarnesses(), JSON.stringify(file));
  const view = json === undefined ? undefined : (JSON.parse(json) as FileView);
  views.set(file, view);
  return view;
}

/** Whether a refusal says the file changed since the owner was shown it. */
export const changedRefusal = (message: string): boolean => /(^|\b)changed:/.test(message);

/** A file's state in a word or two, as its section's header shows it. */
export const FILE_LABEL = Object.fromEntries(
  (["untrusted", "invalid", "missing", "trusted"] as ProjectFile["state"][]).map((state) => [state, fileView({ folder: "", project: "", hash: "", state, trusted: state !== "untrusted", agents: [], schedules: [], pending: [] })?.state_line ?? state]),
) as Record<ProjectFile["state"], string>;

/** A file's state as its section shows it, folded or not: "Trusted · 2 awaiting approval". */
export function fileStateLine(file: ProjectFile): string {
  return fileView(file)?.state_line ?? FILE_LABEL[file.state];
}

/** A file's state alone: an untrusted one that does not check reads as both. */
export const fileState = (file: ProjectFile): string => fileStateLine({ ...file, pending: [] });

/**
 * When a file schedule runs, in words with its raw timing: "Daily at 10:30,
 * Europe/Athens (30 10 * * *)". A cron without a timezone runs in UTC, and says so.
 */
export function scheduleWhen(schedule: FileSchedule): string {
  return kit.fileScheduleWords(knownHarnesses(), JSON.stringify(schedule))[1];
}

/** What a file schedule starts each run: "Prompts declared agent lead", or "A new Lumen agent each run". */
export function scheduleTarget(schedule: FileSchedule): string {
  return kit.fileScheduleWords(knownHarnesses(), JSON.stringify(schedule))[2];
}

/** A declared agent's provider, model, and effort in one line: "lumen · large · high". */
export const agentSetup = (agent: DeclaredAgent): string => kit.declaredWords(JSON.stringify(agent))[3];
