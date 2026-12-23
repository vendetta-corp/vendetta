// The `agent` element: the app's own agent card, the chat list's row opened up. The
// plugin sends the overview's entry; the card adds what the app holds from the chat
// (its state, what it waits for, the running tool, where it runs, its subagents and
// manager, the open question's or approval's answers) and the app's own Open chat,
// Terminal, Stop, and Resume. The plugin's `actions` are extra buttons, such as Show team.
import { allows, groupTitle, parseShared } from "../../kit/sharing";
import { ChevronDown, ChevronUp, Clock, CornerDownLeft, Folder, FolderPlus, Hand, MessageSquareText, MoreHorizontal, OctagonX, Pin, RotateCcw, SquareTerminal, StopCircle, Trash2 } from "lucide-react";
import { memo, useEffect, useLayoutEffect, useRef, useState } from "react";
import * as chat from "../../kit/chatState";
import { type AgentState, type Choice, type Message, type Topic, stateLabel, waitsOnOwner } from "../../kit/models";
import { type OverviewAgent } from "../../kit/overview";
import { questionCard } from "../../kit/question";
import { type UiAsk, type UiOn, lastReply, todoShare } from "../../kit/ui";
import { store, useApp } from "../../model/store";
import { useAnswerGuard } from "../answerGuard";
import { deleteConfirmation, forceStopConfirmation, resumeConfirmation, stopConfirmation, useChatActions, useStopControl } from "../chatActions";
import { Button, ChatPicture, type Confirmation, Menu, type MenuItem, MutedMark, PlaceLine, StateGlyph, UnreadBadge, colorStyle, colored, cx, entryPlace, separator, useMenu, usePlace, useProjectColor, useShown } from "../common";
import { useStrip } from "../chat/strip";
import { useSharedStart } from "../Sharing";
import { Markdown } from "../Markdown";
import { useCardWords } from "../rowWords";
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
  /** Optional prompt fields / choices shown before running `on`. */
  ask?: UiAsk;
  /** Its place among the node's `actions`, which a plugin call names. */
  item: number;
  /** Its accessible name, `{title}` standing for the agent's. */
  aria?: string;
}

/** The agent's newest full reply message from the store, falling back to `overview`'s `peek`. */
function latestFullReply(messages: Message[] | undefined, agent: Pick<OverviewAgent, "peek" | "detail">): { text: string; fromMessagesOrPeek: boolean } {
  if (messages) {
    for (let i = messages.length - 1; i >= 0; i--) {
      const m = messages[i];
      if (m.from !== "agent" || m.kind !== "text") continue;
      const body = m.responses
        ? m.responses.filter((_, idx) => !m.thinking?.includes(idx)).join("\n\n").trim()
        : m.text.trim();
      if (body) return { text: body, fromMessagesOrPeek: true };
    }
  }
  const peekReply = agent.peek?.filter((m) => !m.owner && !m.response && m.text.trim()).at(-1)?.text.trim();
  if (peekReply) return { text: peekReply, fromMessagesOrPeek: true };
  return { text: lastReply(agent), fromMessagesOrPeek: false };
}

// MARK: What a card reads from its chat

/** A permission dialog's Allow once or Deny, by what each sends. */
const buttonOf = (message: Message, answer: "allow" | "deny"): Choice | undefined => message.buttons.flat().find((b) => b.data.startsWith("a:") && b.data.endsWith(`:${answer}`));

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

/** The whole reply, as its chat shows it. */
const Opened = ({ text }: { text: string }) => (
  <div className="dash-card__opened">
    <Markdown text={text} />
  </div>
);

/** What it waits for, cut at four lines until it is opened. */
interface Ask {
  line: React.RefObject<HTMLParagraphElement | null>;
  text?: string;
  /** Some of it is out of sight. */
  cut: boolean;
  open: boolean;
  setOpen: (open: boolean) => void;
}

