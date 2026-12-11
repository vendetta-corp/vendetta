// Which endpoint the app connects to: its paired server, or a worker of that
// coordinator directly while it does not answer (crates/kit/src/connect.rs).
import * as kit from "./rust";
import type { WorkerAddress } from "./wire";

export type { WorkerAddress };

/** Where to connect now: `fresh` when it is another endpoint than the last connection's. */
export interface Target {
  url: string;
  worker: WorkerAddress | null;
  fresh: boolean;
}

/** How long the coordinator may be silent before a worker serves, and how often it is tried again, in ms. */
export const ConnectTimers = { fallback: 10_000, retry: 30_000 };

export class Endpoints {
  private inner: kit.Endpoints;

  constructor(
    readonly coordinator: string,
    timers: { fallback: number; retry: number } = ConnectTimers,
  ) {
    this.inner = new kit.Endpoints(coordinator, timers.fallback, timers.retry);
  }

  /** The `workers` a `welcome`, `snapshot`, or `workers` event carried; absent reads as none. */
  workers(list: unknown) {
    this.inner.workers(JSON.stringify(Array.isArray(list) ? list : []));
  }

  target(now: number): Target {
    return JSON.parse(this.inner.target(now)) as Target;
  }

  answered(now: number) {
    this.inner.answered(now);
  }

  failed(now: number) {
    this.inner.failed(now);
  }

  /** While direct, the coordinator's URL once it is due to be tried again. */
  retryDue(now: number): string | undefined {
    return this.inner.retryDue(now) ?? undefined;
  }

  coordinatorAnswered() {
    this.inner.coordinatorAnswered();
  }

  /** The worker serving directly, for "Direct to NAME"; null on the paired server. */
  direct(): WorkerAddress | null {
    return JSON.parse(this.inner.direct()) as WorkerAddress | null;
  }

  /** The `self_worker` a `welcome` or `snapshot` carried: a worker's pairing, which never falls back. */
  serving(selfWorker: string | undefined) {
    this.inner.serving(selfWorker);
  }

  /** Whether a chat on `worker` (its `worker` id) is out of reach, and read-only: on another worker, or its worker unreachable. */
  workerUnreachable(worker: string | undefined): boolean {
    return this.inner.workerUnreachable(worker);
  }

  /** The note in an out-of-reach chat's composer's place. */
  unreachableNote(name: string): string {
    return this.inner.unreachableNote(name);
  }

  /** The worker the app is paired with, on a worker's pairing. */
  pairedWorker(): string | undefined {
    return this.inner.pairedWorker() ?? undefined;
  }

  /** Whether the paired server is a coordinator with workers to fall back to. */
  hasWorkers(): boolean {
    return this.inner.hasWorkers();
  }

  save(): string {
    return this.inner.save();
  }

  load(saved: string): boolean {
    return this.inner.load(saved);
  }
}

/** A chat as a switch of endpoints needs it. */
export interface CarryTopic {
  id: string;
  fleet_key?: string;
}

/** The open chat and the drafts after a switch of endpoints, moved to the new
 *  snapshot's chats by `fleet_key` (crates/kit/src/carry.rs): `open` is null when
 *  the open chat has no counterpart there. */
export function carryOver(
  open: string | undefined,
  drafts: Record<string, string>,
  before: CarryTopic[],
  after: CarryTopic[],
): { open: string | null; drafts: Record<string, string> } {
  return JSON.parse(kit.carryOver(open, JSON.stringify(drafts), JSON.stringify(before), JSON.stringify(after)));
}
