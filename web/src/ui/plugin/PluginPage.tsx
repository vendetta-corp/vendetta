// A plugin's page, drawn with the app's own pieces from the keyed nodes the
// server sends (docs/dev/plugin-ui.md): layouts, elements, and agent cards,
// narrowed by this device's filter, kept current by patches. A node of a kind
// or route this client does not know is skipped with its subtree.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import * as chat from "../../kit/chatState";
import { type OverviewAgent } from "../../kit/overview";
import { type UiFilter, type UiOn, type PageLayout, NO_LAYOUT, filterKey, keptTrees, keptUiFilter, layoutOf, narrows, pathNode, teamOf, treesKey, withLines, withTrees } from "../../kit/ui";
import { outOfReach } from "../../kit/rowLook";
import { readHere, writeHere } from "../../model/storage";
import { pageKey } from "../../model/slices/ui";
import { store, useApp } from "../../model/store";
import { bring, inSight } from "../answerGuard";
import { type Confirmation, ConfirmDialog, Dialog, Empty, SkeletonRows, cx } from "../common";
import { covered } from "../viewport";
import { FilterSheetBody, facetsOf } from "./filters";
import { useFlip } from "./motion";
import { type Answered, type AppDialog, AppDialogs, type LaneCards, Page, type PageContext, RESTORE_MS, SPLIT_WIDTH, followOn, openingName, shown, shownChildren, text, toneClass } from "./page/context";
import { DiffHost, Root } from "./page/Node";
import { PageHead } from "./page/SectionsAndLayout";

export { toneClass };

