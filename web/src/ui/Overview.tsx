// The overview: what needs you, what works, what is ready or ended, what is
// scheduled next, and today's tasks, as the server prepares them.
import { RotateCcw } from "lucide-react";
import { type ReactNode, useEffect } from "react";
import { stateLabel } from "../kit/models";
import { type OverviewAgent, ago, headline, problemLabel, taskDue, when } from "../kit/overview";
import { store, useApp } from "../model/store";
import { Avatar, Button, Empty, Kbd, Spinner, cx, mod } from "./common";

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

function Agent({ agent, now }: { agent: OverviewAgent; now: number }) {
  const meta = [agent.project, PROVIDERS[agent.provider] ?? agent.provider].filter(Boolean).join(" · ");
  const body = (
    <>
      <Avatar name={agent.title} state={agent.state} size={32} dim={agent.state === "exited"} />
      <span className="overview__text">
        <strong>{agent.title}</strong>
        <span className="muted small">{agent.detail && agent.state !== "exited" ? agent.detail : meta}</span>
      </span>
      <span className="overview__aside muted small" title={stateLabel[agent.state]}>
        {agent.detail && agent.state !== "exited" ? `${meta} · ` : ""}
        {ago(agent.updated_ms, now)}
      </span>
    </>
  );
  if (agent.topic) {
    return (
      <li>
        <a className="overview__item" href={`#/topic/${encodeURIComponent(agent.topic)}`}>
          {body}
        </a>
      </li>
    );
  }
  return (
    <li>
      <div className="overview__item">
        {body}
        {agent.state === "exited" && agent.id && (
          <Button
            size="sm"
            variant="ghost"
            icon={<RotateCcw size={14} aria-hidden />}
            label={`Resume ${agent.title}`}
            onClick={() =>
              store.resumeAgent({ id: agent.id, provider: agent.provider, project: agent.project, title: agent.title, state: "exited", updatedMs: agent.updated_ms, exited: true, conversationKey: agent.conversation_key })
            }
          />
        )}
      </div>
    </li>
  );
}

function Agents({ agents, now, empty }: { agents: OverviewAgent[]; now: number; empty: string }) {
  if (!agents.length) return <Nothing>{empty}</Nothing>;
  return (
    <ul className="overview__list">
      {agents.map((agent) => (
        <Agent key={agent.conversation_key || agent.id} agent={agent} now={now} />
      ))}
    </ul>
  );
}

export function Overview() {
  const overview = useApp((s) => s.overview);
  const error = useApp((s) => s.overviewError);
  const linked = useApp((s) => s.link.kind === "online");
  const topics = useApp((s) => s.state.topics);
  const now = Date.now();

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
        <div className="screen__body">{error ? <Empty title="The overview is unavailable">{error}</Empty> : <Spinner label="Reading the overview" />}</div>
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
                <Agents agents={overview.attention} now={now} empty="Nothing needs you." />
              </Section>
              <Section title="Working" count={overview.running.length}>
                <Agents agents={overview.running} now={now} empty="No agent is working." />
              </Section>
              <Section title="Ready" count={overview.ready.length}>
                <Agents agents={overview.ready} now={now} empty="No agent is waiting for a prompt." />
              </Section>
              <Section title="Ended today" count={overview.ended.length}>
                <Agents agents={overview.ended} now={now} empty="No conversation ended today." />
              </Section>
            </div>
            <div className="overview__column">
              <Section title="Coming up">
                {!schedules.available ? (
                  <Nothing>Schedules are unavailable.</Nothing>
                ) : (
                  <>
                    {!schedules.worker_running && <p className="overview__warn small">The schedule worker is stopped.</p>}
                    {schedules.next.length === 0 && schedules.problems.length === 0 && <Nothing>Nothing scheduled.</Nothing>}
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
                        <a className="overview__item" href="#/tasks">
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
    </main>
  );
}
