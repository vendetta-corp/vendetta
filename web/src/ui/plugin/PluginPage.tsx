// A plugin's page, drawn with the app's own pieces from the keyed nodes the
// server sends (docs/dev/plugin-ui.md): layouts, elements, and agent cards,
// narrowed by this device's filter, kept current by patches. A node of a kind
// or route this client does not know is skipped with its subtree.
import { ArrowLeft, Check, ChevronDown, ChevronRight, ListFilter, MoreHorizontal } from "lucide-react";
import { createContext, memo, useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type AgentState } from "../../kit/models";
import { type OverviewAgent, taskDue, when } from "../../kit/overview";
import { type UiAsk, type UiFilter, type UiNode, type UiOn, type UiPage, type NodeAction, type Visible, askOf, childrenOf, settingSourceLabel, drawable, filterKey, keptTrees, keptUiFilter, knownOn, narrows, needsUpdate, nodeActions, pathNode, pickerOptions, previewOf, segmentOptions, showsAt, teamOf, treePath, treeWords, treesKey, visible, withTrees } from "../../kit/ui";
import { parseProviderNode } from "../../kit/providers";
import { readLocal, writeLocal } from "../../model/storage";
import { type UiTarget, pageKey, targetOf } from "../../model/slices/ui";
import { routePath, store, useApp } from "../../model/store";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, Menu, type MenuItem, ProjectBar, SkeletonRows, StateGlyph, Spinner, Switch, cx, useMenu } from "../common";
import { NewChat } from "../NewChat";
import { AgentCard, type CardAction } from "./AgentCard";
import { type Facet, FilterBar, FilterSheetBody, SearchField, facetsOf, narrowsMore } from "./filters";
import { UiIcon } from "./icons";
import { Age, Count, useFlip, useNow } from "./motion";
import { DiffFileNode, DiffHostProvider, type DiffHost, FileTreeNode, OpenFilesProvider, PageMarks, ThreadNode } from "./Diff";
import { UsagePart } from "./UsagePart";
import { PagePreview } from "./PagePreview";
import { AskDialog } from "./Ask";
import { MeterView, SparklineView, TableView } from "./Figures";
import { ForwardDialog, copyToClipboard } from "./Forward";
import { ProviderElement } from "./Provider";
import { uiBusyKey } from "../../model/slices/ui";

/** A card answered here comes back if the page still asks for its answers this long after. */
const RESTORE_MS = 8000;

const text = (v: unknown) => (typeof v === "string" ? v : "");
const TONE: Record<string, string> = { ask: "tone-ask-text", alarm: "tone-alarm-text", ok: "tone-live-text", accent: "ui-tone-accent", muted: "muted" };
export const toneClass = (tone: unknown) => (typeof tone === "string" ? TONE[tone] : undefined);
const LANE_STATES: ReadonlySet<string> = new Set(["question", "running", "idle", "exited"]);
/** How wide a page's content must be to show changes side by side. */
const SPLIT_WIDTH = 860;

/** What a page opened from a link is called until it arrives: the link's words. */
const opening = new Map<string, string>();
const openingAs = (plugin: string, on: UiOn | undefined, label: string) => {
  if (on && "page" in on && label) opening.set(`${plugin}/${on.page}`, label);
};

/** The page of the same plugin each page was opened from, for its way back: iOS has its navigation stack, the web draws one. */
const cameFrom = new Map<string, string>();
/** The page `page` was opened from, of the same plugin. */
export const cameFromPage = (plugin: string, page: string): string | undefined => cameFrom.get(`${plugin}/${page}`);

/** Opens a web link outside the app. */
const openUrl = (url: string) => void window.open(url, "_blank", "noopener,noreferrer");

/** A lane and the places of the cards it shows now, in order, its open trees' included. */
interface LaneCards {
  key: string;
  id: string;
  cards: string[];
}

interface PageContext {
  plugin: string;
  pageId: string;
  page: UiPage;
  narrow: boolean;
  vis: Visible;
  filter: UiFilter;
  setFilter: (f: UiFilter) => void;
  /** The `filter_bar`'s facets, for the header's sheet. */
  facets: Facet[];
  lanes: LaneCards[];
  answered: ReadonlyMap<string, number>;
  focused?: string;
  onFocus: (key: string) => void;
  /** The cards whose team trees are open, by node key. */
  trees: ReadonlySet<string>;
  onTree: (key: string) => void;
  onConfirm: (c: Confirmation) => void;
  onAnswered: (key: string) => void;
  /** Follows a node's `on`; `inPlace` opens a page in this one's place, as a picker's choice does. */
  follow: (on: UiOn, node: string, item?: number, choice?: number, inPlace?: boolean, fields?: Record<string, string>) => void;
  openFilters: () => void;
  search: React.RefObject<HTMLInputElement | null>;
}

const Page = createContext<PageContext | null>(null);
const usePage = () => useContext(Page)!;
/** Where a node is drawn, which some kinds draw differently in. */
const Place = createContext<{ lane?: string; rows?: "strip" | "list" | "notices" }>({});

/** Whether a node draws: a known kind and route, at this width, through the filter. */
function shown(c: PageContext, key: string): UiNode | undefined {
  const node = c.page.nodes[key];
  return drawable(node) && showsAt(node, c.narrow) && !c.vis.hidden.has(key) ? node : undefined;
}

/** A node's children that draw, without cards answered here. */
function shownChildren(c: PageContext, node: UiNode, field: "children" | "footer" | "trailing" = "children"): string[] {
  const answers = (k: string) => c.page.nodes[k]?.answers === true && c.answered.has(k);
  return childrenOf(c.page, node, field).filter((k) => shown(c, k) && !answers(k));
}

/** The first `lanes` drawn from the root, through layouts. */
function lanesOf(page: UiPage, narrow: boolean): string | undefined {
  const seen = new Set<string>();
  const walk = (key: string): string | undefined => {
    const node = page.nodes[key];
    if (seen.has(key) || !drawable(node) || !showsAt(node, narrow)) return undefined;
    seen.add(key);
    if (node.kind === "lanes") return key;
    if (node.kind === "agent" || node.kind === "lane") return undefined;
    for (const child of childrenOf(page, node)) {
      const found = walk(child);
      if (found) return found;
    }
    return undefined;
  };
  return walk(page.root);
}

/** The page's `filter_bar`, if it has one this client draws. */
function filterBarOf(page: UiPage): UiNode | undefined {
  return Object.values(page.nodes).find((n) => n.kind === "filter_bar" && drawable(n));
}

// MARK: The screen

