// The overview beside the canvas: what needs you, what is scheduled next,
// today's tasks, each project's agents, and what ended in the last day, as the server prepares them.
import { PanelRightClose, RotateCcw } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { type Topic, machineDown, stateLabel } from "../kit/models";
import { SharedMark } from "./Sharing";
import { groupTitle } from "../kit/sharing";
import { type OverviewAgent, type OverviewMessage, type OverviewProject, ago, headline, problemLabel, taskDue, when } from "../kit/overview";
import { type AppStore, store, useApp } from "../model/store";
import type * as Wire from "../kit/wire";
import { Button, ChatMark, type Confirmation, ConfirmDialog, DeclaredMark, DeletesIn, Empty, EphemeralMark, KeptMark, MachineMark, MutedMark, ProjectBar, ProviderIcon, SectionLabel, SkeletonRows, StateDot, StateGlyph, TeamTags, cx, stateTone } from "./common";
import { resumeConfirmation, useChatActions } from "./chatActions";

export const PROVIDERS: Record<string, string> = { claude: "Claude", codex: "Codex", omp: "OMP", opencode: "OpenCode", gemini: "Gemini", aider: "Aider" };

function Section({ title, count, children }: { title: string; count?: number; children: ReactNode }) {
  return (
    <section className="overview__section" aria-label={title}>
      <SectionLabel
        title={
          <>
            {title}
            {count ? <span className="overview__count num"> {count}</span> : null}
          </>
        }
      />
      {children}
    </section>
  );
}

/** What a project file the overview lists needs from the owner. */
function fileLine(file: Wire.ProjectFile): string {
  const pending = file.pending?.length ?? 0;
  if (file.state === "untrusted" && file.error) return `muxscope.toml does not check; fix it before trusting its folder: ${file.error}`;
  if (file.state === "untrusted") return "muxscope.toml waits for you to trust its folder";
  if (file.state === "invalid") return `muxscope.toml is invalid${file.error ? `: ${file.error}` : ""}`;
  if (file.state === "missing") return "muxscope.toml is missing; what it declared runs on";
  return `${pending} added to muxscope.toml wait${pending === 1 ? "s" : ""} for your approval`;
}

function Nothing({ children }: { children: ReactNode }) {
  return <p className="overview__nothing muted small">{children}</p>;
}

type Resume = (agent: OverviewAgent) => void;

