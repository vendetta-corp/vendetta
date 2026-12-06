// One project with all of its agents: live chats, by checkout or worktree when they run in
// more than one, exited chats, and exited conversations to resume, plus its tasks, schedules,
// pin, and settings.
import { CalendarClock, ChevronDown, Ellipsis, GitBranch, ListChecks, MailOpen, Palette, Pin, PinOff, Plus, Search, SlidersHorizontal } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import type { AgentSandbox, Topic } from "../kit/models";
import { arrange, shownEntry } from "../kit/support";
import { countIn } from "../kit/tasks";
import { matchingRows, nameMatches } from "../kit/projects";
import { foldTeams } from "../kit/teams";
import { filesOf, placeDeclared } from "../kit/projectFiles";
import { store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, Menu, type MenuItem, ProjectTile, SkeletonRows, colorItems, projectColorItem, useColorTarget, useDark, useMenu, useProjectColor } from "./common";
import { HistoryRow } from "./HistoryRow";
import { NewChat } from "./NewChat";
import { TopicRow, teamProps } from "./TopicRow";
import { resumeConfirmation } from "./chatActions";
import { DeclaredRow, ProjectFileCard } from "./ProjectFiles";
import { ProjectSharing, useProjectSharing, useSharedStart } from "./Sharing";
import { usePhone } from "./viewport";
import { usePullToRefresh } from "./touch";
import { ProjectSettings } from "./Places";
import { checkoutGroups } from "../kit/places";