/** A plugin page as a screen; `label` names it until it arrives (its contribution's). A `settings` page reads in Settings' column. */
export function PluginScreen({ plugin, page: pageId, narrow, label, settings = false }: { plugin: string; page: string; narrow: boolean; label: string; settings?: boolean }) {
  useEffect(() => {
    store.openUiPage(plugin, pageId);
    return () => store.closeUiPage(plugin, pageId);
  }, [plugin, pageId]);
  const held = useApp((s) => s.uiPages.get(pageKey(plugin, pageId)));
  const page = held?.data;
  label = opening.get(`${plugin}/${pageId}`) ?? label;
  // Each device keeps its own filter for each page.
  const storage = filterKey(plugin, pageId);
  const [filter, setFilter] = useState<UiFilter>(() => keptUiFilter(readLocal<unknown>(storage, null)));
  useEffect(() => writeLocal(storage, narrows(filter) ? filter : null), [storage, filter]);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [dialog, setDialog] = useState<AppDialog>();
  const [filtering, setFiltering] = useState(false);
  const [focused, setFocused] = useState<string>();
  // Each device keeps the trees open on each page.
  const treesStorage = treesKey(plugin, pageId);
  const [trees, setTrees] = useState<ReadonlySet<string>>(() => keptTrees(readLocal<unknown>(treesStorage, null)));
  useEffect(() => writeLocal(treesStorage, trees.size ? [...trees] : null), [treesStorage, trees]);
  const onTree = useCallback((key: string) => setTrees((open) => {
    const next = new Set(open);
    if (!next.delete(key)) next.add(key);
    return next;
  }), []);
  /** Cards answered here, collapsed until the page moves them on, by when. */
  const [answered, setAnswered] = useState<ReadonlyMap<string, number>>(new Map());
  const search = useRef<HTMLInputElement>(null);
  const root = useRef<HTMLElement>(null);
  const layer = useRef<HTMLDivElement>(null);

  // Side by side when the content is wide enough, whatever the window.
  const [split, setSplit] = useState(false);
  useLayoutEffect(() => {
    const el = root.current;
    if (!el) return;
    const measure = () => setSplit(el.clientWidth >= SPLIT_WIDTH);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const vis = useMemo<Visible>(() => (page ? visible(page, filter) : { hidden: new Set(), counts: {} }), [page, filter]);

  // An answered card stays collapsed while the page still asks for its answers, at most RESTORE_MS; then it comes back.
  useEffect(() => {
    if (!page || !answered.size) return;
    const prune = () => {
      const now = Date.now();
      setAnswered((held) => {
        const kept = new Map([...held].filter(([key, at]) => page.nodes[key]?.answers === true && now - at < RESTORE_MS));
        return kept.size === held.size ? held : kept;
      });
    };
    prune();
    const oldest = Math.min(...answered.values());
    const timer = setTimeout(prune, Math.max(0, oldest + RESTORE_MS - Date.now()) + 50);
    return () => clearTimeout(timer);
  }, [page, answered]);

  const onAnswered = useCallback((key: string) => setAnswered((held) => new Map(held).set(key, Date.now())), []);
  const onFocus = useCallback((key: string) => setFocused(key), []);
  const onConfirm = useCallback((c: Confirmation) => setConfirm(c), []);
  const follow = useCallback(
    (on: UiOn, node: string, item?: number, choice?: number, inPlace?: boolean, fields?: Record<string, string>) =>
      followOn(
        plugin,
        pageId,
        on,
        node,
        item,
        choice,
        {
          filter: (facets) => setFilter((f) => ({ ...f, facets: { ...f.facets, ...facets } })),
          dialog: setDialog,
        },
        inPlace, fields,
      ),
    [plugin, pageId],
  );

  const bar = page ? filterBarOf(page) : undefined;
  const facets = useMemo(() => facetsOf(bar?.facets), [bar]);
  const lanesKey = page ? lanesOf(page, narrow) : undefined;
  const base = { plugin, pageId, narrow, vis, filter, answered } as const;
  const lanes = useMemo<LaneCards[]>(() => {
    if (!page || !lanesKey) return [];
    const c = { ...base, page } as PageContext;
    const member = (k: string) => !!shown(c, k) && !answered.has(k);
    return shownChildren(c, page.nodes[lanesKey])
      .filter((k) => page.nodes[k].kind === "lane")
      .map((k) => ({ key: k, id: text(page.nodes[k].id) || k, cards: withTrees(page, shownChildren(c, page.nodes[k]).filter((card) => page.nodes[card].kind === "agent"), trees, member) }));
    // `base` is made of the values listed.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [page, lanesKey, narrow, vis, answered, trees]);

  const order = lanes.length ? `${narrow}|${lanes.map((l) => `${l.key}:${l.cards.join(",")}`).join("|")}` : "";
  useFlip(root, layer, order);

  // The keyboard: lanes and cards with the arrows, Enter to open, t for the terminal, / to search, and answers.
  const lanesRef = useRef(lanes);
  lanesRef.current = lanes;
  const focusedRef = useRef(focused);
  focusedRef.current = focused;
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable], dialog, .menu-layer") || document.querySelector("dialog[open]")) return;
      if (event.key === "/" && search.current) {
        event.preventDefault();
        search.current.focus();
        return;
      }
      if (event.key === "Escape") {
        if (filter.query) setFilter((f) => ({ ...f, query: "" }));
        return;
      }
      const all = lanesRef.current;
      if (!all.length) return;
      const at = focusedRef.current;
      const laneIndex = at ? all.findIndex((l) => l.cards.includes(at)) : -1;
      const cardIndex = laneIndex >= 0 ? all[laneIndex].cards.indexOf(at!) : -1;
      const focus = (key?: string) => key && setFocused(key);
      switch (event.key) {
        case "ArrowLeft":
        case "ArrowRight": {
          event.preventDefault();
          const step = event.key === "ArrowRight" ? 1 : -1;
          for (let i = (laneIndex < 0 ? (step > 0 ? -1 : all.length) : laneIndex) + step; i >= 0 && i < all.length; i += step) {
            if (all[i].cards.length) return focus(all[i].cards[Math.min(Math.max(0, cardIndex), all[i].cards.length - 1)]);
          }
          return;
        }
        case "ArrowDown":
        case "ArrowUp": {
          event.preventDefault();
          if (laneIndex < 0) return focus(all.find((l) => l.cards.length)?.cards[0]);
          const keys = all[laneIndex].cards;
          return focus(keys[Math.min(keys.length - 1, Math.max(0, cardIndex + (event.key === "ArrowDown" ? 1 : -1)))]);
        }
      }
      if (!at || laneIndex < 0) return;
      const card = root.current?.querySelector<HTMLElement>(`[data-card="${CSS.escape(at)}"]`);
      const node = pathNode(at);
      const agent = page?.nodes[node]?.agent as OverviewAgent | undefined;
      // Space opens or closes the card's team tree.
      if (event.key === " " && page && teamOf(page, page.nodes[node]).length) {
        event.preventDefault();
        onTree(node);
        return;
      }
      if (event.key === "Enter") {
        event.preventDefault();
        if (agent?.topic) store.show({ kind: "topic", topic: agent.topic });
        return;
      }
      // What a card takes is its own: the app's single keys (T for Tasks, the list's digits) go on only when it has none.
      if (event.key === "t") {
        const live = agent?.topic ? store.state.topics[agent.topic] : undefined;
        if (live && live.state !== "exited") {
          event.preventDefault();
          store.inspect(live.id);
        }
        return;
      }
      const answer = /^[1-3]$/.test(event.key) ? event.key : event.key === "a" ? "approve" : event.key === "d" ? "deny" : undefined;
      const button = answer ? card?.querySelector<HTMLButtonElement>(`[data-answer="${answer}"]`) : null;
      if (button) {
        event.preventDefault();
        button.click();
      }
    };
    // Ahead of the app's own keys, which a key this screen took leaves alone.
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [page, filter.query, onTree]);

  const context = useMemo<PageContext | undefined>(
    () => (page ? { plugin, pageId, page, narrow, vis, filter, setFilter, facets, lanes, answered, focused, onFocus, trees, onTree, onConfirm, onAnswered, follow, openFilters: () => setFiltering(true), search } : undefined),
    [plugin, pageId, page, narrow, vis, filter, facets, lanes, answered, focused, onFocus, trees, onTree, onConfirm, onAnswered, follow],
  );

  let body: React.ReactNode;
  if (!held || held.status === "loading" || (held.status === "open" && !page)) {
    body = (
      <>
        <header className="dash-top">
          <h1>{label}</h1>
        </header>
        <div className="dash-loading" aria-busy="true">
          <SkeletonRows count={4} label={`Reading the ${label.toLowerCase()}`} />
        </div>
      </>
    );
  } else if (held.status === "gone" || !context) {
    body = <Empty title={`${label} is not available`}>Its plugin no longer offers it.</Empty>;
  } else if (needsUpdate(context.page)) {
    body = <Empty title="Update the app to see this page" />;
  } else {
    body = (
      <Page.Provider value={context}>
        <DiffHost split={split}>
          <Root />
        </DiffHost>
      </Page.Provider>
    );
  }
  return (
    <main ref={root} className={cx("screen dash", narrow && "is-phone", settings && "is-settings")} aria-label={page?.title || label}>
      {body}
      <div ref={layer} className="dash-ghosts" aria-hidden />
      <div className="dash-ghosts is-under" aria-hidden />
      {filtering && bar && (
        <Dialog title="Filter" onClose={() => setFiltering(false)} className="dash-filter-sheet">
          <FilterSheetBody facets={facets} filter={filter} onChange={setFilter} />
        </Dialog>
      )}
      <AppDialogs dialog={dialog} onClose={() => setDialog(undefined)} />
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}

/**
 * Follows a click's `on` from a page's node: a web link, the page's filter, the plugin's action (its `item` and `choice`),
 * or an app page, in this one's place with `inPlace`.
 */
function followOn(
  plugin: string,
  pageId: string,
  on: UiOn,
  node: string,
  item: number | undefined,
  choice: number | undefined,
  here: { filter: (facets: Record<string, string[]>) => void; dialog: (dialog: AppDialog) => void },
  inPlace = false,
  fields?: Record<string, string>,
) {
  if ("url" in on) return openUrl(on.url);
  if ("copy" in on) return void copyToClipboard(on.copy);
  if ("filter" in on) return here.filter(on.filter);
  if ("action" in on) return void store.uiAction(plugin, node, { page: pageId, item, choice, ...(fields ? { context: { fields } } : {}) });
  if ("page" in on && on.page !== pageId && !inPlace) cameFrom.set(`${plugin}/${on.page}`, pageId);
  const target = targetOf(plugin, on);
  if (target?.kind === "route") store.show(target.route, inPlace);
  else if (target?.kind === "terminal") store.inspect(target.topic);
  else if (target?.kind === "new_agent" || target?.kind === "forward") here.dialog(target);
}

/** An app dialog a page's node opens: New agent (its project and first message), or Send to agent. */
type AppDialog = Extract<UiTarget, { kind: "new_agent" | "forward" }>;

/** The dialog a page opened, if any. */
function AppDialogs({ dialog, onClose }: { dialog: AppDialog | undefined; onClose: () => void }) {
  if (dialog?.kind === "new_agent") return <NewChat project={dialog.project} draft={dialog.draft} onClose={onClose} />;
  if (dialog?.kind === "forward") return <ForwardDialog draft={dialog.draft} onClose={onClose} />;
  return null;
}

/**
 * A plugin page drawn inside another screen, as Connections draws each
 * connection's: its nodes alone, without the screen's header, filter, or
 * lanes. The caller opens and closes the page.
 */
export function PluginInline({ plugin, page: pageId, narrow }: { plugin: string; page: string; narrow: boolean }) {
  const page = useApp((s) => s.uiPages.get(pageKey(plugin, pageId))?.data);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [dialog, setDialog] = useState<AppDialog>();
  const search = useRef<HTMLInputElement>(null);
  const context = useMemo<PageContext | undefined>(() => {
    if (!page) return undefined;
    const filter = { facets: {}, query: "" };
    return {
      plugin,
      pageId,
      page,
      narrow,
      vis: visible(page, filter),
      filter,
      setFilter: () => {},
      facets: [],
      lanes: [],
      answered: new Map(),
      onFocus: () => {},
      trees: new Set(),
      onTree: () => {},
      onConfirm: setConfirm,
      onAnswered: () => {},
      follow: (on, node, item, choice, inPlace, fields) => followOn(plugin, pageId, on, node, item, choice, { filter: () => {}, dialog: setDialog }, inPlace, fields),
      openFilters: () => {},
      search,
    };
  }, [plugin, pageId, page, narrow]);
  if (!context || needsUpdate(context.page)) return null;
  return (
    <Page.Provider value={context}>
      <Node k={context.page.root} />
      <AppDialogs dialog={dialog} onClose={() => setDialog(undefined)} />
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </Page.Provider>
  );
}

/** Up to this many lines on a page, every hunk draws at once; past it, each as it nears the screen. */
const EAGER_LINES = 2000;

/** How many lines a page's hunks hold. */
const linesOn = (page: UiPage) => Object.values(page.nodes).reduce((n, node) => n + (node.kind === "diff_hunk" && Array.isArray(node.lines) ? node.lines.length : 0), 0);

/** What the diff elements need of the page, and the page's mark drafts and their tray. */
function DiffHost({ split, children }: { split: boolean; children: React.ReactNode }) {
  const c = usePage();
  const eager = useMemo(() => linesOn(c.page) <= EAGER_LINES, [c.page]);
  const host = useMemo<DiffHost>(
    () => ({
      plugin: c.plugin,
      pageId: c.pageId,
      page: c.page,
      split,
      eager,
      shows: (key) => shown(c, key),
      open: (key) => {
        const on = knownOn(c.page.nodes[key]?.on);
        if (on) c.follow(on, key);
      },
      act: async (key, item) => (await store.uiAction(c.plugin, key, { page: c.pageId, item })).kind === "done",
    }),
    [c, split, eager],
  );
  return (
    <DiffHostProvider value={host}>
      <OpenFilesProvider key={`${c.plugin}/${c.pageId}`}>
        <PageMarks plugin={c.plugin} pageId={c.pageId} page={c.page}>
          {children}
        </PageMarks>
      </OpenFilesProvider>
    </DiffHostProvider>
  );
}

/**
 * The root: a column stack's children straight in the screen, which lays them
 * out. A page without lanes scrolls as one, its file headers sticking to its top.
 */
function Root() {
  const c = usePage();
  const root = shown(c, c.page.root);
  const body = root?.kind === "stack" && root.axis !== "row" && !root.style ? <Children node={root} /> : <Node k={c.page.root} />;
  if (c.lanes.length || lanesOf(c.page, c.narrow)) return body;
  return <div className="ui-scroll">{body}</div>;
}

function Children({ node, field = "children" }: { node: UiNode; field?: "children" | "footer" | "trailing" }) {
  const c = usePage();
  return (
    <>
      {shownChildren(c, node, field).map((k) => (
        <Node key={k} k={k} />
      ))}
    </>
  );
}

// MARK: Nodes

function Node({ k }: { k: string }) {
  const c = usePage();
  const node = shown(c, k);
  if (!node) return null;
  switch (node.kind) {
    case "stack":
      return <StackNode node={node} />;
    case "lanes":
      return <LanesNode k={k} node={node} />;
    case "lane":
      return <LaneColumn k={k} node={node} />;
    case "list":
      return <ListNode node={node} />;
    case "grid": {
      // A grid whose cells all fail the filter draws nothing, as an empty list does.
      const cells = shownChildren(c, node);
      if (!cells.length) return null;
      // Tiles that show themselves are a gallery: cards, several across, two on a phone.
      if (cells.some((cell) => previewOf(mediaOf(c.page, c.page.nodes[cell])))) {
        return (
          <div className="ui-grid ui-gallery">
            <Children node={node} />
          </div>
        );
      }
      return (
        <div className="ui-grid" style={{ gridTemplateColumns: `repeat(auto-fill, minmax(min(100%, ${Number(node.min_width) || 30}ch), 1fr))` }}>
          <Children node={node} />
        </div>
      );
    }
    case "page_preview": {
      const preview = previewOf(node);
      return preview ? <PagePreview node={preview} label={text(node.label)} className="ui-shot" /> : null;
    }
    case "sections":
      return (
        <div className="ui-sections">
          <Children node={node} />
        </div>
      );
    case "section":
      return <SectionNode k={k} node={node} />;
    case "tabs":
      return <TabsNode node={node} />;
    case "tab":
      return <Children node={node} />;
    case "header":
      return <HeaderNode node={node} />;
    case "text":
      return <TextNode node={node} />;
    case "badge":
      return <span className={cx("ui-badge num", toneClass(node.tone))}>{node.count !== undefined ? String(node.count) : text(node.text)}</span>;
    case "button":
      return <ButtonNode k={k} node={node} />;
    case "row":
      return <RowNode k={k} node={node} />;
    case "notice":
      return <NoticeNode k={k} node={node} />;
    case "filter_bar":
      // Narrow, the header's Filter button opens it in a sheet.
      return c.narrow ? null : <FilterBar facets={c.facets} filter={c.filter} onChange={c.setFilter} />;
    case "empty":
      return <Empty title={text(node.title)}>{text(node.text) || undefined}</Empty>;
    case "agent":
      return <AgentNode k={k} node={node} />;
    case "usage":
      return <UsagePart />;
    case "segmented":
      return <SegmentedNode k={k} node={node} />;
    case "picker":
      return <PickerNode k={k} node={node} />;
    case "file_tree":
      return <FileTreeNode node={node} />;
    case "diff_file":
      return <DiffFileNode k={k} node={node} />;
    case "thread":
      // Drawn by its file, under its line; one elsewhere stands where it is.
      return <ThreadNode node={node} />;
    case "provider": {
      const provider = parseProviderNode(node);
      return provider ? <ProviderElement plugin={c.plugin} page={c.pageId} k={k} provider={provider} /> : null;
    }
    case "toggle_row":
      return <ToggleRow k={k} node={node} />;
    case "meter":
      return <MeterView node={node} />;
    case "sparkline":
      return <SparklineView node={node} />;
    case "table":
      return <TableView node={node} narrow={c.narrow} />;
    default:
      return null;
  }
}

function StackNode({ node }: { node: UiNode }) {
  if (node.style === "strip") {
    return (
      <section className="dash-strip" aria-label={text(node.title) || undefined}>
        <Place.Provider value={{ rows: "strip" }}>
          <Children node={node} />
        </Place.Provider>
      </section>
    );
  }
  return (
    <div className={cx("ui-stack", node.axis === "row" ? "is-row" : "is-column", node.style === "media" && "is-media")}>
      <ToggleRuns node={node} />
    </div>
  );
}

/** A row's `media`: the `page_preview` node it names, drawn atop its tile. */
function mediaOf(page: UiPage, node: UiNode | undefined): UiNode | undefined {
  const key = node?.kind === "row" && typeof node.media === "string" ? node.media : undefined;
  const media = key ? page.nodes[key] : undefined;
  return media?.kind === "page_preview" ? media : undefined;
}

/** A layout's children, each run of switches (`toggle_row`) together as one list of ruled rows. */
function ToggleRuns({ node }: { node: UiNode }) {
  const c = usePage();
  const runs: string[][] = [];
  for (const k of shownChildren(c, node)) {
    const toggle = c.page.nodes[k].kind === "toggle_row";
    const last = runs.at(-1);
    if (toggle && last && c.page.nodes[last[0]].kind === "toggle_row") last.push(k);
    else runs.push([k]);
  }
  return (
    <>
      {runs.map((run) =>
        c.page.nodes[run[0]].kind === "toggle_row" ? (
          <div key={run[0]} className="ui-toggles" role="list">
            {run.map((k) => (
              <Node key={k} k={k} />
            ))}
          </div>
        ) : (
          <Node key={run[0]} k={run[0]} />
        ),
      )}
    </>
  );
}

function TextNode({ node }: { node: UiNode }) {
  const style = text(node.style) || "body";
  const className = cx("ui-text", `is-${style}`, style === "mono" && "num", toneClass(node.tone));
  return style === "title" ? <h2 className={className}>{text(node.text)}</h2> : <p className={className}>{text(node.text)}</p>;
}

function TabsNode({ node }: { node: UiNode }) {
  const c = usePage();
  const tabs = shownChildren(c, node).filter((k) => c.page.nodes[k].kind === "tab");
  const [open, setOpen] = useState(0);
  const at = Math.min(open, Math.max(0, tabs.length - 1));
  if (!tabs.length) return null;
  return (
    <div className="ui-tabs">
      <div className="dash-tabs ui-tabs__bar" role="tablist" style={{ gridTemplateColumns: `repeat(${tabs.length}, minmax(0, 1fr))` }}>
        {tabs.map((k, i) => (
          <button key={k} type="button" role="tab" aria-selected={i === at} className={cx("dash-tab", i === at && "is-on")} onClick={() => setOpen(i)}>
            {text(c.page.nodes[k].title)}
          </button>
        ))}
      </div>
      <div role="tabpanel" aria-label={text(c.page.nodes[tabs[at]].title)}>
        <Node k={tabs[at]} />
      </div>
    </div>
  );
}

function HeaderNode({ node }: { node: UiNode }) {
  const c = usePage();
  const picked = narrowsMore(c.facets, c.filter);
  // Narrow, a page of lanes has no room for it; any other page shows it whole under the title, as iOS does.
  const subtitle = text(node.subtitle) && (!c.narrow || !Object.values(c.page.nodes).some((n) => n.kind === "lanes"));
  // Opened from another of the plugin's pages, without a way back of its own: one to that page (a phone has its own back).
  const from = cameFrom.get(`${c.plugin}/${c.pageId}`);
  const fromTitle = useApp((s) => (from ? s.uiPages.get(pageKey(c.plugin, from))?.data?.title : undefined));
  const back = !c.narrow && from && fromTitle && !Object.values(c.page.nodes).some((n) => n.back === true);
  return (
    <header className="dash-top">
      {back && (
        <Button size="sm" variant="ghost" className="page-back" icon={<ArrowLeft size={15} aria-hidden />} label={`Back to ${fromTitle}`} onClick={() => store.show({ kind: "plugin", plugin: c.plugin, page: from })}>
          {fromTitle}
        </Button>
      )}
      <h1>{text(node.title)}</h1>
      {subtitle && <p className="dash-verdict">{text(node.subtitle)}</p>}
      {node.search === true && <SearchField query={c.filter.query} onChange={(query) => c.setFilter({ ...c.filter, query })} field={c.search} label={text(node.search_label) || "Search"} />}
      <Children node={node} field="trailing" />
      {c.narrow && c.facets.length > 0 && <Button size="sm" variant="ghost" icon={<ListFilter size={16} />} label="Filter" pressed={picked} onClick={c.openFilters} />}
    </header>
  );
}

function ButtonNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const on = knownOn(node.on);
  const label = text(node.label);
  const style = node.style === "primary" || node.style === "ghost" ? node.style : "secondary";
  if (on && "url" in on) {
    // A web link: a real link, opened outside the app.
    return (
      <a className={cx("btn", `btn--${style}`, "btn--sm")} href={on.url} target="_blank" rel="noopener noreferrer">
        {node.icon ? <UiIcon icon={node.icon as { symbol?: string }} size={15} /> : null}
        {label}
      </a>
    );
  }
  const ask = askOf(node.ask);
  // A way back (`back`): the web has no back of its own to the page this one came from, so it draws it, with an arrow.
  const icon = node.icon ? <UiIcon icon={node.icon as { symbol?: string }} size={15} /> : node.back === true ? <ArrowLeft size={15} aria-hidden /> : undefined;
  const busy = useApp((s) => s.uiBusy.has(uiBusyKey(c.plugin, k, { page: c.pageId })));
  const [asking, setAsking] = useState<UiAsk>();
  const run = () => {
    if (ask) return setAsking(ask);
    if (!on) return;
    if (text(node.confirm)) c.onConfirm({ title: text(node.confirm), confirm: label, onConfirm: () => c.follow(on, k) });
    else c.follow(on, k);
  };
  return (
    <>
      <Button size="sm" variant={style} busy={busy} icon={icon} onClick={run} className={node.back === true ? "page-back" : undefined}>
        {label}
      </Button>
      {asking && <AskDialog ask={asking} title={label} onClose={() => setAsking(undefined)} onChoose={(choice, fields) => c.follow(choice.on!, k, undefined, choice.index, false, fields)} />}
    </>
  );
}

/** A titled group; with `count: "visible"` its count beside the title. One whose children all are filtered out goes. */
/** Whether a shown node draws anything: a grid or section only while one of its children does. */
function drawsSomething(c: PageContext, key: string): boolean {
  const node = c.page.nodes[key];
  if (node?.kind !== "grid" && node?.kind !== "section") return true;
  const kids = childrenOf(c.page, node);
  return !kids.length || shownChildren(c, node).some((k) => drawsSomething(c, k));
}

/** The sections open on this page on this device, by key: a `collapsed` one stays open as left. */
const openKey = (plugin: string, page: string) => `ui:${plugin}:${page}:open`;
function sectionOpen(plugin: string, page: string, key: string): boolean {
  const kept = readLocal<unknown>(openKey(plugin, page), null);
  return Array.isArray(kept) && kept.includes(key);
}
function keepSectionOpen(plugin: string, page: string, key: string, open: boolean) {
  const kept = readLocal<unknown>(openKey(plugin, page), null);
  const keys = new Set(Array.isArray(kept) ? kept.filter((k): k is string => typeof k === "string") : []);
  if (open) keys.add(key);
  else keys.delete(key);
  writeLocal(openKey(plugin, page), keys.size ? [...keys] : null);
}

function SectionNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  // `collapsed`: closed until its title is pressed, on this device only.
  const [open, setOpenState] = useState(() => sectionOpen(c.plugin, c.pageId, k));
  const setOpen = (next: (open: boolean) => boolean) =>
    setOpenState((was) => {
      const now = next(was);
      keepSectionOpen(c.plugin, c.pageId, k, now);
      return now;
    });
  // A child layout with nothing left to draw counts as hidden, so a section of emptied grids goes too.
  const keys = shownChildren(c, node).filter((key) => drawsSomething(c, key));
  const title = text(node.title);
  const subtitle = text(node.subtitle);
  const trailing = shownChildren(c, node, "trailing");
  // A subtitle keeps its title line when nothing under it draws: an unreachable host's, say.
  if (!keys.length && childrenOf(c.page, node).length && !subtitle) return null;
  const rows = keys.length > 0 && keys.every((key) => c.page.nodes[key].kind === "toggle_row");
  const body = rows ? (
    <div className="ui-toggles" role="list" aria-label={title || undefined}>
      <Children node={node} />
    </div>
  ) : (
    <Children node={node} />
  );
  if (subtitle || trailing.length || toneClass(node.tone)) return <SectionLine k={k} node={node} keys={keys} trailing={trailing} open={open} onToggle={() => setOpen((o) => !o)} body={body} />;
  if (node.collapsed === true && title) {
    return (
      <section className={cx("ui-section", "is-collapsible", open && "is-open")} aria-label={title}>
        <h2 className="ui-section__title">
          <button type="button" className="ui-section__toggle" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
            <ChevronRight size={14} aria-hidden className="ui-section__chevron" />
            {title}
          </button>
        </h2>
        {open && body}
      </section>
    );
  }
  return (
    <section className="ui-section" aria-label={title || undefined}>
      {title && (
        <h2 className="ui-section__title">
          {title}
          {node.count === "visible" && <span className="ui-section__count num">{c.vis.counts[k] ?? keys.length}</span>}
        </h2>
      )}
      {body}
    </section>
  );
}

