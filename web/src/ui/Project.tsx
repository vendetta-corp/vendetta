// One project with all of its agents: live chats, whatever checkout or worktree they run in,
// exited chats, and exited conversations to resume, plus its tasks, schedules,
// pin, and settings.
import { Ellipsis, MailOpen, Palette, Pin, PinOff, Plus, Search, SlidersHorizontal } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import { shownEntry } from "../kit/support";
import { countIn } from "../kit/tasks";
import type { SectionKind } from "../kit/lists";
import { nameMatches } from "../kit/projects";
import { foldTeams } from "../kit/teams";
import { fileKey, filesOf, placeDeclared, placedTopic, placeholderId, searchPlaced } from "../kit/projectFiles";
import { store, useApp } from "../model/store";
import { ProjectSquare } from "./plugin/AgentCard";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, Menu, type MenuItem, SectionLabel, SkeletonRows, colorItems, projectColorItem, useColorTarget, useDark, useMenu, useProjectColor } from "./common";
import { HistoryRow } from "./HistoryRow";
import { NewChat } from "./NewChat";
import { TopicRow, siblingsOf, teamProps } from "./TopicRow";
import { resumeConfirmation } from "./chatActions";
import { DeclaredRow, ProjectFileLine } from "./ProjectFiles";
import { standing } from "./rowWords";
import { sectionOf, useSections } from "./sections";
import { SharedMark, useSharedStart } from "./Sharing";
import { usePhone } from "./viewport";
import { usePullToRefresh } from "./touch";
import { ProjectSettings } from "./Places";

