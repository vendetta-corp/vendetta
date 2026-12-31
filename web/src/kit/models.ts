// Local views of the app protocol's generated wire types (wire.ts).
import type * as Wire from "./wire";
import { type Timer } from "./timers";
import { agentNeedsAttention, agentStateCounted, agentStateLabel, agentWaitsOnOwner, blobAspectRatio, elapsedText as kitElapsedText, originLabel as kitOriginLabel, latestLine as kitLatestLine, messageFromWire, originTitle as kitOriginTitle, placeFull, placeShort, subagentTool as kitSubagentTool, toolCallLine, toolKind, topicTool } from "./rust";
import { type Ref } from "./references";
import { type PeerState, type ShareTo, type SharedFrom } from "./sharing";

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
export type JsonObject = { [key: string]: Json };

export function obj(value: unknown): JsonObject {
  return value && typeof value === "object" && !Array.isArray(value) ? (value as JsonObject) : {};
}
export function str(value: unknown): string | undefined {
  return typeof value === "string" ? value : undefined;
}
export function num(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}
export function bool(value: unknown): boolean | undefined {
  return typeof value === "boolean" ? value : undefined;
}
export function arr(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}
/** A decimal ID that the server may send as a string or a number. */
export function id(value: unknown): string | undefined {
  if (typeof value === "string") return value;
  if (typeof value === "number" && Number.isFinite(value)) return String(Math.trunc(value));
  return undefined;
}

export type AgentState = Wire.TopicState;
const STATES: AgentState[] = ["running", "idle", "question", "approval", "starting", "team_working", "limited", "unknown", "exited"];

/** Idle for delivery and turn ends: idle, or an idle manager whose team still works. */
export function idleLike(state: AgentState | undefined): boolean {
  return state === "idle" || state === "team_working";
}

/** Its agent works, starts, or waits for a team that does, as the kit counts it (`AgentState::working`). */
export const atWork = (state: AgentState): boolean => state === "running" || state === "starting" || state === "team_working";

export function agentState(value: unknown): AgentState {
  return STATES.includes(value as AgentState) ? (value as AgentState) : "unknown";
}

/** Whether a chat takes a prompt now: idle or at work, at its usage limit, or exited, which a prompt resumes; never with a question or approval open. */
export function takesInput(state: AgentState): boolean {
  return idleLike(state) || state === "running" || state === "limited" || state === "exited";
}

/** `kit`'s answer for a state, asked of it once each: rows read it as they draw. */
function perState(kit: (state: AgentState) => boolean): (state: AgentState) => boolean {
  const yes = new Set(STATES.filter((state) => kit(state)));
  return (state) => yes.has(state);
}

/** Approval and questions need the owner; they sort and badge first. */
export const needsAttention = perState(agentNeedsAttention);

/** It waits on the owner, out of usage too: the list's Needs you, and what "2 need you" counts. */
export const waitsOnOwner = perState(agentWaitsOnOwner);

const COUNTED_IN_GROUP = Object.fromEntries(STATES.map((state) => [state, agentStateCounted(state, true)])) as Record<AgentState, AgentState>;

/** What the list counts a chat as: a group's own question or approval is its member's, and counts in that one's chat. */
export const countedState = (topic: Pick<Topic, "state" | "groupChat">): AgentState => (topic.groupChat ? COUNTED_IN_GROUP[topic.state] : topic.state);

/** What each agent state reads as, in the kit's words: "Ready", "Question waiting". */
export const stateLabel = Object.fromEntries(STATES.map((state) => [state, agentStateLabel(state)])) as Record<AgentState, string>;

export interface ProjectGroup {
  id: string;
  name: string;
  /** A project another person shares: their display name. */
  sharedBy?: string;
  /** A project another person shares: whether their Vendetta answers, from its chats or, with none yet, the share. */
  sharedState?: PeerState;
  /** The project's sandbox, when it is a sandbox project. */
  sandbox?: AgentSandbox;
  /** The project record it is (`agents projects`' `id`); absent for another person's shared project. */
  projectId?: string;
}

