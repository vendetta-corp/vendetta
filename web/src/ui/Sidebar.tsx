// The home list: Master, projects and their agents, history, and search. Its rows
// and dialogs are TopicRow, HistoryRow, NewAgentDialog, AddToManagerDialog, and PinsDialog.
import { navCurrent, navIcon, runContribution, useHome, useSlot } from "./plugin/slots";
import { AudioLines, Headset, MailOpen, CalendarClock, ChevronLeft, Folders, ListTree, Eye, EyeOff, Layers, CalendarDays, ChevronDown, ChevronUp, Clock, Container, Folder, ListChecks, MessagesSquare, MoreHorizontal, Pin, PinOff, Plus, Search, Settings, SquareCheck, SquarePen, Trash2, UserRoundMinus, UserRoundPlus, UsersRound, X, GitBranch } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import * as chat from "../kit/chatState";
import { CHATS } from "../kit/constants";
import { type AgentState, needsAttention, onWorkers, stateLabel, workerNames } from "../kit/models";
import type { BindingId } from "../kit/keymap";
import type { UiStatus } from "../kit/ui";
import { type MessageResults, type SearchScope, INITIAL_SCOPE, NO_MESSAGES, SCOPES, findsMessages, findsTitles, searchMessages, searchPrompt, searchable } from "../kit/search";
import { type HistoryEntry, arrange, entryProject, historyMatches, shownEntry } from "../kit/support";
import { type FileNeed, type ProjectSummary, COUNTED_STATES, countsLabel, fileNeedSpoken, fileNeedTag, homeTree, inHomeOrder, matchingProjects, projectSummaries } from "../kit/projects";
import { countIn, overdue } from "../kit/tasks";
import { between, foldTeams, inTeams } from "../kit/teams";
import { relative } from "../kit/time";
import { readLocal, writeLocal } from "../model/storage";
import { routePath, store, useApp, useVersion, voiceModeOn } from "../model/store";
import { ConnectionBanner } from "./Bars";
import { Button, type Confirmation, ConfirmDialog, Empty, Menu, SandboxMark, Segmented, TeamTags, SkeletonRows, UnreadBadge, cx, separator, useMenu, StateGlyph, TintedStatus, UnreadDot, ProjectBar, ProjectTile, projectColorItem, useBoardColors, useColorTarget, useDark, useProjectColor, WorkerMark } from "./common";
import { usePhone } from "./viewport";
import { usePullToRefresh } from "./touch";
import { SandboxDialog, useSharedStart } from "./Sharing";
import { groupTitle } from "../kit/sharing";
import { AddToManagerDialog } from "./AddToManagerDialog";
import { useFlip } from "./flip";
import { HistoryRow, HistoryList } from "./HistoryRow";
import { NewAgentDialog } from "./NewAgentDialog";
import { checkoutGroups } from "../kit/places";
import { MarkAllRead } from "./MarkAllRead";
import { NewChat } from "./NewChat";
import { PinsDialog } from "./PinsDialog";
import { highlight, teamProps, TopicRow } from "./TopicRow";
import { chatTarget, deleteConfirmation, removeFromManager, resumeConfirmation } from "./chatActions";
import { ActionHint, HintChip, Hinted, navId, revealList, useHint, useShortcut } from "./shortcuts";

type Tab = "chats" | "history";

/** How the chat list shows projects: every agent in one tree, or a list of projects to open. */
type Layout = "tree" | "projects";

/** Which counts a narrow place keeps, in the order it gives them up: exited first, then all but what needs the owner. */
const COUNT_TIERS: ((state: AgentState) => boolean)[] = [() => true, (state) => state !== "exited", needsAttention, () => false];

/**
 * A project's agents by state beside its name: each count before its state's
 * icon, only the states it has, then its exited conversations. With `fit`, it
 * keeps only what fits beside its siblings at their full width, so the name
 * stays whole; its label and tooltip always say every count.
 */
function StateCounts({ summary, className, fit = false }: { summary?: ProjectSummary; className?: string; fit?: boolean }) {
  const ref = useRef<HTMLSpanElement>(null);
  const [tier, setTier] = useState(0);
  const items: { state: AgentState; count: number }[] = summary
    ? [...COUNTED_STATES.filter((state) => summary.counts[state]).map((state) => ({ state, count: summary.counts[state] ?? 0 })), ...(summary.exited ? [{ state: "exited" as const, count: summary.exited }] : [])]
    : [];
  const key = items.map((i) => `${i.state}${i.count}`).join(" ");
  useLayoutEffect(() => {
    const own = ref.current;
    const parent = own?.parentElement;
    if (!fit || !own || !parent) return;
    const measure = () => {
      const style = getComputedStyle(parent);
      const gap = parseFloat(style.columnGap) || 0;
      const siblings = [...parent.children].filter((el): el is HTMLElement => el !== own && el instanceof HTMLElement && el.offsetParent !== null);
      // Each sibling at its whole width: a clipped name counts as unclipped.
      const taken = siblings.reduce((sum, el) => sum + Math.max(el.scrollWidth, el.offsetWidth) + gap, 0) + gap;
      const room = parent.clientWidth - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0) - taken - (parseFloat(getComputedStyle(own).marginLeft) || 0);
      const cells = [...own.querySelectorAll<HTMLElement>("[data-state]")];
      const inner = parseFloat(getComputedStyle(own).columnGap) || 0;
      const width = (keep: (state: AgentState) => boolean) => {
        const kept = cells.filter((cell) => keep(cell.dataset.state as AgentState));
        return kept.reduce((sum, cell) => sum + cell.offsetWidth, 0) + Math.max(0, kept.length - 1) * inner;
      };
      const next = COUNT_TIERS.findIndex((keep) => width(keep) <= room + 0.5);
      setTier(next < 0 ? COUNT_TIERS.length - 1 : next);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(parent);
    // The name settles once its font has loaded: measure again then too.
    for (const el of parent.children) if (el !== own) observer.observe(el);
    return () => observer.disconnect();
  }, [fit, key]);
  if (!summary) return null;
  const label = countsLabel(summary, stateLabel);
  const keep = COUNT_TIERS[fit ? tier : 0];
  return (
    <span ref={ref} className={cx("state-counts", fit && "is-fitted", className)} role="img" aria-label={label} title={label}>
      {items.map(({ state, count }) => (
        <span key={state} data-state={state} className={cx("state-count", "num", `is-${state}`, state === "exited" && "state-count--exited", !keep(state) && "is-dropped")} aria-hidden>
          {count}
          <StateGlyph state={state} size={9} />
        </span>
      ))}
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

/** A project's task and schedule buttons, when it has any. */
function ProjectLinks({ project }: { project: string }) {
  const scheduled = useApp((s) => s.schedules?.schedules.filter((x) => x.tmuxSession === project).length ?? 0);
  const todos = useApp((s) => countIn(s.tasks, project));
  return (
    <>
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
    </>
  );
}

/** A project's actions: open it, pin it, start an agent there, its tasks, its colour. */
function useProjectMenu(project: string, pinned: boolean, onNewAgent: (project: string) => void, group?: chat.TreeSection["group"]) {
  const menu = useMenu();
  const shared = useSharedStart(group);
  const start = shared.own ? () => onNewAgent(project) : shared.start;
  const personalHub = useApp((s) => s.state.personalHub);
  // Simple mode: no pins and no tasks.
  const simple = useApp((s) => s.simple);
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
        ...(simple ? [] : [{ label: pinned ? "Unpin project" : "Pin project", icon: pinned ? <PinOff size={15} /> : <Pin size={15} />, onSelect: () => store.pinProject(project, !pinned) }]),
        ...(start ? [{ label: "New agent here", icon: <Plus size={15} />, onSelect: start }] : []),
        ...(personalHub && !simple ? [{ label: "Project tasks", icon: <ListChecks size={15} />, onSelect: () => store.show({ kind: "tasks", project }) }] : []),
        // A shared project's colour is named with its sharer's person, once the share says who.
        ...(target ? [projectColorItem(target, color, dark)] : []),
      ]}
    />
  );
  return { menu, layer };
}

