// VMs in the apps: what a new sandbox project can run on, and the hosts each
// fleet worker makes as VMs (docs/app-protocol.md, "Sandbox projects" and
// "Hosts"; docs/hosts.md). Words as iOS says them.
import { arr, num, obj, str } from "./models";

/** `container`, `vm`, or `microvm`. */
export type VmKind = "container" | "vm" | "microvm";

/** A VM's sizes as the worker gives them (`"4g"`, `"40G"`). */
export interface VmSize {
  cpus?: number;
  memory?: string;
  disk?: string;
}

/** The VM folder's bytes. */
export interface VmBudget {
  used: number;
  total: number;
  free: number;
}

/** One runtime a new sandbox project can take, or why not. */
export interface SandboxRuntime {
  runtime: string;
  kind: VmKind;
  available: boolean;
  reason?: string;
  default: boolean;
  defaults?: VmSize;
}

export interface SandboxRuntimes {
  runtimes: SandboxRuntime[];
  budget: VmBudget;
}

/** A kind of host one worker can make, or why not. */
export interface HostKind {
  kind: "vm" | "microvm";
  available: boolean;
  reason?: string;
  defaults: VmSize;
}

/** What one worker can make; `worker` names it, absent for the only one. */
export interface HostOptions {
  worker?: string;
  kinds: HostKind[];
  budget: VmBudget;
  canEnroll: boolean;
}

export type HostState = "running" | "stopped" | "busy" | "creating" | "updating" | "missing";

/** A host a worker made; sizes in bytes. */
export interface Host {
  name: string;
  kind: "vm" | "microvm";
  state: HostState;
  cpus: number;
  memory: number;
  disk: number;
  diskUsed: number;
  workerId?: string;
  linked: boolean;
}

/** One worker's hosts, or why they could not be read. */
export interface WorkerHosts {
  /** Its name; absent for the only worker, with no coordinator. */
  worker?: string;
  /** Whether the coordinator hears it, as `workers` says; the relaying one always. */
  linked: boolean;
  options?: HostOptions;
  hosts: Host[];
  /** It did not answer. */
  error?: string;
}

const KINDS: VmKind[] = ["container", "vm", "microvm"];
const HOST_KINDS = ["vm", "microvm"] as const;
const STATES: HostState[] = ["running", "stopped", "busy", "creating", "updating", "missing"];

export const KIND_WORDS: Record<VmKind, string> = { container: "Container", vm: "VM", microvm: "Micro VM" };
export const STATE_WORDS: Record<HostState, string> = { running: "Running", stopped: "Stopped", busy: "Busy", creating: "Creating", updating: "Updating", missing: "Missing" };

function size(value: unknown): VmSize {
  const s = obj(value);
  const cpus = num(s.cpus);
  const memory = str(s.memory);
  const disk = str(s.disk);
  return { ...(cpus !== undefined ? { cpus } : {}), ...(memory ? { memory } : {}), ...(disk ? { disk } : {}) };
}

function budget(value: unknown): VmBudget {
  const b = obj(value);
  return { used: num(b.used) ?? 0, total: num(b.total) ?? 0, free: num(b.free) ?? 0 };
}

/** `projects runtimes`: a runtime of a kind this client does not know is left out. */
export function parseRuntimes(value: unknown): SandboxRuntimes {
  const v = obj(value);
  const runtimes = arr(v.runtimes).flatMap((item): SandboxRuntime[] => {
    const r = obj(item);
    const runtime = str(r.runtime);
    const kind = str(r.kind) as VmKind;
    if (!runtime || !KINDS.includes(kind)) return [];
    const reason = str(r.reason);
    return [{ runtime, kind, available: r.available === true, ...(reason ? { reason } : {}), default: r.default === true, ...(r.defaults ? { defaults: size(r.defaults) } : {}) }];
  });
  return { runtimes, budget: budget(v.budget) };
}

/** `hosts options`. */
export function parseHostOptions(value: unknown): HostOptions {
  const v = obj(value);
  const worker = str(v.worker);
  const kinds = arr(v.kinds).flatMap((item): HostKind[] => {
    const k = obj(item);
    const kind = str(k.kind) as HostKind["kind"];
    if (!HOST_KINDS.includes(kind)) return [];
    const reason = str(k.reason);
    return [{ kind, available: k.available === true, ...(reason ? { reason } : {}), defaults: size(k.defaults) }];
  });
  return { ...(worker ? { worker } : {}), kinds, budget: budget(v.budget), canEnroll: v.can_enroll === true };
}

/** `hosts list`: its hosts, and the worker that answered. */
export function parseHosts(value: unknown): { worker?: string; hosts: Host[] } {
  const v = obj(value);
  const worker = str(v.worker);
  const hosts = arr(v.hosts).flatMap((item): Host[] => {
    const h = obj(item);
    const name = str(h.name);
    const kind = str(h.kind) as Host["kind"];
    if (!name || !HOST_KINDS.includes(kind)) return [];
    const state = STATES.includes(h.state as HostState) ? (h.state as HostState) : "missing";
    const workerId = str(h.worker_id);
    return [{ name, kind, state, cpus: num(h.cpus) ?? 0, memory: num(h.memory) ?? 0, disk: num(h.disk) ?? 0, diskUsed: num(h.disk_used) ?? 0, ...(workerId ? { workerId } : {}), linked: h.linked === true }];
  });
  return { ...(worker ? { worker } : {}), hosts };
}