/** A chat's note on its deletion that waits for its computer (crates/kit/src/deletion.rs). */
export interface DeletionNote {
  state: Wire.DeletionState;
  text: string;
  /** Its button, which asks `agents take_back_deletion`; none once its computer was asked. */
  button?: string;
  /** In the message box's place, not above it. */
  instead: boolean;
}

export interface Topic {
  id: string;
  /** The agent's name, without status symbols, icons, or the project. */
  title: string;
  state: AgentState;
  group?: string;
  master: boolean;
  /** The agent manages a team: the chats whose `managers` name it. */
  manager: boolean;
  /** The chats of the managers whose teams this agent is in, oldest first; absent when none. */
  managers?: string[];
  /** The newest message read on any device. */
  read: number;
  createdMs: number;
  /** The picture the owner chose, shown in place of the chat's initials. */
  avatar?: Avatar;
  /** The tool calls the running agent has in flight, oldest first, or with none open
   *  the turn's newest, done: live state, never history. */
  tools?: ToolCall[];
  /** Its subagents its harness lists as working, oldest started first, whatever its state: live state, never history. */
  subagents?: Subagent[];
  /** The pages pinned to this chat, in the order they were pinned. */
  pins?: Pin[];
  /** Nothing about it notifies the owner or counts unread, but for its alerts and approvals. */
  muted: boolean;
  /** On a manager's chat: its replies to team updates alert the owner as any reply does; absent on any other chat. */
  teamUpdates?: boolean;
  /** The owner keeps the conversation: auto-delete never removes it. */
  kept: boolean;
  /** It goes once idle for the server's `ephemeral_after_ms`. */
  ephemeral: boolean;
  /** Its session reloads for new tools the admin shared once it is idle: live state, never a state of its own. */
  reloadPending: boolean;
  /** Its agent runs without a terminal: no pane to attach to or view. */
  headless?: boolean;
  /** When its status was last reported, while it reports no more (its native bridge stopped). */
  staleMs?: number;
  /** While limited: when its provider's usage limit resets, where that is known. */
  limitResetsMs?: number;
  /** While running only for background work its ended turn left: how many jobs (servers aside). */
  backgroundJobs?: number;
  /** While running only for background work: when its turn ended, by the worker. */
  backgroundSinceMs?: number;
  /** Whom its team waits for or works through, while it is an idle manager. */
  teamMember?: Wire.TopicMember;
  /** How many jobs its agent has in the background, whatever its state, servers among them; its subagents aside. */
  runningJobs: number;
  /** While running a turn: when it began, by the worker, for its elapsed time. */
  turnStartedMs?: number;
  /** Its harness's permission mode, shown after the effort; absent where it reports none. */
  permissionMode?: string;
  /** When its model or effort last changed: what shows them reads `info` again. */
  choiceMs?: number;
  /** While its agent compacts its conversation: since when. */
  compactingMs?: number;
  /** When the owner's Stop reached its agent, while that process runs on: Stopping, then Force stop. */
  stoppingMs?: number;
  /** Its agent runs an older build of its harness than a launch starts now, with each version where known: Restart moves it. */
  staleBuild?: Wire.StaleBuild;
  /** The owner deleted it while its computer was off: what it says of that, as the kit words it. */
  deletion?: DeletionNote;
  /** Why its messages from before the server started are not there, while the message log has nothing of it. */
  lacks?: Wire.TopicLacks;
  /** Its exited conversation can't continue: why, shown with Delete in place of the composer. */
  ended?: string;
  /** Its conversation's hash, as `vendetta://conversation/HASH` names it, while it has one. */
  conversation?: string;
  /** Its chat in the message log, which it is drawn from. */
  log?: Wire.ChatInLog;
  /** Its conversation as every endpoint of the fleet names it, by which a switch of endpoints finds it again. */
  fleetKey?: string;
  /** Its harness provider ID (`claude`, `codex`, `omp`, …). */
  provider?: string;
  /** While snoozed: when the chat comes back, unless a question, an approval, an error or a new reply wakes it first. */
  snoozedUntilMs?: number;
  /** While settled: when and why. */
  settled?: Wire.Settled;
  /** Its agent's change totals and pull request, where the worker knows them. */
  git?: Wire.TopicGit;
  /** When auto-delete will remove this stopped conversation, or an ephemeral one while it stays idle. */
  deletesMs?: number;
  /** The project sandbox the agent runs in; absent for the host's own. */
  sandbox?: AgentSandbox;
  /** Another worker of the coordinator runs it; absent for the server's own. */
  worker?: Wire.TopicWorker;
  /** The checkout or worktree its agent works in, by which a project's chats are grouped; absent in Chats and for another person's. */
  checkout?: Wire.TopicCheckout;
  /** The project file that declares the agent: it always runs, a stop pauses it. */
  declared?: Declared;
  /** A new agent's start, until it is ready (`Wire.Start`). */
  start?: Wire.Start;
  /** The group chat it is: its members, and what it asks them. */
  groupChat?: Wire.TopicGroup;
  /** Another person shares this chat: whose, with what role, and whether their Vendetta answers. */
  shared?: SharedFrom;
  /** Who this person shares the chat's project with. */
  shares?: ShareTo[];
}

