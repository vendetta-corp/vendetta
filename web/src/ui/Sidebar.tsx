// The chat list: what needs the owner, what is ready to review, what is at work, or every project with its chats;
// history and search in its place. Its header, rows and phone tab bar are ListHead, TopicRow, HistoryRow, ProjectHeader and TabBar.
import { ChevronRight, Layers, MailOpen, Plus, Search, Trash2, UserRoundMinus, UserRoundPlus, UsersRound, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import * as chat from "../kit/chatState";
import type { SectionKind } from "../kit/lists";
import type { Topic } from "../kit/models";
import { homeTree, projectSummaries } from "../kit/projects";
import { type MessageResults, type SearchScope, INITIAL_SCOPE, NO_MESSAGES, SCOPES, findsMessages, findsTitles, searchMessages, searchPrompt, searchable } from "../kit/search";
import { groupTitle } from "../kit/sharing";
import { type HistoryEntry, historyMatches, shownEntry, unmutedFirst } from "../kit/support";
import { between, foldTeams, inTeams } from "../kit/teams";
import { relative } from "../kit/time";
import { routePath, store, useApp, useVersion, voiceModeOn } from "../model/store";
import { AddToManagerDialog } from "./AddToManagerDialog";
import { ConnectionBanner } from "./Bars";
import { ServerLine } from "./Servers";
import { Button, type Confirmation, ConfirmDialog, Empty, Segmented, SkeletonRows, cx, useBoardColors } from "./common";
import { chatTarget, deleteConfirmation, removeFromManager, resumeConfirmation } from "./chatActions";
import { useFlip } from "./flip";
import { HistoryList, HistoryRow } from "./HistoryRow";
import { LogList } from "./LogList";
import { type ListBy, ListHead } from "./ListHead";
import { NewAgentDialog } from "./NewAgentDialog";
import { NewChat } from "./NewChat";
import { PinsDialog } from "./PinsDialog";
import { ProjectHeader } from "./ProjectHeader";
import { WaitingCards, useWaitingCards } from "./SecretCard";
import { ScreenKeys, useScreens } from "./screens";
import { arrangeProjects, flatTopics, useSections } from "./sections";
import { listsChats, revealList, useShortcut } from "./shortcuts";
import { TabBar } from "./TabBar";
import { TopicRow, highlight, siblingsOf, teamProps } from "./TopicRow";
import { usePullToRefresh } from "./touch";
import { covered, useNarrow, usePhone } from "./viewport";

type Tab = "chats" | "history";
/** History's two lists: the agents to resume, and every chat to read. */
type HistoryOf = "agents" | "log";
const HISTORY_OF: { value: HistoryOf; label: string }[] = [
  { value: "agents", label: "Agents" },
  { value: "log", label: "All chats" },
];

const NO_HISTORY: readonly HistoryEntry[] = [];

/** Every project's agents counted by state, exited chats and history's exited conversations included. */
function useSummaries() {
  const state = useApp((s) => s.view);
  const history = useApp((s) => s.history) ?? NO_HISTORY;
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    // Exited conversations come from history: the counts wait for it.
    if (online && !store.history && !store.historyLoading) store.refreshHistory();
  }, [online]);
  const files = useApp((s) => s.projectFiles);
  // Every project home lists, in this order, each chat once under its manager when shown.
  const all = homeTree(state);
  const { topics } = state;
  const summaries = useMemo(() => projectSummaries({ topics }, all, history, files), [topics, all, history, files]);
  return { summaries, history, files };
}