const TONES: ReadonlySet<string> = new Set(["ask", "alarm", "ok", "accent", "muted"]);

/**
 * A section with a title line of its own: a state dot (`tone`), the title, its `subtitle` beside
 * it (under it when narrow), and its `trailing` compact meters at the line's end (below when
 * narrow), shown open or not. `collapsed` opens it from the line; one with nothing to open is
 * the line alone.
 */
function SectionLine({ k, node, keys, trailing, open, onToggle, body }: { k: string; node: UiNode; keys: string[]; trailing: string[]; open: boolean; onToggle: () => void; body: React.ReactNode }) {
  const c = usePage();
  const title = text(node.title);
  const subtitle = text(node.subtitle);
  const tone = typeof node.tone === "string" && TONES.has(node.tone) ? node.tone : undefined;
  const folds = node.collapsed === true;
  const opens = folds && keys.length > 0;
  const shown = keys.length > 0 && (!folds || open);
  const id = useId();
  const name = (
    <>
      {/* Without a tone, its place is kept when a sibling's line has one, so titles line up. */}
      <span className={cx("ui-section__dot", `is-${tone ?? "none"}`)} aria-hidden />
      <span className="ui-section__name">{title}</span>
    </>
  );
  return (
    <section className={cx("ui-section", "has-line", opens && "is-collapsible", shown && "is-open", tone && `is-${tone}`, c.narrow && "is-narrow")} aria-label={title || undefined} data-section={k}>
      <div className="ui-section__head">
        <h2 className="ui-section__title">
          {opens ? (
            <button type="button" className="ui-section__toggle" aria-expanded={open} aria-controls={open ? id : undefined} onClick={onToggle}>
              <ChevronRight size={14} aria-hidden className="ui-section__chevron" />
              {name}
            </button>
          ) : (
            <span className="ui-section__toggle is-still">
              {/* Beside others that open, its title lines up with theirs. */}
              <span className="ui-section__chevron is-space" aria-hidden />
              {name}
            </span>
          )}
        </h2>
        {subtitle && <p className="ui-section__subtitle">{subtitle}</p>}
        {trailing.length > 0 && (
          <div className="ui-section__trailing">
            {trailing.map((key) => (
              <Node key={key} k={key} />
            ))}
          </div>
        )}
      </div>
      {shown && (
        <div id={id} className="ui-section__body">
          {body}
        </div>
      )}
    </section>
  );
}