function ProjectHeader({ section, summary, collapsed, pinned, onNewAgent }: { section: chat.TreeSection; summary?: ProjectSummary; collapsed: boolean; pinned: boolean; onNewAgent: (project: string) => void }) {
  const { menu, layer } = useProjectMenu(section.title, pinned, onNewAgent, section.group);
  const simple = useApp((s) => s.simple);
  const current = useApp((s) => s.route.kind === "project" && s.route.project === section.title);
  const fleet = useApp((s) => onWorkers(s.state.topics));
  return (
    <div className={cx("project", simple && "is-simple", current && "is-current")} data-project={section.title} onContextMenu={menu.fromContext}>
      <button
        type="button"
        className="icon-button project__fold"
        aria-expanded={!collapsed}
        aria-label={collapsed ? `Show ${section.title}'s agents` : `Hide ${section.title}'s agents`}
        onClick={() => store.toggleProject(section.id)}
      >
        <ChevronDown size={14} className={cx("project__chevron", collapsed && "is-folded")} aria-hidden />
      </button>
      <a className="project__toggle" href={`#/${routePath({ kind: "project", project: section.title })}`} title="Open the project with all its agents" aria-current={current ? "page" : undefined}>
        <ProjectBar project={section.title} />
        <span className="project__name">{section.title}</span>
        {fleet && <WorkerMark names={workerNames(section.topics)} className="project__sandbox" />}
        {pinned && <Pin size={11} className="project__pin" aria-label="Pinned" />}
        {summary?.fileNeed && !simple && <FileNeedTag need={summary.fileNeed} />}
        {/* Simple marks a sandbox project always, naming its sandbox's state only when it is not running. */}
        {section.status && (simple && section.status === "running" ? <SandboxMark sandbox={{ name: section.title, state: "running" }} named={false} className="project__sandbox" /> : <ProjectStatusTag status={section.status} />)}
        {/* A sandbox project with agents keeps its sandbox's mark, as one without them does. */}
        {!section.status && section.group?.sandbox && <SandboxMark sandbox={section.group.sandbox} named={false} className="project__sandbox" />}
        {!simple && <StateCounts summary={summary} className="project__counts" fit />}
      </a>
      {!simple && <ProjectLinks project={section.title} />}
      <NewHere project={section.title} group={section.group} onNewAgent={onNewAgent} />
      <button type="button" className="icon-button project__more" onClick={menu.fromButton} aria-label={`Actions for ${section.title}`} aria-haspopup="menu">
        <MoreHorizontal size={15} />
      </button>
      {layer}
    </div>
  );
}

/** A project in the projects view: its agents by state; it opens to list them. */

const PROJECT_STATUS: Record<chat.ProjectStatus, string> = { building: "building", failed: "not finished", running: "running", stopped: "stopped", unreachable: "unreachable", unavailable: "unavailable", updating: "updating", starting: "starting" };

const PROJECT_STATUS_TITLE: Record<chat.ProjectStatus, string> = {
  building: "Its sandbox is being made; agents can start in it once it is ready",
  failed: "Its sandbox was never finished; its Sandbox sheet finishes creating it, or removes it",
  running: "Its sandbox runs; no agents in it yet",
  stopped: "Its sandbox is stopped; starting an agent starts it",
  unreachable: "Its sandbox cannot be reached",
  unavailable: "The container runtime is not available",
  updating: "Its sandbox is being updated to Vendetta's new version; agents can start in it once it runs",
  starting: "Vendetta just started and is reading its sandbox's state",
};

/** How a sandbox project with no agents yet is, beside its name. */
function ProjectStatusTag({ status }: { status: chat.ProjectStatus }) {
  return (
    <span className={cx("team-tag", "project-status", status === "failed" && "is-alarm")} title={PROJECT_STATUS_TITLE[status]} aria-label={`Sandbox ${PROJECT_STATUS[status]}`}>
      <Container size={11} aria-hidden />
      {PROJECT_STATUS[status]}
    </span>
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

function ProjectRow({ summary, pinned, onEnter, onNewAgent }: { summary: ProjectSummary; pinned: boolean; onEnter: (project: string) => void; onNewAgent: (project: string) => void }) {
  const { menu, layer } = useProjectMenu(summary.name, pinned, onNewAgent, summary.section?.group);
  const group = summary.section?.group;
  const sandbox = group?.sandbox ?? summary.section?.topics.find((t) => t.sandbox)?.sandbox;
  const fleet = useApp((s) => onWorkers(s.state.topics));
  const workers = fleet ? workerNames(summary.section?.topics ?? []) : [];
  return (
    <div className={cx("row", "project-row", summary.attention > 0 && "needs-you", summary.unread > 0 && "is-unread")} onContextMenu={menu.fromContext} onPointerDown={menu.fromHold}>
      <button type="button" className="row__link" onClick={() => onEnter(summary.name)} aria-label={`${summary.name}: ${countsLabel(summary, stateLabel)}${summary.unread ? `, ${summary.unread} unread` : ""}${summary.fileNeed ? `. ${fileNeedSpoken(summary.fileNeed)}` : ""}`}>
        <ProjectTile project={summary.name} className="project-row__icon" />
        <span className="row__body">
          <span className="row__top">
            {summary.unread > 0 && <UnreadDot />}
            <span className="row__title">{summary.name}</span>
            {summary.section?.status ? <ProjectStatusTag status={summary.section.status} /> : sandbox && <SandboxMark sandbox={sandbox} named={false} className="row__sandbox" />}
            <WorkerMark names={workers} className="row__sandbox" />
            {summary.fileNeed && <FileNeedTag need={summary.fileNeed} />}
            {pinned && <Pin size={12} className="row__pin" aria-label="Pinned" />}
          </span>
          <span className="row__bottom">
            <StateCounts summary={summary} className="project-row__counts" fit />
            <UnreadBadge count={summary.unread} />
          </span>
        </span>
      </button>
      <NewHere project={summary.name} group={group} onNewAgent={onNewAgent} className="project-row__new" />
      {layer}
    </div>
  );
}

/** Every project's agents counted by state, exited chats and history's exited conversations included. */
function useSummaries() {
  const state = useApp((s) => s.view);
  const pins = useApp((s) => s.pins);
  const history = useApp((s) => s.history);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    // Exited conversations come from history: the counts wait for it.
    if (online && !store.history && !store.historyLoading) store.refreshHistory();
  }, [online]);
  const sandboxes = useApp((s) => s.sandboxes[""]);
  const files = useApp((s) => s.projectFiles);
  // Both layouts list these projects, in this order.
  const all = useMemo(() => homeTree(state, sandboxes ?? [], pins, history ?? [], files), [state, pins, sandboxes, history, files]);
  const summaries = useMemo(() => projectSummaries(state, all, history ?? [], files), [state, all, history, files]);
  return { all, summaries };
}