function ChatsList({ by, query, scope, onNewAgent, onResume, onConfirm }: { by: ListBy; query: string; scope: SearchScope; onNewAgent: (p?: string) => void; onResume: (e: HistoryEntry) => void; onConfirm: (c: Confirmation) => void }) {
  const s = useVersion();
  const narrow = useNarrow();
  const own = useWaitingCards();
  const state = s.view;
  const { summaries: allSummaries, history, files } = useSummaries();
  const route = s.route;
  const selected = route.kind === "topic" ? route.topic : undefined;
  const searching = searchable(query);
  const titles = !searching || findsTitles(scope);
  // All agents (live and exited) stay in one unified list; status dot distinguishes them.
  const rawTree = chat.tree(state, titles ? query : "", true, { once: true, dropEmpty: searching && titles });
  // What the list shows of the chats: the same object while they are, whatever their agents say.
  const { topics } = state;
  // By project: the kit's order, Needs you first in each project, snoozed and settled chats in folded sections after them.
  const projectSections = useSections("project");
  const { tree, away } = useMemo(() => (searching ? { tree: rawTree, away: [] } : arrangeProjects({ topics }, rawTree, projectSections)), [searching, topics, rawTree, projectSections]);
  // A project's header counts the chats it lists: snoozed and settled ones are in their own sections.
  const summaries = useMemo(() => (searching ? allSummaries : projectSummaries({ topics }, tree, history, files)), [searching, allSummaries, topics, tree, history, files]);
  // By its section: two projects may share a name, as on two workers.
  const summaryOf = useMemo(() => new Map(summaries.map((p) => [p.section?.id ?? p.name, p])), [summaries]);
  // Titles filter as the owner types; messages wait for a pause, and a newer query cancels them.
  const [found, setFound] = useState<MessageResults>(NO_MESSAGES);
  useEffect(() => searchMessages(() => store.view, query, scope, setFound), [query, scope]);
  const scanning = searching && findsMessages(scope);
  const hits = scanning ? found.hits : [];
  // Exited conversations without a chat, ready to resume; one whose chat is listed is found as its chat.
  const exited = searching
    ? unmutedFirst((s.history ?? []).filter((e) => e.exited && historyMatches(e, query) && !(e.topic && s.state.topics[e.topic])))
        .slice(0, 20)
        .map((e) => shownEntry(e, s.resuming, s.state.topics))
    : [];
  // Exited conversations come from history; until it has loaded, the search is not done.
  const searchingHistory = searching && !s.history && !s.historyError && s.isOnline;
  useEffect(() => {
    // Searching also finds exited conversations, such as a paused coach.
    if (searching && !s.history && s.isOnline) store.refreshHistory();
  }, [searching, s]);
  const empty = chat.noAgents(rawTree) && !query;
  // By state lists every chat once, in its band; a search lists matches under their projects.
  const grouped = by === "state" && !searching;
  const kitSections = useSections("state");
  const listed = useMemo(
    () =>
      grouped
        ? kitSections.sections
            .map((section) => ({ ...section, topics: flatTopics({ topics }, section) }))
            .filter((section) => section.topics.length > 0)
        : [],
    [grouped, kitSections, topics],
  );
  // By project's trailing Snoozed and Settled, flat as By state lists them.
  const awayListed = useMemo(
    () =>
      !grouped && !searching
        ? away
            .map((section) => ({ ...section, topics: flatTopics({ topics }, section) }))
            .filter((section) => section.topics.length > 0)
        : [],
    [grouped, searching, away, topics],
  );
  // As the owner last left it, else as the kit gives it; one the kit folds opens for the chat on screen.
  const folds = s.sectionFolds;
  const bandOpen = (band: { kind: SectionKind; folded: boolean; topics: Topic[] }) => !(folds[band.kind] ?? (band.folded && !band.topics.some((topic) => topic.id === selected)));
  // The project on screen takes the tree; with none on screen every project is a header (`store.projectFolded`).
  const follow = s.followProjects;
  const { ids: focusIds, key: focus } = store.projectFocus();
  const folded = (section: chat.TreeSection) => !query && store.projectFolded(section.id);
  // Folded teams show only their managers, but a search shows every match.
  const filtering = !!query.trim();
  // A project's chats beneath it, whatever checkout or worktree each runs in.
  const shownRows = useMemo(
    () => new Map(tree.sections.map((section) => [section.id, foldTeams(section.rows, filtering ? [] : s.foldsNow())])),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [tree, filtering, s.foldedTeams, s.dragging],
  );
  /** Each row's siblings, by its section, how many it lists, and its place: worked out once while the rows are the same. */
  const siblings = useMemo(() => new Map<string, string[] | undefined>(), [shownRows]);
  const siblingsAt = (section: string, visible: chat.TreeRow[], at: number) => {
    const key = `${visible.length} ${at} ${section}`;
    if (!siblings.has(key)) siblings.set(key, siblingsOf(visible, at));
    return siblings.get(key);
  };
  const rowsOf = (section: chat.TreeSection) => shownRows.get(section.id)?.rows ?? section.rows;
  const limitOf = (section: chat.TreeSection) => {
    if (searching || s.projectLimit <= 0) return rowsOf(section).length;
    // Following the screen, its project lists every agent: the others are folded.
    if (follow && focusIds.has(section.id)) return rowsOf(section).length;
    // The chat on screen is always listed, past the limit too.
    return Math.max(s.projectLimit, rowsOf(section).findIndex((row) => row.topic.id === selected) + 1);
  };
  /** The agents' rows as listed, for choosing a range of them. */
  const order = useRef<string[]>([]);
  order.current = grouped
    ? listed.flatMap((b) => (bandOpen(b) ? b.topics.map((topic) => topic.id) : []))
    : titles ? [...tree.sections.flatMap((section) => (folded(section) ? [] : rowsOf(section).slice(0, limitOf(section)).map((row) => row.topic.id))), ...awayListed.flatMap((b) => (bandOpen(b) ? b.topics.map((topic) => topic.id) : []))] : [];
  // The next and previous chat keys go by the rows as they are here.
  const master = titles ? tree.master?.id : undefined;
  useLayoutEffect(() => listsChats(master ? [master, ...order.current] : order.current));
  const anchor = useRef<string>(undefined);
  const pick = useCallback((topic: string, event: React.MouseEvent) => {
    if (event.shiftKey && anchor.current) return store.select(between(order.current, anchor.current, topic), true);
    store.select([topic], !store.selection?.includes(topic));
    anchor.current = topic;
  }, []);
  const band = (sect: (typeof listed)[number]) => {
    const { kind, title, topics } = sect;
    const open = bandOpen(sect);
    return (
      <section key={sect.id} className="band" aria-label={title} data-band={kind}>
        <h3 className="band__title">
          <button type="button" className="band__head" aria-expanded={open} onClick={() => store.foldSection(kind, open)}>
            {title}
            <span className="band__count num">{topics.length}</span>
            <ChevronRight size={13} className={cx("band__chevron", open && "is-open")} aria-hidden />
          </button>
        </h3>
        {open && topics.map((topic) => <TopicRow key={topic.id} topic={topic} title={topic.title} selected={selected === topic.id} onConfirm={onConfirm} query={query} onPick={pick} />)}
      </section>
    );
  };
  return (
    <div className="list" aria-busy={scanning && found.query !== query}>
      {hits.length > 0 && (
        <>
          <div className="list__label">Messages</div>
          {hits.map((hit) => (
            <a key={`${hit.topic}-${hit.message.id}`} className="hit" href={hit.topic ? `#/topic/${encodeURIComponent(hit.topic)}` : `#/notices/${encodeURIComponent(hit.message.id)}`}>
              <span className="hit__top">
                <span className="hit__name">{hit.topic && state.topics[hit.topic]?.master ? "Master" : chat.displayName(state, hit.topic)}</span>
                <span className="hit__time num">{relative(hit.message.ts)}</span>
              </span>
              <span className="hit__text">{highlight(hit.snippet, found.query)}</span>
            </a>
          ))}
        </>
      )}
      {/* A narrow window has no Home beside the list: what waits in no chat is answered here. */}
      {narrow && !searching && own.length > 0 && (
        <section className="list__cards" aria-label="Your computers">
          <WaitingCards cards={own} />
        </section>
      )}
      {titles && tree.master && (
        <TopicRow topic={tree.master} title="Master" selected={selected === tree.master.id} onConfirm={onConfirm} query={query} />
      )}
      {titles && grouped && listed.map(band)}
      {titles &&
        !grouped &&
        tree.sections.map((section) => {
          const hidden = folded(section);
          const limit = limitOf(section);
          return (
            <section key={section.id} className="group" aria-label={section.title} data-flip={`group:${section.id}`}>
              <ProjectHeader section={section} summary={summaryOf.get(section.id)} collapsed={hidden} focus={focus} pinned={s.state.pinned.projects.includes(section.title)} onNewAgent={onNewAgent} />
              {!hidden &&
                (() => {
                  const visible = rowsOf(section).slice(0, limit);
                  return visible
                    .map((r) => ({ ...r, key: chat.rowKey(r) }))
                    .map((r, at) => {
                      const { topic, depth, above, key } = r;
                      const siblings = !filtering ? siblingsAt(section.id, visible, at) : undefined;
                      return (
                        <TopicRow
                          key={key}
                          above={above?.join("\n")}
                          topic={topic}
                          title={topic.title}
                          selected={selected === topic.id}
                          onConfirm={onConfirm}
                          query={query}
                          heading={section.title}
                          depth={depth}
                          siblings={siblings}
                          onPick={pick}
                          {...teamProps(shownRows.get(section.id)?.teams.get(topic.id), !filtering)}
                        />
                      );
                    });
                })()}
              {/* Opens the project's page with all of its agents instead of expanding the sidebar in place. */}
              {!hidden && rowsOf(section).length > limit && (
                <a className="see-all" href={`#/${routePath({ kind: "project", project: section.title })}`}>
                  <Layers size={15} aria-hidden /> See all {new Set(section.topics.map((t) => t.id)).size} agents
                </a>
              )}
            </section>
          );
        })}
      {titles && !grouped && awayListed.map(band)}
      {exited.length > 0 && (
        <>
          <div className="list__label">Ended</div>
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
          New manager
        </Button>
        <Button size="sm" icon={<UserRoundPlus size={14} />} disabled={!ids.length} onClick={() => onAddTo(ids)}>
          Add to manager…
        </Button>
        {(members.length > 0 || managers.length > 0) && (
          <Button size="sm" icon={<UserRoundMinus size={14} />} onClick={() => removeFromManager(ids, onConfirm)}>
            Remove from manager
          </Button>
        )}
        {/* A chosen manager's team with it, wherever it runs. */}
        <Button size="sm" icon={<MailOpen size={14} />} disabled={!store.hasUnread({ chats: ids })} onClick={() => store.markReadAll({ chats: ids }) > 0 && store.endSelecting()}>
          Mark as read
        </Button>
        <Button size="sm" variant="danger" icon={<Trash2 size={14} />} disabled={!ids.length} onClick={() => onConfirm(deleteChosen(ids))}>
          Delete
        </Button>
      </div>
    </div>
  );
}

/** Distance in layout pixels from the top of `root` to `el`, ignoring WAAPI transforms. */
function offsetIn(el: HTMLElement, root: HTMLElement): number {
  let y = 0;
  let at: HTMLElement | null = el;
  while (at && at !== root && root.contains(at)) {
    y += at.offsetTop;
    at = at.offsetParent as HTMLElement | null;
  }
  return y;
}

export function Sidebar() {
  const personalHub = useApp((s) => s.state.personalHub);
  const link = useApp((s) => s.link);
  const route = useApp((s) => s.route);
  const phone = usePhone();
  const voiceOn = useApp((s) => s.state.transcription);
  const talkOn = useApp(voiceModeOn);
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
  const [tab, setTabState] = useState<Tab>("chats");
  const by = useApp((s) => s.listBy);
  const rowSize = useApp((s) => s.rowSize);
  const screens = useScreens();
  const [newAgent, setNewAgent] = useState<{ project?: string; members?: string[]; manager?: boolean } | null>(null);
  const [addingTo, setAddingTo] = useState<string[] | null>(null);
  const pins = useApp((s) => s.pinsOpen);
  const selection = useApp((s) => s.selection);
  const [confirm, setConfirm] = useState<Confirmation>();
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  // Chats and projects that change places glide there, as on iOS.
  useFlip(list);
  // The list shows where the app is: the chat on screen unfolded and scrolled to;
  // back home on a phone, the chat it came from in view.
  const shownTopic = route.kind === "topic" ? route.topic : undefined;
  const shownProject = route.kind === "project" ? route.project : undefined;
  const hasShownTopic = useApp((s) => !shownTopic || !!s.state.topics[shownTopic]);
  const lastShown = useRef<string>(undefined);
  const jumpSeq = useApp((s) => s.jumped?.seq ?? 0);
  const jumpedTopic = useApp((s) => s.jumped?.topic);
  const lastJump = useRef(0);
  const scrollJump = useRef(0);
  useEffect(() => {
    const newJump = jumpSeq !== lastJump.current && (!jumpedTopic || jumpedTopic === shownTopic);
    if (newJump) {
      lastJump.current = jumpSeq;
      scrollJump.current = jumpSeq;
      if (tab !== "chats") {
        setTab("chats");
        return;
      }
    }
    if (tab !== "chats") scrollJump.current = 0;
    const isJump = scrollJump.current === jumpSeq && jumpSeq !== 0 && (!jumpedTopic || jumpedTopic === shownTopic);
    if (!hasShownTopic) return;
    if (shownTopic) {
      lastShown.current = shownTopic;
      store.reveal(shownTopic);
    } else if (shownProject) store.revealProject(shownProject);
    const chatId = shownTopic ?? (route.kind === "home" ? lastShown.current : undefined);
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        if (isJump) scrollJump.current = 0;
        const box = list.current;
        // A phone's list is hidden while a chat is open.
        if (!box || !box.getClientRects().length) return;
        const target = shownProject
          ? box.querySelector<HTMLElement>(`.project[data-project="${CSS.escape(shownProject)}"]`)
          : chatId
            ? (box.querySelector<HTMLElement>(".row.is-selected") ?? box.querySelector<HTMLElement>(`.row[data-flip="${CSS.escape(chatId)}"], .row[data-flip$="/${CSS.escape(chatId)}"]`))
            : null;
        if (!target) return;
        if (isJump) {
          const header = target.closest("section.group")?.querySelector<HTMLElement>(".project");
          if (header) {
            let nextTop = offsetIn(header, box);
            const targetBottom = offsetIn(target, box) + target.offsetHeight;
            if (targetBottom - nextTop > box.clientHeight) nextTop = targetBottom - box.clientHeight + 8;
            box.scrollTop = Math.max(0, nextTop);
          } else {
            box.scrollTop = Math.max(0, offsetIn(target, box));
          }
          return;
        }
        const outer = box.getBoundingClientRect();
        const inner = target.getBoundingClientRect();
        if (inner.top < outer.top) box.scrollTop += inner.top - outer.top - 8;
        else if (inner.bottom > outer.bottom) box.scrollTop += inner.bottom - outer.bottom + 8;
      });
    });
    return () => cancelAnimationFrame(frame);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shownTopic, shownProject, hasShownTopic, tab, route.kind, jumpSeq, jumpedTopic]);
  const online = link.kind === "online";
  useEffect(() => {
    // Project headers show task and schedule buttons when a project has any.
    if (!online) return;
    if (!store.schedules && !store.schedulesLoading) store.refreshSchedules();
    if (!store.tasks && !store.tasksLoading && personalHub) store.refreshTasks();
  }, [online, personalHub]);
  const setTab = (value: Tab) => {
    setTabState(value);
    // Agents are chosen on the chat list only.
    if (value !== "chats") store.endSelecting();
  };
  const [historyOf, setHistoryOf] = useState<HistoryOf>("agents");
  const selecting = !!selection && tab === "chats";
  // The chat list's search is the switcher's, with a keyboard. History, agents being chosen, and a
  // phone's list, as on iOS, filter in place: a field under the header.
  const pops = tab === "chats" && !selecting && !phone;
  const [searchOpen, setSearchOpen] = useState(false);
  const field = tab === "history" || selecting || (phone && searchOpen);
  const listQuery = field ? query : "";
  const openField = () => {
    setSearchOpen(true);
    // A narrow window draws the list, and the header its field, as they come back.
    requestAnimationFrame(() => {
      search.current?.focus();
      search.current?.select();
    });
  };
  useEffect(() => {
    if (!selecting) return;
    const key = (event: KeyboardEvent) => {
      // Escape closes what covers the page first, and clears a search before that.
      if (event.key !== "Escape" || event.defaultPrevented || covered()) return;
      store.endSelecting();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [selecting]);
  const startSearch = () => {
    if (pops) return store.openSearch();
    revealList();
    openField();
  };
  useShortcut("searchChats", startSearch);
  // The tabs and the header's buttons: each key does what its control does, the list shown.
  const showTab = (value: Tab) => {
    revealList();
    setTab(value);
  };
  useShortcut("chats", () => {
    setTab("chats");
    store.showInbox();
  });
  useShortcut("history", () => showTab("history"));
  useShortcut("newAgent", () => setNewAgent({}));
  const startSelecting = () => {
    revealList();
    setTab("chats");
    store.startSelecting();
  };
  useShortcut("selectAgents", () => (selecting ? store.endSelecting() : startSelecting()));
  useShortcut("markAllRead", () => {
    if (!store.unreadChats()) return false;
    store.paletteArmed = "mark-all-read";
    store.openSearch(">mark all");
  });
  useShortcut("toggleListBy", () => {
    revealList();
    setTab("chats");
    store.toggleListBy();
  });
  useShortcut("talkToMaster", () => store.startVoiceMode(store.masterTopic), talkOn);
  useShortcut("command", () => store.enterCommand(), !!voiceOn);
  const unreadChats = useApp((s) => s.unreadChats());
  const noticesMark = useApp((s) => chat.notices(s.state).has_mark);
  const noticesCurrent = useApp((s) => s.route.kind === "notices");
  const markAll = () =>
    setConfirm({
      title: "Mark all as read?",
      message: unreadChats === 1 ? "Mark 1 chat as read." : `Mark ${unreadChats} chats as read.`,
      confirm: "Mark as read",
      onConfirm: () => void store.markAllRead(),
    });
  // Pulled down, the chat list reconnects at once and the history rereads, as on iOS.
  const pull = usePullToRefresh(() => (tab === "chats" ? store.reconnectNow() : historyOf === "log" ? store.log.refresh() : store.refreshHistory()), { scroller: list });
  const onResume = (entry: HistoryEntry) => setConfirm(resumeConfirmation(entry));
  return (
    <nav className={cx("sidebar", rowSize !== "regular" && `sidebar--rows-${rowSize}`)} aria-label="Chats">
      <ListHead
        history={tab === "history"}
        by={by}
        unread={unreadChats}
        noticesMark={noticesMark}
        noticesCurrent={noticesCurrent}
        onBy={(value) => store.setListBy(value)}
        onChats={() => setTab("chats")}
        onHistory={() => showTab("history")}
        onSelect={startSelecting}
        onMarkAll={markAll}
        onNotices={() => store.show({ kind: "notices" })}
        onSearch={startSearch}
        onNewAgent={() => setNewAgent({})}
      />
      <ServerLine />
      {field && (
        <div className="sidebar__search">
          <span className="search">
            <Search size={15} aria-hidden />
            <input
              ref={search}
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape" && (query || searchOpen)) {
                  // The search clears first, then its field goes; selecting goes on.
                  e.preventDefault();
                  if (query) setQuery("");
                  else setSearchOpen(false);
                }
                // Enter opens the top result; Down moves into the results.
                const first = query.trim() ? list.current?.querySelector<HTMLElement>("a.hit, .row__link") : null;
                if (first && (e.key === "Enter" || e.key === "ArrowDown")) {
                  e.preventDefault();
                  if (e.key === "Enter") first.click();
                  else first.focus();
                }
              }}
              placeholder={tab === "history" ? "Search history" : searchPrompt(scope)}
              aria-label={tab === "history" ? "Search history" : "Search chats"}
            />
            {(query || (searchOpen && tab === "chats")) && (
              <button
                type="button"
                className="search__clear"
                onClick={() => {
                  if (query) setQuery("");
                  else setSearchOpen(false);
                }}
                aria-label={query ? "Clear search" : "Close search"}
              >
                <X size={14} />
              </button>
            )}
          </span>
          {tab === "chats" && query && <Segmented size="sm" label="Search in" value={scope} onChange={setScope} options={SCOPES} />}
          {tab === "history" && <Segmented size="sm" label="Show" value={historyOf} onChange={setHistoryOf} options={HISTORY_OF} />}
        </div>
      )}
      <ConnectionBanner />
      <div className="sidebar__list" ref={list}>
        {pull.indicator}
        {tab === "history" && historyOf === "log" ? (
          <LogList query={listQuery} />
        ) : tab === "history" ? (
          <HistoryList query={listQuery} onResume={onResume} onConfirm={setConfirm} />
        ) : (
          <ChatsList by={by} query={listQuery} scope={scope} onNewAgent={(project) => setNewAgent({ project })} onResume={onResume} onConfirm={setConfirm} />
        )}
      </div>
      <ScreenKeys screens={screens} />
      {phone && !selecting && <TabBar screens={screens} onHistory={() => setTab("history")} onChats={() => setTab("chats")} />}
      {selecting && <SelectionBar chosen={selection} onNewManager={(members) => setNewAgent({ members, manager: true })} onAddTo={setAddingTo} onConfirm={setConfirm} />}
      {/* A manager of chosen chats keeps its dialog, with its team; every other new chat is the new chat screen. */}
      {newAgent &&
        (newAgent.members?.length || newAgent.manager ? (
          <NewAgentDialog project={newAgent.project} members={newAgent.members} manager={newAgent.manager} onClose={() => setNewAgent(null)} />
        ) : (
          <NewChat project={newAgent.project} onClose={() => setNewAgent(null)} />
        ))}
      {addingTo && <AddToManagerDialog members={addingTo} onClose={() => setAddingTo(null)} />}
      {pins && <PinsDialog onClose={() => store.editPins(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </nav>
  );
}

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