export type Declared = Wire.Declared;

/** A declared agent the owner can start: paused, idle-stopped, or failed after a crash loop or an uncertain start. */
export const startable = (declared?: Declared): boolean => !!declared && (declared.paused || declared.idle_stopped || !!declared.failed);

export type AgentSandbox = Wire.AgentSandbox;
export type SandboxState = Wire.SandboxState;
const SANDBOX_STATES: SandboxState[] = ["running", "stopped", "unreachable", "unavailable", "updating"];

/**
 * An agent's project sandbox. A state this client does not know reads
 * unreachable, so the agent is never taken for the host's own or for one
 * that takes input; a name Vendetta would never give is no sandbox.
 */
export function parseSandbox(value: unknown): AgentSandbox | undefined {
  if (value === undefined || value === null) return undefined;
  const fields = obj(value);
  const name = str(fields.name);
  if (!name || name.length > 63 || !/^[a-z0-9][a-z0-9_.-]*$/.test(name)) return undefined;
  const state = SANDBOX_STATES.includes(fields.state as SandboxState) ? (fields.state as SandboxState) : "unreachable";
  return { name, state };
}

/** A sandbox agent that takes no input now: its sandbox is stopped, out of reach, being updated, or its runtime is unusable. */
export const sandboxDown = (sandbox?: AgentSandbox): boolean => !!sandbox && sandbox.state !== "running";

const REFUSALS: Wire.Refusal[] = [
  "sandbox_stopped",
  "sandbox_unreachable",
  "sandbox_unavailable",
  "sandbox_unsupported",
  "sandbox_busy",
  "sandbox_updating",
  "share_none",
  "sharer_only",
  "share_revoked",
  "peer_unreachable",
  "peer_unsupported",
  "not_sandbox",
  "not_git",
  "admin_only",
  "starting",
  "host_busy",
  "host_needs_coordinator",
  "worker_unreachable",
  "coordinator_unreachable",
  "page_not_shown",
];

/** A refusal's reason, when a failure carries one this client knows. */
export function parseRefusal(value: unknown): Wire.Refusal | undefined {
  return REFUSALS.includes(value as Wire.Refusal) ? (value as Wire.Refusal) : undefined;
}

/** A page pinned to a chat, as its file now is. */
export interface Pin {
  /** The page's file name without `.html`, the same as the agent rewrites the page. */
  page: string;
  /** Its `<title>`, or its file name made readable. */
  title: string;
  /** The blob `fetch` returns its current content for. */
  blob: string;
}

/** One tool call, as a terminal agent shows it: `⏺ Bash(cargo test)`. */
export interface ToolCall {
  name: string;
  /** Its most telling input, on one line. */
  detail?: string;
  /** Its result arrived: no call is open, and this was the turn's newest. */
  done?: true;
}

/** What the working line shows while a chat's agent runs, as the kit decides it: the
 *  newest call in flight and how many others are, or with none open the turn's newest,
 *  done, alone. Work it out as the chat changes, not on every draw. */
