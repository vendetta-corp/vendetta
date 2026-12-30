// What a chat's agent has working beside it, its subagents and its background jobs: a row each, wherever they are
// listed, and the sheet a row opens.
import { SquareTerminal } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { type AgentState, type Subagent, elapsedText, subagentLine, toolText } from "../kit/models";
import { type Job, type JobRead, type Jobs, type JobsAnswer, jobOpened, jobRead, jobsView } from "../kit/jobs";
import { subagentStatus } from "../kit/words";
import { store } from "../model/store";
import { Dialog, RuledRow, RuledTable, StateGlyph, cx, providerName } from "./common";
import { PlainSection } from "./ToolCallPart";

/** Now, ticking each second while mounted. */
function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

function Started({ ms }: { ms: number }) {
  return (
    <RuledRow label="Started">
      <time>{new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" })}</time>
    </RuledRow>
  );
}

const running = (subagent: Subagent, now: number): string | undefined => (subagent.started_ms ? elapsedText(now - subagent.started_ms) : undefined);

/** Drawn as an agent's state is; one that waits on its parent stands still. */
const GLYPH: Record<Subagent["status"], AgentState> = { pending: "starting", running: "running", waiting: "unknown" };

function SubagentMark({ status }: { status: Subagent["status"] }) {
  return (
    <span className="subagents__mark" aria-hidden>
      <StateGlyph state={GLYPH[status]} size={14} />
    </span>
  );
}

function SubagentRow({ subagent, now, onOpen }: { subagent: Subagent; now: number; onOpen: () => void }) {
  const line = useMemo(() => subagentLine(subagent), [subagent]);
  const time = running(subagent, now);
  return (
    <li>
      <button type="button" className="subagents__row" onClick={onOpen} aria-label={`${subagent.description}, ${subagentStatus(subagent.status).toLowerCase()}${time ? `, ${time}` : ""}`}>
        <SubagentMark status={subagent.status} />
        <span className="subagents__text">
          <span className="subagents__task">{subagent.description}</span>
          {line && <span className="subagents__line">{line}</span>}
        </span>
        {time && <span className="subagents__time num">{time}</span>}
      </button>
    </li>
  );
}

/** A subagent's sheet: what it was asked, its type and model, how long it has run, and what it is doing. */
function SubagentSheet({ subagent, now, onClose }: { subagent: Subagent; now: number; onClose: () => void }) {
  const time = running(subagent, now);
  const tools = subagent.tools ?? [];
  return (
    <Dialog title={subagent.description} onClose={onClose} className="subagent-sheet">
      <RuledTable label="Subagent">
        {subagent.kind && <RuledRow label="Type">{subagent.kind}</RuledRow>}
        {subagent.model && <RuledRow label="Model">{subagent.model}</RuledRow>}
        <RuledRow label="Status">
          <span className="subagents__status">
            <SubagentMark status={subagent.status} />
            {subagentStatus(subagent.status)}
          </span>
        </RuledRow>
        {time && (
          <RuledRow label="Running for">
            <span className="num">{time}</span>
          </RuledRow>
        )}
        {subagent.started_ms && <Started ms={subagent.started_ms} />}
        {subagent.activity && <RuledRow label="Doing now">{subagent.activity}</RuledRow>}
      </RuledTable>
      {tools.length > 0 && (
        <ul className="subagent-sheet__tools mono" aria-label="Tool calls">
          {tools.map((call, index) => (
            <li key={index} className={cx(call.done && "is-done")}>
              ⏺ {toolText({ name: call.name, detail: call.detail })}
            </li>
          ))}
        </ul>
      )}
    </Dialog>
  );
}

/** A chat's working subagents, whatever its state: each opens its sheet. */
export function SubagentList({ subagents }: { subagents: Subagent[] }) {
  const now = useNow();
  const [opened, setOpened] = useState<string>();
  const open = subagents.find((s) => s.id === opened);
  // One that finished closes its sheet.
  useEffect(() => {
    if (opened && !open) setOpened(undefined);
  }, [opened, open]);
  return (
    <>
      <ul className="subagents__list" aria-label="Subagents">
        {subagents.map((subagent) => (
          <SubagentRow key={subagent.id} subagent={subagent} now={now} onOpen={() => setOpened(subagent.id)} />
        ))}
      </ul>
      {open && <SubagentSheet subagent={open} now={now} onClose={() => setOpened(undefined)} />}
    </>
  );
}

/** How long the list, and an open job, rest between two reads. */
const LIST_MS = 5000;
const JOB_MS = 2000;

/** Reads a chat's background jobs, `job` in full, at once and `every` ms after each answer, while mounted, not `idle` and the page is on screen. */
function useJobReads(topic: string, job: string | undefined, every: number, idle: boolean, take: (answer: JobsAnswer) => void) {
  const taken = useRef(take);
  taken.current = take;
  useEffect(() => {
    if (idle) return;
    let over = false;
    let asking = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const ask = async () => {
      clearTimeout(timer);
      if (over || asking || document.visibilityState === "hidden") return;
      asking = true;
      const answer = await store.fetchAgentJobs(topic, job);
      asking = false;
      if (over) return;
      taken.current(answer);
      timer = setTimeout(ask, every);
    };
    void ask();
    document.addEventListener("visibilitychange", ask);
    return () => {
      over = true;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", ask);
    };
  }, [topic, job, every, idle]);
}

const ran = (job: Job, now: number): string | undefined => (job.startedMs ? elapsedText(Math.max(0, now - job.startedMs)) : undefined);

function JobRow({ job, now, onOpen }: { job: Job; now: number; onOpen: () => void }) {
  const time = ran(job, now);
  const row = (
    <>
      <span className="subagents__mark" aria-hidden>
        <SquareTerminal size={14} />
      </span>
      <span className="subagents__text">
        <span className="subagents__task">{job.title}</span>
        {job.kind && <span className="subagents__line">{job.kind}</span>}
      </span>
      {time && <span className="subagents__time num">{time}</span>}
    </>
  );
  return (
    <li>
      {job.opens ? (
        <button type="button" className="subagents__row" onClick={onOpen} aria-label={[job.title, job.kind, time].filter(Boolean).join(", ")}>
          {row}
        </button>
      ) : (
        <div className="subagents__row is-still">{row}</div>
      )}
    </li>
  );
}

/** What a chat's agent runs in the background, read while it shows; still while `opened`, whose sheet reads. */
export function JobList({ topic, provider, subagents, opened, onOpen }: { topic: string; provider?: string; /** The chat lists its subagents itself. */ subagents: boolean; opened: boolean; onOpen: (job: Job) => void }) {
  const now = useNow();
  const [list, setList] = useState<Jobs>();
  const harness = provider ? providerName(provider) : "Its agent";
  useJobReads(topic, undefined, LIST_MS, opened, (answer) => setList((held) => jobsView(held, answer, harness, subagents)));
  if (!list) return <p className="jobs__note">Loading…</p>;
  return (
    <>
      {list.jobs.length > 0 && (
        <ul className="subagents__list" aria-label="Background jobs">
          {list.jobs.map((job) => (
            <JobRow key={job.id} job={job} now={now} onOpen={() => onOpen(job)} />
          ))}
        </ul>
      )}
      {list.note && <p className="jobs__note">{list.note}</p>}
    </>
  );
}

/** A job's sheet: its whole command and its latest output, fresh while it shows; one that ended keeps what it showed. */
export function JobSheet({ topic, job, onClose }: { topic: string; job: Job; onClose: () => void }) {
  const now = useNow();
  const [read, setRead] = useState<JobRead>(() => jobOpened(job));
  useJobReads(topic, job.id, JOB_MS, read.ended, (answer) => setRead((held) => jobRead(held, answer)));
  const time = read.ended ? undefined : ran(read.job, now);
  const empty = read.command === undefined && read.output === undefined && !read.note;
  return (
    <Dialog title={read.job.title} onClose={onClose} className="job-sheet">
      <RuledTable label="Background job">
        {read.job.kind && <RuledRow label="Type">{read.job.kind}</RuledRow>}
        {time && (
          <RuledRow label="Running for">
            <span className="num">{time}</span>
          </RuledRow>
        )}
        {read.job.startedMs && <Started ms={read.job.startedMs} />}
      </RuledTable>
      {read.command !== undefined && <PlainSection label="Command" text={read.command} cut={read.commandCut && "The rest is not shown"} />}
      {read.output !== undefined && <PlainSection label="Output" text={read.output} cut={read.outputCut && "Earlier output is not shown"} follows />}
      {(read.note || empty) && (
        <p className="jobs__note" role="status">
          {read.note ?? "Loading…"}
        </p>
      )}
    </Dialog>
  );
}
