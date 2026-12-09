// The `agent` element: the app's own agent card. The plugin sends the overview's
// entry; the card adds what the app holds from the chat (the state glyph, the
// running tool, the team badge, the open question's or approval's answers) and
// the app's own Open chat, Terminal, Stop, and Resume. The plugin's `actions`
// are extra buttons, such as Show team.
import { MessageSquareText, MoreHorizontal, OctagonX, RotateCcw, SquareTerminal, StopCircle } from "lucide-react";
import { memo, useEffect, useRef } from "react";
import * as chat from "../../kit/chatState";
import { type AgentState, type Choice, type Message, type Topic, toolText } from "../../kit/models";
import { type OverviewAgent } from "../../kit/overview";
import { isResolvedMenu, questionCard } from "../../kit/question";
import { isManager, managersOf, teamSize } from "../../kit/teams";
import { type UiOn, lastReply, teamBadge, todoShare } from "../../kit/ui";
import { store, useApp } from "../../model/store";
import { forceStopConfirmation, restartItem, restartable, resumeConfirmation, stopConfirmation, stopItem, useStopControl } from "../chatActions";
import { Button, type Confirmation, LimitedWords, Menu, type MenuItem, ProviderIcon, StateGlyph, colorStyle, colored, cx, useMenu, useProjectColor } from "../common";
import { Age } from "./motion";
import { UiIcon } from "./icons";

const COLLAPSE_MS = 250;
/** The gap between cards, which a collapsing card takes with it. */
const CARD_GAP = 8;