export function currentTool(topic?: Topic): { call: ToolCall; others: number } | undefined {
  if (!topic?.tools?.length) return undefined;
  const current = topicTool(topic.state, JSON.stringify(topic.tools));
  return current ? (JSON.parse(current) as { call: ToolCall; others: number }) : undefined;
}

/** A subagent working for a chat's agent, as its harness lists it (`Wire.Subagent`). */
export type Subagent = Wire.Subagent;

/** What a subagent is doing: its newest call in flight, else its newest, done. */
export function subagentTool(subagent: Subagent): ToolCall | undefined {
  if (!subagent.tools?.length) return undefined;
  const call = kitSubagentTool(JSON.stringify(subagent.tools));
  return call ? (JSON.parse(call) as ToolCall) : undefined;
}

/** The strip's heading: "1 subagent working", "3 subagents working". */
export function subagentsLabel(count: number): string {
  return `${count} ${count === 1 ? "subagent" : "subagents"} working`;
}

/** A subagent's second line: its type, model, and what it is doing, those it has. */
export function subagentLine(subagent: Subagent): string {
  const tool = subagentTool(subagent);
  return [subagent.kind, subagent.model, tool && toolText(tool)].filter(Boolean).join(" · ");
}

/** A tool call as a terminal agent writes it: `Bash(cargo test)`. */
export function toolText(call: ToolCall): string {
  return call.detail ? `${call.name}(${call.detail})` : call.name;
}

/** What a tool does, for its icon. */
export type ToolKind = "terminal" | "read" | "edit" | "search" | "web" | "agent" | "todo" | "other";

/** What a tool does, by its name, as the shared kit tells. */
export function kindOf(name: string): ToolKind {
  return toolKind(name) as ToolKind;
}

/** One tool-call line's parts; `described` when `detail` is the call's own description, in words. */
export interface ToolCallParts {
  name: string;
  detail?: string;
  described?: true;
}

/** One tool-call line (`⏺ Bash(cargo test)`, `⏺ Bash “Run the tests”`) as its parts; none for any other line. */
export function parseToolLine(line: string): ToolCallParts | undefined {
  if (!line.includes("\u23FA")) return undefined;
  const parts = toolCallLine(line);
  return parts ? (JSON.parse(parts) as ToolCallParts) : undefined;
}

/** A chat's picture: an emoji, or an image blob `fetch` returns. */
/** `generated`: the picture Vendetta drew for the chat, shown while the owner has set none. */
export type Avatar = { emoji: string } | { image: string; generated?: boolean };

export type MessageKind = Wire.Kind;
export type MessageFormat = Wire.TextFormat;
export type Sender = Wire.Sender;
/** Local delivery progress for the owner's own messages. */
export type Delivery = "sending" | "queued" | "delivered" | "accepted" | "rejected" | "failed";

export interface Blob {
  id: string;
  mime: string;
  size: number;
  width?: number;
  height?: number;
  fileName?: string;
  /** Seconds of a voice note or spoken reply. */
  duration?: number;
  /** Milliseconds of a video or audio file. */
  durationMs?: number;
  /** A video's frames a second, once the server says. */
  frameRate?: number;
  /** A video's timed text tracks, in link order. */
  subtitles?: Wire.Subtitle[];
}

export function aspectRatio(blob: Blob): number | undefined {
  return blobAspectRatio(blob.width, blob.height);
}

export interface Choice {
  text: string;
  data: string;
  role?: Wire.ButtonRole;
}

/** An `@Name` an owner message names: the link it opens and where the shown text has it, in UTF-16 offsets. */
export interface MentionLink {
  name: string;
  kind: "agent" | "task" | "photo";
  /** The agent's conversation key, the task's ID, or the photo's place among the message's attachments. */
  id: string;
  /** `vendetta://conversation/HASH` for an agent's chat, `vendetta://task/ID` for a task, `vendetta://photo/N` for the message's own photo. */
  link: string;
  at: [number, number][];
}