/**
 * Simple mode's home: one list of chats grouped by project, with no teams,
 * views, or history. A project's ended chats follow its live ones, greyed,
 * the newest few shown; tapping one resumes it.
 */
function SimpleList({ query, onNewAgent, onConfirm }: { query: string; onNewAgent: (p?: string) => void; onConfirm: (c: Confirmation) => void }) {
  const s = useVersion();
  const state = s.view;
  const route = s.route;
  const selected = route.kind === "topic" ? route.topic : undefined;
  const sandboxes = s.sandboxes[""];
  const tree = useMemo(
    () => arrange(chat.withProjects(chat.tree(state, query, true), state, sandboxes ?? [], query), s.pins),
    [state, query, sandboxes, s.pins],
  );
  /** Projects whose every chat shows. */
  const [more, setMore] = useState<ReadonlySet<string>>(new Set());
  const empty = !tree.master && !tree.sections.length;
  return (
    <div className="list" aria-label="Chats">
      {tree.master && !query && <TopicRow topic={tree.master} title="Master" pinned={false} selected={selected === tree.master.id} onConfirm={onConfirm} query="" />}
      {tree.sections.map((section) => {
        const hidden = !query && s.collapsedProjects.includes(section.id);
        const { shown, hidden: more_ } = chat.simpleChats(state, section);
        // The chat on screen is always listed.
        const all = more.has(section.id) || query || (!!selected && more_.some((t) => t.id === selected));
        const listed = all ? [...shown, ...more_].sort((a, b) => chat.activity(state, b) - chat.activity(state, a)) : shown;
        return (
          <section key={section.id} className="group" aria-label={section.title} data-flip={`group:${section.id}`}>
            <ProjectHeader section={section} collapsed={hidden} pinned={false} onNewAgent={onNewAgent} />
            {!hidden && listed.map((topic) => <TopicRow key={topic.id} topic={topic} title={topic.title} pinned={false} selected={selected === topic.id} onConfirm={onConfirm} query={query} />)}
            {!hidden && !all && more_.length > 0 && (
              <button type="button" className="see-all" onClick={() => setMore(new Set(more).add(section.id))}>
                <ChevronDown size={15} aria-hidden /> Show {more_.length} more
              </button>
            )}
          </section>
        );
      })}
      {query && empty && <Empty title="No matches">Nothing matches "{query}".</Empty>}
      {!query &&
        chat.noAgents(tree) &&
        (!state.epoch && s.link.kind !== "online" ? (
          <SkeletonRows count={5} />
        ) : (
          <Empty
            title="No agents yet"
            action={
              <Button variant="primary" icon={<Plus size={16} />} onClick={() => onNewAgent()}>
                New agent
              </Button>
            }
          >
            Pick a project and say what you need.
          </Empty>
        ))}
    </div>
  );
}

function ChatsList({ query, scope, onNewAgent, onResume, onConfirm }: { query: string; scope: SearchScope; onNewAgent: (p?: string) => void; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void }) {
  const s = useVersion();
  const state = s.view;
  const { all: home, summaries } = useSummaries();
  // By its section: two projects may share a name, as on two workers.
  const summaryOf = useMemo(() => new Map(summaries.map((p) => [p.section?.id ?? p.name, p])), [summaries]);
  const route = s.route;
  const selected = route.kind === "topic" ? route.topic : undefined;
  const searching = searchable(query);
  const titles = !searching || findsTitles(scope);
  // Hiding exited agents hides their rows, never their project: it stays, its header alone.
  const tree = useMemo(
    () => inHomeOrder(arrange(chat.withProjects(chat.tree(state, titles ? query : "", s.showExited || searching), state, s.sandboxes[""] ?? [], titles ? query : ""), s.pins), home, titles ? query : ""),
    [state, titles, query, s.pins, s.showExited, searching, s.sandboxes, home],
  );
  // Those with unread replies are listed already, until read.
  const exitedCount = Object.values(state.topics).filter((t) => t.state === "exited" && !t.master && !t.start && !chat.unreadExited(state, t)).length;
  // Titles filter as the owner types; messages wait for a pause, and a newer query cancels them.
  const [found, setFound] = useState<MessageResults>(NO_MESSAGES);
  useEffect(() => searchMessages(() => store.view, query, scope, setFound), [query, scope]);
  const scanning = searching && findsMessages(scope);
  const hits = scanning ? found.hits : [];
  // Exited conversations without a chat, ready to resume; one whose chat is listed is found as its chat.
  const exited = searching
    ? (s.history ?? [])
        .filter((e) => e.exited && historyMatches(e, query) && !(e.topic && s.state.topics[e.topic]))
        .slice(0, 20)
        .map((e) => shownEntry(e, s.resuming, s.state.topics))
    : [];
  // Exited conversations come from history; until it has loaded, the search is not done.
  const searchingHistory = searching && !s.history && !s.historyError && s.isOnline;
  useEffect(() => {
    // Searching also finds exited conversations, such as a paused coach.
    if (searching && !s.history && s.isOnline) store.refreshHistory();
  }, [searching, s]);
  const empty = chat.noAgents(tree) && !query;
  const folded = (section: chat.TreeSection) => !query && s.collapsedProjects.includes(section.id);
  // Folded teams show only their managers, but a search shows every match.
  const filtering = !!query.trim();
  // A project in several checkouts or worktrees lists each one's chats together, under its folder.
  const shownRows = useMemo(
    () =>
      new Map(
        tree.sections.map((section) => {
          const shown = foldTeams(section.rows, filtering ? [] : s.foldedTeams);
          const groups = checkoutGroups(shown.rows);
          const captions = new Map(groups.flatMap((g) => (g.title ? [[chat.rowKey(g.rows[0]), g.title] as [string, string]] : [])));
          return [section.id, { ...shown, rows: groups.flatMap((g) => g.rows), captions }];
        }),
      ),
    [tree, filtering, s.foldedTeams],
  );
  const rowsOf = (section: chat.TreeSection) => shownRows.get(section.id)?.rows ?? section.rows;
  const expanded = (section: chat.TreeSection) => s.expandedProjects.includes(section.title);
  const limitOf = (section: chat.TreeSection) => {
    if (searching || s.projectLimit <= 0 || expanded(section)) return rowsOf(section).length;
    // The chat on screen is always listed, past the limit too.
    return Math.max(s.projectLimit, rowsOf(section).findIndex((row) => row.topic.id === selected) + 1);
  };
  /** The agents' rows as listed, for choosing a range of them. */
  const order = useRef<string[]>([]);
  order.current = titles ? tree.sections.flatMap((section) => (folded(section) ? [] : rowsOf(section).slice(0, limitOf(section)).map((row) => row.topic.id))) : [];
  const anchor = useRef<string>(undefined);
  const pick = useCallback((topic: string, event: React.MouseEvent) => {
    if (event.shiftKey && anchor.current) return store.select(between(order.current, anchor.current, topic), true);
    store.select([topic], !store.selection?.includes(topic));
    anchor.current = topic;
  }, []);
  return (
    <div className="list" aria-busy={scanning && found.query !== query}>
      {hits.length > 0 && (
        <>
          <div className="list__label">Messages</div>
          {hits.map((hit) => (
            <a key={`${hit.topic}-${hit.message.id}`} className="hit" href={hit.topic ? `#/topic/${encodeURIComponent(hit.topic)}` : "#/root"}>
              <span className="hit__top">
                <span className="hit__chat">
                  <span className="hit__name">{hit.topic && state.topics[hit.topic]?.master ? "Master" : chat.displayName(state, hit.topic)}</span>
                </span>
                <span className="num muted">{relative(hit.message.ts)}</span>
              </span>
              <span className="hit__text">
                <TeamTags topic={hit.topic} className="line-tag" />
                {highlight(snippet(hit.message.text || hit.message.transcript || "", found.query), found.query)}
              </span>
            </a>
          ))}
        </>
      )}
      {titles && tree.master && (
        <TopicRow topic={tree.master} title="Master" pinned={false} selected={selected === tree.master.id} onConfirm={onConfirm} query={query} />
      )}
      {titles &&
        tree.sections.map((section) => {
          const hidden = folded(section);
          const limit = limitOf(section);
          return (
            <section key={section.id} className="group" aria-label={section.title} data-flip={`group:${section.id}`}>
              <ProjectHeader section={section} summary={summaryOf.get(section.id)} collapsed={hidden} pinned={s.pins.projects.includes(section.title)} onNewAgent={onNewAgent} />
              {!hidden &&
                rowsOf(section)
                  .slice(0, limit)
                  .map((r) => ({ ...r, key: chat.rowKey(r) }))
                  // One flat list: a row nested in a pair by its caption would be keyed by its index, remounting as it moves.
                  .flatMap(({ topic, depth, above, managedBy, elsewhere, key }) => [
                    shownRows.get(section.id)?.captions.has(key) && (
                      <p key={`checkout:${key}`} className="checkout-caption" role="heading" aria-level={3}>
                        <GitBranch size={11} aria-hidden /> {shownRows.get(section.id)!.captions.get(key)}
                      </p>
                    ),
                    <TopicRow
                      key={key}
                      above={above?.join("\n")}
                      topic={topic}
                      title={topic.title}
                      pinned={s.pins.chats.includes(topic.id)}
                      selected={selected === topic.id}
                      onConfirm={onConfirm}
                      query={query}
                      depth={depth}
                      managedBy={managedBy}
                      elsewhere={elsewhere}
                      // Its project's header marks the sandbox: a member from another project keeps its own.
                      inProject={!elsewhere}
                      onPick={pick}
                      {...teamProps(shownRows.get(section.id)?.teams.get(topic.id), !filtering)}
                    />,
                  ])}
              {/* Here, where it was asked: the project's page is a click on its name. */}
              {!hidden && rowsOf(section).length > limit && (
                <button type="button" className="see-all" onClick={() => store.expandProject(section.title, true)}>
                  <Layers size={15} aria-hidden /> See all {new Set(section.topics.map((t) => t.id)).size} agents
                </button>
              )}
              {!hidden && !searching && expanded(section) && s.projectLimit > 0 && rowsOf(section).length > s.projectLimit && (
                <button type="button" className="see-all" onClick={() => store.expandProject(section.title, false)}>
                  <ChevronUp size={15} aria-hidden /> Show fewer
                </button>
              )}
            </section>
          );
        })}
      {titles && !searching && exitedCount > 0 && (
        <button type="button" className="exited-toggle" onClick={() => store.setShowExited(!s.showExited)}>
          {s.showExited ? <EyeOff size={15} aria-hidden /> : <Eye size={15} aria-hidden />}
          {s.showExited ? "Hide exited agents" : `Show ${exitedCount} exited agent${exitedCount === 1 ? "" : "s"}`}
        </button>
      )}
      {exited.length > 0 && (
        <>
          <div className="list__label">Exited</div>
          {exited.map((e) => (
            <HistoryRow key={e.id} entry={e} onResume={onResume} onConfirm={onConfirm} query={query} />
          ))}
        </>
      )}
      {searchingHistory && <SkeletonRows count={2} label="Searching history" />}
      {searching && !searchingHistory && !hits.length && !exited.length && !tree.master && !tree.sections.length && <Empty title="No matches">Nothing matches "{query}".</Empty>}
      {empty &&
        (!state.epoch && s.link.kind !== "online" ? (
          <SkeletonRows count={5} />
        ) : (
          <Empty
            title="No agents yet"
            action={
              <Button variant="primary" icon={<Plus size={16} />} onClick={() => onNewAgent()}>
                New agent
              </Button>
            }
          >
            Start one, or resume one from History.
          </Empty>
        ))}
    </div>
  );
}

