// What the paired server says of its workers: whether it is a coordinator or one of them, and which
// are out of reach (crates/kit/src/connect.rs).
import * as kit from "./rust";
import type { WorkerAddress } from "./wire";

export type { WorkerAddress };

/** What stands in a chat's message box while its sandbox `name` is down. */
export const sandboxDownNote = (name: string): string => kit.sandboxDownNote(name);

/** When the kit would go to a worker by itself, in ms: the iPhone app does, the web app never asks. */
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

  answered(now: number) {
    this.inner.answered(now);
  }

  failed(now: number) {
    this.inner.failed(now);
  }

  /** The app is back from away, as a hidden tab: until the server answers, a list that reads every worker unlinked is old. */
  resumed(now: number) {
    this.inner.resumed(now);
  }

  /** The `self_worker` a `welcome` or `snapshot` carried: a worker's pairing. */
  serving(selfWorker: string | undefined) {
    this.inner.serving(selfWorker);
  }

  /** Whether a chat on `worker` (its `worker` id) is out of reach, and read-only: its worker reads unreachable. */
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

  /** Whether the paired server is a coordinator with workers. */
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