export interface Message {
  id: string;
  topic?: string;
  from: Sender;
  ts: number;
  kind: MessageKind;
  text: string;
  format: MessageFormat;
  bold: [number, number][];
  /** Each separate agent response of a running turn. */
  responses?: string[];
  /** Which `responses` are the agent's thinking, by index. */
  thinking?: number[];
  /** A `progress_card`'s plan: the agent's Progress as it was when created or replaced. */
  progress?: Wire.Progress;
  /** A `progress_update`'s change of the agent's Progress. */
  progressUpdate?: Wire.ProgressUpdate;
  /** The Progress item an owner message replied to. */
  progressItem?: Wire.ProgressItemRef;
  /** A question menu as a card; `resolved` once it takes no more answers. */
  question?: Wire.Question;
  /** On the receipt of an answer the agent took: each question with what was picked or typed. */
  answered?: Answered;
  /** A permission dialog, on the message holding its buttons: the call it asks about, and how it ended. */
  approval?: Wire.Approval;
  /** The approval's Always allow, beside its buttons. */
  always?: Wire.AlwaysAllow;
  /** The approval's Deny takes the owner's words as its press's `value`. */
  denyWords?: boolean;
  /** A request for a secret, on the message holding its buttons: who asks, for what, the choices, and how it ended. */
  secret?: Wire.SecretCard;
  /** Resolved question menus shown as one, with the reply prompts and the owner's replies between them, in order. */
  questionRun?: Message[];
  /** How the question of a resolved menu ended, as the messages after it tell. */
  resolution?: Resolution;
  /** Each question of `questionRun` as last shown, with the owner's replies to it, and what each asked as one line, as the kit chose them. */
  questionAsked?: { page: Wire.Question; replies: Message[] }[];
  questionTitles?: string[];
  /** The answer's one line, on a thread that has its receipt (`question::receipt`). */
  questionReceipt?: { lead: string; items: { question: string; answer: string | null }[]; text: string };
  buttons: Choice[][];
  replyPrompt: boolean;
  replyTo?: string;
  blobs: Blob[];
  clientId?: string;
  edited?: number;
  delivery?: Delivery;
  /** What became of an accepted owner prompt, as the server last said: live messages only. */
  receipt?: Wire.Receipt;
  /** While it waits, Vendetta can still keep it from the agent: Cancel takes it back. */
  cancellable?: boolean;
  /** The `send` of one never written to a server, as JSON (`isHeld`). */
  unsent?: string;
  error?: string;
  /** Why the worker refused it, on a `rejected` one; several reasons on their own lines. */
  reason?: string;
  /** The worker refused it for the agent's project sandbox: `error` says why, and sending it again would not help. */
  refusal?: Wire.Refusal;
  /** Read back from the agent's transcript: never unread, and a live copy wins. */
  history?: boolean;
  /** A worker's note: shown, never unread. */
  quiet?: boolean;
  /** What an owner voice note said, once transcribed and submitted. */
  transcript?: string;
  /** The owner interrupted the turn after this message, from any device. */
  interrupted?: boolean;
  /** Drawn from the message log: what a reply names, `CHAT.KEY`. */
  row?: string;
  /** Said in a chat of the message log, which never got it. */
  unlogged?: boolean;
  /** Its agent writes it now: nothing can be done with it yet. */
  writing?: boolean;
  /** UTF-16 units of a `writing` message's text already present when the chat opened mid-reply (`reset`). */
  writingSettled?: number;
  /** A `writing` message whose `source` has arrived (whole, waiting for its row). */
  writingDone?: boolean;
  /** Web links in the text. */
  links?: string[];
  /** The server's revision of the message, which `progress` events build on. */
  rev?: number;
  /** Content keys: a history message sharing one with a live message is the same message. */
  same?: string[];
  /** An agent's alert, which sounds when it arrives live. */
  alert?: Wire.AlertSound;
  /** The title of the page an owner message was sent from. */
  page?: string;
  /** An agent's countdown to its alert, edited when it rings or is cancelled. */
  timer?: Timer;
  /** On the first message of an agent's final reply: what a reference link names that reply by. */
  anchor?: string;
  /** The `vendetta://conversation/…` links in the text, with the chat each names. */
  refs?: Ref[];
  /** Who sent an owner-side message in the owner's place: never the owner's own, so no delivery or receipt. */
  origin?: Origin;
  /** One response of a running turn, as `displayed` shows it. */
  step?: boolean;
  /** A step that is the agent's thinking: shown apart, never read aloud or previewed. */
  thought?: boolean;
  /** The owner's marks on media the agent sent, and that media as the server keeps it. */
  marks?: Wire.Mark[];
  marked?: Wire.BlobRef[];
  /** A marked send's spoken notes and message, transcribed once heard. */
  spoken?: Wire.Spoken[];
  /** The owner's marks on lines of a plugin page. */
  pageMarks?: Wire.PageMarkShown[];
  /** The agents and tasks an owner message names, as links: the kit takes the server's references block off its text. */
  mentions?: MentionLink[];
  /** A note between the people of a shared chat, never the agent's: who wrote it and whom it names. */
  note?: Wire.Note;
  /** In a group's chat: who wrote it and whom it asks. */
  inGroup?: Wire.InGroup;
  /** A shown response's live code changes, in the order of its tool lines (never saved). */
  edits?: Wire.LiveEdit[];
  /** The page of the turn's full uncommitted changes, `vendetta://page/diff/work-ID`. */
  editsLink?: string;
  /** A shown response in the order the agent made it: text, tool lines (with the key that expands them) and edit cards. Draw these in turn; absent for any other message. */
  parts?: Wire.Part[];
  // What the kit works out of it, as the engine reports it.
  /** Sent by the owner from this or another app, rather than in their place. */
  isOwn?: boolean;
  /** A send that failed or was refused offers Send again: never one the worker refused for a project sandbox. */
  offersSendAgain?: boolean;
  /** What sending a dropped prompt again sends: its text, or a voice note's transcript. */
  resendText?: string;
  /** The status and plan that remain of progress once its responses are shown. */
  isStatus?: boolean;
  /** It may have prose to read aloud; `spokenText` derives it. */
  mayBeSpoken?: boolean;
  /** A text message without text, media, or buttons; a timer or an alert shows without text. */
  blank?: boolean;
}

