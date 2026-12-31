// Chat row presentation, previews, queued cards, plan bars, quotes, and calendar days.
import * as kit from "../rust";
import { type AgentState, type ChatRow, type Message, type Resolution, type Topic, needsAttention } from "../models";
import { kept } from "../kept";
import type { Writer } from "../group";
import type * as Wire from "../wire";
import type { LogLine } from "../log";
import { type ChatState, ROOT_KEY, engineReading } from "./engine";
import { drawnSpan } from "./logged";
import { find } from "./messages";

/** `read`, once per state and chat: every row asks on each change of the store, and the state rarely changes. */
function once<T>(read: (state: ChatState, topic: string | undefined, agent: AgentState) => T) {
  const answers = new WeakMap<ChatState, Map<string, T>>();
  return (state: ChatState, topic: string | undefined, agent: AgentState): T => {
    let known = answers.get(state);
    if (!known) answers.set(state, (known = new Map()));
    const k = `${topic ?? ""}\u0000${agent}`;
    if (!known.has(k)) known.set(k, read(state, topic, agent));
    return known.get(k) as T;
  };
}

/** What a chat's row says under its title while its agent is in `agent`, from its newest message; none while it holds none. */
export const rowPreview = once((state, topic, agent) => engineReading(state)?.rowPreview(topic, agent) ?? undefined);

/** What a chat waits on the owner for (`chat::Asking`). */
export interface Asking {
  /** The message whose buttons answer it here; none while only its terminal can, or only the person who shares it. */
  message: string | null;
  /** What it asks, in one line. */
  text: string | null;
  /** The same as a list's row says it: a subagent goes unnamed. */
  row: string | null;
  /** Whether `text` says all of it, so it can be allowed beside that line alone. */
  whole: boolean;
}

/**
 * What a chat waits for while its agent is in `agent`, in a state that asks something. The words beside a chat and the
 * buttons on its card both come from here, so a button answers only what stands above it.
 */
export const asking = once((state, topic, agent): Asking | undefined => {
  const json = needsAttention(agent) ? engineReading(state)?.asking(topic, agent) : undefined;
  return json ? (JSON.parse(json) as Asking) : undefined;
});

/** A message sent while a chat's agent works, as its card in the message box shows it (`queued::Card`). */
export interface QueuedCard {
  id: string;
  text: string;
  /** "queue": goes after the turn (`queue` requests); "harness": the agent's harness has it (`press`); "device": this browser, until its server answers. */
  waits: "queue" | "harness" | "device";
  /** What it waits for, in place of "Queued", where Vendetta knows it. */
  reason?: string;
  /** "send_now": `press` n:now; "edit": `queue` edit; "again": `queue` again, of one nobody knows the fate of; "remove": `queue` remove, or `press` n:cancel on a harness card. */
  actions: ("send_now" | "edit" | "again" | "remove")[];
}

/** The cards of a chat's message box: waiting messages, then its queue; `paused` when a refused message stopped the queue. */
export function queued(state: ChatState, topic: string | undefined, running: boolean, deliversNow: boolean): { cards: QueuedCard[]; paused: boolean } {
  const json = engineReading(state)?.queued(topic, running, deliversNow);
  return json ? JSON.parse(json) : { cards: [], paused: false };
}

/** What waits to be sent, in words: "2 queued", "Queue paused, 2" (`queued::summary`). */
export const queueSummary = (items: number, paused = false): string => kit.queueSummary(items, paused);

/** The plan as one line: done of total, the step in hand, and the fill (`plan_bar::PlanBar`); none without a plan. */
export interface PlanBar {
  done: number;
  total: number;
  /** The step in progress, else the first blocked one, else the next; none when the plan is done. */
  step?: string;
  /** That step's status. */
  stepStatus?: "running" | "blocked" | "pending";
  /** The step in words, "Plan finished" once there is none. */
  says: string;
  fraction: number;
  finished: boolean;
  blocked: boolean;
}

export function planBar(state: ChatState, topic: string | undefined): PlanBar | undefined {
  const json = engineReading(state)?.planBar(topic);
  return json ? JSON.parse(json) : undefined;
}

