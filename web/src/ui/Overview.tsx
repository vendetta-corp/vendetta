// The overview: what needs you, what works, what is ready or ended, what is
// scheduled next, and today's tasks, as the server prepares them.
import { RotateCcw } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { type Topic, stateLabel } from "../kit/models";
import { type OverviewAgent, type OverviewMessage, ago, headline, problemLabel, taskDue, when } from "../kit/overview";
import { store, useApp } from "../model/store";
import { Avatar, Button, type Confirmation, ConfirmDialog, Empty, Kbd, SkeletonRows, StateDot, cx, mod } from "./common";
import { resumeConfirmation, useChatActions } from "./Sidebar";

const PROVIDERS: Record<string, string> = { claude: "Claude", codex: "Codex", omp: "OMP", opencode: "OpenCode", gemini: "Gemini", aider: "Aider" };

function Section({ title, count, children }: { title: string; count?: number; children: ReactNode }) {
  return (
    <section className="overview__section" aria-label={title}>
      <h2>
        {title}
        {count ? <span className="muted"> {count}</span> : null}
      </h2>
      {children}
    </section>
  );
}

function Nothing({ children }: { children: ReactNode }) {
  return <p className="overview__nothing muted small">{children}</p>;
}

type Resume = (agent: OverviewAgent) => void;

/** What an agent last said and was asked: the owner's prompts in their bubble, text between steps muted. */
function Peek({ messages }: { messages: OverviewMessage[] }) {
  return (
    <span className="overview__peek" role="group" aria-label="Latest messages">
      {messages.map((message, index) => (
        <span key={`${message.ts_ms}-${index}`} className={cx("overview__said", message.owner && "is-owner", message.response && "is-step")}>
          {message.text}
        </span>
      ))}
    </span>
  );
}

type Confirm = (confirmation: Confirmation) => void;

/** A live agent with an app chat: its row's link and peek, with the chat list's own actions. */
function LiveAgent({ topic, title, href, body, peek, onConfirm }: { topic: Topic; title: string; href: string; body: ReactNode; peek: ReactNode; onConfirm: Confirm }) {
  const actions = useChatActions(topic, title, onConfirm);
  return (
    <li onContextMenu={actions.onContextMenu}>
      <div className="overview__item">
        <a className="overview__link" href={href}>
          {body}
        </a>
        {actions.voice("overview__control")}
        {actions.more("overview__control")}
        {peek && (
          <a className="overview__peek-link" href={href} tabIndex={-1}>
            {peek}
          </a>
        )}
        {actions.layers}
      </div>
    </li>
  );
}

function Agent({ agent, now, onResume, onConfirm, latest }: { agent: OverviewAgent; now: number; onResume: Resume; onConfirm: Confirm; latest?: boolean }) {
  const resuming = useApp((s) => agent.state === "exited" && s.resuming.has(agent.conversation_key || agent.id));
  const state = resuming ? "starting" : agent.state;
  const topic = useApp((s) => (agent.topic && state !== "exited" ? s.view.topics[agent.topic] : undefined));
  const avatar = useApp((s) => (agent.topic ? s.state.topics[agent.topic]?.avatar : undefined));
  // Ready agents show only their last reply, so a long list stays short.
  const said = latest ? agent.peek?.slice(-1) : agent.peek;
  const meta = [agent.project, PROVIDERS[agent.provider] ?? agent.provider].filter(Boolean).join(" · ");
  const body = (
    <>
      <Avatar name={agent.title} state={state} avatar={avatar} size={32} dim={state === "exited"} />
      <span className="overview__text">
        <strong>{agent.title}</strong>
        <span className="muted small">{agent.detail && state !== "exited" ? agent.detail : meta}</span>
      </span>
      <span className="overview__aside muted small" title={stateLabel[state]}>
        {agent.detail && state !== "exited" ? <span className="overview__meta">{meta} · </span> : null}
        {state === "starting" ? stateLabel.starting : ago(agent.updated_ms, now)}
      </span>
    </>
  );
  const chat = agent.topic && `#/topic/${encodeURIComponent(agent.topic)}`;
  const resume = state === "exited" && agent.id;
  const peek = said?.length ? <Peek messages={said} /> : null;
  if (topic && chat) return <LiveAgent topic={topic} title={agent.title} href={chat} body={body} peek={peek} onConfirm={onConfirm} />;
  if (chat && !resume) {
    return (
      <li>
        <a className="overview__item" href={chat}>
          {body}
          {peek}
        </a>
      </li>
    );
  }
  return (
    <li>
      <div className="overview__item">
        {chat ? (
          <a className="overview__link" href={chat}>
            {body}
          </a>
        ) : (
          body
        )}
        {resume && <Button size="sm" variant="ghost" icon={<RotateCcw size={14} aria-hidden />} label={`Resume ${agent.title}`} onClick={() => onResume(agent)} />}
        {resuming && (
          <span className="overview__control overview__resuming">
            <StateDot state="starting" size={14} />
          </span>
        )}
        {peek}
      </div>
    </li>
  );
}

