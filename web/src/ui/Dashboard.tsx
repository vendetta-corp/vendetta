// The overview: every agent in a lane by what it needs from the owner (needs
// you, working, ready, ended today), filtered by project, provider, and search;
// questions and approvals answered on their cards; what runs next, today's
// tasks, and usage along the bottom. Cards keep their key across lanes, so a
// card that changes lane travels there.
import { ChevronDown, ListFilter, MessageSquareText, UsersRound, MoreHorizontal, Plus, RotateCcw, Search, SquareTerminal, StopCircle, X } from "lucide-react";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import * as chat from "../kit/chatState";
import { type Dashboard as Lanes, type Filter, type LaneId, LANES, NO_FILTER, cardAgent, dashboardLanes, filtering as narrowed, keptFilter, laneTitle, lastReply, openingLane, teamBadge, todoShare, verdict } from "../kit/dashboard";
import { type AgentState, type Choice, type Message, type Topic, toolText } from "../kit/models";
import { type Overview, type OverviewAgent, taskDue, when } from "../kit/overview";
import { isResolvedMenu, questionCard } from "../kit/question";
import { isManager, managersOf, teamSize } from "../kit/teams";
import { type AgentInfo, shortLimit } from "../kit/usage";
import { readLocal, writeLocal } from "../model/storage";
import { store, useApp } from "../model/store";
import { resumeConfirmation, stopConfirmation } from "./chatActions";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, Menu, type MenuItem, ProviderIcon, SkeletonRows, StateGlyph, age, colorStyle, colored, cx, providerName, useMenu, useProjectColor } from "./common";
import { NewChat } from "./NewChat";
import { Notices, useOverview } from "./Overview";
import { Meter, UsageDialog } from "./Usage";

/** Cards moving within or between lanes: the iOS spring's feel. */
const MOVE = { duration: 380, easing: "cubic-bezier(0.2, 0.9, 0.25, 1)" };
const ENTER_MS = 250;
const EXIT_MS = 200;
const COLLAPSE_MS = 250;
/** The gap between cards, which a collapsing card takes with it. */
const CARD_GAP = 8;
/** A card answered here comes back if the overview still has it asking this long after. */
const RESTORE_MS = 8000;

const keyOf = (agent: OverviewAgent) => agent.conversation_key || agent.id;

/** What a card shows of its agent: a card draws again only when this changes. */
function signature(agent: OverviewAgent, lane: LaneId): string {
  const { title, state, detail, updated_ms, project, provider, topic, todo, schedule, id } = agent;
  return JSON.stringify([title, state, detail, updated_ms, project, provider, topic, todo, schedule, id, lane === "ready" ? lastReply(agent) : ""]);
}

/** Each lane's glyph: the state that puts an agent there. */
const LANE_STATE: Record<LaneId, AgentState> = { needs: "question", working: "running", ready: "idle", ended: "exited" };

const EMPTY: Record<LaneId, string> = { needs: "Nothing waiting", working: "Nothing working", ready: "Nothing ready", ended: "Nothing ended today" };

// MARK: Time

const clock = { now: Date.now(), listeners: new Set<() => void>(), timer: 0 };

function subscribeClock(listener: () => void) {
  clock.listeners.add(listener);
  if (!clock.timer) {
    clock.timer = window.setInterval(() => {
      clock.now = Date.now();
      for (const l of clock.listeners) l();
    }, 30_000);
  }
  return () => {
    clock.listeners.delete(listener);
    if (!clock.listeners.size) {
      clearInterval(clock.timer);
      clock.timer = 0;
    }
  };
}

/** The time, every half minute: what ages and coming runs are counted from. */
function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => subscribeClock(() => setNow(clock.now)), []);
  return now;
}

function Age({ ms }: { ms: number }) {
  const now = useNow();
  return <span className="dash-card__age num">{ms > 0 ? age(ms, now) : ""}</span>;
}

// MARK: Motion

/** A count whose digits roll up or down when it changes. */
function Count({ value, className }: { value: number; className?: string }) {
  const [roll, setRoll] = useState<{ value: number; old?: number }>({ value });
  useEffect(() => {
    if (value === roll.value) return;
    setRoll({ value, old: roll.value });
    const timer = setTimeout(() => setRoll((r) => (r.value === value ? { value } : r)), 200);
    return () => clearTimeout(timer);
  }, [value, roll.value]);
  const up = roll.old !== undefined && roll.value > roll.old;
  return (
    <span className={cx("dash-count num", className)}>
      {roll.old !== undefined && (
        <span key={`old-${roll.old}`} className={cx("dash-count__out", up ? "is-up" : "is-down")} aria-hidden>
          {roll.old}
        </span>
      )}
      <span key={`now-${roll.value}`} className={cx("dash-count__in", roll.old !== undefined && (up ? "is-up" : "is-down"))}>
        {roll.value}
      </span>
    </span>
  );
}

type Snapshot = Map<string, { rect: DOMRect; lane: string; el: HTMLElement }>;

const inView = (r: DOMRect) => r.width > 0 && r.height > 0 && r.bottom > 0 && r.right > 0 && r.top < window.innerHeight && r.left < window.innerWidth;

/** Where each card in view is now, by key. */
function measure(root: HTMLElement): Snapshot {
  const snap: Snapshot = new Map();
  for (const el of root.querySelectorAll<HTMLElement>("[data-card]")) {
    if (el.dataset.collapsing) continue;
    const rect = el.getBoundingClientRect();
    if (inView(rect)) snap.set(el.dataset.card!, { rect, lane: el.dataset.lane!, el });
  }
  return snap;
}