/**
 * When a chat's running turn began, as the kit works it out over every message it holds,
 * not only those shown: the worker's `started` whenever it says; else the owner's prompt
 * unless a final reply came after it, never after `seen`, when this device first saw the
 * turn run; else `seen`.
 */
export function turnStart(state: ChatState, topic: string | undefined, seen: number, started?: number): number {
  return engineReading(state)?.turnStart(topic, started, seen) ?? seen;
}

/** A shown message's one-line preview, as a quote or a notification shows it. */
export function preview(state: ChatState, message: Message): string {
  return engineReading(state)?.preview(message.topic, message.id) ?? "";
}

/** What a reply's quote shows of a message the chat shows: its preview and who wrote it. */
export function quote(state: ChatState, message: Message): { quote: string; quoteFrom: string } {
  const json = engineReading(state)?.quote(message.topic, message.id);
  return json ? (JSON.parse(json) as { quote: string; quoteFrom: string }) : { quote: "Message", quoteFrom: "" };
}

/** The prose a message the chat shows reads aloud: a running turn's response without its tool lines while the chat hides them. */
export function spokenText(state: ChatState, message: Message, toolCalls = true): string {
  return engineReading(state)?.spokenText(message.topic, message.id, toolCalls) ?? "";
}

/** Where a push for `topic` and `fleetKey` leads among the chats listed (`crates/kit/src/push.rs`): `{topic}` to open (undefined, the root chat), or "wait". */
export function pushOpen(state: ChatState, topic: string | undefined, fleetKey: string | undefined): { topic?: string } | "wait" {
  const json = engineReading(state)?.pushOpen(topic, fleetKey);
  const open = json ? (JSON.parse(json) as { kind: "open" | "wait"; topic?: string | null }) : { kind: "wait" as const };
  return open.kind === "wait" ? "wait" : open.topic ? { topic: open.topic } : {};
}

/** A message's Markdown, as the kit reads it: its text, or a running turn's responses. */
export function commandMarkdown(state: ChatState, message: Pick<Message, "topic" | "id" | "text">): string {
  return engineReading(state)?.commandMarkdown(message.topic, message.id) ?? message.text;
}

/** Command mode's priority cards, as `crates/kit/src/command.rs` gives them, in JSON. `away`: the hosts out of reach. */
export function priorityCardsJson(state: ChatState, away: string[]): string {
  return engineReading(state)?.priorityCards(away) ?? "[]";
}

/** The same for every agent, a team's members too. */
export function openCardsJson(state: ChatState, away: string[]): string {
  return engineReading(state)?.openCards(away) ?? "[]";
}

/** The open cards a computer raised itself (docs/app-protocol.md, "Secret requests"): they wait outside every agent's chat, so Needs you holds them. */
export function waitingCards(state: ChatState): Message[] {
  const ids = engineReading(state)?.waitingCards() ?? [];
  return ids.flatMap((id) => find(state, undefined, id) ?? []);
}

export interface NoticeTarget {
  kind: "resources" | "project" | "topic";
  name: string | null;
}

export interface NoticeItem {
  id: string;
  text: string;
  ts: number;
  source: string | null;
  target: NoticeTarget | null;
  unknown_target: boolean;
  unread: boolean;
  alert: string | null;
  timer_ends_ms: number | null;
  timer_state: string | null;
  settled_secret: boolean;
}

export interface NoticesData {
  waiting: string[];
  items: NoticeItem[];
  unread: number;
  has_mark: boolean;
}

const EMPTY_NOTICES: NoticesData = { waiting: [], items: [], unread: 0, has_mark: false };

/** Notices memoized by the root chat's messages and read mark: shared across callers, and an update in another chat asks nothing anew. */
const noticesByRoot = new WeakMap<Message[], { rootRead: number; data: NoticesData }>();

