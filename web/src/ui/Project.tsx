// One project with all of its agents: live chats, exited chats, and exited
// conversations to resume, plus its tasks, schedules, and pin.
import { CalendarClock, ListChecks, Pin, PinOff, Plus } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import { topicTitle } from "../kit/models";
import { arrange } from "../kit/support";
import { countIn } from "../kit/tasks";
import { store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Empty } from "./common";
import { HistoryRow, NewAgentDialog, TopicRow, resumeConfirmation, stopConfirmation } from "./Sidebar";

export function Project({ project }: { project: string }) {
  const state = useApp((s) => s.state);
  const pins = useApp((s) => s.pins);
  const history = useApp((s) => s.history);
  const route = useApp((s) => s.route);
  const tasks = useApp((s) => countIn(s.tasks, project));
  const schedules = useApp((s) => s.schedules?.schedules.filter((x) => x.tmuxSession === project).length ?? 0);
  const online = useApp((s) => s.link.kind === "online");
  const [confirm, setConfirm] = useState<Confirmation>();
  const [newAgent, setNewAgent] = useState(false);
  useEffect(() => {
    if (online) store.refreshHistory();
  }, [online]);
  const topics = useMemo(() => arrange(chat.tree(state), pins).sections.find((s) => s.title === project)?.topics ?? [], [state, pins, project]);
  const live = topics.filter((t) => t.state !== "exited");
  const exited = topics.filter((t) => t.state === "exited");
  // Exited conversations without a chat here, ready to resume.
  const resumable = (history ?? []).filter((e) => e.exited && e.project === project && !(e.topic && topics.some((t) => t.id === e.topic)));
  const pinned = pins.projects.includes(project);
  const selected = route.kind === "topic" ? route.topic : undefined;
  const row = (topic: (typeof topics)[number]) => (
    <TopicRow key={topic.id} topic={topic} title={topicTitle(topic, project)} pinned={pins.chats.includes(topic.id)} selected={selected === topic.id} onStop={(t) => setConfirm(stopConfirmation(t))} query="" />
  );
  return (
    <main className="screen screen--project" aria-label={project}>
      <header className="screen__head">
        <h1>{project}</h1>
        <span className="screen__spacer" />
        <Button variant="ghost" icon={pinned ? <PinOff size={16} /> : <Pin size={16} />} onClick={() => store.pinProject(project, !pinned)}>
          {pinned ? "Unpin project" : "Pin project"}
        </Button>
      </header>
      <div className="screen__body">
        <div className="project-page">
          <nav className="shortcuts-row" aria-label="Project shortcuts">
            {state.personalHub && (
              <a className="shortcut" href={`#/tasks/${encodeURIComponent(project)}`}>
                <ListChecks size={18} aria-hidden />
                <span>
                  Tasks <span className="num muted">{tasks}</span>
                </span>
              </a>
            )}
            <a className="shortcut" href={`#/schedules/${encodeURIComponent(project)}`}>
              <CalendarClock size={18} aria-hidden />
              <span>
                Schedules <span className="num muted">{schedules}</span>
              </span>
            </a>
            <button type="button" className="shortcut" onClick={() => setNewAgent(true)}>
              <Plus size={18} aria-hidden />
              <span>New agent</span>
            </button>
          </nav>
          {live.length > 0 && (
            <section className="project-group" aria-label="Agents">
              <h2>
                agents <span className="num muted">{live.length}</span>
              </h2>
              <div className="list">{live.map(row)}</div>
            </section>
          )}
          {exited.length > 0 && (
            <section className="project-group" aria-label="Exited">
              <h2>
                exited <span className="num muted">{exited.length}</span>
              </h2>
              <div className="list">{exited.map(row)}</div>
            </section>
          )}
          {resumable.length > 0 && (
            <section className="project-group" aria-label="Resume">
              <h2>resume</h2>
              <p className="muted small">Earlier conversations in this project. Resuming starts a new pane in its Agents window.</p>
              <div className="list">
                {resumable.map((e) => (
                  <HistoryRow key={e.id} entry={e} onResume={(entry) => setConfirm(resumeConfirmation(entry))} query="" />
                ))}
              </div>
            </section>
          )}
          {!topics.length && !resumable.length && (
            <Empty title="No agents" action={<Button variant="primary" icon={<Plus size={16} />} onClick={() => setNewAgent(true)}>New agent</Button>}>
              Nothing is running in {project} right now.
            </Empty>
          )}
        </div>
      </div>
      {newAgent && <NewAgentDialog project={project} onClose={() => setNewAgent(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}
