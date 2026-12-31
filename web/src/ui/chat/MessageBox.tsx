// The card at a chat's foot. On its top edge, whenever the agent isn't simply ready, what it is at: a tap opens its
// plan, what waits to be sent, its subagents and its background jobs. Beneath it the newest message still waiting,
// then the message box.
import { ChevronUp, ListChecks, ListOrdered, Pause, SquareTerminal } from "lucide-react";
import { type ReactNode, useEffect, useMemo, useState } from "react";
import * as chat from "../../kit/chatState";
import { type Job, jobsLabel } from "../../kit/jobs";
import { type Topic, elapsedText, subagentsLabel, toolText } from "../../kit/models";
import { count } from "../../kit/teams";
import type { Progress } from "../../kit/wire";
import { readLocal, writeLocal } from "../../model/storage";
import { routePath, store, useApp } from "../../model/store";
import { QueueDialog } from "../Bars";
import { Button, StateGlyph, cx, useShown } from "../common";
import { SEND_NOW } from "../MessageRow";
import { ProgressList } from "../Progress";
import { StartCard } from "../Start";
import { JobList, JobSheet, SubagentList } from "../Subagents";
import { Since, useStrip } from "./strip";

type Action = chat.QueuedCard["actions"][number];

/** What the chat's agent has not read yet, oldest first, as the kit lists it, and what each message can still do. */
function useWaiting(topic: string, running: boolean) {
  const queue = useApp((s) => s.state.queues[topic]);
  const messages = useApp((s) => s.state.messages[chat.key(topic)]);
  // The array changes in place; what the cards read of it is each owner message's receipt.
  const waitingKey = useApp((s) => (s.state.messages[chat.key(topic)] ?? []).map((m) => (m.from === "owner" ? `${m.id}${m.receipt ?? ""}${m.reason ?? ""}${m.cancellable ? "c" : ""}${m.text}` : "")).join("|"));
  const deliversNow = useApp((s) => {
    if (s.link.kind !== "online") return false;
    // Without a terminal every agent takes it, through what keeps it.
    if (s.state.topics[topic]?.headless) return true;
    const provider = s.state.topics[topic]?.provider ?? s.history?.find((e) => e.topic === topic)?.provider;
    return !!provider && !!s.harnesses.find((h) => h.id === provider)?.capabilities.includes("delivers_now");
  });
  // What an agent starts with stands in the chat already, and waits here once it is up.
  const starts = useApp((s) => !!s.state.topics[topic]?.start);
  const [ordering, setOrdering] = useState(false);
  const [busy, setBusy] = useState<string>();
  const { cards, paused } = useMemo(() => chat.queued(store.state, topic, running, deliversNow), [topic, queue, waitingKey, running, starts, deliversNow]);
  // A press the worker refuses leaves the card as it was: it frees again with the card's state, or after a while.
  useEffect(() => {
    setBusy(undefined);
  }, [waitingKey]);
  useEffect(() => {
    if (!busy) return;
    const timer = setTimeout(() => setBusy(undefined), 8000);
    return () => clearTimeout(timer);
  }, [busy]);
  const act = async (card: chat.QueuedCard, action: Action) => {
    if (action === "edit") return setOrdering(true);
    setBusy(card.id);
    // One that waits in this browser goes at once; another waiting prompt's card stays pressed until the agent answers; a queue item's returns when the worker has.
    if (card.waits === "queue") {
      await store.queue(action === "again" ? "again" : "remove", topic, { id: card.id });
      setBusy(undefined);
    } else {
      const message = messages?.find((m) => m.id === card.id);
      if (!message || !(action === "send_now" ? store.press({ text: "Send now", data: SEND_NOW }, message) : store.cancelWaiting(message))) setBusy(undefined);
    }
  };
  return { cards, paused, busy, act, ordering, setOrdering };
}

type Waiting = ReturnType<typeof useWaiting>;

/** Messages the agent has not read yet, and what each can still do: while its host is out of reach (`away`), only Cancel on one that waits here. `headed`: the list stands under its own "Queued". */
function QueuedMessages({ cards, busy, act, away, headed = false }: Pick<Waiting, "cards" | "busy" | "act"> & { away: boolean; headed?: boolean }) {
  return (
    <ul className="queued" aria-label="Queued messages">
      {cards.map((card) => (
        <li key={card.id} className="queued__card">
          {(card.reason || !headed) && <span className="queued__label">{card.reason ?? "Queued"}</span>}
          <span className="queued__text">{card.text}</span>
          {card.actions.length > 0 && (!away || card.waits === "device") && (
            <span className="queued__actions">
              {card.actions.includes("send_now") && (
                <button type="button" disabled={busy === card.id} title="Stop the agent's turn so this message goes now" onClick={() => void act(card, "send_now")}>
                  Send now
                </button>
              )}
              {card.actions.includes("edit") && (
                <button type="button" onClick={() => void act(card, "edit")}>
                  Edit
                </button>
              )}
              {card.actions.includes("again") && (
                <button type="button" title="Nobody knows whether it arrived: this queues it once more" disabled={busy === card.id} onClick={() => void act(card, "again")}>
                  Send again
                </button>
              )}
              {card.actions.includes("remove") && (
                <button type="button" title={card.waits === "queue" ? "Remove it from the queue" : "Takes it back; it is never sent"} aria-label={card.waits === "queue" ? "Remove queued message" : "Cancel this message"} data-testid={card.waits === "queue" ? undefined : "cancel-waiting"} disabled={busy === card.id} onClick={() => void act(card, "remove")}>
                  {card.waits === "queue" ? "Remove" : "Cancel"}
                </button>
              )}
            </span>
          )}
        </li>
      ))}
    </ul>
  );
}

