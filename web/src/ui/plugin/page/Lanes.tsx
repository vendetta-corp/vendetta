// Agent cards with team trees, lanes, columns, and phone lane pager for PluginPage.
import { ChevronDown } from "lucide-react";
import { type CSSProperties, useCallback, useContext, useId, useLayoutEffect, useRef, useState } from "react";
import type { OverviewAgent } from "../../../kit/overview";
import { type UiAsk, type UiNode, nodeActions, teamOf, treePath, treeWords } from "../../../kit/ui";
import { StateGlyph, cx } from "../../common";
import { AgentCard, type CardAction } from "../AgentCard";
import { AskDialog } from "../Ask";
import { Count } from "../motion";
import { Place, shown, shownChildren, text, toneClass, usePage } from "./context";
import { Children, Node } from "./Node";

/**
 * An agent's card, and its team's tree beneath when it has one: a disclosure
 * with the members' count and how many work, and, open, their cards indented,
 * each with its own tree. `path` is the card's place: its own key, or in a tree
 * its managers' and its own; `above` the keys on it, which a tree never repeats.
 */
export function AgentNode({ k, node, path = k, above }: { k: string; node: UiNode; path?: string; above?: ReadonlySet<string> }) {
  const c = usePage();
  const place = useContext(Place);
  const agent = node.agent as OverviewAgent | undefined;
  const actions: CardAction[] = nodeActions(node);
  const [asking, setAsking] = useState<{ ask: UiAsk; label: string; item: number }>();
  const onAction = useCallback((a: CardAction) => (a.ask ? setAsking({ ask: a.ask, label: a.label, item: a.item }) : c.follow(a.on, k, a.item)), [c.follow, k]);
  const onNewAgent = useCallback((project: string) => c.follow({ navigate: { new_agent: { project } } }, k), [c.follow, k]);
  // An answer hides the agent's card wherever it draws.
  const onAnswered = useCallback((_: string, message: string) => c.onAnswered(k, message), [c.onAnswered, k]);
  const id = useId();
  if (!agent || typeof agent !== "object" || typeof agent.title !== "string") return null;
  const on = new Set(above).add(k);
  const members = teamOf(c.page, node).filter((m) => !on.has(m) && shown(c, m) && !c.answered.has(m));
  const counts = c.vis.trees?.[k];
  const open = members.length > 0 && c.trees.has(k);
  // The disclosure shows while a member passes the filter.
  const tree = members.length > 0 && !!counts?.shown;
  const card = (
    <>
      <AgentCard agent={agent} cardKey={path} lane={place.lane} tree={tree} answers={node.answers === true} actions={actions} focused={c.focused === path} onFocus={c.onFocus} onConfirm={c.onConfirm} onAnswered={path === k ? c.onAnswered : onAnswered} onAction={onAction} onNewAgent={onNewAgent} />
      {asking && <AskDialog ask={asking.ask} title={asking.label} onClose={() => setAsking(undefined)} onChoose={(choice, fields) => c.follow(choice.on!, k, asking.item, choice.index, false, fields)} />}
    </>
  );
  if (!tree) return card;
  const words = treeWords(counts);
  return (
    <div className={cx("dash-tree", open && "is-open")}>
      {card}
      <button type="button" className="dash-tree__toggle" aria-expanded={open} aria-controls={open ? id : undefined} aria-label={`Team of ${agent.title}: ${words}`} title={words} onClick={() => c.onTree(k)}>
        <ChevronDown size={13} className="dash-tree__chevron" aria-hidden />
        <span className="dash-tree__words num">{words}</span>
      </button>
      {open && (
        <div id={id} className="dash-tree__members" role="group" aria-label={`Team of ${agent.title}`}>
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

/** What a lane counts: its children that show, less cards answered here. */
const laneCount = (c: ReturnType<typeof usePage>, node: UiNode): number => shownChildren(c, node).length;

type LaneState = "question" | "running" | "idle" | "exited";
const isLaneState = (state: unknown): state is LaneState => state === "question" || state === "running" || state === "idle" || state === "exited";

export function LaneColumn({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const id = text(node.id) || k;
  return (
    <section className={cx("dash-lane", `is-${id}`)} aria-label={text(node.title)}>
      <header className="dash-lane__head">
        {/* Its title says what it holds: the mark is for the eye. */}
        {isLaneState(node.state) && (
          <span className="dash-lane__glyph" aria-hidden>
            <StateGlyph state={node.state} size={14} />
          </span>
        )}
        <h2>{text(node.title)}</h2>
        {node.count !== "none" && <Count value={laneCount(c, node)} />}
      </header>
      <div className="dash-lane__list">
        <Place.Provider value={{ lane: id }}>
          <LaneBody node={node} />
        </Place.Provider>
      </div>
    </section>
  );
}

export function LanesNode({ k, node }: { k: string; node: UiNode }) {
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
  const columns = lanes.length === 4 ? undefined : ({ gridTemplateColumns: `repeat(${lanes.length}, minmax(0, 1fr))`, "--tabs": lanes.length } as CSSProperties);
  return (
    <>
      <div className="dash-tabs" role="tablist" aria-label="Lanes" style={columns}>
        {lanes.map((key, index) => {
          const lane = c.page.nodes[key];
          return (
            <button key={key} type="button" role="tab" aria-selected={page === index} className={cx("dash-tab", page === index && "is-on")} onClick={() => go(index)}>
              {text(lane.tab_title) || text(lane.title)}
              {lane.count !== "none" && (lane.tab_count !== false || laneCount(c, lane) > 0) && <Count value={laneCount(c, lane)} className={cx(laneCount(c, lane) > 0 && toneClass(lane.tone))} />}
            </button>
          );
        })}
        <span ref={line} className="dash-tabs__line" aria-hidden />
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