const GB = 1024 ** 3;

/** Bytes as GB: `4 GB`, `12.1 GB` (one decimal below 100, none from there). */
export function gb(bytes: number): string {
  const value = bytes / GB;
  const shown = value >= 100 || Number.isInteger(value) ? String(Math.round(value)) : (Math.round(value * 10) / 10).toFixed(1).replace(/\.0$/, "");
  return `${shown} GB`;
}

/** A size string (`"4g"`, `"512M"`, `"1t"`) in GB; undefined for one that is not a size. */
export function sizeGb(text: string | undefined): number | undefined {
  const match = /^\s*(\d+(?:\.\d+)?)\s*([kmgt])?i?b?\s*$/i.exec(text ?? "");
  if (!match) return undefined;
  const scale: Record<string, number> = { k: 1 / 1024 ** 2, m: 1 / 1024, g: 1, t: 1024 };
  return Number(match[1]) * scale[(match[2] ?? "g").toLowerCase()];
}

/** `2 CPUs · 4 GB · 40 GB`. */
export function sizesLine(host: Pick<Host, "cpus" | "memory" | "disk">): string {
  return `${host.cpus} ${host.cpus === 1 ? "CPU" : "CPUs"} · ${gb(host.memory)} · ${gb(host.disk)}`;
}

/** `VM folder: 14 GB of 40 GB used`. */
export function budgetLine(budget: VmBudget): string {
  return `VM folder: ${gb(budget.used)} of ${gb(budget.total)} used`;
}

/** A stepper's bounds, as iOS's. */
export const LIMITS = {
  cpus: { min: 1, max: 32, step: 1 },
  memory: { min: 1, max: 64, step: 1 },
  disk: { min: 5, max: 500, step: 5 },
} as const;

const clamp = (value: number, limit: { min: number; max: number }) => Math.min(limit.max, Math.max(limit.min, value));

/** A kind's defaults as stepper values: CPUs, memory GB, disk GB. */
export interface Sizes {
  cpus: number;
  memory: number;
  disk: number;
}

export function startSizes(defaults: VmSize | undefined): Sizes {
  return {
    cpus: clamp(Math.round(defaults?.cpus ?? 2), LIMITS.cpus),
    memory: clamp(Math.round(sizeGb(defaults?.memory) ?? 4), LIMITS.memory),
    disk: clamp(Math.round((sizeGb(defaults?.disk) ?? 30) / 5) * 5, LIMITS.disk),
  };
}

/** The sizes to send: only those changed from the defaults, as `"4g"` and `"40G"`; none left out reads `[vms]`'s. */
export function changedSize(sizes: Sizes, defaults: VmSize | undefined): VmSize {
  const start = startSizes(defaults);
  return {
    ...(sizes.cpus !== start.cpus ? { cpus: sizes.cpus } : {}),
    ...(sizes.memory !== start.memory ? { memory: `${sizes.memory}g` } : {}),
    ...(sizes.disk !== start.disk ? { disk: `${sizes.disk}G` } : {}),
  };
}

/** A host's name as the worker takes it: `a-z 0-9 -`. */
export const validHostName = (name: string): boolean => /^[a-z0-9-]+$/.test(name);

/** Tags typed comma or space separated. */
export function parseTags(text: string): string[] {
  return [...new Set(text.split(/[\s,]+/).map((t) => t.trim()).filter(Boolean))];
}

/** The agents a `host_busy` refusal names: `agents run on lab: Fix login, Review PR. Stop them first`. */
export function busyAgents(message: string, host: string): string[] | undefined {
  const prefix = `agents run on ${host}: `;
  const at = message.indexOf(prefix);
  if (at < 0) return undefined;
  const rest = message.slice(at + prefix.length).replace(/\.?\s*Stop them first\.?\s*$/, "");
  const names = rest.split(", ").map((n) => n.trim()).filter(Boolean);
  return names.length ? names : undefined;
}

/** Why a worker makes no hosts: its first unavailable kind's reason, or that it joined no coordinator. */
export function makesNone(options: HostOptions): string | undefined {
  if (!options.canEnroll) return "not joined to a coordinator";
  if (options.kinds.some((k) => k.available)) return undefined;
  return options.kinds.find((k) => k.reason)?.reason ?? "no VM kind runs here";
}

/** Whether a worker can make a host now. */
export const canMake = (options: HostOptions | undefined): boolean => !!options && options.canEnroll && options.kinds.some((k) => k.available);

/** A runtime that cannot run here: `Micro VM can't run here: REASON.` */
export function cannotRun(runtime: SandboxRuntime): string {
  return `${KIND_WORDS[runtime.kind]} can't run here${runtime.reason ? `: ${runtime.reason.replace(/\.$/, "")}` : ""}.`;
}