export function Project({ project }: { project: string }) {
  const state = useApp((s) => s.view);
  const pins = useApp((s) => s.state.pinned);
  const history = useApp((s) => s.history);
  const historyError = useApp((s) => s.historyError);
  const resuming = useApp((s) => s.resuming);
  const route = useApp((s) => s.route);
  const foldedTeams = useApp((s) => s.foldedTeams);
  // A dragged manager's team folds until the drop.
  const dragging = useApp((s) => s.dragging);
  const tasks = useApp((s) => countIn(s.tasks, project));
  const schedules = useApp((s) => s.schedules?.schedules.filter((x) => x.tmuxSession === project).length ?? 0);
  const online = useApp((s) => s.link.kind === "online");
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
  const section = useMemo(() => chat.tree(state, "", true, { starting: resuming.keys(), project }).sections.find((s) => s.title === project), [state, project, resuming]);
  const all = section?.rows ?? [];
  const sections = useSections();
  // A project another person shares is listed with its sharer; its own name is the group's.
  const group = section?.group ?? Object.values(state.groups).find((g) => g.name === project && !g.sharedBy);
  const name = group?.name ?? project;
  const sharedBy = group?.sharedBy;
  // New agent: the usual dialog in one's own; at the sharer's in a shared one, while they are reachable.
  const sharedStart = useSharedStart(group);
  const newHere = sharedStart.own ? () => setNewAgent(true) : sharedStart.start;
  useEffect(() => {
    if (online && !sharedBy && !store.projects) void store.refreshProjects();
  }, [online, sharedBy]);
  // Its record, whose name, colour, and default place the owner sets: its group names it before the records are read.
  const record = useApp((s) => (sharedBy ? undefined : s.projectRecord(name)));
  const hasRecord = !sharedBy && (!!group?.projectId || !!record);
  const searching = query.trim() !== "";
  // Exited conversations without a chat here, ready to resume.
  const resumable = (history ?? [])
    .filter((e) => e.exited && e.project === name && (sharedBy ? e.shared?.by === sharedBy : !e.shared) && !(e.topic && all.some((r) => r.topic.id === e.topic)) && nameMatches(e.title, query))
    .map((e) => shownEntry(e, resuming, state.topics));
  // Earlier conversations come from history; nothing reads as missing before it loads.
  const loadingHistory = !history && !historyError;
  const pinned = pins.projects.includes(project);
  const selected = route.kind === "topic" ? route.topic : undefined;
  // Declared agents no chat shows yet sit among the agents, in their declared teams, as on iOS.
  const chatOfKey = useMemo(() => new Map((history ?? []).flatMap((e) => (e.topic ? [[e.conversationKey, e.topic] as [string, string]] : []))), [history]);
  const placed = useMemo(() => searchPlaced(placeDeclared(all, files, chatOfKey), query).map((p) => ({ p, topic: placedTopic(p), depth: p.kind === "chat" ? p.row.depth : p.depth })), [all, files, chatOfKey, query]);
  // Folded teams show only their managers, as in the chat list, but a search shows every match.
  const shown = foldTeams(placed, searching ? [] : dragging ? [...foldedTeams, dragging] : foldedTeams);
  const chats = shown.rows.flatMap(({ p }) => (p.kind === "chat" ? [p.row] : []));
  const row =
    (teams: typeof shown.teams, list: readonly chat.TreeRow[]) =>
    (r: chat.TreeRow) => {
      const { topic, depth, above } = r;
      return (
        <TopicRow
          key={chat.rowKey({ topic, depth, above })}
          above={above?.join("\n")}
          topic={topic}
          title={topic.title}
          selected={selected === topic.id}
          onConfirm={setConfirm}
          query={query}
          depth={depth}
          siblings={!searching ? siblingsOf(list, list.indexOf(r)) : undefined}
          heading={project}
          {...teamProps(teams.get(topic.id), !searching)}
        />
      );
    };
  // Its agents by what they do, in words, whatever is searched for: Home's count, of this project's own.
  const here = new Set(all.map((r) => r.topic.id));
  const count = (kind: SectionKind) => (sectionOf(sections, kind)?.rows ?? []).filter((r) => here.has(r.topic)).length;
  const counts = standing(count("needs_you"), count("working"));
  const search = (
    <span className="search">
      <Search size={14} aria-hidden />
      <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => e.key === "Escape" && query && (e.stopPropagation(), setQuery(""))} placeholder="Search" aria-label={`Search ${project}`} />
    </span>
  );
  // The title's square wears the project's colour.
  useEffect(() => store.readColors(), []);
  return (
    <main className="screen screen--project" aria-label={project}>
      <header className="screen__head">
        <ProjectSquare project={project} />
        <h1>{name}</h1>
        {sharedBy && <SharedMark shared={{ by: sharedBy, state: sharedStart.own || sharedStart.start ? "linked" : "unreachable" }} />}
        {!phone && counts && <span className="screen__sub">{counts}</span>}
        <span className="screen__spacer" />
        {!phone && search}
        {/* Wider than a phone, each action is a button of its own. */}
        {!(phone && !sharedBy) && (
          <>
            {store.hasUnread({ projects: [project] }) && <Button variant="ghost" label="Mark as read" icon={<MailOpen size={16} />} onClick={() => store.markReadAll({ projects: [project] })} />}
            {hasRecord ? <Button variant="ghost" label="Settings" icon={<SlidersHorizontal size={16} />} onClick={() => setSettings(true)} /> : <ProjectColorButton project={project} group={group} />}
          </>
        )}
        <Button variant="ghost" label={pinned ? "Unpin project" : "Pin project"} icon={pinned ? <PinOff size={16} /> : <Pin size={16} />} onClick={() => store.pinProject(project, !pinned)} />
        {/* A phone keeps the name in view: Pin, and the rest in one menu after it, as on iOS. */}
        {phone && !sharedBy && <ProjectActions project={project} group={group} hasRecord={hasRecord} onSettings={() => setSettings(true)} />}
        {newHere && (
          <Button variant="secondary" className="screen__add" icon={<Plus size={16} />} onClick={newHere}>
            New agent
          </Button>
        )}
      </header>
      <div className="screen__body" ref={pull.ref}>
        {pull.indicator}
        <div className="screen__col project-page">
          {phone && search}
          {(state.personalHub || !sharedBy) && (
            <nav className="project-links" aria-label="Project shortcuts">
              {state.personalHub && (
                <a href={`#/tasks/${encodeURIComponent(project)}`}>
                  Tasks{tasks > 0 && <> <span className="num">{tasks}</span></>}
                </a>
              )}
              {!sharedBy && (
                <a href={`#/schedules/${encodeURIComponent(project)}`}>
                  Schedules{schedules > 0 && <> <span className="num">{schedules}</span></>}
                </a>
              )}
              {phone && counts && <span className="project-links__counts">{counts}</span>}
            </nav>
          )}
          {files.length > 0 && (
            <div className="rows">
              {files.map((file) => (
                <ProjectFileLine key={fileKey(file)} file={file} folder={files.length > 1} onConfirm={setConfirm} />
              ))}
            </div>
          )}
          {shown.rows.length > 0 && (
            <section className="project-group" aria-label="Agents">
              <SectionLabel title={<>Agents <span className="num">{new Set(placed.map((r) => r.topic.id)).size}</span></>} />
              <div className="list">
                {shown.rows.map(({ p, topic }) => (p.kind === "chat" ? row(shown.teams, chats)(p.row) : <DeclaredRow key={placeholderId(p.file, p.agent)} file={p.file} agent={p.agent} depth={p.depth} {...teamProps(shown.teams.get(topic.id), !searching)} onConfirm={setConfirm} />))}
              </div>
            </section>
          )}
          {resumable.length > 0 && (
            <section className="project-group" aria-label="Ended">
              <SectionLabel title={<>Ended <span className="num">{resumable.length}</span></>} />
              <div className="list">
                {resumable.map((e) => (
                  <HistoryRow key={e.id} entry={e} onResume={(entry) => setConfirm(resumeConfirmation(entry))} onConfirm={setConfirm} query={query} inProject />
                ))}
              </div>
            </section>
          )}
          {loadingHistory && (
            <section className="project-group" aria-label="Ended">
              <SectionLabel title="Ended" />
              <SkeletonRows count={2} label="Loading earlier conversations" />
            </section>
          )}
          {searching && !shown.rows.length && !resumable.length && !loadingHistory && (
            <Empty title="No matches">
              No agent in {project} matches “{query.trim()}”.
            </Empty>
          )}
          {!searching && shown.rows.length === 0 && !resumable.length && !loadingHistory && <Empty title="No agents">{newHere ? `New agent starts one in ${name}.` : `Nothing is running in ${name}.`}</Empty>}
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
      <Button variant="ghost" label="Color" icon={<Palette size={16} />} onClick={menu.fromButton} />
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

/** A project's actions on a phone, in one menu: Mark as read, and Settings (or Color). */
function ProjectActions({ project, group, hasRecord, onSettings }: { project: string; group?: { id: string; name: string; sharedBy?: string }; hasRecord: boolean; onSettings: () => void }) {
  const menu = useMenu();
  const color = useProjectColor(project);
  const target = useColorTarget(group, project);
  const dark = useDark();
  const items: MenuItem[] = [
    ...(store.hasUnread({ projects: [project] }) ? [{ label: "Mark as read", icon: <MailOpen size={15} />, onSelect: () => store.markReadAll({ projects: [project] }) }] : []),
    ...(hasRecord ? [{ label: "Settings…", icon: <SlidersHorizontal size={15} />, onSelect: onSettings }] : target ? [projectColorItem(target, color, dark)] : []),
  ];
  return (
    <>
      <Button variant="ghost" label="Project actions" icon={<Ellipsis size={18} />} onClick={menu.fromButton} />
      {menu.at && <Menu at={menu.at} onClose={menu.close} items={items} />}
    </>
  );
}