/** What an agent last said and was asked: the owner's prompts in their bubble, text between steps muted. */
export function Peek({ messages }: { messages: OverviewMessage[] }) {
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
    <li onContextMenu={actions.onContextMenu} onPointerDown={actions.onPointerDown}>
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

/** Whether the owner keeps an agent's conversation, and when auto-delete removes it: its chat's, else history's. */
function keptOf(s: AppStore, agent: OverviewAgent): { kept: boolean; ephemeral?: boolean; deletesMs?: number } {
  const chat = agent.topic ? s.state.topics[agent.topic] : undefined;
  if (chat) return chat;
  const entry = agent.conversation_key ? s.history?.find((e) => e.conversationKey === agent.conversation_key) : undefined;
  return entry ?? { kept: agent.kept, ephemeral: agent.ephemeral };
}

function Agent({ agent, now, onResume, onConfirm, latest }: { agent: OverviewAgent; now: number; onResume: Resume; onConfirm: Confirm; latest?: boolean }) {
  const resuming = useApp((s) => agent.state === "exited" && s.resuming.has(agent.conversation_key || agent.id));
  const state = resuming ? "starting" : agent.state;
  const topic = useApp((s) => (agent.topic && state !== "exited" ? s.view.topics[agent.topic] : undefined));
  const avatar = useApp((s) => (agent.topic ? s.state.topics[agent.topic]?.avatar : undefined));
  const muted = useApp((s) => !!agent.topic && !!s.state.topics[agent.topic]?.muted);
  // The chat's topic events are newer than the overview read.
  const machine = useApp((s) => (agent.topic && s.state.topics[agent.topic] ? s.state.topics[agent.topic].machine : agent.machine));
  const declared = useApp((s) => (agent.topic && s.state.topics[agent.topic] ? s.state.topics[agent.topic].declared : agent.declared));
  const shared = useApp((s) => (agent.topic && s.state.topics[agent.topic] ? s.state.topics[agent.topic].shared : agent.shared));
  // Keeping comes from its chat, else from history once read.
  const kept = useApp((s) => keptOf(s, agent).kept);
  const ephemeral = useApp((s) => !!keptOf(s, agent).ephemeral);
  const deletesMs = useApp((s) => (state === "exited" ? keptOf(s, agent).deletesMs : undefined));
  // Ready agents show only their last reply, so a long list stays short.
  const said = latest ? agent.peek?.slice(-1) : agent.peek;
  const provider = agent.provider ? (
    <>
      {" · "}
      <ProviderIcon provider={agent.provider} size={11} className="overview__provider" />
    </>
  ) : null;
  // A machine is named after its project: its badge stands where the project would.
  const meta = machine ? (
    <>
      <ProjectBar project={agent.project} small className="overview__bar" />
      <MachineMark machine={machine} />
      {provider}
    </>
  ) : (
    <>
      {agent.project && <ProjectBar project={agent.project} small className="overview__bar" />}
      {agent.project}
      {provider}
    </>
  );
  const body = (
    <>
      <ChatMark state={state} avatar={avatar} dim={state === "exited" || machineDown(machine) || (!!shared && shared.state !== "linked")} />
      <span className="overview__text">
        <strong>
          {agent.title}
          {muted && <MutedMark />}
          {kept && <KeptMark />}
          {ephemeral && <EphemeralMark />}
          <DeclaredMark declared={declared} />
          <SharedMark shared={shared} />
        </strong>
        <span className="muted small">
          <TeamTags topic={agent.topic} opens className="line-tag" />
          {agent.detail && state !== "exited" ? agent.detail : meta}
        </span>
      </span>
      <span className="overview__aside muted small" title={stateLabel[state]}>
        {agent.detail && state !== "exited" ? <span className="overview__meta">{meta} · </span> : null}
        {state === "starting" ? stateLabel.starting : ago(agent.updated_ms, now)}
        {deletesMs !== undefined && (
          <>
            {" · "}
            <DeletesIn deletesMs={deletesMs} />
          </>
        )}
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

/** Each project's agents that need the owner, are working, and are ready, each count before its state's dot. */
function ProjectCounts({ project }: { project: OverviewProject }) {
  const items = [
    { state: "question" as const, count: project.attention, label: "need you" },
    { state: "running" as const, count: project.running, label: "working" },
    { state: "idle" as const, count: project.ready, label: "ready" },
  ].filter((item) => item.count > 0);
  if (!items.length) return null;
  const label = items.map((item) => `${item.count} ${item.label}`).join(", ");
  return (
    <span className="state-counts q-counts overview__counts" role="img" aria-label={label} title={label}>
      {items.map(({ state, count }) => (
        <span key={state} data-state={state} className={cx("state-count q-counts__item", `tone-${stateTone[state]}`)} aria-hidden>
          {count}
          <StateGlyph state={state} size={9} />
        </span>
      ))}
    </span>
  );
}

function Projects({ projects }: { projects: OverviewProject[] }) {
  if (!projects.length) return <Nothing>No agents are running.</Nothing>;
  return (
    <ul className="overview__list">
      {projects.map((project) => {
        // Another person's project is its own, named with them as the chat list names it.
        const title = groupTitle({ name: project.name, ...(project.shared_by ? { sharedBy: project.shared_by } : {}) });
        return (
        <li key={title}>
          <a className="overview__item overview__project" href={`#/project/${encodeURIComponent(title)}`}>
            <span className="overview__text">
              <strong>{title}</strong>
            </span>
            <ProjectCounts project={project} />
          </a>
        </li>
        );
      })}
    </ul>
  );
}

/** Rereads the overview when any agent changes, and each minute for the clock-driven parts. */
export function useOverview() {
  const linked = useApp((s) => s.link.kind === "online");
  const topics = useApp((s) => s.state.topics);
  useEffect(() => {
    if (!linked) return;
    const timer = setTimeout(() => store.refreshOverview(), 300);
    return () => clearTimeout(timer);
  }, [linked, topics]);
  useEffect(() => {
    const timer = setInterval(() => store.refreshOverview(), 60_000);
    return () => clearInterval(timer);
  }, []);
}

/**
 * The overview's lists, beside the canvas or on a phone alone: what needs the
 * owner, what works, what is ready, what is coming up, today's tasks, each
 * project, and recent ends.
 */
export function OverviewPanel({ onClose }: { onClose?: () => void }) {
  const overview = useApp((s) => s.overview);
  const error = useApp((s) => s.overviewError);
  const [confirm, setConfirm] = useState<Confirmation>();
  const now = Date.now();
  useOverview();
  // Resuming launches an agent, so it asks first, as the history does.
  const onResume: Resume = (agent) =>
    setConfirm(
      resumeConfirmation({ id: agent.id, provider: agent.provider, project: agent.project, title: agent.title, state: "exited", updatedMs: agent.updated_ms, exited: true, conversationKey: agent.conversation_key, topic: agent.topic, kept: false, ephemeral: false }),
    );
  const close = onClose && <Button variant="ghost" size="sm" label="Hide the side panel" icon={<PanelRightClose size={16} />} onClick={onClose} className="overview__close" />;

  if (!overview) {
    return error ? (
      <div className="overview__inner">
        {close}
        <Empty title="The overview is unavailable">{error}</Empty>
      </div>
    ) : (
      <div className="overview__inner" aria-busy="true">
        <header className="overview__head">
          <span className="skeleton overview__skeleton-title" />
          {close}
        </header>
        <SkeletonRows count={4} label="Reading the overview" />
        <SkeletonRows count={3} />
      </div>
    );
  }
  const { schedules, tasks } = overview;
  const zone = tasks.timezone || undefined;
  return (
    <div className="overview__inner">
      <header className="overview__head">
        <div>
          <h1>{headline(overview)}</h1>
          <p className="muted small">
            {overview.attention.length} need you · {overview.running.length} working · {overview.ready.length} ready
            {tasks.available ? ` · ${tasks.items.length} today` : ""}
          </p>
          {error && <p className="overview__stale small">Not current: {error}</p>}
        </div>
        {close}
      </header>
      <Section title="Needs you" count={overview.attention.length}>
        <Agents agents={overview.attention} now={now} onResume={onResume} onConfirm={setConfirm} empty="Nothing needs you." />
      </Section>
      {!!overview.project_files?.length && (
        <Section title="Project files" count={overview.project_files.length}>
          <ul className="overview__list">
            {overview.project_files.map((file) => (
              <li key={file.folder}>
                <a className="overview__item" href={`#/project/${encodeURIComponent(file.project)}`}>
                  <span className="overview__text">
                    <strong>{file.project}</strong>
                    <span className={cx("small", file.error ? "tone-alarm-text" : "muted")}>{fileLine(file)}</span>
                  </span>
                </a>
              </li>
            ))}
          </ul>
        </Section>
      )}
      <Section title="Working" count={overview.running.length}>
        <Agents agents={overview.running} now={now} onResume={onResume} onConfirm={setConfirm} empty="No agent is working." />
      </Section>
      <Section title="Ready" count={overview.ready.length}>
        <Agents agents={overview.ready} now={now} onResume={onResume} onConfirm={setConfirm} latest empty="No agent is waiting for a prompt." />
      </Section>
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
                    <span className="overview__text">
                      <strong>{schedule.prompt || schedule.id}</strong>
                      <span className="muted small">
                        {schedule.project && <ProjectBar project={schedule.project} small className="overview__bar" />}
                        {schedule.project}
                        {schedule.provider && (
                          <>
                            {schedule.project && " · "}
                            <ProviderIcon provider={schedule.provider} size={11} className="overview__provider" />
                          </>
                        )}
                        {schedule.file && `${schedule.project || schedule.provider ? " · " : ""}muxscope.toml`}
                      </span>
                    </span>
                    <span className={cx("overview__when small", schedule.problem && "is-problem")}>
                      {schedule.problem ? problemLabel[schedule.problem] : schedule.next_ms !== undefined ? when(schedule.next_ms, now) : ""}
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
                  <span className={cx("overview__due", task.overdue ? "tone-alarm-text" : "tone-ask-text")}>{taskDue(task, zone)}</span>
                </a>
              </li>
            ))}
          </ul>
        )}
      </Section>
      <Section title="Projects">
        <Projects projects={overview.projects} />
      </Section>
      <Section title="Recently ended" count={overview.ended.length}>
        <Agents agents={overview.ended} now={now} onResume={onResume} onConfirm={setConfirm} empty="No conversation ended in the last day." />
      </Section>
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </div>
  );
}