export function Project({ project }: { project: string }) {
  const state = useApp((s) => s.view);
  const pins = useApp((s) => s.pins);
  const history = useApp((s) => s.history);
  const historyError = useApp((s) => s.historyError);
  const resuming = useApp((s) => s.resuming);
  const route = useApp((s) => s.route);
  const foldedTeams = useApp((s) => s.foldedTeams);
  const tasks = useApp((s) => countIn(s.tasks, project));
  const schedules = useApp((s) => s.schedules?.schedules.filter((x) => x.tmuxSession === project).length ?? 0);
  const online = useApp((s) => s.link.kind === "online");
  const simple = useApp((s) => s.simple);
  const allFiles = useApp((s) => s.projectFiles);
  const files = useMemo(() => filesOf(allFiles, project), [allFiles, project]);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [newAgent, setNewAgent] = useState(false);
  const [settings, setSettings] = useState(false);
  const phone = usePhone();
  /** Filters the project's agents and resumable conversations by name. */
  const [query, setQuery] = useState("");
  useEffect(() => setQuery(""), [project]);
  // Pulled down, the project rereads its history, as on iOS.
  const pull = usePullToRefresh(() => Promise.all([store.refreshHistory(), store.refreshProjectFiles()]));
  useEffect(() => {
    if (online) store.refreshHistory();
  }, [online]);
  // As iOS lists a project: its chats with their teams beneath them, wherever those run, and its chats whose manager is elsewhere.
  const section = useMemo(() => arrange(chat.tree(state, "", true, { starting: resuming.keys(), project }), pins).sections.find((s) => s.title === project), [state, pins, project, resuming]);
  const all = section?.rows ?? [];
  // A project another person shares is listed with its sharer; its own name is the group's.
  const group = section?.group ?? Object.values(state.groups).find((g) => g.name === project && !g.sharedBy);
  const name = group?.name ?? project;
  const sharedBy = group?.sharedBy;
  // New agent: the usual dialog in one's own; at the sharer's in a shared one, while they are reachable.
  const sharedStart = useSharedStart(group);
  const newHere = sharedStart.own ? () => setNewAgent(true) : sharedStart.start;
  const folder = useApp((s) => s.projects?.find((p) => p.name === name)?.cwd);
  // A sandbox project: its group says so, or a chat in its sandbox, or the person's list of them.
  const listed = useApp((s) => (sharedBy ? undefined : s.sandbox(name)));
  const sandbox = group?.sandbox ?? all.find((r) => r.topic.sandbox && !r.topic.shared)?.topic.sandbox ?? (listed && listed.state !== "absent" && listed.state !== "starting" ? { name: listed.name, state: listed.state } : undefined);
  useEffect(() => {
    if (online && !sharedBy) void store.refreshSandboxes();
  }, [online, sharedBy]);
  useEffect(() => {
    if (online && !sharedBy && !store.projects) void store.refreshProjects();
  }, [online, sharedBy]);
  // Its record, whose name, colour, and default place the owner sets: its group names it before the records are read.
  const record = useApp((s) => (sharedBy ? undefined : s.projectRecord(name)));
  const hasRecord = !sharedBy && (!!group?.projectId || !!record);
  const rows = useMemo(() => matchingRows(all, query), [all, query]);
  const searching = query.trim() !== "";
  const topics = rows.map((r) => r.topic);
  // A team with anyone still running, or declared by a file, stays live whole; the rest ended.
  const { live, ended: exited } = useMemo(() => chat.liveAndEnded(rows), [rows]);
  /** Simple shows the newest few and every chat that works or needs the owner, until asked for all. */
  const [allChats, setAllChats] = useState(false);
  useEffect(() => setAllChats(false), [project]);
  // Exited conversations without a chat here, ready to resume.
  const resumable = (history ?? [])
    .filter((e) => e.exited && e.project === name && (sharedBy ? e.shared?.by === sharedBy : !e.shared) && !(e.topic && all.some((r) => r.topic.id === e.topic)) && nameMatches(e.title, query))
    .map((e) => shownEntry(e, resuming, state.topics));
  // Earlier conversations come from history; nothing reads as missing before it loads.
  const loadingHistory = !history && !historyError;
  const pinned = pins.projects.includes(project);
  const selected = route.kind === "topic" ? route.topic : undefined;
  // Folded teams show only their managers, as in the chat list.
  // Simple has no teams: every chat on its own, newest first, running or not: one that is not resumes with the next message.
  const simpleList = useMemo(() => (simple && section ? chat.simpleChats(state, chat.withRows(section, rows)) : { shown: [], hidden: [] }), [simple, section, rows, state]);
  const expanded = allChats || searching;
  const simpleShown = expanded ? [...simpleList.shown, ...simpleList.hidden].sort((a, b) => chat.activity(state, b) - chat.activity(state, a)) : simpleList.shown;
  const flat = (list: Topic[]) => ({ rows: list.map((topic) => ({ topic, depth: 0 })), teams: new Map() as ReturnType<typeof foldTeams>["teams"] });
  const shownLive = simple ? flat(simpleShown) : foldTeams(live, foldedTeams);
  const shownExited = simple ? flat([]) : foldTeams(exited, foldedTeams);
  const moreChats = simple && !expanded ? simpleList.hidden.length : 0;
  // Live agents by checkout; declared agents with no chat yet join the first.
  const byCheckout = useMemo(() => checkoutGroups(shownLive.rows), [shownLive.rows]);
  // Declared agents no chat shows yet sit among the agents, in their declared teams, as on iOS.
  const chatOfKey = useMemo(() => new Map((history ?? []).flatMap((e) => (e.topic ? [[e.conversationKey, e.topic] as [string, string]] : []))), [history]);
  const placed = simple
    ? shownLive.rows.map((row) => ({ kind: "chat" as const, row }))
    : placeDeclared(shownLive.rows, files, chatOfKey, all.map((r) => r.topic)).filter((p) => p.kind === "chat" || nameMatches(p.agent.name ?? p.agent.id, query));
  const row =
    (teams: typeof shownLive.teams) =>
    ({ topic, depth, above, managedBy, elsewhere }: chat.TreeRow) =>
      simple ? (
        // Simple: every chat on its own, an ended one resuming on a tap.
        <TopicRow key={topic.id} topic={topic} title={topic.title} pinned={false} selected={selected === topic.id} onConfirm={setConfirm} query={query} inProject />
      ) : (
        <TopicRow
          key={chat.rowKey({ topic, depth, above })}
          above={above?.join("\n")}
          topic={topic}
          title={topic.title}
          pinned={pins.chats.includes(topic.id)}
          selected={selected === topic.id}
          onConfirm={setConfirm}
          query={query}
          depth={depth}
          managedBy={managedBy}
          elsewhere={elsewhere}
          inProject
          {...teamProps(teams.get(topic.id), true)}
        />
      );
  // The title's tile wears the project's colour.
  useEffect(() => store.readColors(), []);
  return (
    <main className="screen screen--project" aria-label={project}>
      <header className="screen__head">
        <ProjectTile project={project} className="screen__tile" />
        <h1>{project}</h1>
        <span className="screen__spacer" />
        {/* Wider than a phone, each action is a button of its own. */}
        {!(phone && !sharedBy) && (
          <>
            <ProjectSharing project={name} folder={folder} group={group?.id} sandbox={sandbox} sharedBy={sharedBy} />
            {store.hasUnread({ projects: [project] }) && (
              <Button variant="ghost" icon={<MailOpen size={16} />} onClick={() => store.markReadAll({ projects: [project] })}>
                Mark as read
              </Button>
            )}
            {hasRecord ? (
              <Button variant="ghost" icon={<SlidersHorizontal size={16} />} onClick={() => setSettings(true)}>
                Settings
              </Button>
            ) : (
              <ProjectColorButton project={project} group={group} />
            )}
          </>
        )}
        {!simple && (
          <Button variant="ghost" icon={pinned ? <PinOff size={16} /> : <Pin size={16} />} onClick={() => store.pinProject(project, !pinned)}>
            {pinned ? "Unpin project" : "Pin project"}
          </Button>
        )}
        {/* A phone keeps the name in view: Pin, and the rest in one menu after it, as on iOS. */}
        {phone && !sharedBy && <ProjectActions project={project} name={name} folder={folder} sandbox={sandbox} group={group} hasRecord={hasRecord} onSettings={() => setSettings(true)} />}
      </header>
      <div className="screen__body" ref={pull.ref}>
        {pull.indicator}
        <div className="project-page">
          <span className="search project-search">
            <Search size={15} aria-hidden />
            <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => e.key === "Escape" && query && (e.stopPropagation(), setQuery(""))} placeholder={`Search ${project}`} aria-label={`Search ${project}`} />
          </span>
          <nav className="shortcuts-row" aria-label="Project shortcuts">
            {state.personalHub && !simple && (
              <a className="project-shortcut" href={`#/tasks/${encodeURIComponent(project)}`}>
                <ListChecks size={18} aria-hidden />
                <span>Tasks</span>
                {tasks > 0 && <> <span className="project-shortcut__count">{tasks}</span></>}
              </a>
            )}
            {!sharedBy && !simple && (
              <a className="project-shortcut" href={`#/schedules/${encodeURIComponent(project)}`}>
                <CalendarClock size={18} aria-hidden />
                <span>Schedules</span>
                {schedules > 0 && <> <span className="project-shortcut__count">{schedules}</span></>}
              </a>
            )}
            {newHere && (
              <button type="button" className="project-shortcut project-shortcut--new" onClick={newHere}>
                <Plus size={18} aria-hidden />
                <span>New agent</span>
              </button>
            )}
          </nav>
          {!simple && files.map((file) => <ProjectFileCard key={file.folder} file={file} onConfirm={setConfirm} />)}
          {/* Each checkout or worktree its own section, once there is more than one. */}
          {!simple && byCheckout.length > 1 &&
            byCheckout.map((checkout, index) => (
              <section key={checkout.id} className="project-group" aria-label={checkout.title}>
                <h2>
                  <GitBranch size={14} aria-hidden className="project-group__branch" /> {checkout.title} <span className="num muted">{new Set(checkout.rows.map((r) => r.topic.id)).size}</span>
                </h2>
                <div className="list">
                  {checkout.rows.map(row(shownLive.teams))}
                  {index === 0 && placed.map((p) => (p.kind === "chat" ? null : <DeclaredRow key={`${p.file.folder}#${p.agent.id}`} file={p.file} agent={p.agent} depth={p.depth} onConfirm={setConfirm} />))}
                </div>
              </section>
            ))}
          {placed.length > 0 && !(!simple && byCheckout.length > 1) && (
            <section className="project-group" aria-label={simple ? "Chats" : "Agents"}>
              <h2>
                {simple ? "Chats" : "Agents"} <span className="num muted">{(simple ? simpleList.shown.length + simpleList.hidden.length : placed.length)}</span>
              </h2>
              <div className="list">
                {placed.map((p) => (p.kind === "chat" ? row(shownLive.teams)(p.row) : <DeclaredRow key={`${p.file.folder}#${p.agent.id}`} file={p.file} agent={p.agent} depth={p.depth} onConfirm={setConfirm} />))}
                {moreChats > 0 && (
                  <button type="button" className="see-all" onClick={() => setAllChats(true)}>
                    <ChevronDown size={15} aria-hidden /> Show {moreChats} more
                  </button>
                )}
              </div>
            </section>
          )}
          {exited.length > 0 && !simple && (
            <section className="project-group" aria-label="Exited">
              <h2>
                Exited <span className="num muted">{exited.length}</span>
              </h2>
              <div className="list">{shownExited.rows.map(row(shownExited.teams))}</div>
            </section>
          )}
          {resumable.length > 0 && !simple && (
            <section className="project-group" aria-label="Resume">
              <h2>Resume</h2>
              <p className="muted small">
                {store.launchPlace(project) === "terminal" ? "Earlier conversations in this project. Resuming starts a new pane in its Agents window." : "Earlier conversations in this project. Resuming one picks it up where it left off."}
              </p>
              <div className="list">
                {resumable.map((e) => (
                  <HistoryRow key={e.id} entry={e} onResume={(entry) => setConfirm(resumeConfirmation(entry))} onConfirm={setConfirm} query={query} />
                ))}
              </div>
            </section>
          )}
          {loadingHistory && !simple && (
            <section className="project-group" aria-label="Resume">
              <h2>Resume</h2>
              <SkeletonRows count={2} label="Loading earlier conversations" />
            </section>
          )}
          {searching && !topics.length && (simple || (!resumable.length && !loadingHistory)) && (
            <Empty title="No matches">
              No agent in {project} matches “{query.trim()}”.
            </Empty>
          )}
          {!searching && !topics.length && placed.length === 0 && (simple || (!resumable.length && !loadingHistory)) && (
            <Empty title="No agents" action={newHere && <Button variant="primary" icon={<Plus size={16} />} onClick={newHere}>New agent</Button>}>
              Nothing is running in {project} right now.
            </Empty>
          )}
        </div>
      </div>
      {newAgent && <NewChat project={project} onClose={() => setNewAgent(false)} />}
      {settings && (record ? <ProjectSettings project={record} onClose={() => setSettings(false)} /> : <SettingsLoading onClose={() => setSettings(false)} />)}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}

