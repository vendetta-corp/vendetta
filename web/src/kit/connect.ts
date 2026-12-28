// What the paired server says of its workers: whether it is a coordinator or one of them, and which
// are out of reach (crates/kit/src/connect.rs).
import * as kit from "./rust";
import type { WorkerAddress } from "./wire";

export type { WorkerAddress };

/** What stands in a chat's message box while its sandbox `name` is down. */
export const sandboxDownNote = (name: string): string => kit.sandboxDownNote(name);

export class Endpoints {
  private inner: kit.Endpoints;

  constructor(server: string) {
    this.inner = new kit.Endpoints(server);
  }

  /** The `workers` a `welcome`, `snapshot`, or `workers` event carried; absent reads as none. */
  workers(list: unknown) {
    this.inner.workers(JSON.stringify(Array.isArray(list) ? list : []));
  }

  /** A connection was answered or failed. */
  tried() {
    this.inner.tried();
  }

  /** The app is back from away, as a hidden tab: until the server answers, a list that reads every worker unlinked is old. */
  resumed() {
    this.inner.resumed();
  }

  /** The `self_worker` and `coordinator_web` a `welcome` or `snapshot` carried: a worker's pairing. */
  serving(selfWorker: string | undefined, coordinatorWeb?: string) {
    this.inner.serving(selfWorker, coordinatorWeb);
  }

  /** What to say of a chat not listed, on a worker's pairing: where other computers' chats are. */
  elsewhereNote(): string | undefined {
    return this.inner.elsewhereNote() ?? undefined;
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