/** A row's small buttons (`actions`), each with its own `ask`. */
interface RowAction {
  item: number;
  label: string;
  icon?: { symbol?: string };
  pressed?: boolean;
  /** Its accessible name, when its label alone is not enough ("Share gate with everyone"). */
  aria?: string;
  on: UiOn;
  ask?: UiAsk;
}

const rowActionsOf = (node: UiNode): RowAction[] =>
  (Array.isArray(node.actions) ? node.actions : []).flatMap((a, item): RowAction[] => {
    const action = a && typeof a === "object" ? (a as Record<string, unknown>) : {};
    const on = knownOn(action.on);
    if (!on || typeof action.label !== "string") return [];
    const ask = askOf(action.ask);
    return [{ item, label: action.label, on, ...(action.icon && typeof action.icon === "object" ? { icon: action.icon as { symbol?: string } } : {}), ...(typeof action.pressed === "boolean" ? { pressed: action.pressed } : {}), ...(typeof action.aria === "string" && action.aria ? { aria: action.aria } : {}), ...(ask ? { ask } : {}) }];
  });

/**
 * A row with a switch showing `value` (none without `on`): flipping it runs `on` (after `ask`, whose choice runs instead;
 * flipping it off after `confirm_off`), busy while its call runs or while the plugin says it is still applying it
 * (`busy`); the page's next patch shows the result. `locked` disables the switch. `spans` follow `status` on its line.
 */