/** One of the plugin's extra buttons on a card. */
export interface CardAction {
  label: string;
  icon?: { symbol?: string };
  on: UiOn;
  /** Its place among the node's `actions`, which a plugin call names. */
  item: number;
  /** Its accessible name, `{title}` standing for the agent's. */
  aria?: string;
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

// MARK: Pieces

export function ProjectSquare({ project }: { project: string }) {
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

/** A question's options or an approval's two answers, pressed on the card through the app's question path; anything more opens the chat. */
function Answers({ agent, onPressed }: { agent: OverviewAgent; onPressed: () => void }) {
  const question = useApp((s) => (agent.state === "question" && agent.topic ? openQuestion(s.state.messages[agent.topic]) : undefined));
  const approval = useApp((s) => (agent.state === "approval" && agent.topic ? openApproval(s.state.messages[agent.topic]) : undefined));
  const press = (button: Choice | undefined, message: Message) => {
    if (button && store.press(button, message)) onPressed();
  };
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
  return (
    <div className="dash-answers">
      <Button size="sm" variant="ghost" onClick={() => openChat(agent.topic)} disabled={!agent.topic}>
        Open
      </Button>
    </div>
  );
}

// MARK: The card

export interface CardProps {
  agent: OverviewAgent;
  /** Its node's key: the card's identity, kept as it moves. */
  cardKey: string;
  /** The column it is in (a lane's `id`), which styles it; none outside lanes. */
  lane?: string;
  answers: boolean;
  actions: readonly CardAction[];
  focused: boolean;
  onFocus: (key: string) => void;
  onConfirm: (c: Confirmation) => void;
  onAnswered: (key: string) => void;
  onAction: (action: CardAction) => void;
}

const sameCard = (a: CardProps, b: CardProps) =>
  a.agent === b.agent && a.cardKey === b.cardKey && a.lane === b.lane && a.answers === b.answers && a.actions === b.actions && a.focused === b.focused && a.onFocus === b.onFocus && a.onConfirm === b.onConfirm && a.onAnswered === b.onAnswered && a.onAction === b.onAction;

export const AgentCard = memo(function AgentCard({ agent, cardKey, lane, answers, actions, focused, onFocus, onConfirm, onAnswered, onAction }: CardProps) {
  const ref = useRef<HTMLDivElement>(null);
  const topic = useApp((s) => (agent.topic ? s.state.topics[agent.topic] : undefined));
  const resuming = useApp((s) => agent.state === "exited" && s.resuming.has(agent.conversation_key || agent.id));
  const team = useApp((s) => {
    const t = agent.topic ? s.state.topics[agent.topic] : undefined;
    if (!t || s.simple) return undefined;
    if (isManager(t)) return teamBadge(true, teamSize(s.state, t.id));
    const first = managersOf(s.state, t.id)[0];
    return first ? teamBadge(false, 0, chat.displayName(s.state, first)) : undefined;
  });
  const menu = useMenu();
  const state: AgentState = resuming ? "starting" : agent.state;
  const ended = agent.state === "exited";
  const live: Topic | undefined = topic && topic.state !== "exited" ? topic : undefined;
  const forcing = useApp((s) => !!live && s.forceStopping.has(live.id));
  const stopControl = useStopControl(live?.stoppingMs);
  const restarting = useApp((s) => !!live && s.restarting.has(live.id));
  const tool = state === "running" && !!live?.tools?.some((t) => !t.done);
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
    onConfirm(resumeConfirmation({ id: agent.id, provider: agent.provider, project: agent.project, title: agent.title, state: "exited", updatedMs: agent.updated_ms, exited: true, conversationKey: agent.conversation_key, topic: agent.topic, muted: false, kept: false, ephemeral: false }));
  const items: MenuItem[] = [
    ...(agent.topic ? [{ label: "Open chat", icon: <MessageSquareText size={15} />, onSelect: () => openChat(agent.topic) }] : []),
    ...(live ? [{ label: "View terminal", icon: <SquareTerminal size={15} />, onSelect: () => store.inspect(live.id) }] : []),
    ...actions.map((a) => ({ label: a.label, icon: <UiIcon icon={a.icon} size={15} />, onSelect: () => onAction(a) })),
    ...(ended && agent.id && !resuming ? [{ label: "Resume", icon: <RotateCcw size={15} />, onSelect: resume }] : []),
    ...(restartable(live, false) ? [restartItem(live.id, restarting, onConfirm)] : []),
    ...(live && !live.shared && !live.master ? [stopItem(live.id, stopControl, { label: live.declared ? "Pause agent" : "Stop agent", icon: <StopCircle size={15} />, danger: true, onSelect: () => onConfirm(stopConfirmation(live)) }, forcing, onConfirm)] : []),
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
  } else if (state === "limited") {
    line = (
      <p className="dash-card__line tone-limit-text">
        <LimitedWords resetsMs={live?.limitResetsMs} />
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
      className={cx("dash-card", lane ? `is-${lane}` : ended && "is-ended", focused && "is-focused")}
      data-card={cardKey}
      data-lane={lane ?? ""}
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
          {team && (
            <span className="dash-meta dash-team">
              <span className="dash-meta__name">{team}</span>
            </span>
          )}
          {agent.schedule && (
            <span className="dash-meta dash-schedule" title={`Started by the schedule ${agent.schedule}`}>
              ⏱ <span className="dash-schedule__id dash-meta__name">{agent.schedule}</span>
            </span>
          )}
          <span className="dash-card__actions">
            {agent.topic && (
              <button type="button" className="icon-button" onClick={() => openChat(agent.topic)} aria-label={`Open ${agent.title}`} title="Open">
                <MessageSquareText size={14} />
              </button>
            )}
            {live && (
              <button type="button" className="icon-button" onClick={() => store.inspect(live.id)} aria-label={`Terminal of ${agent.title}`} title="Terminal">
                <SquareTerminal size={14} />
              </button>
            )}
            {actions.map((a) => (
              <button key={a.label} type="button" className="icon-button" onClick={() => onAction(a)} aria-label={a.aria ? a.aria.replaceAll("{title}", agent.title) : `${a.label}: ${agent.title}`} title={a.label}>
                <UiIcon icon={a.icon} size={14} />
              </button>
            ))}
            {live && !live.shared && !live.master && (
              stopControl.phase === "force_stop" ? (
                <button type="button" className="icon-button" onClick={() => onConfirm(forceStopConfirmation(live.id))} disabled={forcing} aria-label={`Force stop ${agent.title}`} title={stopControl.label}>
                  <OctagonX size={14} />
                </button>
              ) : (
                <button type="button" className="icon-button" onClick={() => onConfirm(stopConfirmation(live))} disabled={stopControl.phase === "stopping"} aria-label={stopControl.phase === "stopping" ? `${stopControl.label}: ${agent.title}` : `Stop ${agent.title}`} title={stopControl.label}>
                  <StopCircle size={14} />
                </button>
              )
            )}
          </span>
        </div>
      )}
      {answers && <Answers agent={agent} onPressed={collapse} />}
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} />}
    </div>
  );
}, sameCard);