/**
 * The projects view: every project as a row with its agents by state, or,
 * entered, one project's agents as the tree lists them, live first, then
 * exited, with a way back. A search filters the projects by name, or the
 * entered project's agents by title.
 */
function ProjectsList({ query, entered, onEnter, onNewAgent, onResume, onConfirm }: { query: string; entered?: string; onEnter: (project?: string) => void; onNewAgent: (p?: string) => void; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void }) {
  const s = useVersion();
  const { all, summaries } = useSummaries();
  const route = s.route;
  const selected = route.kind === "topic" ? route.topic : undefined;
  const summary = entered ? summaries.find((p) => p.name === entered) : undefined;
  const pick = useCallback((topic: string, event: React.MouseEvent) => {
    if (event.shiftKey) return;
    store.select([topic], !store.selection?.includes(topic));
  }, []);
  if (!summary) {
    const shown = matchingProjects(summaries, query);
    const master = all.master;
    return (
      <div className="list" aria-label="Projects">
        {master && !query.trim() && <TopicRow topic={master} title="Master" pinned={false} selected={selected === master.id} onConfirm={onConfirm} query="" />}
        {shown.map((p) => (
          <ProjectRow key={p.section?.id ?? p.name} summary={p} pinned={s.pins.projects.includes(p.name)} onEnter={onEnter} onNewAgent={onNewAgent} />
        ))}
        {(query.trim() ? !shown.length : !master && shown.every((p) => !p.section?.topics.length && !p.exited && p.name === CHATS)) &&
          (query.trim() ? (
            <Empty title="No matches">No project matches "{query}".</Empty>
          ) : (
            <Empty
              title="No agents yet"
              action={
                <Button variant="primary" icon={<Plus size={16} />} onClick={() => onNewAgent()}>
                  New agent
                </Button>
              }
            >
              Start one, or resume one from History.
            </Empty>
          ))}
      </div>
    );
  }
  const q = query.trim().toLowerCase();
  const matches = (title: string) => !q || title.toLowerCase().includes(q);
  const rows = chat.keepRows(summary.section?.rows ?? [], (t) => matches(t.title));
  const filtering = !!q;
  const live = foldTeams(chat.keepRows(rows, (t) => t.state !== "exited"), filtering ? [] : s.foldedTeams);
  const exited = foldTeams(chat.keepRows(rows, (t) => t.state === "exited"), filtering ? [] : s.foldedTeams);
  // Exited conversations of this project without a chat here, ready to resume.
  const resumable = (s.history ?? []).filter((e) => e.exited && entryProject(e) === summary.name && !(e.topic && s.state.topics[e.topic]) && matches(e.title)).map((e) => shownEntry(e, s.resuming, s.state.topics));
  const row =
    (teams: typeof live.teams) =>
    ({ topic, depth, above, managedBy, elsewhere }: chat.TreeRow) => (
      <TopicRow
        key={chat.rowKey({ topic, depth, above })}
        above={above?.join("\n")}
        topic={topic}
        title={topic.title}
        pinned={s.pins.chats.includes(topic.id)}
        selected={selected === topic.id}
        onConfirm={onConfirm}
        query={query}
        depth={depth}
        managedBy={managedBy}
        elsewhere={elsewhere}
        inProject={!elsewhere}
        onPick={pick}
        {...teamProps(teams.get(topic.id), !filtering)}
      />
    );
  const pinned = s.pins.projects.includes(summary.name);
  return (
    <section className="list project-agents" aria-label={summary.name}>
      <div className="project project--entered">
        <button type="button" className="icon-button project__back" onClick={() => onEnter(undefined)} aria-label="Back to projects" title="Back to projects">
          <ChevronLeft size={16} aria-hidden />
        </button>
        <a className="project__toggle" href={`#/${routePath({ kind: "project", project: summary.name })}`} title="Open the project with all its agents">
          <ProjectBar project={summary.name} />
          <span className="project__name">{summary.name}</span>
          {pinned && <Pin size={11} className="project__pin" aria-label="Pinned" />}
          {/* Its rows leave the sandbox to this header, as the tree's project header does. */}
          {summary.section?.group?.sandbox && <SandboxMark sandbox={summary.section.group.sandbox} named={false} className="project__sandbox" />}
          <StateCounts summary={summary} className="project__counts" fit />
        </a>
        <ProjectLinks project={summary.name} />
        <NewHere project={summary.name} group={summary.section?.group} onNewAgent={onNewAgent} />
      </div>
      {live.rows.map(row(live.teams))}
      {exited.rows.length + resumable.length > 0 && <div className="list__label">Exited</div>}
      {exited.rows.map(row(exited.teams))}
      {resumable.map((e) => (
        <HistoryRow key={e.id} entry={e} onResume={onResume} onConfirm={onConfirm} query={query} />
      ))}
      {!rows.length && !resumable.length && (q ? <Empty title="No matches">No agent in {summary.name} matches "{query}".</Empty> : <Empty title="No agents here">Start one with New agent.</Empty>)}
    </section>
  );
}