/** A copy of a card drawn over the page at `rect`, for a card on its way somewhere the lanes would clip it. */
function ghostOf(layer: HTMLElement, source: HTMLElement, rect: DOMRect): HTMLElement {
  const ghost = source.cloneNode(true) as HTMLElement;
  ghost.removeAttribute("data-card");
  ghost.removeAttribute("tabindex");
  ghost.classList.add("is-ghost");
  Object.assign(ghost.style, { position: "fixed", left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px`, height: `${rect.height}px`, margin: "0", visibility: "visible", transform: "" });
  layer.appendChild(ghost);
  return ghost;
}

/**
 * FLIP for the lanes: each card in view goes from where it was to where it is,
 * across lanes over the page; new ones fade in sliding down, gone ones fade out.
 */
function play(root: HTMLElement, layer: HTMLElement, before: Snapshot) {
  const now = new Map<string, HTMLElement>();
  for (const el of root.querySelectorAll<HTMLElement>("[data-card]")) now.set(el.dataset.card!, el);
  for (const [key, el] of now) {
    if (el.dataset.collapsing) continue;
    for (const running of el.getAnimations()) running.cancel();
    const rect = el.getBoundingClientRect();
    const was = before.get(key);
    const visible = inView(rect);
    if (!was) {
      if (visible) el.animate([{ opacity: 0, transform: "translateY(-8px)" }, { opacity: 1, transform: "none" }], { duration: ENTER_MS, easing: "ease-out" });
      continue;
    }
    if (!visible) {
      leave(layer, was.el, was.rect);
      continue;
    }
    const dx = was.rect.left - rect.left;
    const dy = was.rect.top - rect.top;
    if (Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5) continue;
    const from = { transform: `translate(${dx}px, ${dy}px)` };
    if (was.lane === el.dataset.lane) {
      el.animate([from, { transform: "none" }], MOVE);
      continue;
    }
    const ghost = ghostOf(layer, el, rect);
    el.style.visibility = "hidden";
    const travel = ghost.animate([from, { transform: "none" }], MOVE);
    const done = () => {
      ghost.remove();
      el.style.visibility = "";
    };
    travel.onfinish = done;
    travel.oncancel = done;
  }
  for (const [key, was] of before) if (!now.has(key)) leave(layer, was.el, was.rect);
}

/** A card gone from the dashboard fades out where it was, beneath the cards that stay. */
function leave(layer: HTMLElement, el: HTMLElement, rect: DOMRect) {
  const ghost = ghostOf(layer.nextElementSibling instanceof HTMLElement ? layer.nextElementSibling : layer, el, rect);
  const out = ghost.animate([{ opacity: 1, transform: "scale(1)" }, { opacity: 0, transform: "scale(0.97)" }], { duration: EXIT_MS, easing: "ease-out" });
  out.onfinish = () => ghost.remove();
  out.oncancel = () => ghost.remove();
}

/** Animates the cards whenever the lanes' order changes; the positions are read before React changes the page. */
function useFlip(root: React.RefObject<HTMLElement | null>, layer: React.RefObject<HTMLElement | null>, order: string) {
  const last = useRef<string | undefined>(undefined);
  const snap = useRef<Snapshot | undefined>(undefined);
  if (last.current !== order) {
    // Ghosts still travelling land first, so each card is read where it lies. The first lanes shown arrive still.
    if (last.current && root.current) {
      for (const ghost of root.current.querySelectorAll<HTMLElement>(".dash-ghosts .is-ghost")) for (const a of ghost.getAnimations()) a.finish();
      snap.current = measure(root.current);
    }
    last.current = order;
  }
  useLayoutEffect(() => {
    const before = snap.current;
    snap.current = undefined;
    if (before && root.current && layer.current) play(root.current, layer.current, before);
  }, [order, root, layer]);
}

// MARK: What a card reads from its chat

/** The chat's open question, among its newest messages. */
function openQuestion(messages: Message[] | undefined): Message | undefined {
  if (!messages) return undefined;
  for (let i = messages.length - 1; i >= Math.max(0, messages.length - 8); i--) {
    const m = messages[i];
    if (m.question && !isResolvedMenu(m)) return m;
  }
  return undefined;
}

const APPROVAL_BUTTON = /^a:[^:]+:(allow|deny)$/;

/** The chat's open permission dialog: the message with its Allow and Deny. */
function openApproval(messages: Message[] | undefined): Message | undefined {
  if (!messages) return undefined;
  for (let i = messages.length - 1; i >= Math.max(0, messages.length - 12); i--) {
    const m = messages[i];
    if (m.buttons.some((row) => row.some((b) => APPROVAL_BUTTON.test(b.data)))) return m;
  }
  return undefined;
}

const buttonOf = (message: Message, answer: "allow" | "deny"): Choice | undefined => message.buttons.flat().find((b) => b.data.endsWith(`:${answer}`) && APPROVAL_BUTTON.test(b.data));

// MARK: Cards

function ProjectSquare({ project }: { project: string }) {
  const color = useProjectColor(project);
  return <span className={cx("dash-square", ...colored(color))} style={colorStyle(color)} aria-hidden />;
}

function Todo({ done, total }: { done: number; total: number }) {
  return (
    <span className="dash-todo" title={`${done} of ${total} done`}>
      <span className="dash-todo__track" aria-hidden>
        <span className="dash-todo__fill" style={{ transform: `scaleX(${todoShare({ done, total })})` }} />
      </span>
      <span className="num">
        {done}/{total}
      </span>
    </span>
  );
}

const openChat = (topic?: string) => topic && store.show({ kind: "topic", topic });

/** One answer on a card; `answer` is what the keyboard presses it by. */
function AnswerButton({ answer, filled, title, onClick, children }: { answer: string; filled?: boolean; title?: string; onClick: () => void; children: React.ReactNode }) {
  return (
    <button type="button" className={cx("btn btn--sm dash-answer", filled ? "btn--primary" : "btn--secondary")} data-answer={answer} title={title} onClick={onClick}>
      {children}
    </button>
  );
}

/** A question's options or an approval's two answers, pressed on the card; anything more opens the chat. */
function Answers({ agent, onPressed }: { agent: OverviewAgent; onPressed: () => void }) {
  const question = useApp((s) => (agent.state === "question" && agent.topic ? openQuestion(s.state.messages[agent.topic]) : undefined));
  const approval = useApp((s) => (agent.state === "approval" && agent.topic ? openApproval(s.state.messages[agent.topic]) : undefined));
  const press = (button: Choice | undefined, message: Message) => {
    if (button && store.press(button, message)) onPressed();
  };
  const open = (
    <Button size="sm" variant="ghost" onClick={() => openChat(agent.topic)} disabled={!agent.topic}>
      Open
    </Button>
  );
  if (approval) {
    return (
      <div className="dash-answers">
        <AnswerButton answer="approve" filled onClick={() => press(buttonOf(approval, "allow"), approval)}>
          Approve
        </AnswerButton>
        <AnswerButton answer="deny" onClick={() => press(buttonOf(approval, "deny"), approval)}>
          Deny
        </AnswerButton>
      </div>
    );
  }
  const card = question ? questionCard(question) : undefined;
  // One question, one pick: the router submits it at once. Anything more is answered in the chat.
  if (question && card && card.submitsOnPick && !card.multi && card.options.length && (card.steps ?? 1) <= 1) {
    const options = [...card.options].sort((a, b) => Number(b.recommended) - Number(a.recommended));
    return (
      <div className="dash-answers">
        {options.map((option, index) => (
          <AnswerButton key={option.button.data} answer={String(index + 1)} filled={option.recommended} title={option.detail} onClick={() => press(option.button, question)}>
            {option.label}
          </AnswerButton>
        ))}
      </div>
    );
  }
  return <div className="dash-answers">{open}</div>;
}

interface CardProps {
  agent: OverviewAgent;
  /** The agent as the server sent it, which says when the card must draw again. */
  sig: string;
  cardKey: string;
  lane: LaneId;
  focused: boolean;
  onFocus: (key: string) => void;
  onConfirm: (c: Confirmation) => void;
  onAnswered: (key: string) => void;
  onShowTeam: (manager: string) => void;
}

const sameCard = (a: CardProps, b: CardProps) => a.sig === b.sig && a.cardKey === b.cardKey && a.lane === b.lane && a.focused === b.focused && a.onFocus === b.onFocus && a.onConfirm === b.onConfirm && a.onAnswered === b.onAnswered && a.onShowTeam === b.onShowTeam;

const AgentCard = memo(function AgentCard({ agent, cardKey, lane, focused, onFocus, onConfirm, onAnswered, onShowTeam }: CardProps) {
  const ref = useRef<HTMLDivElement>(null);
  const topic = useApp((s) => (agent.topic ? s.state.topics[agent.topic] : undefined));
  const resuming = useApp((s) => agent.state === "exited" && s.resuming.has(cardKey));
  const team = useApp((s) => {
    const t = agent.topic ? s.state.topics[agent.topic] : undefined;
    if (!t || s.simple) return undefined;
    if (isManager(t)) return teamBadge(true, teamSize(s.state, t.id));
    const first = managersOf(s.state, t.id)[0];
    return first ? teamBadge(false, 0, chat.displayName(s.state, first)) : undefined;
  });
  const menu = useMenu();
  const state: AgentState = resuming ? "starting" : agent.state;
  const ended = lane === "ended";
  const live: Topic | undefined = topic && topic.state !== "exited" ? topic : undefined;
  const tool = state === "running" && !!live?.tools?.some((t) => !t.done);
  const manages = !!topic && isManager(topic);
  useEffect(() => {
    if (focused && ref.current && !ref.current.contains(document.activeElement)) {
      ref.current.focus({ preventScroll: true });
      ref.current.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }, [focused]);

  const collapse = () => {
    const el = ref.current;
    if (!el) return onAnswered(cardKey);
    el.dataset.collapsing = "1";
    el.style.overflow = "hidden";
    const height = el.offsetHeight;
    const out = el.animate([{ height: `${height}px`, opacity: 1, marginBottom: "0px" }, { height: "0px", opacity: 0, marginBottom: `-${CARD_GAP}px`, paddingTop: "0px", paddingBottom: "0px" }], { duration: COLLAPSE_MS, easing: "ease-out", fill: "forwards" });
    out.onfinish = () => onAnswered(cardKey);
  };

  const resume = () =>
    onConfirm(resumeConfirmation({ id: agent.id, provider: agent.provider, project: agent.project, title: agent.title, state: "exited", updatedMs: agent.updated_ms, exited: true, conversationKey: agent.conversation_key, topic: agent.topic, kept: false, ephemeral: false }));
  const items: MenuItem[] = [
    ...(agent.topic ? [{ label: "Open chat", icon: <MessageSquareText size={15} />, onSelect: () => openChat(agent.topic) }] : []),
    ...(live ? [{ label: "View terminal", icon: <SquareTerminal size={15} />, onSelect: () => store.inspect("terminal", live.id) }] : []),
    ...(manages && topic ? [{ label: "Show team", icon: <UsersRound size={15} />, onSelect: () => onShowTeam(topic.id) }] : []),
    ...(ended && agent.id && !resuming ? [{ label: "Resume", icon: <RotateCcw size={15} />, onSelect: resume }] : []),
    ...(live && !live.shared && !live.master ? [{ label: live.declared ? "Pause agent" : "Stop agent", icon: <StopCircle size={15} />, danger: true, onSelect: () => onConfirm(stopConfirmation(live)) }] : []),
  ];

  let line: React.ReactNode = null;
  if (state === "question") {
    line = (
      <p className="dash-card__line">
        <span className="dash-card__kicker tone-ask-text">Question</span> {agent.detail}
      </p>
    );
  } else if (state === "approval") {
    line = (
      <p className="dash-card__line">
        <span className="dash-card__kicker tone-alarm-text">Approval</span> <code className="dash-card__code">{agent.detail}</code>
      </p>
    );
  } else if (state === "running" || state === "starting") {
    const text = tool && live?.tools ? toolText(live.tools.filter((t) => !t.done).at(-1)!) : agent.detail;
    if (text) line = <p className={cx("dash-card__line", tool && "is-mono")}>{text}</p>;
  } else if (!ended) {
    const reply = lastReply(agent);
    if (reply) line = <p className="dash-card__line">{reply}</p>;
  }

  return (
    <div
      ref={ref}
      className={cx("dash-card", `is-${lane}`, focused && "is-focused")}
      data-card={cardKey}
      data-lane={lane}
      role="group"
      aria-label={agent.title}
      tabIndex={focused ? 0 : -1}
      onFocus={(event) => event.target === event.currentTarget && onFocus(cardKey)}
      onClick={(event) => {
        if ((event.target as Element).closest("button, a, .menu-layer")) return;
        onFocus(cardKey);
        if (agent.topic) openChat(agent.topic);
        else if (items.length) menu.fromContext(event);
      }}
      onContextMenu={items.length ? menu.fromContext : undefined}
      onPointerDown={items.length ? menu.fromHold : undefined}
    >
      <div className="dash-card__head">
        <StateGlyph state={state} size={10} />
        <span className="dash-card__title">{agent.title}</span>
        <Age ms={agent.updated_ms} />
        {ended && items.length > 0 && (
          <button type="button" className="icon-button dash-card__more" onClick={menu.fromButton} aria-label={`Actions for ${agent.title}`} aria-haspopup="menu">
            <MoreHorizontal size={15} />
          </button>
        )}
      </div>
      {line}
      {!ended && (
        <div className="dash-card__meta">
          {agent.project && (
            <span className="dash-meta is-project">
              <ProjectSquare project={agent.project} />
              <span className="dash-meta__name">{agent.project}</span>
            </span>
          )}
          {agent.provider && (
            <span className="dash-meta">
              <ProviderIcon provider={agent.provider} size={12} />
            </span>
          )}
          {agent.todo && agent.todo.total > 0 && (
            <span className="dash-meta">
              <Todo done={agent.todo.done} total={agent.todo.total} />
            </span>
          )}
          {team && <span className="dash-meta dash-team">{team}</span>}
          {agent.schedule && (
            <span className="dash-meta dash-schedule" title={`Started by the schedule ${agent.schedule}`}>
              ⏱ <span className="dash-schedule__id">{agent.schedule}</span>
            </span>
          )}
          <span className="dash-card__actions">
            {agent.topic && (
              <button type="button" className="icon-button" onClick={() => openChat(agent.topic)} aria-label={`Open ${agent.title}`} title="Open">
                <MessageSquareText size={14} />
              </button>
            )}
            {live && (
              <button type="button" className="icon-button" onClick={() => store.inspect("terminal", live.id)} aria-label={`Terminal of ${agent.title}`} title="Terminal">
                <SquareTerminal size={14} />
              </button>
            )}
            {manages && topic && (
              <button type="button" className="icon-button" onClick={() => onShowTeam(topic.id)} aria-label={`Show the team of ${agent.title}`} title="Show team">
                <UsersRound size={14} />
              </button>
            )}
            {live && !live.shared && !live.master && (
              <button type="button" className="icon-button" onClick={() => onConfirm(stopConfirmation(live))} aria-label={`Stop ${agent.title}`} title="Stop">
                <StopCircle size={14} />
              </button>
            )}
          </span>
        </div>
      )}
      {lane === "needs" && <Answers agent={agent} onPressed={collapse} />}
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} />}
    </div>
  );
}, sameCard);

// MARK: Lanes

interface LaneProps {
  overview: Overview;
  id: LaneId;
  keys: string[];
  agents: Map<string, { agent: OverviewAgent; sig: string }>;
  focused?: string;
  onFocus: (key: string) => void;
  onConfirm: (c: Confirmation) => void;
  onAnswered: (key: string) => void;
  onShowTeam: (manager: string) => void;
}

function Cards({ id, keys, agents, focused, onFocus, onConfirm, onAnswered, onShowTeam }: Omit<LaneProps, "overview">) {
  if (!keys.length) return <p className="dash-lane__empty">{EMPTY[id]}</p>;
  return (
    <>
      {keys.map((key) => {
        const held = agents.get(key);
        return held ? <AgentCard key={key} agent={held.agent} sig={held.sig} cardKey={key} lane={id} focused={focused === key} onFocus={onFocus} onConfirm={onConfirm} onAnswered={onAnswered} onShowTeam={onShowTeam} /> : null;
      })}
    </>
  );
}

function LaneColumn(props: LaneProps) {
  return (
    <section className={cx("dash-lane", `is-${props.id}`)} aria-label={laneTitle[props.id]}>
      <header className="dash-lane__head">
        <StateGlyph state={LANE_STATE[props.id]} size={10} mono={props.id !== "needs"} />
        <h2>{laneTitle[props.id]}</h2>
        <Count value={props.keys.length} />
      </header>
      <div className="dash-lane__list">
        <Cards {...props} />
      </div>
    </section>
  );
}

// MARK: Around the lanes

function SearchField({ query, onChange, field }: { query: string; onChange: (q: string) => void; field: React.RefObject<HTMLInputElement | null> }) {
  return (
    <label className="dash-search">
      <Search size={14} aria-hidden />
      <input
        ref={field}
        type="search"
        value={query}
        placeholder="Search agents"
        aria-label="Search agents"
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            onChange("");
            e.currentTarget.blur();
          }
        }}
      />
      {query && (
        <button type="button" className="icon-button dash-search__clear" onClick={() => onChange("")} aria-label="Clear the search">
          <X size={13} />
        </button>
      )}
    </label>
  );
}

function ProviderMenu({ providers, chosen, onChange }: { providers: string[]; chosen: string[]; onChange: (providers: string[]) => void }) {
  const menu = useMenu();
  const button = useRef<HTMLButtonElement>(null);
  const items: MenuItem[] = [
    { label: "Any provider", selected: !chosen.length, onSelect: () => onChange([]) },
    ...providers.map((p) => ({ label: providerName(p), icon: <ProviderIcon provider={p} size={13} />, selected: chosen.includes(p), onSelect: () => onChange(chosen.includes(p) ? chosen.filter((c) => c !== p) : [...chosen, p]) })),
  ];
  return (
    <>
      <button ref={button} type="button" className={cx("dash-chip", chosen.length > 0 && "is-on")} onClick={menu.fromButton} aria-haspopup="menu">
        {chosen.length ? chosen.map(providerName).join(", ") : "Any provider"}
        <ChevronDown size={13} aria-hidden />
      </button>
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} within={button.current?.closest("dialog")} />}
    </>
  );
}

/** A manager's name, as the chat list gives it. */
const useChatName = (id: string) => useApp((s) => (s.state.topics[id] ? chat.displayName(s.state, id) : id));

function TeamMenu({ managers, chosen, onChange }: { managers: string[]; chosen: string[]; onChange: (managers: string[]) => void }) {
  const menu = useMenu();
  const button = useRef<HTMLButtonElement>(null);
  const names = useApp((s) => [...new Set([...managers, ...chosen])].map((m) => `${m}\t${s.state.topics[m] ? chat.displayName(s.state, m) : m}`).join("\n"));
  const listed = names ? names.split("\n").map((line) => line.split("\t") as [string, string]) : [];
  const name = (m: string) => listed.find(([id]) => id === m)?.[1] ?? m;
  const items: MenuItem[] = [
    { label: "Any team", selected: !chosen.length, onSelect: () => onChange([]) },
    ...listed.map(([id, title]) => ({ label: title, icon: <UsersRound size={13} />, selected: chosen.includes(id), onSelect: () => onChange(chosen.includes(id) ? chosen.filter((c) => c !== id) : [...chosen, id]) })),
  ];
  return (
    <>
      <button ref={button} type="button" className={cx("dash-chip", chosen.length > 0 && "is-on")} onClick={menu.fromButton} aria-haspopup="menu" disabled={!listed.length}>
        <UsersRound size={13} aria-hidden />
        {chosen.length ? chosen.map(name).join(", ") : "Any team"}
        <ChevronDown size={13} aria-hidden />
      </button>
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} within={button.current?.closest("dialog")} />}
    </>
  );
}

function TeamChip({ manager, onRemove }: { manager: string; onRemove: () => void }) {
  const name = useChatName(manager);
  return <FilterChip label={`Team: ${name}`} onRemove={onRemove} />;
}

function FilterChip({ label, onRemove }: { label: string; onRemove: () => void }) {
  return (
    <span className="dash-chip is-on dash-active">
      {label}
      <button type="button" className="dash-active__remove" onClick={onRemove} aria-label={`Remove ${label}`}>
        <X size={12} aria-hidden />
      </button>
    </span>
  );
}

/** Every filter that narrows the dashboard as a chip that removes it, and Clear. */
function ActiveFilters({ filter, onChange, sheet = false }: { filter: Filter; onChange: (f: Filter) => void; sheet?: boolean }) {
  if (!narrowed(filter)) return null;
  const without = (key: "projects" | "providers" | "managers", value: string) => onChange({ ...filter, [key]: filter[key].filter((v) => v !== value) });
  return (
    <div className={cx("dash-filters dash-actives", sheet && "is-sheet")} role="group" aria-label="Active filters">
      {filter.projects.map((p) => (
        <FilterChip key={`p-${p}`} label={`Project: ${p}`} onRemove={() => without("projects", p)} />
      ))}
      {filter.providers.map((p) => (
        <FilterChip key={`v-${p}`} label={`Provider: ${providerName(p)}`} onRemove={() => without("providers", p)} />
      ))}
      {filter.managers.map((m) => (
        <TeamChip key={`t-${m}`} manager={m} onRemove={() => without("managers", m)} />
      ))}
      {filter.query.trim() && <FilterChip label={`Search: ${filter.query.trim()}`} onRemove={() => onChange({ ...filter, query: "" })} />}
      <button type="button" className="dash-clear" onClick={() => onChange(NO_FILTER)}>
        Clear
      </button>
    </div>
  );
}

function ProjectChips({ projects, chosen, onChange }: { projects: string[]; chosen: string[]; onChange: (projects: string[]) => void }) {
  return (
    <>
      <button type="button" className={cx("dash-chip", !chosen.length && "is-on")} aria-pressed={!chosen.length} onClick={() => onChange([])}>
        All projects
      </button>
      {projects.map((p) => {
        const on = chosen.includes(p);
        return (
          <button key={p} type="button" className={cx("dash-chip", on && "is-on")} aria-pressed={on} onClick={() => onChange(on ? chosen.filter((c) => c !== p) : [...chosen, p])}>
            <ProjectSquare project={p} />
            {p}
          </button>
        );
      })}
    </>
  );
}

/** The plan's limits for the Master: how much of each window is used. */
function Usage() {
  const topics = useApp((s) => s.state.topics);
  const topic = useMemo(() => (topics ? store.masterTopic : undefined), [topics]);
  const [info, setInfo] = useState<AgentInfo>();
  const [open, setOpen] = useState(false);
  const linked = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (!topic || !linked) return;
    let alive = true;
    const load = async () => {
      const result = await store.agentInfo(topic, true);
      if (alive && "info" in result) setInfo(result.info);
    };
    void load();
    const timer = setInterval(load, 120_000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [topic, linked]);
  const close = useCallback(() => setOpen(false), []);
  if (!info || !topic) return null;
  const limits = info.limits.slice(0, 2);
  return (
    <>
      <button type="button" className="dash-strip__part dash-usage" onClick={() => setOpen(true)} aria-label="Usage">
        <span className="dash-strip__label">{providerName(info.provider)}</span>
        {limits.length ? (
          limits.map((limit, index) => {
            const percent = Math.round(limit.usedPercent);
            return (
              <span key={`${limit.name}-${index}`} className="dash-usage__limit">
                <Meter percent={percent} label={limit.name} text={`${percent}% used`} />
                <span className="num">{percent}%</span>
                <span className="dash-strip__faint">{shortLimit(limit)}</span>
              </span>
            );
          })
        ) : (
          <span className="dash-strip__faint">{info.supported ? "No limits recorded" : "Usage not readable"}</span>
        )}
      </button>
      {open && <UsageDialog topic={topic} onClose={close} />}
    </>
  );
}

/** A coming run's time, briefly: the hour today, else its day too. */
const runAt = (ms: number, now: number, zone?: string) => when(ms, now, zone).split(" · ")[0];

/** One line along the bottom: the next runs, today's tasks, and usage; each opens its screen. */
function Strip({ overview }: { overview: Overview }) {
  const now = useNow();
  const next = overview.schedules.available ? overview.schedules.next.slice(0, 3) : [];
  const tasks = overview.tasks.available ? overview.tasks.items : [];
  const zone = overview.tasks.timezone || undefined;
  const overdue = tasks.filter((t) => t.overdue).length;
  return (
    <section className="dash-strip" aria-label="Coming up">
      <button type="button" className="dash-strip__part" onClick={() => store.show({ kind: "schedules" })} aria-label="Next runs">
        <span className="dash-strip__label">Next</span>
        {next.length ? (
          next.map((s) => (
            <span key={s.id} className="dash-strip__item">
              {s.next_ms !== undefined && <span className="num">{runAt(s.next_ms, now, zone)}</span>} {s.id}
              {s.project && <span className="dash-strip__faint"> · {s.project}</span>}
            </span>
          ))
        ) : (
          <span className="dash-strip__faint">Nothing scheduled</span>
        )}
      </button>
      <button type="button" className="dash-strip__part" onClick={() => store.show({ kind: "tasks" })} aria-label="Today's tasks">
        <span className="dash-strip__label">Today</span>
        {tasks.length ? (
          <>
            <span className="num">{tasks.length}</span>
            {overdue > 0 && <span className="tone-alarm-text">{overdue} overdue</span>}
            {tasks.slice(0, 2).map((t) => (
              <span key={t.id} className={cx("dash-strip__item", t.overdue && "tone-alarm-text")}>
                {t.title}
              </span>
            ))}
          </>
        ) : (
          <span className="dash-strip__faint">{overview.tasks.available ? "Nothing due" : "Tasks are off"}</span>
        )}
      </button>
      <Usage />
    </section>
  );
}

/** A phone's Needs you page ends with what comes up: the next runs and today's tasks. */
function ComingUp({ overview }: { overview: Overview }) {
  const now = useNow();
  const next = overview.schedules.available ? overview.schedules.next.slice(0, 3) : [];
  const tasks = overview.tasks.available ? overview.tasks.items : [];
  const zone = overview.tasks.timezone || undefined;
  if (!next.length && !tasks.length) return null;
  return (
    <section className="dash-coming" aria-label="Coming up">
      <h2>Coming up</h2>
      <ul>
        {next.map((s) => (
          <li key={`run-${s.id}`}>
            <a href={`#/schedule/${encodeURIComponent(s.id)}`}>
              <span className="num dash-coming__when">{s.next_ms !== undefined ? runAt(s.next_ms, now, zone) : ""}</span>
              <span className="dash-coming__what">
                {s.id}
                {s.project && <span className="dash-strip__faint"> · {s.project}</span>}
              </span>
            </a>
          </li>
        ))}
        {tasks.map((t) => (
          <li key={`task-${t.id}`}>
            <a href={`#/task/${encodeURIComponent(t.id)}`}>
              <span className={cx("num dash-coming__when", t.overdue && "tone-alarm-text")}>{taskDue(t, zone, now)}</span>
              <span className="dash-coming__what">{t.title}</span>
            </a>
          </li>
        ))}
      </ul>
    </section>
  );
}