/** `request`: the message that asks it, where one does. */
function useAsk(text: string | undefined, request: string | null | undefined): Ask {
  const line = useRef<HTMLParagraphElement>(null);
  // Opened, it is so for this request alone, however many come to wait beside it.
  const [opened, setOpened] = useState<string>();
  const [cut, setCut] = useState(false);
  const asked = request ?? text;
  const open = !!text && opened === asked;
  useLayoutEffect(() => {
    const el = line.current;
    if (!el || open) return setCut(false);
    const measure = () => setCut(el.scrollHeight > el.clientHeight + 1);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, [text, open]);
  return { line, text, cut, open, setOpen: (on) => setOpened(on ? asked : undefined) };
}

/** `answered`: Show all stands among the answers instead. */
function AskLine({ ask: { line, text, cut, open, setOpen }, answered }: { ask: Ask; answered: boolean }) {
  return (
    <div className="dash-card__ask">
      <p ref={line} className={cx("dash-card__line is-ask", open && "is-open")}>
        {text}
      </p>
      {(open || (cut && !answered)) && (
        <button type="button" className="dash-card__reply-toggle" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? "Show less" : "Show all"}
        </button>
      )}
    </div>
  );
}

/** Said at the line's end instead. */
const UNDER = ["manager"] as const;

const openChat = (topic?: string) => topic && store.show({ kind: "topic", topic });

/** What a card's answers go to, `state` as the card draws it: its words are of the same message (`chat.asking`). None for
 * an approval those words don't say all of: that is allowed in its chat. */
function askedOf(state: chat.ChatState, topic: string | undefined, at: AgentState): Message | undefined {
  const asking = topic ? chat.asking(state, topic, at) : undefined;
  const asked = asking?.message ? chat.find(state, topic, asking.message) : undefined;
  return asked?.approval && !asking?.whole ? undefined : asked;
}

/** One answer on a card; `answer` is what the keyboard presses it by. */
function AnswerButton({ answer, filled, held, title, onClick, children }: { answer: string; filled?: boolean; held: boolean; title?: string; onClick: () => void; children: React.ReactNode }) {
  return (
    <button type="button" className={cx("btn btn--sm dash-answer", filled ? "btn--primary" : "btn--secondary")} data-answer={answer} title={title} aria-disabled={held || undefined} onClick={held ? undefined : onClick}>
      {children}
    </button>
  );
}

/** An approval's two answers, where it has both. */
function allowOrDeny(asked: Message | undefined): [allow: Choice, deny: Choice] | undefined {
  const [allow, deny] = asked?.approval ? [buttonOf(asked, "allow"), buttonOf(asked, "deny")] : [];
  return allow && deny ? [allow, deny] : undefined;
}

/** A question's options or an approval's two answers, pressed on the card through the app's question path; anything more
 * opens the chat. Allow comes once all of what is `cut` was opened. */