/** The Notices screen's waiting decisions, alerts, and bell mark (`crates/kit/src/notices.rs`). */
export function notices(state: ChatState): NoticesData {
  const root = state.messages[ROOT_KEY];
  if (!root?.length) return EMPTY_NOTICES;
  const cached = noticesByRoot.get(root);
  if (cached && cached.rootRead === state.rootRead) return cached.data;
  const json = engineReading(state)?.notices();
  if (!json) return EMPTY_NOTICES;
  const data = JSON.parse(json) as NoticesData;
  noticesByRoot.set(root, { rootRead: state.rootRead, data });
  return data;
}

/** What the server's voice reads of a message: a turn's responses without its thinking, else its text. */
export function narrationText(state: ChatState, message: Message): string {
  const engine = engineReading(state);
  return engine ? kit.narrationText(engine, message.topic, message.id) : message.text;
}

// MARK: What a chat draws

/** How a chat shows its messages. */
export interface RowsOptions {
  /** How many of the newest rows the window holds. */
  rows: number;
  showThinking: boolean;
  showToolCalls: boolean;
  /** Code changes of a running turn show as diff cards; true when absent. */
  showLiveDiffs?: boolean;
  /** The chat's agent is running a turn. */
  running: boolean;
  /** How much of the agent's work shows (`ViewMode`); "all" when absent. */
  mode?: ViewMode;
}

/** Reply: prompts, final replies, questions and approvals. Normal: tool calls fold into runs. All: every tool call expanded. */
export type ViewMode = "reply" | "normal" | "all";

/** What a chat draws of its messages, as the kit works it out (`crates/kit/src/rows.rs`). */
/** Which card or bubble a message's row draws (`row_look::RowKind`). */
export type RowKind = "note" | "origin" | "thinking" | "timer" | "alert" | "answered" | "resolved" | "progressCard" | "progressUpdate" | "secret" | "approval" | "bubble";

/** How one shown message's row draws, as the kit decides it with the chat's rows (`row_look::MessageLook`). */
export interface MessageLook {
  kind: RowKind;
  /** It starts or ends a run of one sender's messages. */
  first: boolean;
  last: boolean;
  /** The one-line preview of the message it replies to, while the chat holds it, and who wrote that. */
  quote: string | null;
  quoteFrom: string | null;
  /** In a group, who wrote it, at the first message of a run of theirs; on every card of a person, whom it names. */
  writer?: Writer | null;
  /** In a group, under its words: what of it is not to be had here. */
  marks?: string[];
  /** An answered question's one line (`question::Receipt`). */
  receipt?: AnswerReceipt;
  /** A live question's options numbered with the digit key that picks each; none when it shows no buttons. */
  options?: NumberedOption[];
  /** Picking an option, or its digit key, answers at once. */
  submitsOnPick?: boolean;
  /** Where its Markdown cuts collapsed: from the start, or for live progress from the end. */
  collapse: "start" | "end" | null;
  /** Its other text, or a transcript, as it shows collapsed, when it is long enough to collapse. */
  short: string | null;
  /** Its time, delivery and receipt show under it. */
  footer: boolean;
  edited: boolean;
}

/** An option as its card draws it: its number, the digit key that picks it (1 to 9), and its flags. */
export interface NumberedOption {
  number: number;
  key?: string;
  label: string;
  detail?: string;
  recommended: boolean;
  selected: boolean;
  /** The button data that picks it. */
  data: string;
}

/** "You answered *Per key or per IP?* · Per key": the lead, then each question with its answer. */
export interface AnswerReceipt {
  lead: string;
  items: { question: string; answer: string | null }[];
  text: string;
}

export interface ChatRows {
  /** Where the window starts among the chat's messages. */
  start: number;
  /** Earlier messages exist: "Show earlier" shows. */
  earlier: boolean;
  /** The messages shown, in order; a question thread's carries its `questionRun` and `resolution`. */
  shown: Message[];
  rows: ChatRow[];
  /** The running turn's status and plan, for the working bar. */
  status?: Message;
  /** The shown messages an "Interrupted" mark goes under. */
  interrupted: Set<string>;
  /** How each shown message's row draws, by message, as the kit decides it. */
  looks: Map<string, MessageLook>;
  /** Each row starts a day: the row before it ends on another. */
  days: boolean[];
  /** Routine team update runs, each by the shown message it stands in for. */
  routine: Map<string, RoutineRun>;
  /** The quiet lines between the rows of a chat of the message log. */
  lines?: LogLine[];
}