function Agents({ agents, now, empty, onResume, onConfirm, latest }: { agents: OverviewAgent[]; now: number; empty: string; onResume: Resume; onConfirm: Confirm; latest?: boolean }) {
  if (!agents.length) return <Nothing>{empty}</Nothing>;
  return (
    <ul className="overview__list">
      {agents.map((agent) => (
        <Agent key={agent.conversation_key || agent.id} agent={agent} now={now} onResume={onResume} onConfirm={onConfirm} latest={latest} />
      ))}
    </ul>
  );
}

export function Overview() {
  const overview = useApp((s) => s.overview);
  const error = useApp((s) => s.overviewError);
  const linked = useApp((s) => s.link.kind === "online");
  const topics = useApp((s) => s.state.topics);
  const [confirm, setConfirm] = useState<Confirmation>();
  const now = Date.now();
  // Resuming launches an agent, so it asks first, as the history does.
  const onResume: Resume = (agent) =>
    setConfirm(
      resumeConfirmation({ id: agent.id, provider: agent.provider, project: agent.project, title: agent.title, state: "exited", updatedMs: agent.updated_ms, exited: true, conversationKey: agent.conversation_key, topic: agent.topic }),
    );

  // Reread when any agent changes, and each minute for the clock-driven parts.
  useEffect(() => {
    if (!linked) return;
    const timer = setTimeout(() => store.refreshOverview(), 300);
    return () => clearTimeout(timer);
  }, [linked, topics]);
  useEffect(() => {
    const timer = setInterval(() => store.refreshOverview(), 60_000);
    return () => clearInterval(timer);
  }, []);

  if (!overview) {
    return (
      <main className="screen overview" aria-label="Overview">
        <div className="screen__body">
          {error ? (
            <Empty title="The overview is unavailable">{error}</Empty>
          ) : (
            <div className="overview__inner" aria-busy="true">
              <header className="overview__head">
                <span className="skeleton overview__skeleton-title" />
              </header>
              <div className="overview__grid">
                <div className="overview__column">
                  <SkeletonRows count={4} label="Reading the overview" />
                </div>
                <div className="overview__column">
                  <SkeletonRows count={3} />
                </div>
              </div>
            </div>
          )}
        </div>
      </main>
    );
  }
  const { schedules, tasks } = overview;
  const zone = tasks.timezone || undefined;
  return (
    <main className="screen overview" aria-label="Overview">
      <div className="screen__body">
        <div className="overview__inner">
          <header className="overview__head">
            <h1>{headline(overview)}</h1>
            <p className="muted">
              {overview.attention.length} need you · {overview.running.length} working · {overview.ready.length} ready
              {tasks.available ? ` · ${tasks.items.length} today` : ""}
            </p>
            {error && <p className="overview__stale small">Not current: {error}</p>}
          </header>
          <div className="overview__grid">
            <div className="overview__column">
              <Section title="Needs you" count={overview.attention.length}>
                <Agents agents={overview.attention} now={now} onResume={onResume} onConfirm={setConfirm} empty="Nothing needs you." />
              </Section>
              <Section title="Working" count={overview.running.length}>
                <Agents agents={overview.running} now={now} onResume={onResume} onConfirm={setConfirm} empty="No agent is working." />
              </Section>
              <Section title="Ready" count={overview.ready.length}>
                <Agents agents={overview.ready} now={now} onResume={onResume} onConfirm={setConfirm} latest empty="No agent is waiting for a prompt." />
              </Section>
              <Section title="Recently ended" count={overview.ended.length}>
                <Agents agents={overview.ended} now={now} onResume={onResume} onConfirm={setConfirm} empty="No conversation ended in the last day." />
              </Section>
            </div>
            <div className="overview__column">
              <Section title="Coming up">
                {!schedules.available ? (
                  <Nothing>Schedules are unavailable.</Nothing>
                ) : (
                  <>
                    {!schedules.worker_running && <p className="overview__warn small">The schedule worker is stopped.</p>}
                    {schedules.next.length === 0 && schedules.problems.length === 0 && (
                      <Nothing>{schedules.paused ? `Nothing scheduled to run; ${schedules.paused} paused.` : "Nothing scheduled."}</Nothing>
                    )}
                    <ul className="overview__list">
                      {[...schedules.next, ...schedules.problems].map((schedule) => (
                        <li key={`${schedule.id}-${schedule.problem ?? "next"}`}>
                          <a className="overview__item" href={`#/schedule/${encodeURIComponent(schedule.id)}`}>
                            <span className={cx("overview__when small", schedule.problem && "is-problem")}>
                              {schedule.problem ? problemLabel[schedule.problem] : schedule.next_ms !== undefined ? when(schedule.next_ms, now) : ""}
                            </span>
                            <span className="overview__text">
                              <strong>{schedule.prompt || schedule.id}</strong>
                              <span className="muted small">{[schedule.project, PROVIDERS[schedule.provider] ?? schedule.provider].filter(Boolean).join(" · ")}</span>
                            </span>
                          </a>
                        </li>
                      ))}
                    </ul>
                    {schedules.paused > 0 && (schedules.next.length > 0 || schedules.problems.length > 0) && <Nothing>{schedules.paused} paused.</Nothing>}
                  </>
                )}
              </Section>
              <Section title="Today" count={tasks.items.length}>
                {!tasks.available ? (
                  <Nothing>Personal tasks are off or unreadable.</Nothing>
                ) : tasks.items.length === 0 ? (
                  <Nothing>Nothing due today.</Nothing>
                ) : (
                  <ul className="overview__list">
                    {tasks.items.map((task) => (
                      <li key={task.id}>
                        <a className="overview__item" href={`#/task/${encodeURIComponent(task.id)}`}>
                          <span className="overview__text">
                            <strong>{task.title}</strong>
                            {task.project && <span className="muted small">{task.project}</span>}
                          </span>
                          <span className={cx("chip", task.overdue ? "chip--alarm" : "chip--ask")}>{taskDue(task, zone)}</span>
                        </a>
                      </li>
                    ))}
                  </ul>
                )}
              </Section>
              <Section title="Projects" count={overview.projects.length}>
                {overview.projects.length === 0 ? (
                  <Nothing>No agents are running.</Nothing>
                ) : (
                  <ul className="overview__list">
                    {overview.projects.map((project) => (
                      <li key={project.name}>
                        <a className="overview__item" href={`#/project/${encodeURIComponent(project.name)}`}>
                          <span className="overview__text">
                            <strong>{project.name}</strong>
                          </span>
                          {project.attention > 0 && <span className="chip chip--ask">{project.attention} need you</span>}
                          {project.running > 0 && <span className="chip chip--live">{project.running} working</span>}
                          {project.ready > 0 && <span className="chip">{project.ready} ready</span>}
                        </a>
                      </li>
                    ))}
                  </ul>
                )}
              </Section>
            </div>
          </div>
          <dl className="facts shortcuts overview__keys">
            <div>
              <dt>Search</dt>
              <dd>
                <Kbd>{mod} K</Kbd>
              </dd>
            </div>
            <div>
              <dt>Next chat</dt>
              <dd>
                <Kbd>Alt ↓</Kbd>
              </dd>
            </div>
            <div>
              <dt>Talk to Master</dt>
              <dd>
                <Kbd>Alt M</Kbd>
              </dd>
            </div>
          </dl>
        </div>
      </div>
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}