function Answers({ topic, asked, cut, onOpen, onPressed }: { topic?: string; asked?: Message; cut: boolean; onOpen: () => void; onPressed: (message: string) => void }) {
  const approval = allowOrDeny(asked);
  // Allow in the place of Show all is an answer just come.
  const [held, answers] = useAnswerGuard(asked && (approval && cut ? `${asked.id}/cut` : asked.id));
  const press = (button: Choice, message: Message) => {
    if (store.press(button, message)) onPressed(message.id);
  };
  if (asked && approval) {
    const [allow, deny] = approval;
    return (
      <div key={asked.id} ref={answers} className="card__actions dash-card__answers">
        {cut ? (
          <AnswerButton answer="approve" held={held} onClick={onOpen}>
            Show all
          </AnswerButton>
        ) : (
          <AnswerButton answer="approve" filled held={held} onClick={() => press(allow, asked)}>
            {allow.text}
          </AnswerButton>
        )}
        <AnswerButton answer="deny" held={held} onClick={() => press(deny, asked)}>
          {deny.text}
        </AnswerButton>
      </div>
    );
  }
  const question = asked?.question ? asked : undefined;
  const card = question && questionCard(question);
  // One question, one pick: the router submits it at once. Anything more is answered in the chat.
  if (question && card && card.submitsOnPick && !card.multi && card.options.length && (card.steps ?? 1) <= 1) {
    const options = [...card.options].sort((a, b) => Number(b.recommended) - Number(a.recommended));
    return (
      <div key={question.id} ref={answers} className="card__actions dash-card__answers">
        {options.map((option, index) => (
          <AnswerButton key={option.button.data} answer={String(index + 1)} filled={option.recommended} held={held} title={option.detail} onClick={() => press(option.button, question)}>
            {option.label}
          </AnswerButton>
        ))}
      </div>
    );
  }
  return (
    <div className="card__actions dash-card__answers">
      <Button size="sm" variant="secondary" onClick={() => openChat(topic)} disabled={!topic}>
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
  /** Its team is a tree beneath it, which says how it stands. */
  tree?: boolean;
  answers: boolean;
  actions: readonly CardAction[];
  focused: boolean;
  onFocus: (key: string) => void;
  onConfirm: (c: Confirmation) => void;
  /** `message`: the one answered, which its topic may ask another after. */
  onAnswered: (key: string, message: string) => void;
  onAction: (action: CardAction) => void;
  onNewAgent?: (project: string) => void;
}

const sameCard = (a: CardProps, b: CardProps) =>
  a.agent === b.agent && a.cardKey === b.cardKey && a.lane === b.lane && a.tree === b.tree && a.answers === b.answers && a.actions === b.actions && a.focused === b.focused && a.onFocus === b.onFocus && a.onConfirm === b.onConfirm && a.onAnswered === b.onAnswered && a.onAction === b.onAction && a.onNewAgent === b.onNewAgent;

export const AgentCard = memo(function AgentCard(props: CardProps) {
  const topic = useApp((s) => (props.agent.topic ? s.state.topics[props.agent.topic] : undefined));
  if (topic) return <TopicAgentCard {...props} topic={topic} />;
  return <PlainAgentCard {...props} />;
}, sameCard);

interface BodyProps extends CardProps {
  topic?: Topic;
  /** Builds the chat's menu, when it opens. */
  chatMenuItems?: () => readonly MenuItem[];
  chatDialogs?: React.ReactNode;
}

function TopicAgentCard({ topic, ...props }: CardProps & { topic: Topic }) {
  // A chat row's menu, as the kit gives it; the card's own items go around it.
  const chatActions = useChatActions(topic, props.agent.title, props.onConfirm);
  return <AgentCardBody {...props} topic={topic} chatMenuItems={chatActions.items} chatDialogs={chatActions.dialogs} />;
}

function PlainAgentCard(props: CardProps) {
  return <AgentCardBody {...props} />;
}

function AgentCardBody({ agent, cardKey, lane, tree, answers, actions, focused, onFocus, onConfirm, onAnswered, onAction, onNewAgent, topic, chatMenuItems, chatDialogs }: BodyProps) {
  const ref = useRef<HTMLDivElement>(null);
  const resuming = useApp((s) => agent.state === "exited" && s.resuming.has(agent.conversation_key || agent.id));
  const pinned = useApp((s) => !!agent.topic && s.state.pinned.agents.includes(agent.topic));
  const messages = useApp((s) => (agent.topic ? s.state.messages[agent.topic] : undefined));
  const manager = useApp((s) => (topic && !topic.master ? s.managerNameOf(topic.id) : undefined));
  const unread = useApp((s) => (topic ? chat.unread(s.state, topic.id) : 0));
  // Another person's project may bear the name of one's own, and its agents start at its sharer's.
  const sharer = agent.shared?.by;
  // Its chat's group; without a chat here, a shared project's by its name and sharer.
  const group = useApp((s) => (topic?.group ? s.state.groups[topic.group] : sharer ? Object.values(s.state.groups).find((g) => g.sharedBy === sharer && g.name === agent.project) : undefined));
  const project = groupTitle(group ?? { name: agent.project, sharedBy: sharer });
  const shared = useSharedStart(group ?? (sharer ? { id: "", name: agent.project, sharedBy: sharer } : undefined));
  const menu = useMenu();
  const [replyExpanded, setReplyExpanded] = useState(false);
  const [replying, setReplying] = useState(false);
  const [replyDraft, setReplyDraft] = useState("");
  // Its age is its chat's, as the list counts it.
  const active = useApp((s) => (topic ? chat.activity(s.state, topic) : 0));
  const shown = useShown(topic, agent.state);
  const state: AgentState = resuming ? "starting" : topic ? shown.state : agent.state;
  const words = useCardWords(topic, state);
  const asked = useApp((s) => (answers ? askedOf(s.state, agent.topic, state) : undefined));
  const runsAt = usePlace(topic, UNDER);
  const place = topic ? runsAt : entryPlace(agent);
  const ended = agent.state === "exited";
  const muted = Boolean(topic?.muted ?? agent.muted);
  const live: Topic | undefined = topic && topic.state !== "exited" ? topic : undefined;
  const forcing = useApp((s) => !!live && s.forceStopping.has(live.id));
  const interrupting = useApp((s) => !!live && s.interrupting.has(live.id));
  const stopControl = useStopControl(live?.stoppingMs);
  const doing = useStrip(state === "running" ? live?.id : undefined, { doing: true });
  useEffect(() => {
    if (focused && ref.current && !ref.current.contains(document.activeElement)) {
      ref.current.focus({ preventScroll: true });
      ref.current.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }, [focused]);

  const collapse = (message: string) => {
    const el = ref.current;
    if (!el) return onAnswered(cardKey, message);
    el.dataset.collapsing = "1";
    el.style.overflow = "hidden";
    const height = el.offsetHeight;
    const out = el.animate([{ height: `${height}px`, opacity: 1, marginBottom: "0px" }, { height: "0px", opacity: 0, marginBottom: `-${CARD_GAP}px`, paddingTop: "0px", paddingBottom: "0px" }], { duration: COLLAPSE_MS, easing: "ease-out", fill: "forwards" });
    out.onfinish = () => onAnswered(cardKey, message);
  };

  const reached = state !== "unknown";
  const canReplyInline = Boolean(live && reached && allows(live.shared, "send"));
  const resume = () =>
    onConfirm(resumeConfirmation({ id: agent.id, provider: agent.provider, project: agent.project, title: agent.title, state: "exited", updatedMs: agent.updated_ms, exited: true, conversationKey: agent.conversation_key, topic: agent.topic, muted, kept: false, ephemeral: false, shared: parseShared(agent.shared) }));
  const replyShowing = !["question", "approval", "limited", "running", "starting"].includes(state);
  const collapsedReply = replyShowing ? lastReply(agent) : "";
  const fullReply = replyShowing ? latestFullReply(messages, agent) : { text: "", fromMessagesOrPeek: false };
  const activeReply = replyExpanded ? fullReply.text || collapsedReply : collapsedReply || fullReply.text;
  const canExpandReply = Boolean(
    activeReply &&
      (replyExpanded ||
        (fullReply.text && fullReply.text !== collapsedReply) ||
        collapsedReply.length > 80 ||
        collapsedReply.includes("\n") ||
        (ended && fullReply.fromMessagesOrPeek)),
  );

  // The card's own items, then its chat's menu, then its project's: as iOS's card.
  const cardExtras: MenuItem[] = [
    ...(agent.topic ? [{ label: "Open chat", icon: <MessageSquareText size={15} />, onSelect: () => openChat(agent.topic) }] : []),
    ...(canReplyInline ? [{ label: "Reply…", icon: <CornerDownLeft size={15} />, onSelect: () => setReplying(true) }] : []),
    // Its turn, interrupted from the card: a card's own item, as the chat row's menu has none.
    ...(live && state === "running" && allows(live.shared, "interrupt") ? [{ label: "Interrupt", icon: <Hand size={15} />, disabled: interrupting, onSelect: () => void store.interruptAgent(live.id) }] : []),
    ...(canExpandReply ? [{ label: replyExpanded ? "Hide full reply" : "Read latest reply", icon: replyExpanded ? <ChevronUp size={15} /> : <ChevronDown size={15} />, onSelect: () => setReplyExpanded((v) => !v) }] : []),
    ...(ended && agent.id && !resuming ? [{ label: "Resume", icon: <RotateCcw size={15} />, onSelect: resume }] : []),
    ...actions.map((a) => ({ label: a.label, icon: <UiIcon icon={a.icon} size={15} />, onSelect: () => onAction(a) })),
  ];
  const start = shared.own ? onNewAgent && (() => onNewAgent(agent.project)) : shared.start;
  const projectItems: MenuItem[] = agent.project
    ? [
        { label: "Open project", icon: <Folder size={15} />, onSelect: () => store.show({ kind: "project", project }) },
        ...(start ? [{ label: `New agent in ${project}`, icon: <FolderPlus size={15} />, onSelect: start }] : []),
      ]
    : [];
  const deleteItems: MenuItem[] = ended && (agent.conversation_key || agent.id) && allows(parseShared(agent.shared), "delete")
    ? [
        {
          label: "Delete conversation",
          icon: <Trash2 size={15} />,
          danger: true,
          onSelect: () => onConfirm(deleteConfirmation([{ conversationKey: agent.conversation_key || agent.id, title: agent.title }])),
        },
      ]
    : [];
  const sections = (chatItems: readonly MenuItem[] | undefined): MenuItem[] =>
    [cardExtras, chatItems ? [...chatItems] : [], projectItems, chatItems ? [] : deleteItems]
      .filter((section) => section.length > 0)
      .flatMap((section, index) => (index > 0 ? [separator, ...section] : section));
  // A chat's menu is built only when it opens; it always has items.
  const items = (): MenuItem[] => sections(chatMenuItems?.());
  const hasItems = !!chatMenuItems || items().length > 0;

  const waits = waitsOnOwner(state);
  // Without a chat here, only the Overview knows what it asks.
  const request = useApp((s) => (waits && topic ? chat.asking(s.state, topic.id, state)?.message : undefined));
  const ask = useAsk(waits ? (!topic && agent.detail) || words.ask || agent.detail || undefined : undefined, request);
  const more = (closed: string, open: string) => (
    <button type="button" className="dash-card__reply-toggle" onClick={() => setReplyExpanded((v) => !v)}>
      {replyExpanded ? open : closed}
    </button>
  );
  let line: React.ReactNode = null;
  if (waits) {
    line = <AskLine ask={ask} answered={answers && !!allowOrDeny(asked)} />;
  } else if (state === "running" || state === "starting") {
    // Its plan's step or its call, as its message box says it.
    const text = doing && doing.text !== stateLabel.running ? doing.text : agent.detail;
    if (text) line = <p className="dash-card__line">{text}</p>;
  } else if (!ended && activeReply) {
    line = (
      <div className="dash-card__reply">
        {replyExpanded ? <Opened text={activeReply} /> : <p className="dash-card__line">{activeReply}</p>}
        {canExpandReply && more("Read more", "Show less")}
      </div>
    );
  } else if (ended && replyExpanded && fullReply.text) {
    line = <Opened text={fullReply.text} />;
  }

  const submitReply = (event: React.FormEvent) => {
    event.preventDefault();
    const text = replyDraft.trim();
    if (!text || !agent.topic) return;
    store.send(text, agent.topic);
    setReplyDraft("");
    setReplying(false);
  };

  return (
    <div
      ref={ref}
      className={cx("dash-card", lane ? `is-${lane}` : ended && "is-ended", (waits || unread > 0) && "is-unread", focused && "is-focused")}
      data-card={cardKey}
      data-lane={lane ?? ""}
      role="group"
      aria-label={agent.title}
      tabIndex={focused ? 0 : -1}
      onFocus={(event) => event.target === event.currentTarget && onFocus(cardKey)}
      onClick={(event) => {
        if ((event.target as Element).closest("button, a, input, form, .dash-reply, .menu-layer")) return;
        onFocus(cardKey);
        if (agent.topic) openChat(agent.topic);
        else if (hasItems) menu.fromContext(event);
      }}
      onContextMenu={hasItems ? menu.fromContext : undefined}
      onPointerDown={hasItems ? menu.fromHold : undefined}
    >
      <StateGlyph state={state} size={16} />
      <div className="dash-card__body">
        <div className="dash-card__head">
          <ChatPicture avatar={topic?.avatar} />
          <span className="dash-card__title">{agent.title}</span>
          {pinned && (
            <span className="dash-card__mark" role="img" title="Pinned" aria-label="Pinned">
              <Pin size={12} aria-hidden />
            </span>
          )}
          {muted && <MutedMark />}
          <span className="dash-card__end">
            <UnreadBadge count={unread} muted={muted} />
            <Age ms={active || agent.updated_ms} />
          </span>
          {hasItems && (
            <button type="button" className="icon-button dash-card__more" onClick={menu.fromButton} aria-label={`Actions for ${agent.title}`} aria-haspopup="menu" aria-expanded={!!menu.at}>
              <MoreHorizontal size={15} />
            </button>
          )}
        </div>
        {line}
        <div className="dash-card__foot">
          <PlaceLine parts={place} provider={agent.provider} className="dash-card__place" />
          <span className="dash-card__facts">
            {agent.todo && agent.todo.total > 0 && !ended && <Todo done={agent.todo.done} total={agent.todo.total} />}
            {words.team && !tree ? <span className={cx("dash-members", `tone-${words.team.tone}`)}>{words.team.text}</span> : words.subagents && <span>{words.subagents}</span>}
            {manager && !ended && <span className="dash-team">under {manager}</span>}
            {agent.schedule && (
              <span className="dash-schedule" title={`Started by the schedule ${agent.schedule}`}>
                <Clock size={12} role="img" aria-label="Started by the schedule" />
                <span className="dash-schedule__id">{agent.schedule}</span>
              </span>
            )}
            {ended && fullReply.fromMessagesOrPeek && fullReply.text && more("Read latest reply", "Hide latest reply")}
          </span>
          {!ended && (
            <span className="dash-card__actions">
              {canReplyInline && (
                <button type="button" className="icon-button" onClick={() => setReplying((v) => !v)} aria-label={`Reply to ${agent.title}`} title="Reply">
                  <CornerDownLeft size={14} />
                </button>
              )}
              {agent.topic && (
                <button type="button" className="icon-button" onClick={() => openChat(agent.topic)} aria-label={`Open ${agent.title}`} title="Open">
                  <MessageSquareText size={14} />
                </button>
              )}
              {live && reached && (
                <button type="button" className="icon-button" onClick={() => store.inspect(live.id)} aria-label={`Terminal of ${agent.title}`} title="Terminal">
                  <SquareTerminal size={14} />
                </button>
              )}
              {actions.map((a) => (
                <button key={a.label} type="button" className="icon-button" onClick={() => onAction(a)} aria-label={a.aria ? a.aria.replaceAll("{title}", agent.title) : `${a.label}: ${agent.title}`} title={a.label}>
                  <UiIcon icon={a.icon} size={14} />
                </button>
              ))}
              {live && reached && !live.shared && !live.master && (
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
          )}
        </div>
        {replying && (
          <form className="dash-reply" onSubmit={submitReply}>
            <input
              type="text"
              className="dash-reply__input"
              aria-label={`Message to ${agent.title}`}
              placeholder={`Reply to ${agent.title}…`}
              value={replyDraft}
              onChange={(event) => setReplyDraft(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Escape") {
                  event.stopPropagation();
                  setReplying(false);
                }
              }}
              autoFocus
            />
            <button type="submit" className="btn btn--primary btn--sm" disabled={!replyDraft.trim()}>
              Send
            </button>
          </form>
        )}
        {answers && <Answers topic={agent.topic} asked={asked} cut={ask.cut} onOpen={() => ask.setOpen(true)} onPressed={collapse} />}
      </div>
      {menu.at && <Menu items={items()} at={menu.at} onClose={menu.close} />}
      {chatDialogs}
    </div>
  );
}