/** One question of an answer, as asked, with what was picked or typed. */
export type AnsweredItem = Wire.AnsweredItem;
/** What the owner answered to an agent's question, or that they cancelled it. */
export type Answered = Wire.Answered;
/** How a question menu ended: answered or cancelled here, or resolved otherwise, as in the agent's terminal. */
export type Resolution = "answered" | "cancelled" | "resolved";

/** A message frame's payload as the kit's engine reads it; none when the kit can't read it (an alert sound it doesn't know), as the engine drops it. */
export function fromWire(message: Wire.Message): Message | undefined {
  const read = messageFromWire(JSON.stringify(message));
  return read === undefined ? undefined : (JSON.parse(read) as Message);
}

/** Who sent an owner-side message in the owner's place. */
export interface Origin {
  kind: Wire.OriginKind;
  /** What to call the sender: "Team update", the sending agent's title, or the schedule's ID. */
  name?: string;
  /** The sending agent's chat, when it has one. */
  topic?: string;
  /** For a person: what of theirs sent it, as their worker says; shown, never trusted. */
  via?: Wire.OriginVia;
}


/**
 * An origin card's label: a lead, and the sender's name after it, which links to
 * the sender's chat when it has one. "Team update", "From Review agent", "Schedule daily-seo".
 */
export function originLabel(origin: Origin): { lead: string; name?: string } {
  const [lead, name] = kitOriginLabel(origin.kind, origin.name);
  return name === undefined ? { lead } : { lead, name };
}

/** The label as one line, for screen readers and quotes. */
export function originTitle(origin: Origin): string {
  return kitOriginTitle(origin.kind, origin.name);
}

/**
 * What sounded a root-chat alert or timer, as its card names it: "From bambu-watch-p1p".
 * An agent's own alerts have none: their chat is the agent.
 */
export function sourceLabel(message: Message): string | undefined {
  const origin = message.from === "agent" ? message.origin : undefined;
  if (!origin || (origin.kind !== "process" && origin.kind !== "plugin") || (!message.alert && !message.timer)) return undefined;
  return origin.name ? `From ${origin.name}` : origin.kind === "process" ? "From a process" : "From a plugin";
}

