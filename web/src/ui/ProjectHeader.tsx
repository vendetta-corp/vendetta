// What heads a project's chats in the list by project: its name and what it needs, its counts, and what can be done there.
import { CalendarClock, ChevronDown, Folder, ListChecks, MailOpen, MoreHorizontal, Pin, PinOff, Plus } from "lucide-react";
import * as chat from "../kit/chatState";
import { type AgentState, waitsOnOwner } from "../kit/models";
import { type FileNeed, type ProjectSummary, COUNTED_STATES, fileNeedSpoken, fileNeedTag } from "../kit/projects";
import { countIn } from "../kit/tasks";
import { routePath, store, useApp } from "../model/store";
import { Menu, SandboxMark, StateGlyph, cx, projectColorItem, stateTone, useColorTarget, useDark, useMenu, useProjectColor } from "./common";
import { GroupMark, useSharedStart } from "./Sharing";

/**
 * How many live agents a project has, faint, and those that need the owner by state; folded, with its rows
 * hidden, how many work too. A mark says its number above one; the label and tooltip say every count.
 */
function StateCounts({ summary, className, collapsed = false }: { summary?: ProjectSummary; className?: string; collapsed?: boolean }) {
  if (!summary) return null;
  const { counts, spoken } = summary;
  const total = COUNTED_STATES.reduce((sum, state) => sum + (counts[state] ?? 0), 0);
  const marks: [AgentState, number][] = COUNTED_STATES.filter(waitsOnOwner).map((state) => [state, counts[state] ?? 0]);
  if (collapsed) marks.push(["running", (counts.running ?? 0) + (counts.team_working ?? 0)]);
  return (
    <span className={cx("state-counts", className)} role="img" aria-label={spoken} title={spoken}>
      {total > 0 && (
        <span className="num project__total" aria-hidden>
          {total}
        </span>
      )}
      {marks.map(
        ([state, count]) =>
          count > 0 && (
            <span key={state} className={cx("project__mark num", `is-${stateTone[state]}`)} data-state={state} aria-hidden>
              <StateGlyph state={state} />
              {count > 1 && count}
            </span>
          ),
      )}
    </span>
  );
}

/** Starts an agent or a manager in this project, from right where it is listed. */
function NewHere({ project, group, onNewAgent, className }: { project: string; group?: chat.TreeSection["group"]; onNewAgent: (project: string) => void; className?: string }) {
  // A shared project's agents start at its sharer's, and not while they are out of reach.
  const shared = useSharedStart(group);
  if (!shared.own && !shared.start) return null;
  const start = shared.own ? () => onNewAgent(project) : shared.start!;
  return (
    <button type="button" className={cx("icon-button", "project__new", className)} onClick={start} aria-label={`Start an agent in ${project}`} title={`New agent or manager in ${project}`}>
      <Plus size={15} aria-hidden />
    </button>
  );
}

/** A project's task and schedule buttons, when it has any: those the row has no room for are only in its menu. */
function ProjectLinks({ project }: { project: string }) {
  const scheduled = useApp((s) => s.schedules?.schedules.filter((x) => x.tmuxSession === project).length ?? 0);
  const todos = useApp((s) => countIn(s.tasks, project));
  if (!todos && !scheduled) return null;
  return (
    <span className="project__links">
      {todos > 0 && (
        <a className="project__link num" href={`#/${routePath({ kind: "tasks", project })}`} aria-label={`${project} tasks, ${todos}`} title={`${project} tasks`}>
          <ListChecks size={14} aria-hidden />
          {todos}
        </a>
      )}
      {scheduled > 0 && (
        <a className="project__link num" href={`#/${routePath({ kind: "schedules", project })}`} aria-label={`${project} schedules, ${scheduled}`} title={`${project} schedules`}>
          <CalendarClock size={14} aria-hidden />
          {scheduled}
        </a>
      )}
    </span>
  );
}