function Group({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="details__group" aria-label={title}>
      <h3 className="details__title">
        {title}
        {action}
      </h3>
      {children}
    </section>
  );
}

/** What the strip opens: the plan, the messages waiting, the subagents, the background jobs. */
function Details({ topic, info, away, progress, waiting, job, onJob }: { topic: string; info: Topic; away: boolean; progress?: Progress; waiting: Waiting; job?: Job; onJob: (job: Job) => void }) {
  const { cards, paused } = waiting;
  return (
    <div className="details">
      {progress && (
        <Group title="Plan">
          <ProgressList progress={progress} topic={topic} replyable={() => true} />
        </Group>
      )}
      {(cards.length > 0 || paused) && (
        <Group
          title="Queued"
          action={
            !away &&
            cards.some((c) => c.waits === "queue") && (
              <button type="button" className="details__action" onClick={() => waiting.setOrdering(true)}>
                Reorder or clear…
              </button>
            )
          }
        >
          {paused && (
            <p className="details__paused">
              The queue is paused.
              {!away && (
                <Button size="sm" onClick={() => void store.queue("resume", topic)}>
                  Resume
                </Button>
              )}
            </p>
          )}
          {cards.length > 0 && <QueuedMessages {...waiting} away={away} headed />}
        </Group>
      )}
      {!!info.subagents?.length && (
        <Group title="Subagents">
          <SubagentList subagents={info.subagents} />
        </Group>
      )}
      {info.runningJobs > 0 && (
        <Group title="Background jobs">
          <JobList topic={topic} provider={info.provider} subagents={!!info.subagents?.length} opened={!!job} onOpen={onJob} />
        </Group>
      )}
    </div>
  );
}