/** A plugin page as a screen; `label` names it until it arrives (its contribution's). */
export function PluginScreen({ plugin, page: pageId, section, narrow, label, embedded }: { plugin: string; page: string; section?: string; narrow: boolean; label: string; embedded?: boolean }) {
  useEffect(() => {
    store.openUiPage(plugin, pageId);
    return () => store.closeUiPage(plugin, pageId);
  }, [plugin, pageId]);
  const held = useApp((s) => s.uiPages.get(pageKey(plugin, pageId)));
  const data = held?.data;
  label = openingName(plugin, pageId) ?? label;
  // Each device keeps its own filter for each page.
  const storage = filterKey(plugin, pageId);
  const [filter, setFilter] = useState<UiFilter>(() => keptUiFilter(readHere<unknown>(storage, null)));
  useEffect(() => writeHere(storage, narrows(filter) ? filter : null), [storage, filter]);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [dialog, setDialog] = useState<AppDialog>();
  const [filtering, setFiltering] = useState(false);
  const [focused, setFocused] = useState<string>();
  // Each device keeps the trees open on each page.
  const treesStorage = treesKey(plugin, pageId);
  const [trees, setTrees] = useState<ReadonlySet<string>>(() => keptTrees(readHere<unknown>(treesStorage, null)));
  useEffect(() => writeHere(treesStorage, trees.size ? [...trees] : null), [treesStorage, trees]);
  const onTree = useCallback((key: string) => setTrees((open) => {
    const next = new Set(open);
    if (!next.delete(key)) next.add(key);
    return next;
  }), []);
  /** Cards answered here, collapsed until the page moves them on. */
  const [answered, setAnswered] = useState<ReadonlyMap<string, Answered>>(new Map());
  const search = useRef<HTMLInputElement>(null);
  const root = useRef<HTMLElement>(null);
  // Beside a chat it is a section of the panel; as a screen, the page's main.
  const Frame = embedded ? "section" : "main";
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

  const vis = useMemo<PageLayout>(() => (data ? layoutOf(data, filter, narrow) : NO_LAYOUT), [data, filter, narrow]);
  const page = useMemo(() => data && withLines(data, vis.lines), [data, vis]);

  /** The answered cards whose chat asks something else by now, as when several approvals were open; one only its terminal
   * answers has no message to press. */
  const again = useApp((s) =>
    [...answered]
      .filter(([key, { message }]) => {
        const agent = page?.nodes[key]?.agent as OverviewAgent | undefined;
        const topic = agent?.topic ? s.state.topics[agent.topic] : undefined;
        const asks = topic && chat.asking(s.state, topic.id, topic.state);
        return !!asks && (asks.message ? asks.message !== message : topic.state === "approval" && !!asks.text);
      })
      .map(([key]) => key)
      .join("\n"),
  );
  // An answered card stays collapsed while the page still asks for its answers, until it asks something else or RESTORE_MS
  // passed; then it comes back.
  useEffect(() => {
    if (!page || !answered.size) return;
    const prune = () => {
      const now = Date.now();
      const asks = new Set(again.split("\n"));
      setAnswered((heldMap) => {
        const kept = new Map([...heldMap].filter(([key, { at }]) => page.nodes[key]?.answers === true && !asks.has(key) && now - at < RESTORE_MS));
        return kept.size === heldMap.size ? heldMap : kept;
      });
    };
    prune();
    const oldest = Math.min(...[...answered.values()].map(({ at }) => at));
    const timer = setTimeout(prune, Math.max(0, oldest + RESTORE_MS - Date.now()) + 50);
    return () => clearTimeout(timer);
  }, [page, answered, again]);

  const onAnswered = useCallback((key: string, message: string) => setAnswered((heldMap) => new Map(heldMap).set(key, { at: Date.now(), message })), []);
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

  const bar = page && vis.filterBar ? page.nodes[vis.filterBar] : undefined;
  const facets = useMemo(() => facetsOf(bar?.facets), [bar]);
  useEffect(() => {
    if (!bar) return;
    const known = new Set(facets.map((f) => f.id));
    setFilter((current) => {
      const kept = Object.entries(current.facets).filter(([id]) => known.has(id));
      return kept.length === Object.keys(current.facets).length ? current : { ...current, facets: Object.fromEntries(kept) };
    });
  }, [bar, facets]);
  const lanesKey = vis.lanes;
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

  // When opened for a specific section (e.g. a computer on Resources), expand and scroll to it once loaded.
  const scrolledSection = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!section || !page || scrolledSection.current === section) return;
    const el = root.current?.querySelector<HTMLElement>(`[data-section="${CSS.escape(section)}"]`);
    if (!el) return;
    scrolledSection.current = section;
    const toggle = el.querySelector<HTMLButtonElement>(".ui-section__toggle[aria-expanded='false']");
    if (toggle) toggle.click();
    el.scrollIntoView?.({ block: "start", behavior: "smooth" });
  }, [section, page]);

  // The keyboard: lanes and cards with the arrows, Enter to open, t for the terminal, / to search, and answers.
  const lanesRef = useRef(lanes);
  lanesRef.current = lanes;
  const focusedRef = useRef(focused);
  focusedRef.current = focused;
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable], dialog, .menu-layer") || covered()) return;
      // A button on a card takes its own press.
      if ((event.key === "Enter" || event.key === " ") && target?.closest("button, a")) return;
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
      const focus = (k?: string) => k && setFocused(k);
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
        if (live && live.state !== "exited" && !live.headless && !outOfReach(live, store.endpoints)) {
          event.preventDefault();
          store.inspect(live.id);
        }
        return;
      }
      const answer = /^[1-3]$/.test(event.key) ? event.key : event.key === "a" ? "approve" : event.key === "d" ? "deny" : undefined;
      const button = answer ? card?.querySelector<HTMLButtonElement>(`[data-answer="${answer}"]`) : null;
      if (button) {
        event.preventDefault();
        // Held down, it would answer the next card too.
        if (event.repeat) return;
        // Scrolled away, the card comes back to be read first.
        if (inSight(button)) button.click();
        else bring(card!);
      }
    };
    // Ahead of the app's own keys, which a key this screen took leaves alone.
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [page, filter.query, onTree]);

  const context = useMemo<PageContext | undefined>(
    () => (page ? { plugin, pageId, page, narrow, embedded, vis, filter, setFilter, facets, lanes, answered, focused, onFocus, trees, onTree, onConfirm, onAnswered, follow, openFilters: () => setFiltering(true), search } : undefined),
    [plugin, pageId, page, narrow, embedded, vis, filter, facets, lanes, answered, focused, onFocus, trees, onTree, onConfirm, onAnswered, follow],
  );

  let body: React.ReactNode;
  if (!held || held.status === "loading" || (held.status === "open" && !page)) {
    body = (
      <>
        <PageHead title={label} panel={embedded} />
        <div className="dash-loading" aria-busy="true">
          <SkeletonRows count={4} label={`Reading the ${label.toLowerCase()}`} />
        </div>
      </>
    );
  } else if (held.status === "gone" || !context) {
    body = <Empty title={`${label} is not available`}>Its plugin no longer offers it.</Empty>;
  } else if (context.vis.needsUpdate) {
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
    <Frame ref={root} className={cx("screen dash", narrow && "is-phone", embedded && "is-embedded")} aria-label={page?.title || label}>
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
    </Frame>
  );
}