function ToggleRow({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const on = knownOn(node.on);
  const ask = askOf(node.ask);
  const title = text(node.title);
  const value = node.value === true;
  const actions = useMemo(() => rowActionsOf(node), [node]);
  const working = useApp((s) => [undefined, ...actions.map((a) => a.item)].some((item) => s.uiBusy.has(uiBusyKey(c.plugin, k, { page: c.pageId, item }))));
  /** What was asked for (the switch, or one of `actions`), shown as asked until the page's next patch of this row. */
  const [asked, setAsked] = useState<{ item?: number }>();
  const [asking, setAsking] = useState<{ ask: UiAsk; item?: number }>();
  useEffect(() => setAsked(undefined), [node]);
  useEffect(() => {
    if (working || !asked) return;
    // A patch that never comes frees the row all the same.
    const t = setTimeout(() => setAsked(undefined), 5000);
    return () => clearTimeout(t);
  }, [working, asked]);
  const run = async (target: UiOn, item?: number, choice?: number, fields?: Record<string, string>) => {
    if (!("action" in target)) return c.follow(target, k, item, choice);
    setAsked({ item });
    const outcome = await store.uiAction(c.plugin, k, { page: c.pageId, item, choice, ...(fields ? { context: { fields } } : {}) });
    if (outcome.kind !== "done") setAsked(undefined);
  };
  const confirmOff = text(node.confirm_off);
  const flip = () => {
    if (!on) return;
    if (value && confirmOff) return c.onConfirm({ title: `Turn off ${title}?`, message: confirmOff, confirm: "Turn off", danger: true, onConfirm: () => void run(on) });
    if (ask) return setAsking({ ask });
    void run(on);
  };
  const busy = working || !!asked || node.busy === true;
  const status = text(node.status);
  // Where a settings value comes from, after its status.
  const source = settingSourceLabel(node.source);
  // After its status on its line, such as when a grant ends: times the app words and keeps current.
  const spans = spansOf(node);
  return (
    <div className={cx("entry", node.locked === true && "is-locked")} role="listitem" aria-label={title}>
      <div className="entry__text">
        <span className="entry__top">
          <strong>{title}</strong>
          {status && <span className={cx("small", toneClass(node.tone) ?? "muted")}>{status}</span>}
          {source && <span className="small muted entry__source">{source}</span>}
          {spans.length > 0 && (
            <span className={cx("small entry__spans", toneClass(node.tone) ?? "muted")}>
              {spans.map((span, i) => (
                <Span key={i} span={span} strip={false} />
              ))}
            </span>
          )}
        </span>
        {text(node.detail) && <span className="small muted">{text(node.detail)}</span>}
      </div>
      {busy && <Spinner size={13} label="Working" />}
      {actions.map((a) => {
        const pressed = asked && asked.item === a.item ? !a.pressed : a.pressed;
        return (
          <Button
            key={a.item}
            size="sm"
            variant="ghost"
            className={cx("entry__everyone", pressed && "is-on")}
            icon={a.icon ? <UiIcon icon={a.icon} size={14} /> : undefined}
            pressed={pressed}
            label={a.aria}
            disabled={busy}
            onClick={() => (a.ask ? setAsking({ ask: a.ask, item: a.item }) : void run(a.on, a.item))}
          >
            {a.label}
          </Button>
        );
      })}
      {/* No `on`, no switch: a row that can't be changed, such as an unavailable one. */}
      {on && <Switch checked={asked && asked.item === undefined ? !value : value} label={title} disabled={busy || node.locked === true} onChange={flip} />}
      {asking && <AskDialog ask={asking.ask} title={title} onClose={() => setAsking(undefined)} onChoose={(choice, fields) => void run(choice.on!, asking.item, choice.index, fields)} />}
    </div>
  );
}

/**
 * A segmented control whose options open the page's other views; the selected one is
 * this page's. Each option is a button, reached with Tab and the arrow keys.
 */
function SegmentedNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const bar = useRef<HTMLDivElement>(null);
  const options = segmentOptions(node);
  if (!options.length) return null;
  const move = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    const buttons = [...(bar.current?.querySelectorAll<HTMLButtonElement>(".segmented__option") ?? [])];
    const at = buttons.indexOf(e.currentTarget);
    const to = e.key === "ArrowRight" ? at + 1 : e.key === "ArrowLeft" ? at - 1 : e.key === "Home" ? 0 : e.key === "End" ? buttons.length - 1 : undefined;
    if (to === undefined || !buttons.length) return;
    e.preventDefault();
    buttons[(to + buttons.length) % buttons.length].focus();
  };
  return (
    <nav className={cx("ui-segmented", c.narrow && "is-narrow")} aria-label={text(node.label) || "Views"}>
      <div ref={bar} className="segmented">
        {options.map((o) => (
          <button
            key={o.item}
            type="button"
            className={cx("segmented__option", o.selected && "is-on")}
            aria-current={o.selected ? "page" : undefined}
            onClick={() => {
              if (!o.on) return;
              openingAs(c.plugin, o.on, o.label);
              c.follow(o.on, k, o.item);
            }}
            onKeyDown={move}
          >
            {o.short ? (
              <>
                <span className="segmented__full">{o.label}</span>
                <span className="segmented__short">{o.short}</span>
              </>
            ) : (
              <span>{o.label}</span>
            )}
            {o.count !== undefined && <span className="segmented__count num">{o.count.toLocaleString()}</span>}
          </button>
        ))}
      </div>
    </nav>
  );
}