/** A project's actions: open it, pin it, start an agent there, its tasks and schedules, its colour. */
function useProjectMenu(project: string, pinned: boolean, onNewAgent: (project: string) => void, group?: chat.TreeSection["group"]) {
  const menu = useMenu();
  const shared = useSharedStart(group);
  const start = shared.own ? () => onNewAgent(project) : shared.start;
  const personalHub = useApp((s) => s.state.personalHub);
  const color = useProjectColor(project);
  const target = useColorTarget(group, project);
  const dark = useDark();
  const layer = menu.at && (
    <Menu
      at={menu.at}
      onClose={menu.close}
      items={[
        { label: "Open project", icon: <Folder size={15} />, onSelect: () => store.show({ kind: "project", project }) },
        // Every chat the project shows, its teams wherever they run included.
        ...(store.hasUnread({ projects: [project] }) ? [{ label: "Mark as read", icon: <MailOpen size={15} />, onSelect: () => void store.markReadAll({ projects: [project] }) }] : []),
        { label: pinned ? "Unpin project" : "Pin project", icon: pinned ? <PinOff size={15} /> : <Pin size={15} />, onSelect: () => store.pinProject(project, !pinned) },
        ...(start ? [{ label: "New agent here", icon: <Plus size={15} />, onSelect: start }] : []),
        ...(personalHub ? [{ label: "Project tasks", icon: <ListChecks size={15} />, onSelect: () => store.show({ kind: "tasks", project }) }] : []),
        // Schedules stay with their owner.
        ...(group?.sharedBy ? [] : [{ label: "Project schedules", icon: <CalendarClock size={15} />, onSelect: () => store.show({ kind: "schedules", project }) }]),
        // A shared project's colour is its sharer's.
        ...(target ? [projectColorItem(target, color, dark)] : []),
      ]}
    />
  );
  return { menu, layer };
}

export function ProjectHeader({ section, summary, collapsed, focus, pinned, onNewAgent }: { section: chat.TreeSection; summary?: ProjectSummary; collapsed: boolean; /** What the list follows, for a hand fold to hold against. */ focus: string; pinned: boolean; onNewAgent: (project: string) => void }) {
  const { menu, layer } = useProjectMenu(section.title, pinned, onNewAgent, section.group);
  const current = useApp((s) => s.route.kind === "project" && s.route.project === section.title);
  const follow = useApp((s) => s.followProjects);
  // A row beneath that says which host its sandbox is on says it for the heading; one put away or ended and read is only its title.
  const named = useApp((s) => !collapsed && section.topics.some((t) => !!t.sandbox?.host && !t.settled && (t.state !== "exited" || chat.unread(s.state, t.id) > 0)));
  const flip = () => (follow ? store.setProjectOpen(section.id, collapsed, focus) : store.toggleProject(section.id));
  return (
    <div className={cx("project", current && "is-current")} data-project={section.title} onContextMenu={menu.fromContext}>
      {/* The chevron folds or unfolds on its own; the header opens the project, or folds/unfolds it when already open. */}
      <button
        type="button"
        className="project__fold"
        aria-expanded={!collapsed}
        aria-label={collapsed ? `Show ${section.title}'s agents` : `Hide ${section.title}'s agents`}
        title={collapsed ? `Show ${section.title}'s agents` : `Hide ${section.title}'s agents`}
        onClick={flip}
      >
        <ChevronDown size={14} className={cx("project__chevron", collapsed && "is-folded")} aria-hidden />
      </button>
      <button
        type="button"
        className="project__open"
        aria-current={current ? "page" : undefined}
        title={current ? (collapsed ? `Show ${section.title}'s agents` : `Hide ${section.title}'s agents`) : `Open ${section.title}`}
        onClick={() => {
          if (current) return flip();
          if (follow) store.revealProject(section.title);
          else if (collapsed) store.toggleProject(section.id);
          store.show({ kind: "project", project: section.title });
        }}
      >
        <span className="project__title">
          {/* A shared one goes by its own name; `title` is its key in the list. */}
          <span className="project__name">{section.group?.sharedBy ? section.group.name : section.title}</span>
          {pinned && <Pin size={11} className="project__pin" aria-label="Pinned" />}
        </span>
        <span className="project__marks">
          <GroupMark group={section.group} />
          {summary?.fileNeed && <FileNeedTag need={summary.fileNeed} />}
          {section.group?.sandbox && <SandboxMark sandbox={section.group.sandbox} named={named} />}
          <StateCounts summary={summary} className="project__counts" collapsed={collapsed} />
        </span>
      </button>
      <ProjectLinks project={section.title} />
      <NewHere project={section.title} group={section.group} onNewAgent={onNewAgent} />
      <button type="button" className="icon-button project__more" onClick={menu.fromButton} aria-label={`Actions for ${section.title}`} aria-haspopup="menu">
        <MoreHorizontal size={15} />
      </button>
      {layer}
    </div>
  );
}

/** What a project's vendetta.toml needs, beside its name wherever the project is listed. */
function FileNeedTag({ need }: { need: FileNeed }) {
  return (
    <span className={cx("team-tag", "file-need", need === "invalid" && "is-alarm")} title={fileNeedSpoken(need)}>
      {fileNeedTag(need)}
    </span>
  );
}