function snippet(text: string, query: string): string {
  // Plain, as the chat list previews a message.
  const flat = text.replaceAll("**", "").replaceAll("`", "").replace(/^#+\s*/gm, "").replace(/\s+/g, " ");
  const at = flat.toLowerCase().indexOf(query.trim().toLowerCase());
  if (at < 40) return flat.slice(0, 140);
  return "…" + flat.slice(at - 30, at + 110);
}

/** What the owner can do with the agents chosen on the chat list. */
function SelectionBar({ chosen, onNewManager, onAddTo, onConfirm }: { chosen: readonly string[]; onNewManager: (members: string[]) => void; onAddTo: (members: string[]) => void; onConfirm: (c: Confirmation) => void }) {
  const state = useApp((s) => s.state);
  // Chats that went away are no longer chosen.
  const ids = chosen.filter((id) => state.topics[id]);
  const { members, managers } = inTeams(state, ids);
  return (
    <div className="selection-bar" role="toolbar" aria-label="Selected agents">
      <div className="selection-bar__head">
        <span className="selection-bar__count num" role="status">
          {ids.length ? `${ids.length} selected` : "Select agents"}
        </span>
        <Button variant="ghost" size="sm" onClick={() => store.endSelecting()}>
          Done
        </Button>
      </div>
      <div className="selection-bar__actions">
        <Button size="sm" icon={<UsersRound size={14} />} onClick={() => onNewManager(ids)}>
          New Manager
        </Button>
        <Button size="sm" icon={<UserRoundPlus size={14} />} disabled={!ids.length} onClick={() => onAddTo(ids)}>
          Add to Manager…
        </Button>
        {(members.length > 0 || managers.length > 0) && (
          <Button size="sm" icon={<UserRoundMinus size={14} />} onClick={() => removeFromManager(ids, onConfirm)}>
            Remove from Manager
          </Button>
        )}
        {/* A chosen manager's team with it, wherever it runs. */}
        <Button size="sm" icon={<MailOpen size={14} />} disabled={!store.hasUnread({ chats: ids })} onClick={() => store.markReadAll({ chats: ids }) > 0 && store.endSelecting()}>
          Mark as Read
        </Button>
        <Button size="sm" variant="danger" icon={<Trash2 size={14} />} disabled={!ids.length} onClick={() => onConfirm(deleteChosen(ids))}>
          Delete
        </Button>
      </div>
    </div>
  );
}

/** One of the screens beside the chats, named as well as drawn. */
/**
 * What needs the owner and what is at work, in the header where a title would be: display only, never a filter,
 * and nothing when all are none. Narrow, the states that need the owner stay; the others go first, then the
 * words, leaving each state's mark and count, as on iOS.
 */
function StatusSummary() {
  const key = useApp((s) => {
    const n = { question: 0, approval: 0, running: 0 };
    for (const t of Object.values(s.view.topics)) if (t.state === "question" || t.state === "approval" || t.state === "running") n[t.state]++;
    const now = new Date();
    // Tasks are Advanced's.
    const late = s.simple ? 0 : s.tasks?.tasks.filter((t) => t.status !== "done" && t.status !== "canceled" && overdue(t, now)).length ?? 0;
    return `${n.question} ${n.approval} ${n.running} ${late}`;
  });
  const [question, approval, running, late] = key.split(" ").map(Number);
  const none = !question && !approval && !running && !late;
  const line = useRef<HTMLParagraphElement>(null);
  // 0: every count in words; 1: without the overdue tasks; 2: marks and counts; 3: marks of what needs the owner.
  const [level, setLevel] = useState(0);
  useLayoutEffect(() => setLevel(0), [key]);
  useLayoutEffect(() => {
    const el = line.current;
    if (el && level < 3 && el.scrollWidth > el.clientWidth + 1) setLevel(level + 1);
  });
  useEffect(() => {
    const el = line.current;
    if (!el) return;
    let width = el.clientWidth;
    const observer = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      setLevel(0);
    });
    observer.observe(el.parentElement ?? el);
    return () => observer.disconnect();
  }, [none]);
  if (none) return null;
  const words = level < 2;
  const spoken = [
    question > 0 && `${question} asking`,
    approval > 0 && `${approval} ${approval === 1 ? "approval" : "approvals"}`,
    running > 0 && `${running} running`,
    late > 0 && `${late} overdue`,
  ].filter(Boolean).join(", ");
  return (
    <p ref={line} className={cx("sidebar__summary", !words && "is-marks")} role="status" aria-label={spoken}>
      {question > 0 && <TintedStatus state="question">{words ? `${question} asking` : question}</TintedStatus>}
      {approval > 0 && <TintedStatus state="approval">{words ? `${approval} ${approval === 1 ? "approval" : "approvals"}` : approval}</TintedStatus>}
      {running > 0 && level < 3 && <TintedStatus state="running">{words ? `${running} running` : running}</TintedStatus>}
      {late > 0 && level === 0 && <span className="sidebar__late">{late} overdue</span>}
    </p>
  );
}

/** A screen in the sidebar, its key at the line's end, in the column every row's key takes. */
function NavItem({ label, icon, count, status, current, onClick, action }: { label: string; icon: React.ReactNode; count?: number; status?: UiStatus; current?: boolean; onClick: () => void; action: BindingId }) {
  const key = useHint(action);
  useShortcut(action, onClick);
  return (
    <button type="button" className="nav-item" data-action={action} data-key-badge={key} aria-label={status ? `${label}, ${status.text}` : label} aria-current={current ? "page" : undefined} onClick={onClick}>
      {icon}
      <span className="nav-item__label">{label}</span>
      {/* A plugin's figure in the count's place, in its tone; the count is then left out. */}
      {status ? <NavStatus status={status} className="nav-item__status" /> : !!count && <span className="nav-item__count num">{count}</span>}
    </button>
  );
}

