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

  /** The `workers` a `welcome` or `snapshot` carried; absent reads as none. */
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