export function images(message: Message): Blob[] {
  return message.blobs.filter((blob) => blob.mime.startsWith("image/"));
}

/** Whether a message's response is the agent's thinking. */
export function isThinking(message: Message, index: number): boolean {
  return !!message.thinking?.includes(index);
}

/** What a turn said: its responses that are not thinking. */
export function said(message: Message): string[] {
  return (message.responses ?? []).filter((_, index) => !isThinking(message, index));
}


/** The agent's final reply, the one that notifies; only finals are Markdown. */
export function isFinal(message: Message): boolean {
  return message.from === "agent" && message.format === "markdown" && !message.step;
}

/**
 * Whether a message may notify the owner: never a turn's in-between work (its
 * running copy, a step, or one carrying responses), only what ends or stops a
 * turn and what an agent sends on purpose; an alert always, as the server's
 * pushes do.
 */
export function notifies(message: Message): boolean {
  if (message.alert) return true;
  return !(message.format === "progress" || !!message.step || !!message.responses?.length);
}

/** A chat row: one message, as the kit's rows give them. */
export type ChatRow = { id: string; message: Message };

/** The messages a row shows, oldest first. */
export function rowMessages(row: ChatRow): Message[] {
  return [row.message];
}

/** The newest line a message says, as plain text: what a working agent is on. */
export function latestLine(message: Message): string {
  return kitLatestLine(message.responses?.at(-1) ?? message.text);
}

/** A text message without text, media, or buttons, as the kit reads it: a timer or an alert shows without text. */
export const isBlank = (message: Message): boolean => !!message.blank;

/** How long something has run: "12s" in its first minute, then "20m", "1h 3m". */
export function elapsedText(ms: number): string {
  return kitElapsedText(Math.max(0, ms) / 1000);
}

/** Whether the chats run on more than one worker, the server's own counting as one: only then is each named by its worker. */
export function onWorkers(topics: Record<string, Topic>): boolean {
  const workers = new Set<string>();
  for (const topic of Object.values(topics)) {
    workers.add(topic.worker?.id ?? "");
    if (workers.size > 1) return true;
  }
  return false;
}

/** Where a chat's agent runs, as iOS's `AgentPlace` (#381): `short` before a row's folder
 *  (`arch`, `arch/home`), `full` in its header and what search matches (`arch · sandbox home`). */
export interface AgentPlace {
  short: string;
  full: string;
  sandbox: boolean;
  /** Its worker's id, whose icon stands in its name's place while the workers list has it. */
  worker?: string;
  /** The sandbox's name, drawn beside its worker's icon. */
  sandboxName?: string;
}

/** The place of an agent on worker `worker` in sandbox `sandbox`: none when neither is named,
 *  as a host's own agent off a coordinator. */
export function agentPlace(worker: string | undefined, sandbox: string | undefined): AgentPlace | undefined {
  const short = placeShort(worker, sandbox);
  const full = placeFull(worker, sandbox);
  return short && full ? { short, full, sandbox: !!sandbox } : undefined;
}

/** A chat's place, its worker as `worker` names it when given (the one the coordinator
 *  named, while the app is direct to another). */
export function topicPlace(topic: Pick<Topic, "worker" | "sandbox">, worker?: Wire.TopicWorker): AgentPlace | undefined {
  const on = topic.worker ?? worker;
  const place = agentPlace(on?.name, topic.sandbox?.name);
  return place && { ...place, worker: on?.id, sandboxName: place.sandbox ? topic.sandbox?.name : undefined };
}

/** The worker a chat's agent runs on while it is out of reach, and read-only: the app is on another worker (paired with it, or
 *  direct while the coordinator is down), or the coordinator does not hear it. */
export function unreachableWorker(topic: { worker?: Wire.TopicWorker } | undefined, endpoints: { workerUnreachable(worker: string | undefined): boolean } | undefined): Wire.TopicWorker | undefined {
  const worker = topic?.worker;
  return worker && endpoints?.workerUnreachable(worker.id) ? worker : undefined;
}