/**
 * One choice among many of the same view, such as a change's revisions: closed, a button
 * with the chosen one's label; open, a list of whole rows, each its label over its spans,
 * the chosen one checked. Another opens its page in this one's place. The arrows, Home
 * and End move through the list, Enter picks, Escape and Tab close it.
 */
function PickerNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const id = useId();
  const options = useMemo(() => pickerOptions(node), [node]);
  const chosen = options.find((o) => o.selected) ?? options[0];
  const label = text(node.label) || "Choose";

  // Opened, the chosen row takes the focus; a press outside closes it.
  useLayoutEffect(() => {
    if (!open) return;
    const rows = [...(list.current?.querySelectorAll<HTMLButtonElement>(".ui-picker__option") ?? [])];
    (rows.find((r) => r.getAttribute("aria-selected") === "true") ?? rows[0])?.focus();
    const away = (event: PointerEvent) => {
      if (!wrap.current?.contains(event.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", away, true);
    return () => window.removeEventListener("pointerdown", away, true);
  }, [open]);

  if (!chosen) return null;
  const close = (focus: boolean) => {
    setOpen(false);
    if (focus) button.current?.focus();
  };
  const pick = (o: (typeof options)[number]) => {
    if (!o.on) return close(true);
    setOpen(false);
    openingAs(c.plugin, o.on, c.page.title);
    c.follow(o.on, k, o.item, undefined, true);
  };
  const keys = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const rows = [...(list.current?.querySelectorAll<HTMLButtonElement>(".ui-picker__option") ?? [])];
    const at = rows.indexOf(document.activeElement as HTMLButtonElement);
    const to = e.key === "ArrowDown" ? at + 1 : e.key === "ArrowUp" ? at - 1 : e.key === "Home" ? 0 : e.key === "End" ? rows.length - 1 : undefined;
    if (to !== undefined && rows.length) {
      e.preventDefault();
      rows[Math.max(0, Math.min(rows.length - 1, to))].focus();
    } else if (e.key === "Escape") {
      // The list's Escape, never also the page's.
      e.preventDefault();
      e.stopPropagation();
      close(true);
    } else if (e.key === "Tab") close(false);
  };
  return (
    <div ref={wrap} className={cx("ui-picker", c.narrow && "is-narrow", open && "is-open")}>
      <button
        ref={button}
        type="button"
        className="ui-picker__button"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? `${id}-list` : undefined}
        aria-label={`${label}: ${chosen.label}`}
        onClick={() => setOpen((v) => !v)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            setOpen(true);
          }
        }}
      >
        <span className="ui-picker__chosen">{chosen.label}</span>
        <ChevronDown size={16} aria-hidden className="ui-picker__chevron" />
      </button>
      {open && (
        <div ref={list} id={`${id}-list`} className="ui-picker__list" role="listbox" aria-label={label} onKeyDown={keys}>
          {options.map((o) => (
            <button key={o.item} type="button" role="option" aria-selected={o.selected} className={cx("ui-picker__option", o.selected && "is-on")} onClick={() => pick(o)}>
              <span className="ui-picker__check" aria-hidden>
                {o.selected && <Check size={15} />}
              </span>
              <span className="ui-picker__text">
                <span className="ui-picker__label">{o.label}</span>
                {o.spans.length > 0 && (
                  <span className="ui-picker__spans">
                    {o.spans.map((span, i) => (
                      <Span key={i} span={span} strip={false} />
                    ))}
                  </span>
                )}
              </span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

// MARK: Rows and notices

/** A time the app words and keeps current: a run's time, a task's due, or an age. */
function TimeSpan({ span }: { span: Record<string, unknown> }) {
  const now = useNow();
  const ms = Number(span.time);
  const zone = text(span.zone) || undefined;
  if (span.style === "age") return <Age ms={ms} className={cx("ui-time", toneClass(span.tone))} />;
  // A due time in the alarm's tone is past its deadline: it says so, as the tasks do.
  const words = span.style === "due" ? taskDue({ id: "", title: "", all_day: span.all_day === true, deadline: false, overdue: span.tone === "alarm", due_ms: ms }, zone, now) : when(ms, now, zone).split(" · ")[0];
  return <span className={cx("num", toneClass(span.tone))}>{words}</span>;
}

function Span({ span, strip }: { span: Record<string, unknown>; strip: boolean }) {
  if (span.time !== undefined) return <TimeSpan span={span} />;
  return <span className={cx(span.faint === true && (strip ? "dash-strip__faint" : "ui-faint"), span.mono === true && "num", toneClass(span.tone))}>{text(span.text)}</span>;
}

const spansOf = (node: UiNode): Record<string, unknown>[] => (Array.isArray(node.spans) ? node.spans.filter((s): s is Record<string, unknown> => !!s && typeof s === "object") : []);

/** An `on` as a link where it opens an app page by address. */
function hrefOf(plugin: string, on: UiOn | undefined): string | undefined {
  const target = on ? targetOf(plugin, on) : undefined;
  return target?.kind === "route" ? `#/${routePath(target.route)}` : undefined;
}

function RowNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const place = useContext(Place);
  const media = mediaOf(c.page, node);
  return <RowView k={k} node={node} media={media} rows={place.rows} plugin={c.plugin} follow={c.follow} />;
}

/** A row with its own `actions`: the row opens what it opens; a trailing button, or a right-click, opens the menu of its actions. */
function RowWithActions({ k, node, actions, follow, children }: { k: string; node: UiNode; actions: NodeAction[]; follow: PageContext["follow"]; children: React.ReactElement }) {
  const menu = useMenu();
  const title = text(node.title) || text(node.kicker);
  const [asking, setAsking] = useState<NodeAction>();
  const items: MenuItem[] = actions.map((a) => ({ label: a.label, icon: a.icon ? <UiIcon icon={a.icon} size={15} /> : undefined, onSelect: () => (a.ask ? setAsking(a) : follow(a.on, k, a.item)) }));
  return (
    <div className="ui-row ui-row--actions" onContextMenu={menu.fromContext}>
      {children}
      <button type="button" className="icon-button ui-row__more" onClick={menu.fromButton} aria-label={title ? `Actions for ${title}` : "Actions"} aria-haspopup="menu" title="Actions">
        <MoreHorizontal size={16} />
      </button>
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} title={title || undefined} />}
      {asking?.ask && <AskDialog ask={asking.ask} title={asking.label} onClose={() => setAsking(undefined)} onChoose={(choice, fields) => follow(choice.on!, k, asking.item, choice.index, false, fields)} />}
    </div>
  );
}

/** A row draws again only when its node or where it is changes: a long list's patch redraws only what it touched. */
const RowView = memo(function RowView({ k, node, media, rows, plugin, follow }: { k: string; node: UiNode; media?: UiNode; rows?: "strip" | "list" | "notices"; plugin: string; follow: PageContext["follow"] }) {
  const on = knownOn(node.on);
  const spans = spansOf(node);
  const project = node.project && typeof node.project === "object" ? text((node.project as Record<string, unknown>).name) : "";
  const click = on
    ? () => {
        openingAs(plugin, on, text(node.title));
        follow(on, k);
      }
    : undefined;
  const place = { rows };
  if (place.rows === "strip") {
    return (
      <button type="button" className="dash-strip__part" onClick={click} disabled={!click} aria-label={text(node.label) || undefined}>
        {text(node.kicker) && <span className="dash-strip__label">{text(node.kicker)}</span>}
        {text(node.title) && <span className="dash-strip__item">{text(node.title)}</span>}
        {spans.map((s, i) => (
          <Span key={i} span={s} strip />
        ))}
      </button>
    );
  }
  if (place.rows === "list") {
    // The first part leads in its own column, the row's tone on it; the title and the rest follow.
    const [lead, ...rest] = spans;
    const inner = (
      <>
        <span className={cx("num dash-coming__when", toneClass(node.tone))}>{lead && <Span span={lead} strip={false} />}</span>
        <span className="dash-coming__what">
          {text(node.title)}
          {rest.map((s, i) => (
            <Span key={i} span={s} strip={false} />
          ))}
          {project && <span className="dash-strip__faint"> · {project}</span>}
        </span>
      </>
    );
    const href = hrefOf(plugin, on);
    return (
      <li>
        {href ? (
          <a href={href}>{inner}</a>
        ) : click ? (
          <a href="#" onClick={(e) => (e.preventDefault(), click())}>
            {inner}
          </a>
        ) : (
          <a>{inner}</a>
        )}
      </li>
    );
  }
  const icon = node.icon && typeof node.icon === "object" ? (node.icon as { symbol?: string }) : typeof node.icon === "string" ? node.icon : undefined;
  const preview = previewOf(media);
  const inner = (
    <>
      {/* The app as it looks, on top of its card; its icon if it cannot be drawn. */}
      {preview && (
        <PagePreview
          node={preview}
          label={text(media?.label)}
          className="ui-row__media"
          fallback={
            icon && (
              <span className="ui-row__media-icon">
                <UiIcon icon={icon} size={28} />
              </span>
            )
          }
        />
      )}
      {/* An icon leads the row in the project bar's place; the project's name stays on its line. */}
      {project && !icon && <ProjectBar project={project} small />}
      {icon && (
        <span className={cx("ui-row__icon", toneClass(node.tone))}>
          <UiIcon icon={icon} size={18} />
        </span>
      )}
      <span className="ui-row__body">
        {text(node.kicker) && <span className={cx("ui-row__kicker", toneClass(node.tone))}>{text(node.kicker)}</span>}
        <span className="ui-row__line">
          {text(node.title) && <span className="ui-row__title">{text(node.title)}</span>}
          {(spans.length > 0 || project) && (
            <span className="ui-row__spans">
              {/* The project's name leads the row's line, by its colour's mark. */}
              {project && <Span span={{ text: project }} strip={false} />}
              {spans.map((s, i) => (
                <Span key={i} span={s} strip={false} />
              ))}
            </span>
          )}
        </span>
        {text(node.text) && <span className="ui-row__text">{text(node.text)}</span>}
      </span>
    </>
  );
  const actions = nodeActions(node);
  const cls = cx(actions.length ? "ui-row__main" : "ui-row", preview && "ui-row--card");
  const main =
    on && "url" in on ? (
      <a className={cls} href={on.url} target="_blank" rel="noopener noreferrer">
        {inner}
      </a>
    ) : click ? (
      <button type="button" className={cls} onClick={click}>
        {inner}
      </button>
    ) : (
      <div className={cls}>{inner}</div>
    );
  return actions.length ? (
    <RowWithActions k={k} node={node} actions={actions} follow={follow}>
      {main}
    </RowWithActions>
  ) : (
    main
  );
});

function NoticeNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const place = useContext(Place);
  // In a list of notices, a line of it; on its own, a paragraph whose text wraps.
  const alone = place.rows !== "notices";
  const on = knownOn(node.on);
  const href = hrefOf(c.plugin, on);
  const project = node.project && typeof node.project === "object" ? text((node.project as Record<string, unknown>).name) : "";
  const inner = (
    <>
      <span className={cx("dash-notice__kicker", toneClass(node.tone))}>{text(node.kicker)}</span>
      <span className="dash-notice__text">{text(node.text)}</span>
      {project && (
        <span className="dash-notice__meta">
          <ProjectBar project={project} small />
          {project}
        </span>
      )}
    </>
  );
  const className = cx("dash-notice", alone && "is-alone");
  const item = href ? (
    <a className={className} href={href}>
      {inner}
    </a>
  ) : on ? (
    <button type="button" className={className} onClick={() => c.follow(on, k)}>
      {inner}
    </button>
  ) : (
    <div className={className} role={alone ? "note" : undefined}>
      {inner}
    </div>
  );
  return alone ? item : <li>{item}</li>;
}

function ListNode({ node }: { node: UiNode }) {
  const c = usePage();
  const place = useContext(Place);
  const keys = shownChildren(c, node);
  const title = text(node.title);
  if (!keys.length && !text(node.empty)) return null;
  // Notices are a list of their own, as the screens' notices are.
  if (node.style === "notices" || (keys.length && keys.every((k) => c.page.nodes[k].kind === "notice"))) {
    if (!keys.length) return null;
    return (
      <ul className="dash-notices" aria-label={title || "Notices"}>
        <Place.Provider value={{ ...place, rows: "notices" }}>
          <Children node={node} />
        </Place.Provider>
      </ul>
    );
  }
  // Outside a lane, rows are full rows under the list's title.
  if (!place.lane) {
    return (
      <section className="ui-list" aria-label={title || undefined}>
        {title && <h2 className="ui-section__title">{title}</h2>}
        {keys.length ? <Children node={node} /> : text(node.empty) && <p className="ui-list__empty">{text(node.empty)}</p>}
      </section>
    );
  }
  return (
    <section className="dash-coming" aria-label={title || undefined}>
      {title && <h2>{title}</h2>}
      {keys.length ? (
        <ul>
          <Place.Provider value={{ rows: "list" }}>
            {keys.map((k) => (
              <Node key={k} k={k} />
            ))}
          </Place.Provider>
        </ul>
      ) : (
        <p className="dash-lane__empty">{text(node.empty)}</p>
      )}
    </section>
  );
}

// MARK: Agents and lanes

const actionsOf = (node: UiNode): CardAction[] =>
  (Array.isArray(node.actions) ? node.actions : []).flatMap((a, item): CardAction[] => {
    const on = a && typeof a === "object" ? knownOn((a as Record<string, unknown>).on) : undefined;
    return on && typeof a.label === "string" ? [{ label: a.label, icon: a.icon && typeof a.icon === "object" ? a.icon : typeof a.icon === "string" ? { symbol: a.icon } : undefined, on, item, ...(typeof a.aria === "string" ? { aria: a.aria } : {}) }] : [];
  });

/**
 * An agent's card, and its team's tree beneath when it has one: a disclosure
 * with the members' count and how many work, and, open, their cards indented,
 * each with its own tree. `path` is the card's place: its own key, or in a tree
 * its managers' and its own; `above` the keys on it, which a tree never repeats.
 */
function AgentNode({ k, node, path = k, above }: { k: string; node: UiNode; path?: string; above?: ReadonlySet<string> }) {
  const c = usePage();
  const place = useContext(Place);
  const agent = node.agent as OverviewAgent | undefined;
  const actions = useMemo(() => actionsOf(node), [node]);
  const onAction = useCallback((a: CardAction) => c.follow(a.on, k, a.item), [c.follow, k]);
  // An answer hides the agent's card wherever it draws.
  const onAnswered = useCallback(() => c.onAnswered(k), [c.onAnswered, k]);
  const tree = useId();
  if (!agent || typeof agent !== "object" || typeof agent.title !== "string") return null;
  const on = new Set(above).add(k);
  const members = teamOf(c.page, node).filter((m) => !on.has(m) && shown(c, m) && !c.answered.has(m));
  const counts = c.vis.trees?.[k];
  const open = members.length > 0 && c.trees.has(k);
  const card = <AgentCard agent={agent} cardKey={path} lane={place.lane} answers={node.answers === true} actions={actions} focused={c.focused === path} onFocus={c.onFocus} onConfirm={c.onConfirm} onAnswered={path === k ? c.onAnswered : onAnswered} onAction={onAction} />;
  // The disclosure shows while a member passes the filter.
  if (!members.length || !counts?.shown) return card;
  const words = treeWords(counts);
  return (
    <div className={cx("dash-tree", open && "is-open")}>
      {card}
      <button type="button" className="dash-tree__toggle" aria-expanded={open} aria-controls={open ? tree : undefined} aria-label={`Team of ${agent.title}: ${words}`} title={words} onClick={() => c.onTree(k)}>
        <ChevronDown size={13} className="dash-tree__chevron" aria-hidden />
        <span className="dash-tree__words num">{words}</span>
      </button>
      {open && (
        <div id={tree} className="dash-tree__members" role="group" aria-label={`Team of ${agent.title}`}>
          {members.map((m) => (
            <AgentNode key={m} k={m} node={c.page.nodes[m]} path={treePath(path, m)} above={on} />
          ))}
        </div>
      )}
    </div>
  );
}

/** A lane's cards (and other children), or its empty line, then its footer. */
function LaneBody({ node }: { node: UiNode }) {
  const c = usePage();
  const keys = shownChildren(c, node);
  return (
    <>
      {keys.length ? keys.map((k) => <Node key={k} k={k} />) : <p className="dash-lane__empty">{text(node.empty)}</p>}
      <Children node={node} field="footer" />
    </>
  );
}

/** What a lane counts: its visible children, less cards answered here. */
function laneCount(c: PageContext, k: string, node: UiNode): number {
  const counted = c.vis.counts[k] ?? childrenOf(c.page, node).filter((key) => !c.vis.hidden.has(key)).length;
  const answered = childrenOf(c.page, node).filter((key) => c.page.nodes[key]?.answers === true && c.answered.has(key) && !c.vis.hidden.has(key)).length;
  return Math.max(0, counted - answered);
}

const laneState = (node: UiNode): AgentState => (LANE_STATES.has(text(node.state)) ? (node.state as AgentState) : "idle");

function LaneColumn({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const id = text(node.id) || k;
  return (
    <section className={cx("dash-lane", `is-${id}`)} aria-label={text(node.title)}>
      <header className="dash-lane__head">
        <StateGlyph state={laneState(node)} size={10} mono={!node.tone} />
        <h2>{text(node.title)}</h2>
        {node.count !== "none" && <Count value={laneCount(c, k, node)} />}
      </header>
      <div className="dash-lane__list">
        <Place.Provider value={{ lane: id }}>
          <LaneBody node={node} />
        </Place.Provider>
      </div>
    </section>
  );
}

function LanesNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const lanes = shownChildren(c, node).filter((key) => c.page.nodes[key].kind === "lane");
  if (c.narrow) return <Pager lanes={lanes} open={text(node.open)} key={k} />;
  return (
    <div className="dash-lanes" style={lanes.length === 4 ? undefined : { gridTemplateColumns: `repeat(${lanes.length}, minmax(0, 1fr))` }}>
      {lanes.map((key) => (
        <LaneColumn key={key} k={key} node={c.page.nodes[key]} />
      ))}
    </div>
  );
}

/** A phone's lanes as pages to swipe between, under tabs whose underline follows the swipe. */
function Pager({ lanes, open }: { lanes: string[]; open: string }) {
  const c = usePage();
  const pager = useRef<HTMLDivElement>(null);
  const line = useRef<HTMLSpanElement>(null);
  const opening = Math.max(0, lanes.indexOf(open));
  const [page, setPage] = useState(opening);
  // Opens on the lane the page names.
  useLayoutEffect(() => {
    const el = pager.current;
    if (el) el.scrollLeft = opening * el.clientWidth;
    // Only where it opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const follow = () => {
    const el = pager.current;
    if (!el || !el.clientWidth) return;
    const at = el.scrollLeft / el.clientWidth;
    if (line.current) line.current.style.transform = `translateX(${at * 100}%)`;
    const nearest = Math.round(at);
    if (nearest !== page) setPage(nearest);
  };
  useLayoutEffect(follow);
  const go = (index: number) => pager.current?.scrollTo({ left: index * pager.current.clientWidth, behavior: "smooth" });
  const columns = lanes.length === 4 ? undefined : { gridTemplateColumns: `repeat(${lanes.length}, minmax(0, 1fr))` };
  return (
    <>
      <div className="dash-tabs" role="tablist" aria-label="Lanes" style={columns}>
        {lanes.map((key, index) => {
          const lane = c.page.nodes[key];
          return (
            <button key={key} type="button" role="tab" aria-selected={page === index} className={cx("dash-tab", page === index && "is-on")} onClick={() => go(index)}>
              {text(lane.tab_title) || text(lane.title)}
              {lane.count !== "none" && lane.tab_count !== false && <Count value={laneCount(c, key, lane)} />}
            </button>
          );
        })}
        <span ref={line} className="dash-tabs__line" aria-hidden style={lanes.length && lanes.length !== 4 ? { width: `${100 / lanes.length}%` } : undefined} />
      </div>
      <div ref={pager} className="dash-pager" onScroll={follow}>
        {lanes.map((key) => {
          const lane = c.page.nodes[key];
          const id = text(lane.id) || key;
          return (
            <section key={key} className={cx("dash-page", `is-${id}`)} role="tabpanel" aria-label={text(lane.title)}>
              <Place.Provider value={{ lane: id }}>
                <LaneBody node={lane} />
              </Place.Provider>
            </section>
          );
        })}
      </div>
    </>
  );
}