/** A manager's routine team updates drawn as one collapsed row (`rows::RoutineRun`). */
export interface RoutineRun {
  id: string;
  updates: number;
  /** "3 routine team updates". */
  title: string;
  messages: Message[];
  /** How each of `messages` draws, as the kit decides it, by message id. */
  looks: Map<string, MessageLook>;
}

type KitThread = { id: string; run: Message[]; ending: Resolution; receiptLine?: AnswerReceipt; asked: { question: Wire.Question; replies: string[] }[]; titles: string[] };

/** The shown messages with each question thread's run and ending on the message it stands in for. */
function threaded(shown: Message[], threads: KitThread[]): Message[] {
  if (!threads.length) return shown;
  const byId = new Map(threads.map((t) => [t.id, t]));
  return shown.map((m) => {
    const thread = byId.get(m.id);
    if (!thread) return m;
    const byRun = new Map(thread.run.map((r) => [r.id, r]));
    const questionAsked = thread.asked.map((a) => ({ page: a.question, replies: a.replies.flatMap((id) => byRun.get(id) ?? []) }));
    return { ...m, questionRun: thread.run, resolution: thread.ending, questionAsked, questionTitles: thread.titles, questionReceipt: thread.receiptLine };
  });
}

/** The reader's time zone, whose calendar days a chat's rows follow: a view's rows are worked out again when it changes. */
export const readerZone = (): string => Intl.DateTimeFormat().resolvedOptions().timeZone;

/** Where the reader's calendar days start, in ms: worked out once per zone, widened as older or newer messages ask. */
const days = { zone: "", starts: [] as number[] };

/** The first index whose start is past `ts`. */
function pastIndex(starts: readonly number[], ts: number): number {
  let low = 0;
  let high = starts.length;
  while (low < high) {
    const mid = (low + high) >> 1;
    if (starts[mid] > ts) high = mid;
    else low = mid + 1;
  }
  return low;
}

/** Where the reader's days start, from the day of `messages`' oldest to the one after their newest, by the local calendar, whatever a day's length. */
export function dayStarts(messages: readonly Pick<Message, "ts">[]): number[] {
  if (!messages.length) return [];
  let oldest = Infinity;
  let newest = -Infinity;
  for (const m of messages) {
    oldest = Math.min(oldest, m.ts);
    newest = Math.max(newest, m.ts);
  }
  const midnight = (ms: number, step = 0) => {
    const day = new Date(ms);
    day.setDate(day.getDate() + step);
    day.setHours(0, 0, 0, 0);
    return day.getTime();
  };
  const zone = readerZone();
  if (days.zone !== zone || !days.starts.length) Object.assign(days, { zone, starts: [midnight(oldest)] });
  const earlier: number[] = [];
  for (let first = days.starts[0]; first > oldest; ) earlier.push((first = midnight(first, -1)));
  if (earlier.length) days.starts = [...earlier.reverse(), ...days.starts];
  const starts = days.starts;
  while (starts[starts.length - 1] <= newest) starts.push(midnight(starts[starts.length - 1], 1));
  return starts.slice(Math.max(0, pastIndex(starts, oldest) - 1), Math.min(starts.length, pastIndex(starts, newest) + 1));
}

const NO_ROWS: ChatRows = { start: 0, earlier: false, shown: [], rows: [], interrupted: new Set(), looks: new Map(), days: [], routine: new Map() };

/** What a chat draws: the window of its newest `options.rows` rows, each running turn's responses on their own, albums, question threads, the running turn's status, and where "Interrupted" marks go. What reads as in `last` is the same object as there. */
export function rows(state: ChatState, topic: string | undefined, options: RowsOptions, last?: ChatRows): ChatRows {
  const engine = engineReading(state);
  if (!engine) return NO_ROWS;
  const drawn = chatRows(JSON.parse(engine.rows(topic, options.rows, options.showThinking, options.showToolCalls, options.showLiveDiffs ?? true, options.running, options.mode ?? "all", new Float64Array(dayStarts(drawnSpan(state, topic))))));
  return last ? keptRows(last, drawn) : drawn;
}