/** A `nav` entry's status: a figure in its tone, after a dot of that tone when it asks or alarms. */
function NavStatus({ status, className }: { status: UiStatus; className: string }) {
  const tone = status.tone === "ask" || status.tone === "alarm" || status.tone === "ok" || status.tone === "muted" ? status.tone : undefined;
  return (
    <span className={cx(className, "num", tone && `is-${tone}`)} aria-hidden>
      {(tone === "ask" || tone === "alarm") && <span className="nav-status__dot" />}
      {status.text}
    </span>
  );
}

/** People shows for the admin, and for anyone a project is shared with or by. */
function usePeopleShown(): boolean {
  return useApp((s) => !!s.state.admin || !!s.state.shares?.received.length || !!s.state.shares?.given.length);
}

/**
 * The plugins' screens a phone's dock has no room for, at 44 px a button beside New
 * agent: the last in order of those but the home page, as many as must go; the list's
 * ⋯ menu holds them, and the app's own screens keep their places.
 */
function useDockExtra(personalHub: boolean, simple: boolean) {
  const nav = useSlot("nav");
  const people = usePeopleShown() && simple;
  const width = useApp(() => window.innerWidth);
  const count = 1 + nav.length + (simple ? (people ? 1 : 0) + 1 : (personalHub ? 1 : 0) + 2);
  const room = Math.max(3, Math.floor((width - 2 * 16 - 56 - 8 - 8 + 2) / 46));
  if (count <= room) return [];
  // The app's own screens and the home page keep their places; the plugins' others fill what is left, in order.
  const others = nav.filter((c) => !c.home);
  return others.slice(Math.max(0, others.length - (count - room)));
}

/** The chat list's floating dock on a phone, as on iOS: the other screens, and a new agent in its own circle. */
function Dock({ personalHub, openTasks, onNewAgent, simple }: { personalHub: boolean; openTasks: number; onNewAgent: () => void; simple: boolean }) {
  const nav = useSlot("nav").map((c) => ({ label: c.label, icon: navIcon(c, 20), count: c.status ? undefined : c.badge, status: c.status, onClick: () => runContribution(c) }));
  const extra = useDockExtra(personalHub, simple);
  const chats = { label: "Chats", icon: <MessagesSquare size={20} />, current: true, onClick: () => document.querySelector(".sidebar__list")?.scrollTo({ top: 0, behavior: "smooth" }) };
  const settings = { label: "Settings", icon: <Settings size={20} />, action: "settings" as const, onClick: () => store.show({ kind: "settings" }) };
  // Simple's dock has room for People; Advanced's is full, and its ⋯ menu holds People instead.
  const people = usePeopleShown() && simple ? [{ label: "Sharing", icon: <UsersRound size={20} />, onClick: () => store.show({ kind: "people" }) }] : [];
  // Simple mode: the chats and Settings, and New agent in its circle.
  const items: { label: string; icon: React.ReactNode; current?: boolean; count?: number; status?: UiStatus; onClick: () => void; action?: BindingId }[] = simple ? [chats, ...nav, ...people, settings] : [
    chats,
    ...nav,
    ...(personalHub
      ? [
          {
            label: "Tasks",
            icon: <ListChecks size={20} />,
            action: "tasks" as const,
            count: openTasks,
            onClick: () => {
              writeLocal("tasksCalendar", false);
              store.show({ kind: "tasks" });
            },
          },
        ]
      : []),
    { label: "Schedules", icon: <Clock size={20} />, action: "schedules" as const, onClick: () => store.show({ kind: "schedules" }) },
    settings,
  ];
  const crowded = extra.length > 0;
  const shown = crowded ? items.filter((item) => !extra.some((c) => c.label === item.label)) : items;
  return (
    <div className="dock">
      <nav className={cx("dock__bar", crowded && "is-crowded")} aria-label="Screens">
        {shown.map((item) => (
          <button key={item.label} type="button" className="dock__item" data-action={item.action} aria-label={item.status ? `${item.label}, ${item.status.text}` : item.label} aria-current={item.current ? "page" : undefined} onClick={item.onClick}>
            {item.icon}
            {item.status ? <NavStatus status={item.status} className="dock__status" /> : !!item.count && <span className="dock__count num" aria-hidden>{item.count}</span>}
          </button>
        ))}
      </nav>
      <button type="button" className="dock__action" aria-label="New agent" onClick={onNewAgent}>
        <SquarePen size={20} />
      </button>
    </div>
  );
}