// MARK: The dashboard

/** The overview at home: the dashboard on a desktop; on a phone, home is the chat list and this opens from it. */
export function Home({ narrow }: { narrow: boolean }) {
  const home = useApp((s) => s.route.kind === "home");
  return narrow && home ? null : <DashboardScreen narrow={narrow} />;
}

function DashboardScreen({ narrow }: { narrow: boolean }) {
  useOverview();
  const overview = useApp((s) => s.overview);
  const json = useApp((s) => s.overviewJson);
  const error = useApp((s) => s.overviewError);
  // Each device keeps its own filter.
  const [filter, setFilter] = useState<Filter>(() => keptFilter(readLocal<unknown>("dashboardFilter", null)));
  useEffect(() => writeLocal("dashboardFilter", narrowed(filter) ? filter : null), [filter]);
  // Every chat's managers, which the team filter follows to any depth.
  const topics = useApp((s) => s.state.topics);
  const teams = useMemo(() => {
    const map: Record<string, string[]> = {};
    for (const t of Object.values(topics)) if (t.managers?.length) map[t.id] = t.managers;
    return map;
  }, [topics]);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [newAgent, setNewAgent] = useState(false);
  const [filtering, setFiltering] = useState(false);
  const [focused, setFocused] = useState<string>();
  /** Cards answered here, collapsed until the overview moves them on, by when. */
  const [answered, setAnswered] = useState<ReadonlyMap<string, number>>(new Map());
  const search = useRef<HTMLInputElement>(null);
  const root = useRef<HTMLElement>(null);
  const layer = useRef<HTMLDivElement>(null);

  const dashboard: Lanes | undefined = useMemo(() => (json ? dashboardLanes(json, filter, teams) : undefined), [json, filter, teams]);
  // Each agent by its card's key, with what it was sent as, so a card draws again only when it changed.
  const agents = useMemo(() => {
    const map = new Map<string, { agent: OverviewAgent; sig: string }>();
    if (!overview || !dashboard) return map;
    for (const lane of dashboard.lanes) {
      for (const card of lane.cards) {
        const agent = cardAgent(overview, card);
        if (agent) map.set(card.key, { agent, sig: signature(agent, lane.id) });
      }
    }
    return map;
  }, [overview, dashboard]);
  const lanes = useMemo(() => LANES.map((id) => ({ id, keys: (dashboard?.lanes.find((l) => l.id === id)?.cards ?? []).map((c) => c.key).filter((k) => !(id === "needs" && answered.has(k))) })), [dashboard, answered]);

  // An answered card stays collapsed while the overview still has it asking, at most RESTORE_MS; then it comes back.
  useEffect(() => {
    if (!overview || !answered.size) return;
    const asking = new Set(overview.attention.map(keyOf));
    const prune = () => {
      const now = Date.now();
      setAnswered((held) => {
        const kept = new Map([...held].filter(([key, at]) => asking.has(key) && now - at < RESTORE_MS));
        return kept.size === held.size ? held : kept;
      });
    };
    prune();
    const oldest = Math.min(...answered.values());
    const timer = setTimeout(prune, Math.max(0, oldest + RESTORE_MS - Date.now()) + 50);
    return () => clearTimeout(timer);
  }, [overview, answered]);

  const onAnswered = useCallback((key: string) => setAnswered((held) => new Map(held).set(key, Date.now())), []);
  const onFocus = useCallback((key: string) => setFocused(key), []);
  const onConfirm = useCallback((c: Confirmation) => setConfirm(c), []);
  const onShowTeam = useCallback((manager: string) => setFilter((f) => ({ ...f, managers: [manager] })), []);

  const order = dashboard ? `${narrow}|${lanes.map((l) => `${l.id}:${l.keys.join(",")}`).join("|")}` : "";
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
      if (event.key === "/") {
        event.preventDefault();
        search.current?.focus();
        return;
      }
      const all = lanesRef.current;
      const at = focusedRef.current;
      const laneIndex = at ? all.findIndex((l) => l.keys.includes(at)) : -1;
      const cardIndex = laneIndex >= 0 ? all[laneIndex].keys.indexOf(at!) : -1;
      const focus = (key?: string) => key && setFocused(key);
      switch (event.key) {
        case "ArrowLeft":
        case "ArrowRight": {
          event.preventDefault();
          const step = event.key === "ArrowRight" ? 1 : -1;
          for (let i = (laneIndex < 0 ? (step > 0 ? -1 : all.length) : laneIndex) + step; i >= 0 && i < all.length; i += step) {
            if (all[i].keys.length) return focus(all[i].keys[Math.min(Math.max(0, cardIndex), all[i].keys.length - 1)]);
          }
          return;
        }
        case "ArrowDown":
        case "ArrowUp": {
          event.preventDefault();
          if (laneIndex < 0) return focus(all.find((l) => l.keys.length)?.keys[0]);
          const keys = all[laneIndex].keys;
          return focus(keys[Math.min(keys.length - 1, Math.max(0, cardIndex + (event.key === "ArrowDown" ? 1 : -1)))]);
        }
        case "Escape":
          if (filter.query) setFilter((f) => ({ ...f, query: "" }));
          return;
      }
      if (!at) return;
      const card = root.current?.querySelector<HTMLElement>(`[data-card="${CSS.escape(at)}"]`);
      const held = agents.get(at)?.agent;
      if (event.key === "Enter") {
        event.preventDefault();
        if (held?.topic) openChat(held.topic);
        return;
      }
      if (event.key === "t") {
        const live = held?.topic ? store.state.topics[held.topic] : undefined;
        if (live && live.state !== "exited") store.inspect("terminal", live.id);
        return;
      }
      const answer = /^[1-3]$/.test(event.key) ? event.key : event.key === "a" ? "approve" : event.key === "d" ? "deny" : undefined;
      if (answer) card?.querySelector<HTMLButtonElement>(`[data-answer="${answer}"]`)?.click();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [agents, filter.query]);

  const setQuery = (query: string) => setFilter((f) => ({ ...f, query }));
  const head = (
    <header className="dash-top">
      <h1>Overview</h1>
      {overview && !narrow && <p className="dash-verdict">{verdict(overview)}</p>}
      <SearchField query={filter.query} onChange={setQuery} field={search} />
      {narrow ? (
        <Button size="sm" variant="ghost" icon={<ListFilter size={16} />} label="Filter" pressed={filter.projects.length + filter.providers.length + filter.managers.length > 0} onClick={() => setFiltering(true)} />
      ) : (
        <Button size="sm" variant="primary" icon={<Plus size={15} />} onClick={() => setNewAgent(true)}>
          New agent
        </Button>
      )}
    </header>
  );

  let body: React.ReactNode;
  if (!overview || !dashboard) {
    body = error ? (
      <Empty title="The overview is unavailable">{error}</Empty>
    ) : (
      <div className="dash-loading" aria-busy="true">
        <SkeletonRows count={4} label="Reading the overview" />
      </div>
    );
  } else if (narrow) {
    body = <Pager overview={overview} lanes={lanes} opening={openingLane(dashboard)} agents={agents} focused={focused} onFocus={onFocus} onConfirm={onConfirm} onAnswered={onAnswered} onShowTeam={onShowTeam} />;
  } else {
    body = (
      <>
        <div className="dash-filters" role="toolbar" aria-label="Filters">
          <ProjectChips projects={dashboard.projects} chosen={filter.projects} onChange={(projects) => setFilter((f) => ({ ...f, projects }))} />
          <ProviderMenu providers={dashboard.providers} chosen={filter.providers} onChange={(providers) => setFilter((f) => ({ ...f, providers }))} />
          <TeamMenu managers={dashboard.managers} chosen={filter.managers} onChange={(managers) => setFilter((f) => ({ ...f, managers }))} />
        </div>
        <ActiveFilters filter={filter} onChange={setFilter} />
        <Notices overview={overview} />
        <div className="dash-lanes">
          {lanes.map((lane) => (
            <LaneColumn key={lane.id} overview={overview} id={lane.id} keys={lane.keys} agents={agents} focused={focused} onFocus={onFocus} onConfirm={onConfirm} onAnswered={onAnswered} onShowTeam={onShowTeam} />
          ))}
        </div>
        <Strip overview={overview} />
      </>
    );
  }
  return (
    <main ref={root} className={cx("screen dash", narrow && "is-phone")} aria-label="Overview">
      {head}
      {error && overview && <p className="dash-stale">Not current: {error}</p>}
      {body}
      <div ref={layer} className="dash-ghosts" aria-hidden />
      <div className="dash-ghosts is-under" aria-hidden />
      {filtering && dashboard && (
        <Dialog title="Filter" onClose={() => setFiltering(false)} className="dash-filter-sheet">
          <div className="dash-filters is-sheet" role="toolbar" aria-label="Filters">
            <ProjectChips projects={dashboard.projects} chosen={filter.projects} onChange={(projects) => setFilter((f) => ({ ...f, projects }))} />
          </div>
          <div className="dash-filters is-sheet">
            <ProviderMenu providers={dashboard.providers} chosen={filter.providers} onChange={(providers) => setFilter((f) => ({ ...f, providers }))} />
            <TeamMenu managers={dashboard.managers} chosen={filter.managers} onChange={(managers) => setFilter((f) => ({ ...f, managers }))} />
          </div>
          <ActiveFilters filter={filter} onChange={setFilter} sheet />
        </Dialog>
      )}
      {newAgent && <NewChat onClose={() => setNewAgent(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}

/** A phone's lanes as pages to swipe between, under tabs whose underline follows the swipe. */
function Pager({ overview, lanes, opening, ...rest }: { overview: Overview; lanes: { id: LaneId; keys: string[] }[]; opening: LaneId; agents: LaneProps["agents"]; focused?: string; onFocus: (key: string) => void; onConfirm: (c: Confirmation) => void; onAnswered: (key: string) => void; onShowTeam: (manager: string) => void }) {
  const pager = useRef<HTMLDivElement>(null);
  const line = useRef<HTMLSpanElement>(null);
  const [page, setPage] = useState(() => LANES.indexOf(opening));
  // Opens on Needs you when anything needs the owner, else Working.
  useLayoutEffect(() => {
    const el = pager.current;
    if (el) el.scrollLeft = LANES.indexOf(opening) * el.clientWidth;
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
  return (
    <>
      <Notices overview={overview} />
      <div className="dash-tabs" role="tablist" aria-label="Lanes">
        {lanes.map((lane, index) => (
          <button key={lane.id} type="button" role="tab" aria-selected={page === index} className={cx("dash-tab", page === index && "is-on")} onClick={() => go(index)}>
            {lane.id === "ended" ? "Ended" : laneTitle[lane.id]}
            {lane.id !== "ended" && <Count value={lane.keys.length} />}
          </button>
        ))}
        <span ref={line} className="dash-tabs__line" aria-hidden />
      </div>
      <div ref={pager} className="dash-pager" onScroll={follow}>
        {lanes.map((lane) => (
          <section key={lane.id} className={cx("dash-page", `is-${lane.id}`)} role="tabpanel" aria-label={laneTitle[lane.id]}>
            <Cards id={lane.id} keys={lane.keys} {...rest} />
            {lane.id === "needs" && <ComingUp overview={overview} />}
          </section>
        ))}
      </div>
    </>
  );
}