/** `next` with the messages and looks that read as in `last` the same objects as there, so only a row that changed is drawn again. */
function keptRows(last: ChatRows, next: ChatRows): ChatRows {
  const before = new Map(last.shown.map((m) => [m.id, m]));
  const shown = next.shown.map((m) => kept(before.get(m.id), m));
  const now = new Map(shown.map((m) => [m.id, m]));
  return {
    ...next,
    shown,
    rows: next.rows.map((row) => ({ ...row, message: now.get(row.message.id) ?? row.message })),
    looks: keptLooks(last.looks, next.looks),
    routine: new Map(
      [...next.routine].map(([id, run]) => {
        const old = last.routine.get(id);
        if (!old) return [id, run];
        const held = new Map(old.messages.map((m) => [m.id, m]));
        return [id, { ...run, messages: run.messages.map((m) => kept(held.get(m.id), m)), looks: keptLooks(old.looks, run.looks) }];
      }),
    ),
  };
}

const keptLooks = (last: Map<string, MessageLook>, next: Map<string, MessageLook>) => new Map([...next].map(([id, look]) => [id, kept(last.get(id), look)]));

/** The kit's rows (`wasm_chat::rows_json`) as the views take them. */
export function chatRows(drawn: {
  start: number;
  earlier: boolean;
  shown: Message[];
  looks: MessageLook[];
  rows: { id: string; messages: number[]; day: boolean }[];
  status: Message | null;
  threads: KitThread[];
  interrupted: string[];
  routine: (Omit<RoutineRun, "looks"> & { looks: MessageLook[] })[];
  lines?: LogLine[];
}): ChatRows {
  const shown = threaded(drawn.shown, drawn.threads);
  return {
    start: drawn.start,
    earlier: drawn.earlier,
    shown,
    rows: drawn.rows.map((row) => ({ id: row.id, message: shown[row.messages[0]] })),
    status: drawn.status ?? undefined,
    interrupted: new Set(drawn.interrupted),
    looks: new Map(shown.map((m, i) => [m.id, drawn.looks[i]])),
    days: drawn.rows.map((row) => row.day),
    routine: new Map(drawn.routine.map((run) => [run.id, { ...run, looks: new Map(run.messages.map((m, i) => [m.id, run.looks[i]])) }])),
    lines: drawn.lines,
  };
}

/** How many rows a chat's messages from `from` on draw, as the window counts them. */
export function rowCount(state: ChatState, topic: string | undefined, from: number, options: Omit<RowsOptions, "rows" | "running">): number {
  return engineReading(state)?.rowCount(topic, Math.max(0, from), options.showThinking, options.showToolCalls, options.showLiveDiffs ?? true, options.mode ?? "all") ?? 0;
}

/** A chat's newest `last` messages, each question's resolved menus as one message carrying its `questionRun` and `resolution`. */
export function questions(state: ChatState, topic: string | undefined, last: number): Message[] {
  const engine = engineReading(state);
  if (!engine) return [];
  const { shown, threads } = JSON.parse(engine.questions(topic, last)) as { shown: Message[]; threads: KitThread[] };
  return threaded(shown, threads);
}

/** When each chat was last active, while its messages are the same: every row asks on each change of the store. */
const active = new WeakMap<Message[], number>();
/** The same of chats of the message log, whose line changes too. */
const activeOf = once((state, topic) => (topic === undefined ? undefined : (engineReading(state)?.activity(topic) ?? undefined)));

/** When a chat was last active, as the kit says it: a manager's folded routine updates leave it as it was. */
export function activity(state: ChatState, topic: Topic): number {
  if (topic.log) return activeOf(state, topic.id, topic.state) ?? topic.createdMs;
  const list = state.messages[topic.id];
  if (!list?.length) return topic.createdMs;
  let at = active.get(list);
  if (at === undefined) active.set(list, (at = engineReading(state)?.activity(topic.id) ?? topic.createdMs));
  return at;
}