/** The project's Color: its 12 colours as named swatches, the current one ticked, applied at once. */
function ProjectColorButton({ project, group }: { project: string; group?: { id: string; name: string; sharedBy?: string } }) {
  const menu = useMenu();
  const color = useProjectColor(project);
  const target = useColorTarget(group, project);
  const dark = useDark();
  if (!target) return null;
  return (
    <>
      <Button variant="ghost" icon={<Palette size={16} />} onClick={menu.fromButton}>
        Color
      </Button>
      {menu.at && <Menu at={menu.at} onClose={menu.close} items={colorItems(color, dark, (index) => void store.setProjectColor(target.project, index, target.person))} />}
    </>
  );
}

/** Project settings while the records are read. */
function SettingsLoading({ onClose }: { onClose: () => void }) {
  useEffect(() => void store.refreshProjects(), []);
  return (
    <Dialog title="Project settings" onClose={onClose} closeLabel="Cancel">
      <SkeletonRows count={3} label="Loading the project" />
    </Dialog>
  );
}

/** A project's actions on a phone, in one menu: Mark as read, Settings (or Color), and its sandbox and share actions. */
function ProjectActions({ project, name, folder, sandbox, group, hasRecord, onSettings }: { project: string; name: string; folder?: string; sandbox?: AgentSandbox; group?: { id: string; name: string; sharedBy?: string }; hasRecord: boolean; onSettings: () => void }) {
  const menu = useMenu();
  const sharing = useProjectSharing({ project: name, folder, sandbox });
  const color = useProjectColor(project);
  const target = useColorTarget(group, project);
  const dark = useDark();
  const items: MenuItem[] = [
    ...(store.hasUnread({ projects: [project] }) ? [{ label: "Mark as read", icon: <MailOpen size={15} />, onSelect: () => store.markReadAll({ projects: [project] }) }] : []),
    ...(hasRecord ? [{ label: "Settings…", icon: <SlidersHorizontal size={15} />, onSelect: onSettings }] : target ? [projectColorItem(target, color, dark)] : []),
    ...sharing.items,
  ];
  return (
    <>
      <Button variant="ghost" label="Project actions" icon={<Ellipsis size={18} />} onClick={menu.fromButton} />
      {menu.at && <Menu at={menu.at} onClose={menu.close} items={items} />}
      {sharing.dialogs}
    </>
  );
}
