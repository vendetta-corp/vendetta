// Home, with no chat open: what needs the owner, answered where it stands; the replies not read yet; what runs next,
// what is due today, and the plan's usage.
import { type ReactNode, useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import { when } from "../kit/overview";
import { fileNeed, fileNeedSpoken, homeTree } from "../kit/projects";
import { questionCard } from "../kit/question";
import { type Schedule, scheduleName } from "../kit/schedules";
import { type PersonalTask, agenda, taskSections } from "../kit/tasks";
import { formatTime, validZone } from "../kit/time";
import { ago } from "../kit/words";
import { type PriorityCard, awayHosts, openCards } from "../model/priority";
import { routePath, store, useApp } from "../model/store";
import { useAnswerGuard } from "./answerGuard";
import { AskCard } from "./AskCard";
import { useStrip } from "./chat/strip";
import { Button, type Confirmation, ConfirmDialog, SectionLabel, cx, useShown } from "./common";
import { useMinute } from "./minute";
import { useMasterUsage } from "./plugin/UsagePart";
import { standing, useCardWords } from "./rowWords";
import { WaitingCards, useWaitingCards } from "./SecretCard";
import { sectionOf, useSections } from "./sections";
import { TopicRow } from "./TopicRow";
import { Limits, limitsTitle } from "./Usage";

/** How many unread replies show before the rest are left to the list, and how many runs and tasks. */
const UNREAD = 6;
const ROWS = 5;

const hrefOfTopic = (topic: string) => `#/topic/${encodeURIComponent(topic)}`;

/** A section, its name with its count over what it holds. */
function Part({ title, count, children }: { title: string; count?: number; children: ReactNode }) {
  return (
    <section aria-label={title}>
      <SectionLabel title={count ? <>{title} <span className="num">{count}</span></> : title} />
      {children}
    </section>
  );
}

/** What waits outside the chats, a line each: project files that ask for the owner, schedules to look at. */
function Notices() {
  const files = useApp((s) => s.projectFiles);
  const view = useApp((s) => s.view);
  const schedules = useApp((s) => s.schedules?.schedules);
  const paused = schedules?.filter((x) => x.recoveryNeeded) ?? [];
  const waiting = useMemo(() => {
    const projects = homeTree(view).sections.map((section) => section.title);
    return projects.flatMap((project) => {
      const need = files ? fileNeed(files, project) : undefined;
      return need ? [{ project, need }] : [];
    });
  }, [view, files]);
  if (!waiting.length && !paused.length) return null;
  const link = (project: string) => (
    <a key={project} href={`#/${routePath({ kind: "project", project })}`}>
      {project}
    </a>
  );
  return (
    <ul className="dash-notices home__notices" role="status" aria-label="Notices">
      {waiting.length > 0 && (
        <li className="dash-notice">
          <span className="dash-notice__kicker tone-ask-text">Project files</span>
          <span className="dash-notice__text">
            {waiting.length === 1 ? (
              <>
                {link(waiting[0].project)}: {fileNeedSpoken(waiting[0].need)}
              </>
            ) : (
              <>
                {waiting.length} wait for you: {waiting.map((w, i) => [i > 0 && ", ", link(w.project)])}
              </>
            )}
          </span>
        </li>
      )}
      {paused.length > 0 && (
        <li className="dash-notice">
          <span className="dash-notice__kicker tone-ask-text">Paused</span>
          <span className="dash-notice__text">
            {paused.map((x, i) => [
              i > 0 && ", ",
              <a key={x.id} href={`#/${routePath({ kind: "schedule", id: x.id })}`}>
                {scheduleName(x)}
              </a>,
            ])}
            : check {paused.length === 1 ? "the last run" : "their last runs"}
          </span>
        </li>
      )}
    </ul>
  );
}

const OpenChat = ({ topic }: { topic: string }) => (
  <div className="card__actions">
    <Button size="sm" onClick={() => store.show({ kind: "topic", topic })}>
      Open
    </Button>
  </div>
);

/** A question with its options, or a call with every button its dialog has where all of it shows. */
function Asking({ card }: { card: PriorityCard }) {
  useMinute();
  const [held, answers] = useAnswerGuard(card.message);
  const approval = card.kind === "approval";
  const message = () => chat.find(store.state, card.topic, card.message);
  // Not all of its call shows: Open stands where allowing it would.
  const opens = approval && !card.allow;
  const buttons = opens ? (card.deny ? [card.deny] : []) : approval ? (message()?.buttons.flat() ?? []) : card.options;
  const asked = approval ? undefined : message();
  // What the agent recommends is filled, as Allow is.
  const first = approval ? card.allow?.data : asked && questionCard(asked)?.options.find((option) => option.recommended)?.button.data;
  return (
    <AskCard topic={card.topic} state={approval ? "approval" : "question"} href={hrefOfTopic(card.topic)} says={card.text} call={card.call} end={<span className="num">{ago(card.ts)}</span>}>
      {buttons.length === 0 ? (
        <OpenChat topic={card.topic} />
      ) : (
        <div ref={answers} className="card__actions">
          {opens && (
            <Button size="sm" onClick={() => store.show({ kind: "topic", topic: card.topic })}>
              Open
            </Button>
          )}
          {buttons.map((button) => (
            <Button
              key={button.data}
              size="sm"
              variant={button.data === first ? "primary" : "secondary"}
              held={held}
              onClick={() => {
                const m = message();
                if (m) store.press(button, m);
              }}
            >
              {button.text}
            </Button>
          ))}
        </div>
      )}
    </AskCard>
  );
}

/** One that waits with nothing to press here: out of usage, out of reach, or a dialog only its chat or terminal answers. */
function Waiting({ topic }: { topic: string }) {
  const info = useApp((s) => s.state.topics[topic]);
  const since = useApp((s) => chat.activity(s.state, s.state.topics[topic]));
  const { state } = useShown(info);
  const words = useCardWords(info, state);
  // Out of reach, it says why, as its chat does.
  const strip = useStrip(topic);
  useMinute();
  if (!info) return null;
  return (
    <AskCard topic={topic} state={state} href={hrefOfTopic(topic)} says={(state === "unknown" ? strip?.text : words.ask) ?? undefined} end={since ? <span className="num">{ago(since)}</span> : undefined}>
      {state !== "limited" && <OpenChat topic={topic} />}
    </AskCard>
  );
}

/** A line of what comes up: when, what, and where it belongs. */
function Line({ href, at, what, where, late = false }: { href: string; at: string; what: string; where?: string; late?: boolean }) {
  return (
    <a className="item when-line" href={href}>
      <span className={cx("when-line__at num", late && "tone-alarm-text")}>{at}</span>
      <span className="item__line">
        <span className="item__title">{what}</span>
        <span className="item__end">{where}</span>
      </span>
    </a>
  );
}

function Next({ schedules }: { schedules: Schedule[] }) {
  useMinute();
  const next = schedules
    .filter((x) => x.enabled && x.nextRun && !x.consumed && !x.recoveryNeeded)
    .sort((a, b) => a.nextRun!.getTime() - b.nextRun!.getTime())
    .slice(0, ROWS);
  return (
    <Part title="Next">
      {next.length === 0 && <p className="home__none">Nothing scheduled</p>}
      <div className="rows when-lines">
        {next.map((x) => (
          <Line key={x.id} href={`#/${routePath({ kind: "schedule", id: x.id })}`} at={when(x.nextRun!.getTime()).split(" · ")[0]} what={scheduleName(x)} where={x.tmuxSession} />
        ))}
      </div>
    </Part>
  );
}

const live = (t: PersonalTask) => t.status !== "done" && t.status !== "canceled";

function Today() {
  const list = useApp((s) => s.tasks);
  const minute = useMinute();
  const rows = useMemo(() => {
    if (!list?.available) return [];
    const now = new Date();
    // The Tasks screen's own Overdue and Today, today's by the hour.
    const sections = taskSections({ ...list, tasks: list.tasks.filter(live) }, true, now);
    const held = (title: string) => sections.find((s) => s.title === title && !s.project)?.tasks ?? [];
    const due = new Set(held("Today"));
    const late = held("Overdue").map((task) => ({ id: `${task.id}-late`, task, late: true, time: undefined as Date | undefined }));
    // One that starts and is due today shows once, at the first hour it names.
    const today = new Map<string, { id: string; task: PersonalTask; late: boolean; time?: Date }>();
    for (const { id, task, time } of agenda(list, now, now)) {
      if (due.has(task) && (!today.has(task.id) || (time && !today.get(task.id)!.time))) today.set(task.id, { id, task, late: false, time });
    }
    return [...late, ...today.values()].slice(0, ROWS);
    // The minute moves what is due, late, snoozed, and today.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [list, minute]);
  // Without a task list, or before it is read, there is nothing to say of today.
  if (!list?.available) return null;
  const zone = validZone(list.timezone) ? list.timezone : undefined;
  return (
    <Part title="Today">
      {rows.length === 0 && <p className="home__none">Nothing due</p>}
      <div className="rows when-lines">
        {rows.map((row) => (
          <Line
            key={row.id}
            href={`#/${routePath({ kind: "tasks", task: row.task.id })}`}
            at={row.late ? "overdue" : row.time ? formatTime(row.time, zone) : "today"}
            late={row.late}
            what={row.task.title}
            where={row.task.projectIds[0]}
          />
        ))}
      </div>
    </Part>
  );
}

/** The Master's plan: how much of each limit is used and when it starts again. */
function PlanUsage() {
  const { info } = useMasterUsage();
  useMinute();
  if (!info?.limits.length) return null;
  return (
    <section className="home__usage" aria-label="Usage">
      <Limits title={limitsTitle(info.plan)} limits={info.limits} now={Date.now()} />
    </section>
  );
}

export function Home() {
  const state = useApp((s) => s.state);
  const schedules = useApp((s) => s.schedules?.schedules);
  const sections = useSections();
  const [confirm, setConfirm] = useState<Confirmation>();
  // The list's own Needs you, in its order: a snoozed or settled chat's ask stays out.
  const away = useApp((s) => awayHosts(s.state, s.endpoints));
  const needs = useMemo(() => {
    const cards = openCards(state, away).sort((a, b) => a.ts - b.ts);
    return (sectionOf(sections, "needs_you")?.rows ?? []).map((row) => ({ topic: row.topic, cards: cards.filter((card) => card.topic === row.topic) }));
  }, [state, away, sections]);
  const unread = useMemo(() => (sectionOf(sections, "review")?.rows ?? []).flatMap((row) => (state.topics[row.topic] && !state.topics[row.topic].master && chat.unread(state, row.topic) > 0 ? [state.topics[row.topic]] : [])), [sections, state]);
  // What waits in the computers' own settings, in no chat.
  const own = useWaitingCards();
  const asking = own.length + needs.length;
  const stands = standing(asking, sectionOf(sections, "working")?.count ?? 0);
  return (
    <main className="screen screen--home" aria-label="Home">
      <header className="screen__head">
        <h1>Home</h1>
        {stands && <span className="screen__sub">{stands}</span>}
      </header>
      <div className="screen__body">
        <div className="screen__col home">
          <Notices />
          {asking + unread.length === 0 && <h2 className="home__caught">All caught up</h2>}
          {asking > 0 && (
            <Part title="Needs you" count={asking}>
              <div className="home__cards">
                <WaitingCards cards={own} />
                {needs.map(({ topic, cards }) => (cards.length ? cards.map((card) => <Asking key={card.message} card={card} />) : <Waiting key={topic} topic={topic} />))}
              </div>
            </Part>
          )}
          {unread.length > 0 && (
            <Part title="Unread" count={unread.length}>
              <div className="list home__unread">
                {unread.slice(0, UNREAD).map((topic) => (
                  <TopicRow key={topic.id} topic={topic} title={topic.title} selected={false} onConfirm={setConfirm} query="" />
                ))}
              </div>
              {unread.length > UNREAD && <p className="home__none">{unread.length - UNREAD} more in the list</p>}
            </Part>
          )}
          <div className="home__cols">
            {schedules && <Next schedules={schedules} />}
            <Today />
          </div>
          <PlanUsage />
        </div>
      </div>
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}