export function Sidebar() {
  const personalHub = useApp((s) => s.state.personalHub);
  const link = useApp((s) => s.link);
  const route = useApp((s) => s.route);
  const openTasks = useApp((s) => s.tasks?.tasks.filter((t) => t.status !== "done" && t.status !== "canceled").length ?? 0);
  const schedules = useApp((s) => s.schedules?.schedules.length ?? 0);
  const narrow = useApp(() => window.innerWidth < 900);
  const phone = usePhone();
  const simple = useApp((s) => s.simple);
  const dockExtra = useDockExtra(!!personalHub, simple);
  const voiceOn = useApp((s) => s.state.transcription);
  const talkOn = useApp(voiceModeOn);
  const people = usePeopleShown();
  // Projects' colours: read once online, and again when a listed project has none yet.
  const colors = useBoardColors();
  const uncolored = useApp((s) => Object.values(s.state.groups).filter((g) => !colors.has(groupTitle(g))).length);
  useEffect(() => {
    if (link.kind === "online") store.readColors();
  }, [link.kind, uncolored]);
  const [query, setQueryText] = useState("");
  // Each search starts on titles; clearing it forgets a picked scope.
  const [scope, setScope] = useState<SearchScope>(INITIAL_SCOPE);
  const setQuery = (value: string) => {
    setQueryText(value);
    if (!value) setScope(INITIAL_SCOPE);
  };
  const [tab, setTabState] = useState<Tab>(() => readLocal("homeTab", "chats"));
  const [layout, setLayoutState] = useState<Layout>(() => readLocal("chatsLayout", "tree"));
  const [entered, setEnteredState] = useState<string | undefined>(() => readLocal<string | null>("chatsProject", null) ?? undefined);
  const projectsLayout = layout === "projects";
  const setLayout = (value: Layout) => {
    setLayoutState(value);
    writeLocal("chatsLayout", value);
  };
  const setEntered = (project?: string) => {
    setEnteredState(project);
    writeLocal("chatsProject", project ?? null);
    // A search of the projects filters the agents of none of them.
    setQuery("");
    list.current?.scrollTo({ top: 0 });
  };
  const [newAgent, setNewAgent] = useState<{ project?: string; members?: string[]; manager?: boolean } | null>(null);
  const [newSandbox, setNewSandbox] = useState(false);
  const [addingTo, setAddingTo] = useState<string[] | null>(null);
  const [pins, setPins] = useState(false);
  const selection = useApp((s) => s.selection);
  const [confirm, setConfirm] = useState<Confirmation>();
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  // Chats and projects that change places glide there, as on iOS.
  useFlip(list);
  // The list shows where the app is: the chat on screen unfolded and scrolled to, its project
  // entered in the projects layout; back home on a phone, the chat it came from in view.
  const shownTopic = route.kind === "topic" ? route.topic : undefined;
  const shownProject = route.kind === "project" ? route.project : undefined;
  /** The shown chat's project: "" for none, undefined while the chat is not known yet. */
  const placeOf = useApp((s) => {
    const topic = shownTopic ? s.state.topics[shownTopic] : undefined;
    if (!topic) return undefined;
    const group = topic.group ? s.state.groups[topic.group] : undefined;
    return group && !topic.master ? groupTitle(group) : "";
  });
  const lastShown = useRef<string>(undefined);
  useEffect(() => {
    if (shownTopic && placeOf === undefined) return;
    if (shownTopic) {
      lastShown.current = shownTopic;
      store.reveal(shownTopic);
    } else if (shownProject) store.revealProject(shownProject);
    const project = shownTopic ? placeOf : shownProject;
    if (!simple && layout === "projects" && project && project !== entered) setEntered(project);
    const chatId = shownTopic ?? (route.kind === "home" ? lastShown.current : undefined);
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        const box = list.current;
        // A phone's list is hidden while a chat is open.
        if (!box || !box.getClientRects().length) return;
        const target = shownProject
          ? box.querySelector(`.project[data-project="${CSS.escape(shownProject)}"]`)
          : chatId
            ? (box.querySelector(".row.is-selected") ?? box.querySelector(`.row[data-flip="${CSS.escape(chatId)}"], .row[data-flip$="/${CSS.escape(chatId)}"]`))
            : null;
        if (!target) return;
        const outer = box.getBoundingClientRect();
        const inner = target.getBoundingClientRect();
        if (inner.top < outer.top) box.scrollTop += inner.top - outer.top - 8;
        else if (inner.bottom > outer.bottom) box.scrollTop += inner.bottom - outer.bottom + 8;
      });
    });
    return () => cancelAnimationFrame(frame);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shownTopic, shownProject, placeOf, layout, tab, route.kind, simple]);
  const more = useMenu();
  const online = link.kind === "online";
  useEffect(() => {
    // Project headers show task and schedule buttons when a project has any.
    if (!online) return;
    if (!store.schedules && !store.schedulesLoading) store.refreshSchedules();
    if (!store.tasks && !store.tasksLoading && personalHub) store.refreshTasks();
  }, [online, personalHub]);
  const setTab = (value: Tab) => {
    setTabState(value);
    writeLocal("homeTab", value);
    // Agents are chosen on the chat list only.
    if (value !== "chats") store.endSelecting();
  };
  const selecting = !!selection && tab === "chats";
  useEffect(() => {
    if (!selecting) return;
    const key = (event: KeyboardEvent) => {
      // Escape closes an open dialog or menu first, and clears a search before that.
      if (event.key !== "Escape" || event.defaultPrevented || document.querySelector("dialog[open], .menu-layer")) return;
      store.endSelecting();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [selecting]);
  useShortcut("searchChats", () => {
    revealList();
    // A narrow window draws the list as it comes back.
    requestAnimationFrame(() => {
      search.current?.focus();
      search.current?.select();
    });
  });
  // The tabs, the layouts, and the header's buttons: each key does what its control does, the list shown.
  const showTab = (value: Tab) => {
    if (simple) return false;
    revealList();
    setTab(value);
  };
  useShortcut("chats", () => showTab("chats"));
  useShortcut("history", () => showTab("history"));
  const showLayout = (value: Layout) => {
    if (simple) return false;
    revealList();
    setTab("chats");
    setLayout(value);
  };
  useShortcut("tree", () => showLayout("tree"));
  useShortcut("projects", () => showLayout("projects"));
  useShortcut("newAgent", () => setNewAgent({}));
  useShortcut(
    "selectAgents",
    () => {
      if (selecting) return store.endSelecting();
      revealList();
      setTab("chats");
      store.startSelecting();
    },
    !simple,
  );
  useShortcut("talkToMaster", () => store.startVoiceMode(store.masterTopic), talkOn && !simple);
  useShortcut("command", () => store.enterCommand(), !!voiceOn);
  const nav = useSlot("nav");
  const home = useHome();
  const searchHint = useHint("searchChats");
  const showExited = useApp((s) => s.showExited);
  // Pulled down, the chat list reconnects at once and the history rereads, as on iOS.
  const pull = usePullToRefresh(() => (tab === "history" ? store.refreshHistory() : store.reconnectNow()), { scroller: list });
  const onResume = (entry: HistoryEntry) => setConfirm(resumeConfirmation(entry));
  return (
    <nav className="sidebar" aria-label="Chats">
      <header className="sidebar__head">
        {/* No title shows: the counts take its place; the name stays for screen readers. */}
        <h1 className="visually-hidden">Vendetta</h1>
        <span className={cx("link-dot", `link-${link.kind}`)} title={link.kind === "online" ? "Connected" : link.kind === "refused" ? link.message : "Not connected"} role="img" aria-label={link.kind === "online" ? "Connected" : "Not connected"} />
        <StatusSummary />
        <div className="sidebar__actions">
          {!selecting && <MarkAllRead />}
          {/* The open line to the Master: in the corner, so the nav and the dock keep their places. */}
          {voiceOn && (
            <Hinted action="command">
              <Button variant="ghost" label="Command" icon={<Headset size={16} />} onClick={() => store.enterCommand()} />
            </Hinted>
          )}
          {talkOn && !simple && (
            <Hinted action="talkToMaster">
              <Button variant="ghost" label="Talk to Master" icon={<AudioLines size={16} />} onClick={() => store.startVoiceMode(store.masterTopic)} />
            </Hinted>
          )}
          {/* On a phone the dock starts agents and the menu selects them, as on iOS. */}
          {!phone && (
            <Hinted action="newAgent">
              <Button variant="ghost" label="New agent" icon={<SquarePen size={16} />} onClick={() => setNewAgent({})} />
            </Hinted>
          )}
          {(!phone || selecting) && !simple && (
            <Hinted action="selectAgents">
            <Button
              variant="ghost"
              label={selecting ? "Stop selecting" : "Select agents"}
              icon={<SquareCheck size={16} />}
              pressed={selecting}
              onClick={() => {
                if (selecting) return store.endSelecting();
                setTab("chats");
                store.startSelecting();
              }}
            />
            </Hinted>
          )}
          <Hinted action="settings">
            <Button variant="ghost" label="More" icon={<MoreHorizontal size={16} />} onClick={more.fromButton} />
          </Hinted>
        </div>
        {more.at && (
          <Menu
            at={more.at}
            onClose={more.close}
            items={[
              ...(phone && !selecting && !simple
                ? [
                    {
                      label: "Select agents",
                      icon: <SquareCheck size={15} />,
                      onSelect: () => {
                        setTab("chats");
                        store.startSelecting();
                      },
                    },
                  ]
                : []),
              // A phone has no sidebar nav: Calendar is in this menu, as on iOS.
              ...(phone && personalHub && !simple
                ? [
                    {
                      label: "Calendar",
                      icon: <CalendarDays size={15} />,
                      onSelect: () => {
                        writeLocal("tasksCalendar", true);
                        store.show({ kind: "tasks" });
                      },
                    },
                  ]
                : []),
              // The plugins' screens the dock has no room for.
              ...(phone ? dockExtra.map((c) => ({ label: c.label, icon: navIcon(c, 15), onSelect: () => runContribution(c) })) : []),
              // Simple mode: a new project and Settings; ended chats always show, greyed, and there are no pins.
              ...(simple
                ? []
                : [
                    { label: "Show exited agents", icon: <Eye size={15} />, checked: showExited, onSelect: () => store.setShowExited(!showExited) },
                    { label: "Edit pins", icon: <Pin size={15} />, onSelect: () => setPins(true) },
                  ]),
              { label: "New project", icon: <Plus size={15} />, onSelect: () => setNewSandbox(true) },
              separator,
              ...(phone && !simple && people ? [{ label: "Sharing", icon: <UsersRound size={15} />, onSelect: () => store.show({ kind: "people" }) }] : []),
              { label: "Settings", icon: <Settings size={15} />, onSelect: () => store.show({ kind: "settings" }) },
            ]}
          />
        )}
      </header>
      {(!simple || nav.length > 0 || people) && (
      <div className="sidebar__nav">
        {nav.map((c) => (
          <NavItem key={`${c.plugin}/${c.id}`} label={c.label} action={c === home ? "overview" : navId(c.plugin, c.id)} icon={navIcon(c, 15)} count={c.badge} status={c.status} current={navCurrent(c, route, home, narrow)} onClick={() => runContribution(c)} />
        ))}
        {people && <NavItem label="Sharing" action="sharing" icon={<UsersRound size={15} />} current={route.kind === "people"} onClick={() => store.show({ kind: "people" })} />}
        {!simple && personalHub && (
          <NavItem
            label="Tasks"
            action="tasks"
            icon={<ListChecks size={15} />}
            count={openTasks}
            current={route.kind === "tasks" && !route.project}
            onClick={() => {
              writeLocal("tasksCalendar", false);
              store.show({ kind: "tasks" });
            }}
          />
        )}
        {!simple && personalHub && (
          <NavItem
            label="Calendar"
            action="calendar"
            icon={<CalendarDays size={15} />}
            onClick={() => {
              writeLocal("tasksCalendar", true);
              store.show({ kind: "tasks" });
            }}
          />
        )}
        {!simple && <NavItem label="Schedules" action="schedules" icon={<Clock size={15} />} count={schedules} current={(route.kind === "schedules" || route.kind === "schedule") && !route.project} onClick={() => store.show({ kind: "schedules" })} />}
      </div>
      )}
      <div className="sidebar__search">
        <span className="search">
          <Search size={15} aria-hidden />
          <input
            ref={search}
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && query) {
                // The search clears first; selecting goes on.
                e.preventDefault();
                setQuery("");
              }
              // Enter opens the top result; Down moves into the results.
              const first = query.trim() ? list.current?.querySelector<HTMLElement>("a.hit, .row__link") : null;
              if (first && (e.key === "Enter" || e.key === "ArrowDown")) {
                e.preventDefault();
                if (e.key === "Enter") first.click();
                else first.focus();
              }
            }}
            placeholder={simple ? "Chats and projects" : tab !== "chats" ? "History" : projectsLayout ? (entered ? `Agents in ${entered}` : "Projects") : searchPrompt(scope)}
            aria-label={simple ? "Search chats" : tab !== "chats" ? "Search history" : projectsLayout ? (entered ? "Search agents in the project" : "Search projects") : "Search chats"}
          />
          {query ? (
            <button type="button" className="search__clear" onClick={() => setQuery("")} aria-label="Clear search">
              <X size={14} />
            </button>
          ) : (
            searchHint && <HintChip keys={searchHint} />
          )}
        </span>
        {tab === "chats" && !projectsLayout && query && !simple && (
          <Segmented
            size="sm"
            label="Search in"
            value={scope}
            onChange={setScope}
            options={SCOPES}
          />
        )}
        {!simple && (
        <div className="sidebar__views">
          <span className="hinted hinted--views">
          <Segmented
            label="View"
            value={tab}
            onChange={setTab}
            options={[
              { value: "chats", label: "Chats" },
              { value: "history", label: "History" },
            ]}
          />
          {/* The tabs' keys: the tabs themselves have no room for them. */}
          <ActionHint action="chats" className="key-hint--caption chats-hint" />
          <ActionHint action="history" className="key-hint--caption history-hint" />
          </span>
          {tab === "chats" && (
            <span className="hinted hinted--layout">
            <Segmented
              label="Layout"
              value={layout}
              onChange={setLayout}
              options={[
                { value: "tree", label: <ListTree size={15} aria-label="Tree" />, title: "Tree: every project's agents in one list" },
                { value: "projects", label: <Folders size={15} aria-label="Projects" />, title: "Projects: one row each, opening to its agents" },
              ]}
            />
            <ActionHint action="tree" className="key-hint--caption tree-hint" />
            <ActionHint action="projects" className="key-hint--caption projects-hint" />
            </span>
          )}
        </div>
        )}
      </div>
      <ConnectionBanner />
      <div className="sidebar__list" ref={list}>
        {pull.indicator}
        {simple ? (
          <SimpleList query={query} onNewAgent={(project) => setNewAgent({ project })} onConfirm={setConfirm} />
        ) : tab === "history" ? (
          <HistoryList query={query} onResume={onResume} onConfirm={setConfirm} />
        ) : layout === "projects" ? (
          <ProjectsList query={query} entered={entered} onEnter={setEntered} onNewAgent={(project) => setNewAgent({ project })} onResume={onResume} onConfirm={setConfirm} />
        ) : (
          <ChatsList query={query} scope={scope} onNewAgent={(project) => setNewAgent({ project })} onResume={onResume} onConfirm={setConfirm} />
        )}
        {/* Advanced ends its lists with a new project, as the menu and New agent offer it. */}
        {!simple && tab === "chats" && !query.trim() && !entered && !selecting && (
          <button type="button" className="see-all list-end" onClick={() => setNewSandbox(true)}>
            <Plus size={15} aria-hidden /> New project
          </button>
        )}
      </div>
      {phone && !selecting && <Dock personalHub={!!personalHub} openTasks={openTasks} onNewAgent={() => setNewAgent({})} simple={simple} />}
      {selecting && <SelectionBar chosen={selection} onNewManager={(members) => setNewAgent({ members, manager: true })} onAddTo={setAddingTo} onConfirm={setConfirm} />}
      {/* A manager of chosen chats keeps its dialog, with its team; every other new chat is the new chat screen. */}
      {newAgent &&
        (newAgent.members?.length || newAgent.manager ? (
          <NewAgentDialog project={newAgent.project} members={newAgent.members} manager={newAgent.manager} onClose={() => setNewAgent(null)} />
        ) : (
          <NewChat project={newAgent.project} onClose={() => setNewAgent(null)} />
        ))}
      {newSandbox && <SandboxDialog onClose={() => setNewSandbox(false)} />}
      {addingTo && <AddToManagerDialog members={addingTo} onClose={() => setAddingTo(null)} />}
      {pins && <PinsDialog onClose={() => setPins(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </nav>
  );
}

export { Trash2 };

/** The chosen chats, deleted once confirmed in one dialog; choosing ends then. */
function deleteChosen(ids: string[]): Confirmation {
  const asked = deleteConfirmation(ids.map(chatTarget));
  return {
    ...asked,
    onConfirm: (value) => {
      store.endSelecting();
      return asked.onConfirm(value);
    },
  };
}
