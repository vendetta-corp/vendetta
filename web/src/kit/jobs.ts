// An agent's background jobs, as the kit words them for every app (crates/kit/src/agent_jobs.rs).
import * as kit from "./rust";
import type * as Wire from "./wire";

export interface Job {
  id: string;
  title: string;
  /** Its kind, where the title doesn't say it. */
  kind?: string;
  startedMs?: number;
  /** There is more to see of it. */
  opens: boolean;
}

export interface Jobs {
  jobs: Job[];
  /** A sentence for what the rows don't say. */
  note?: string;
}

/** One job opened: plain text, the job's own. */
export interface JobRead {
  job: Job;
  command?: string;
  commandCut: boolean;
  output?: string;
  outputCut: boolean;
  ended: boolean;
  note?: string;
}

/** The wire's jobs, or why there are none. */
export type JobsAnswer = { jobs: Wire.AgentJobs } | { failed: string };

const parts = (answer: JobsAnswer): [string | undefined, string | undefined] => ("jobs" in answer ? [JSON.stringify(answer.jobs), undefined] : [undefined, answer.failed]);

/** "2 background jobs". */
export const jobsLabel = (count: number): string => kit.jobsLabel(count);

/** The list after `answer`; `subagents`: the chat lists those itself. */
export const jobsView = (held: Jobs | undefined, answer: JobsAnswer, harness: string | undefined, subagents: boolean): Jobs =>
  JSON.parse(kit.jobsView(held && JSON.stringify(held), ...parts(answer), harness, subagents)) as Jobs;

/** A row opened, before anything of it is read. */
export const jobOpened = (job: Job): JobRead => JSON.parse(kit.jobOpened(JSON.stringify(job))!) as JobRead;

/** The open job after `answer`: refreshed, or as it was once it ended or a read failed. */
export const jobRead = (held: JobRead, answer: JobsAnswer): JobRead => JSON.parse(kit.jobRead(JSON.stringify(held), ...parts(answer))!) as JobRead;