/** The strip on the card's top edge, and what is still to be sent beneath it. */
function Strip({ topic, info, away }: { topic: string; info: Topic; away: boolean }) {
  const running = info.state === "running";
  // A new agent's start says itself on its own card.
  const at = useStrip(topic, { doing: true, inChat: true });
  const said = info.start ? null : at;
  const { team } = useShown(info);
  const progress = useApp((s) => s.state.progress[topic]);
  const queue = useApp((s) => s.state.queues[topic]);
  const waiting = useWaiting(topic, running);
  const [open, setOpen] = useState<boolean>(() => readLocal("progressExpanded", false));
  // The plan as one line, as the kit counts it.
  const plan = useMemo(() => (progress ? chat.planBar(store.state, topic) : undefined), [topic, progress]);
  const { cards, paused } = waiting;
  const helpers = info.subagents?.length ?? 0;
  const jobs = info.runningJobs;
  // It stays open once its job, the last one, ended and the list went.
  const [job, setJob] = useState<Job>();
  // One message waiting shows as itself, beneath the strip.
  const queued = paused || (!running && queue && !cards.length) ? chat.queueSummary(queue?.items.length ?? 0, queue?.paused) : cards.length > 1 ? chat.queueSummary(cards.length) : undefined;
  // One thing in words, the first that holds; the rest as figures at its right.
  const says: { kind: "state" | "queue" | "plan" | "helpers" | "jobs"; icon: ReactNode; text: string } | undefined = said
    ? { kind: "state", icon: <StateGlyph state={said.state} team={team} size={14} />, text: said.text }
    : paused
      ? { kind: "queue", icon: <Pause size={14} />, text: queued! }
      : plan
        ? { kind: "plan", icon: <ListChecks size={14} />, text: plan.says }
        : helpers
          ? { kind: "helpers", icon: <StateGlyph state="running" size={14} />, text: subagentsLabel(helpers) }
          : queued
            ? { kind: "queue", icon: <ListOrdered size={14} />, text: queued }
            : jobs
              ? { kind: "jobs", icon: <SquareTerminal size={14} />, text: jobsLabel(jobs) }
              : undefined;
  const opens = !!progress || cards.length > 0 || paused || helpers > 0 || jobs > 0;
  const newest = cards.at(-1);
  const silent = !says && !newest;
  const shown = open && opens && !silent;
  const beside = [
    helpers > 0 && says?.kind !== "helpers" && { text: count(helpers, "subagent") },
    jobs > 0 && says?.kind !== "jobs" && !info.backgroundJobs && { text: count(jobs, "job") },
    queued && says?.kind !== "queue" && { text: queued, className: paused ? "tone-ask" : undefined },
    plan?.blocked && { text: `${progress?.summary.blocked ?? 1} blocked`, className: "strip__blocked" },
  ].filter((fact) => !!fact);
  const done = plan && `${plan.done} of ${plan.total} done`;
  // It names a member: its words open that member's chat, and what stands at their right the details.
  const member = said?.opens;
  const words = says && (
    <>
      <span className="strip__icon" aria-hidden>
        {says.icon}
      </span>
      {/* Beside it a time ticks, which nobody needs read out. */}
      <span className="strip__text" title={says.text} role={opens || member ? undefined : "status"}>
        {says.text}
      </span>
      {said?.sinceMs !== undefined && <Since ms={said.sinceMs} className="strip__since" />}
    </>
  );
  const facts = says && (
    <span className="strip__facts">
      {beside.map(({ text, className }) => (
        <span key={text} className={className}>
          {text}
        </span>
      ))}
      {plan && (
        <span className="strip__count num" role="img" aria-label={done}>
          {plan.done}/{plan.total}
        </span>
      )}
      {opens && <ChevronUp size={14} className={cx("strip__chevron", shown && "is-open")} aria-hidden />}
    </span>
  );
  // All it shows, read aloud: the time to the minute, so the name keeps still.
  const since = said?.sinceMs !== undefined && Date.now() - said.sinceMs >= 60_000 && elapsedText(Date.now() - said.sinceMs);
  const label = says && [`${shown ? "Hide" : "Show"} ${progress ? "Progress" : "details"}${member ? "" : `: ${says.text}`}`, since, ...beside.map(({ text }) => text), done].filter(Boolean).join(", ");
  const details = {
    type: "button" as const,
    "aria-expanded": shown,
    "aria-label": label,
    onClick: () => {
      setOpen(!shown);
      writeLocal("progressExpanded", !shown);
    },
  };
  return (
    <>
      {shown && <Details topic={topic} info={info} away={away} progress={progress} waiting={waiting} job={job} onJob={setJob} />}
      {says &&
        (member ? (
          <div className="strip strip--member">
            <a className="strip__part strip__open" href={`#/${routePath({ kind: "topic", topic: member })}`}>
              {words}
            </a>
            {opens && (
              <button className="strip__part" {...details}>
                {facts}
              </button>
            )}
          </div>
        ) : opens ? (
          <button className={cx("strip", says.kind === "queue" && paused && "is-held")} {...details}>
            {words}
            {facts}
          </button>
        ) : (
          <div className="strip">
            {words}
            {facts}
          </div>
        ))}
      {newest && !shown && <QueuedMessages {...waiting} away={away} cards={[newest]} />}
      {waiting.ordering && !silent && <QueueDialog topic={topic} onClose={() => waiting.setOrdering(false)} />}
      {job && <JobSheet topic={topic} job={job} onClose={() => setJob(undefined)} />}
    </>
  );
}

/** An approval no card in the chat can answer: the call that waits, unless a card tells of it (`told`), and the terminal that takes the answer. */
export function TerminalAnswer({ topic, info, told }: { topic: string; info: Topic; told: boolean }) {
  const call = told ? undefined : (info.tools ?? []).filter((t) => !t.done).at(-1);
  return (
    <div className="box__approval" role={told ? undefined : "alert"}>
      {call && <code>{toolText(call)}</code>}
      {!told && <p>{info.headless ? "Messages you send wait until its call is done." : "Answer it in the agent's terminal. Messages you send wait until its call is done."}</p>}
      {!info.headless && (
        <Button size="sm" icon={<SquareTerminal size={14} />} onClick={() => store.inspect(topic)}>
          Open terminal
        </Button>
      )}
    </div>
  );
}

export function MessageBox({ topic, info, away, terminal, children }: { topic?: string; info?: Topic; away: boolean; /** It waits for an approval no card in the chat takes, its terminal here (`terminalApproval`). */ terminal?: "told" | "untold"; /** The message box, or why there is none. */ children: ReactNode }) {
  return (
    <div className="box">
      {topic && info?.start && <StartCard topic={topic} start={info.start} />}
      {topic && info && !info.groupChat && <Strip key={topic} topic={topic} info={info} away={away} />}
      {topic && info && terminal && <TerminalAnswer topic={topic} info={info} told={terminal === "told"} />}
      {children}
    </div>
  );
}
