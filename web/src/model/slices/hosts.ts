// VMs: what a new sandbox project can run on, and the hosts each fleet
// worker makes (docs/app-protocol.md, "Hosts"). Another worker's are asked
// with `at`, its name; its jobs are read with `jobs list {at}` while followed.

import { type HostOptions, type WorkerHosts, parseHostOptions, parseHosts, parseRuntimes } from "../../kit/hosts";
import { parseJobs, type Job } from "../../kit/sharing";
import type { AppStore, RequestOutcome } from "../store";

/** How often a job on another worker is read while followed, in ms. */
export const REMOTE_JOB_POLL = { ms: 2000 };

export class HostsSlice {
  async refreshRuntimes(this: AppStore): Promise<void> {
    const outcome = await this.call("projects", "runtimes", undefined, 20);
    if (outcome.kind === "done") this.runtimes = parseRuntimes(outcome.value);
    this.changed();
  }

  /**
   * Every worker's options and hosts: the one this app is relayed through
   * (asked without `at`), then each other worker of `workers` by name.
   */
  async refreshHosts(this: AppStore): Promise<void> {
    this.hostsLoading = true;
    this.changed();
    const ask = async (at?: string): Promise<WorkerHosts> => {
      const args = at ? { at } : undefined;
      const [options, list] = await Promise.all([this.call("hosts", "options", args, 30), this.call("hosts", "list", args, 30)]);
      const linked = at ? this.workerList.find((w) => w.name === at)?.state !== "unreachable" : true;
      if (options.kind !== "done" || list.kind !== "done") {
        const failed = options.kind !== "done" ? options : list;
        return { ...(at ? { worker: at } : {}), linked, hosts: [], error: failed.kind === "done" ? "" : failed.message };
      }
      const parsed = parseHostOptions(options.value);
      const hosts = parseHosts(list.value);
      const worker = parsed.worker ?? hosts.worker ?? at;
      return { ...(worker ? { worker } : {}), linked, options: parsed, hosts: hosts.hosts };
    };
    const others = this.workerList.map((w) => w.name);
    const answers = await Promise.all([ask(), ...others.map((name) => ask(name))]);
    const [own, ...rest] = answers;
    // The relayed-through worker is also among `workers`: one section each.
    const seen = new Set(own.worker ? [own.worker] : []);
    const listed = rest.filter((w) => (w.worker && !seen.has(w.worker) ? (seen.add(w.worker), true) : false)).sort((a, b) => (a.worker ?? "").localeCompare(b.worker ?? ""));
    this.hostWorkers = [own, ...listed];
    this.hostsLoading = false;
    this.changed();
  }

  /** `at` for a worker's section: none for the relayed-through one. */
  hostAt(this: AppStore, worker: string | undefined): string | undefined {
    const own = this.hostWorkers[0]?.worker;
    return worker && worker !== own ? worker : undefined;
  }

  /** The options of a worker this app can make a host on. */
  hostOptions(this: AppStore, worker: string | undefined): HostOptions | undefined {
    return this.hostWorkers.find((w, i) => (worker ? w.worker === worker : i === 0))?.options;
  }

  /** A host request; its job, on another worker, is followed until it ends. */
  async hostRequest(this: AppStore, action: string, args: Record<string, unknown>, busy: string): Promise<RequestOutcome> {
    const outcome = await this.sharing("hosts", action, args, busy, undefined, 45, true);
    const at = typeof args.at === "string" ? args.at : undefined;
    if (outcome.kind === "done" && at) {
      const job = (outcome.value as { job?: unknown } | null)?.job;
      const id = typeof job === "string" ? job : typeof (job as { id?: unknown })?.id === "string" ? (job as { id: string }).id : undefined;
      if (id) {
        if (job && typeof job === "object") this.remoteJobs = { ...this.remoteJobs, ...Object.fromEntries(parseJobs({ jobs: [job] }).map((j) => [j.id, j])) };
        this.followRemoteJob(id, at);
      }
    }
    return outcome;
  }

  /**
   * The running `host_*` job of a host on another worker, whoever started it:
   * read with `jobs list {at}` and followed as one started here.
   */
  async findHostJob(this: AppStore, at: string, name: string): Promise<void> {
    const outcome = await this.call("jobs", "list", { at }, 20);
    if (outcome.kind !== "done") return;
    const job = parseJobs(outcome.value).find((j) => j.kind.startsWith("host_") && j.target === name && j.state === "running");
    if (!job) return;
    this.remoteJobs = { ...this.remoteJobs, [job.id]: job };
    this.changed();
    this.followRemoteJob(job.id, at);
  }

  /** Reads another worker's jobs every 2 s until `id` ends there, for 10 minutes at most; once per job. */
  followRemoteJob(this: AppStore, id: string, at: string) {
    if (this.followedJobs.has(id)) return;
    this.followedJobs.add(id);
    const until = Date.now() + 10 * 60_000;
    const tick = async () => {
      const outcome = await this.call("jobs", "list", { at }, 20);
      let job: Job | undefined;
      if (outcome.kind === "done") {
        job = parseJobs(outcome.value).find((j) => j.id === id);
        if (job) this.remoteJobs = { ...this.remoteJobs, [id]: job };
        this.changed();
      }
      if ((!job || job.state === "running") && Date.now() < until) setTimeout(() => void tick(), REMOTE_JOB_POLL.ms);
      else {
        this.followedJobs.delete(id);
        void this.refreshHosts();
      }
    };
    setTimeout(() => void tick(), REMOTE_JOB_POLL.ms);
  }
}
