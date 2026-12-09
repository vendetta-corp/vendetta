// Local views of the app protocol's generated wire types (wire.ts).
import type * as Wire from "./wire";
import { alertSound } from "./alerts";
import { type Timer, parseTimer } from "./timers";
import { agentNeedsAttention, blobAspectRatio, elapsedText as kitElapsedText, originLabel as kitOriginLabel, latestLine as kitLatestLine, originTitle as kitOriginTitle, toolCallLine, toolKind } from "./rust";
import { type Ref, parseRefs } from "./references";
import { type ShareTo, type SharedFrom } from "./sharing";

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

export function agentState(value: unknown): AgentState {
  return STATES.includes(value as AgentState) ? (value as AgentState) : "unknown";
}

/** Whether a chat takes a prompt now: idle or at work, at its usage limit, or exited, which a prompt resumes; never with a question or approval open. */
export function takesInput(state: AgentState): boolean {
  return idleLike(state) || state === "running" || state === "limited" || state === "exited";
}

/**
 * A chat's state as Simple mode shows it: working, a question, an approval,
 * its team at work, its usage limit, or else ready. Whether its agent still runs is never shown: an exited
 * conversation resumes with the next message.
 */
export function simpleState(state: AgentState): AgentState {
  if (state === "running" || state === "starting") return "running";
  if (state === "question" || state === "approval" || state === "team_working" || state === "limited") return state;
  return "idle";
}

/** A chat's sandbox as Simple shows it: a stopped one, which the next message starts, looks running. */
export function simpleSandbox(sandbox: AgentSandbox | undefined): AgentSandbox | undefined {
  return sandbox?.state === "stopped" ? { ...sandbox, state: "running" } : sandbox;
}

/** How long after a message to a conversation that is not running Simple says it starts. */
export const SIMPLE_RESUME_MS = 120_000;

/**
 * What Simple's working line says, or nothing: "Working" while the agent
 * works, "Starting…" while it starts, and while a message the owner just
 * sent to a conversation that is not running resumes it (until the agent
 * says anything, the message is refused, or two minutes pass).
 */
export function simpleWorking(state: AgentState, messages: readonly Message[], now: number): "Working" | "Starting…" | undefined {
  if (state === "running") return "Working";
  if (state === "starting") return "Starting…";
  if (state !== "exited") return undefined;
  const last = messages.at(-1);
  const resuming = last?.from === "owner" && last.delivery !== "rejected" && last.delivery !== "failed" && now - last.ts < SIMPLE_RESUME_MS;
  return resuming ? "Starting…" : undefined;
}

/** Approval and questions need the owner; they sort and badge first. */
export function needsAttention(state: AgentState): boolean {
  return agentNeedsAttention(state);
}

export const stateLabel: Record<AgentState, string> = {
  running: "Running",
  idle: "Ready",
  question: "Question waiting",
  approval: "Approval required",
  starting: "Starting…",
  team_working: "Team working",
  limited: "Usage limit",
  unknown: "Unknown",
  exited: "Exited",
};

export interface ProjectGroup {
  id: string;
  name: string;
  /** A project another person shares: their display name. */
  sharedBy?: string;
  /** The project's sandbox, when it is a sandbox project. */
  sandbox?: AgentSandbox;
  /** The project record it is (`agents projects`' `id`); absent for another person's shared project. */
  projectId?: string;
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
  /** Nothing about it notifies the owner, but for its alerts; its chat still counts unread. */
  muted: boolean;
  /** The owner keeps the conversation: auto-delete never removes it. */
  kept: boolean;
  /** It goes once idle for the server's `ephemeral_after_ms`. */
  ephemeral: boolean;
  /** Its session reloads for new tools the admin shared once it is idle: live state, never a state of its own. */
  reloadPending: boolean;
  /** When its status was last reported, while it reports no more (its native bridge stopped): live state, never saved. */
  staleMs?: number;
  /** While limited: when its provider's usage limit resets, where that is known: live state, never saved. */
  limitResetsMs?: number;
  /** While running only for background work its ended turn left: how many jobs (servers aside). Live state, never saved. */
  backgroundJobs?: number;
  /** While running only for background work: when its turn ended, by the worker. Live state, never saved. */
  backgroundSinceMs?: number;
  /** While running a turn: when it began, by the worker, for its elapsed time. Live state, never saved. */
  turnStartedMs?: number;
  /** When the owner's Stop reached its agent, while that process runs on: Stopping, then Force stop. Live state, never saved. */
  stoppingMs?: number;
  /** Its agent runs an older build of its harness than a launch starts now, with each version where known: Restart moves it. Live state, never saved. */
  staleBuild?: Wire.StaleBuild;
  /** Its history could not be read (`failed`: "Couldn't load this chat's history" with Retry), or is read again (`retrying`). Live state, never saved. */
  history?: Wire.TopicHistory;
  /** Its exited conversation can't continue: why, shown with Delete in place of the composer. Live state, never saved. */
  ended?: string;
  /** Its conversation's hash, as `vendetta://conversation/HASH` names it, while it has one. */
  conversation?: string;
  /** Its conversation as every endpoint of the fleet names it, by which a switch of endpoints finds it again. */
  fleetKey?: string;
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

/** The tool calls a chat's agent has in flight, oldest first, or with none open its
 *  turn's newest, done; none unless it is running. */
export function inFlight(topic?: Topic): ToolCall[] {
  return topic?.state === "running" ? (topic.tools ?? []) : [];
}

/** What the working line shows: the newest call in flight and how many more there are,
 *  or with none open the turn's newest, done, alone. */
export function currentTool(tools: ToolCall[]): { call: ToolCall; more: number } | undefined {
  const open = tools.filter((t) => !t.done);
  const call = open.at(-1) ?? tools.at(-1);
  return call && { call, more: Math.max(0, open.length - 1) };
}

/** A subagent working for a chat's agent, as its harness lists it (`Wire.Subagent`). */
export type Subagent = Wire.Subagent;

/** What a subagent is doing: its newest call in flight, else its newest, done. */
export function subagentTool(subagent: Subagent): ToolCall | undefined {
  return currentTool((subagent.tools ?? []) as ToolCall[])?.call;
}

/** The strip's heading: "1 subagent working", "3 subagents working". */
export function subagentsLabel(count: number): string {
  return `${count} ${count === 1 ? "subagent" : "subagents"} working`;
}

/** A subagent's status in words. */
export function subagentStatus(status: Wire.SubagentStatus): string {
  return status === "waiting" ? "Waiting" : status === "pending" ? "Pending" : "Running";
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

/** One tool-call line (`⏺ Bash(cargo test)`) as its call; none for any other line. */
export function parseToolLine(line: string): ToolCall | undefined {
  if (!line.includes("\u23FA")) return undefined;
  const parts = toolCallLine(line);
  if (!parts) return undefined;
  return parts.length > 1 ? { name: parts[0], detail: parts[1] } : { name: parts[0] };
}

/** A chat's picture: an emoji, or an image blob `fetch` returns. */
export type Avatar = { emoji: string } | { image: string };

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

function fromWireBlob(blob: Wire.BlobRef): Blob {
  return {
    id: blob.id,
    mime: blob.mime,
    size: blob.size,
    width: blob.width,
    height: blob.height,
    fileName: blob.file_name,
    duration: blob.duration,
    durationMs: blob.duration_ms,
    frameRate: blob.frame_rate,
    subtitles: blob.subtitles,
  };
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
  /** A request for a secret, on the message holding its buttons: who asks, for what, the choices, and how it ended. */
  secret?: Wire.SecretCard;
  /** Resolved question menus shown as one, with the reply prompts and the owner's replies between them, in order. */
  questionRun?: Message[];
  /** How the question of a resolved menu ended, as the messages after it tell. */
  resolution?: Resolution;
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
}

/** One question of an answer, as asked, with what was picked or typed. */
export type AnsweredItem = Wire.AnsweredItem;
/** What the owner answered to an agent's question, or that they cancelled it. */
export type Answered = Wire.Answered;
/** How a question menu ended: answered or cancelled here, or resolved otherwise, as in the agent's terminal. */
export type Resolution = "answered" | "cancelled" | "resolved";

/** An answer card's data; anything malformed is none, and the receipt shows its text. */
export function parseAnswered(value: unknown): Answered | undefined {
  const fields = obj(value);
  const cancelled = bool(fields.cancelled);
  if (cancelled === undefined || !Array.isArray(fields.items)) return undefined;
  const items = arr(fields.items).flatMap((entry): AnsweredItem[] => {
    const f = obj(entry);
    const question = str(f.question)?.trim();
    if (!question) return [];
    const item: AnsweredItem = { question };
    const header = str(f.header)?.trim();
    const choices = arr(f.choices).flatMap((c) => (typeof c === "string" && c.trim() ? [c] : []));
    const custom = str(f.custom);
    const note = str(f.note);
    if (header) item.header = header;
    if (choices.length) item.choices = choices;
    if (custom?.trim()) item.custom = custom;
    if (note?.trim()) item.note = note;
    return [item];
  });
  // An answer names its questions; a cancellation may stand alone.
  if (!items.length && !cancelled) return undefined;
  return { cancelled, items };
}

export function fromWire(message: Wire.Message): Message {
  const history = message.history === true;
  const answered = parseAnswered(message.answered);
  const origin = message.from === "owner" ? parseOrigin(message.origin) : undefined;
  // A prompt someone else sent is not the owner's to track.
  const own = message.from === "owner" && !history && !origin;
  return {
    id: message.id,
    topic: message.topic,
    from: message.from,
    ts: message.ts,
    kind: message.kind,
    text: message.text,
    format: message.format,
    bold: message.bold ?? [],
    responses: message.responses,
    thinking: message.responses && message.thinking?.length ? message.thinking : undefined,
    ...(message.progress ? { progress: message.progress } : {}),
    ...(message.progress_update ? { progressUpdate: message.progress_update } : {}),
    ...(message.progress_item ? { progressItem: message.progress_item } : {}),
    question: message.question,
    ...(answered ? { answered } : {}),
    ...(message.approval ? { approval: message.approval } : {}),
    ...(message.secret ? { secret: message.secret } : {}),
    buttons: message.buttons ?? [],
    replyPrompt: message.reply_prompt ?? false,
    replyTo: message.reply_to,
    blobs: (message.blobs ?? []).map(fromWireBlob),
    clientId: message.client_id,
    edited: message.edited,
    delivery: origin ? undefined : (message.outcome ?? (own ? "queued" : undefined)),
    receipt: own ? message.receipt : undefined,
    ...(own && message.receipt === "waiting" && message.cancellable ? { cancellable: true } : {}),
    ...(own && message.outcome === "rejected" && message.reason ? { reason: message.reason } : {}),
    ...(message.marks?.length ? { marks: message.marks, marked: message.marked ?? [] } : {}),
    ...(message.spoken?.length ? { spoken: message.spoken } : {}),
    ...(message.page_marks?.length ? { pageMarks: message.page_marks } : {}),
    history: history || undefined,
    quiet: message.quiet || undefined,
    transcript: message.transcript,
    ...(message.interrupted ? { interrupted: true } : {}),
    links: message.links,
    same: message.same,
    alert: message.from === "agent" ? alertSound(message.alert) : undefined,
    page: message.from === "owner" ? message.page || undefined : undefined,
    timer: message.from === "agent" ? parseTimer(message.timer) : undefined,
    anchor: message.anchor || undefined,
    refs: parseRefs(message.refs),
    ...(origin ? { origin } : {}),
    ...(message.rev ? { rev: message.rev } : {}),
  };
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

const ORIGIN_KINDS: readonly string[] = ["agent", "worker", "schedule", "dictation", "person", "plugin", "process"] satisfies Wire.OriginKind[];
const VIA_KINDS: readonly string[] = ["app", "terminal", "agent", "dictation", "schedule"] satisfies Wire.OriginViaKind[];

function parseOrigin(value: unknown): Origin | undefined {
  const fields = obj(value);
  const kind = str(fields.kind);
  if (!kind || !ORIGIN_KINDS.includes(kind)) return undefined;
  const name = str(fields.name)?.trim();
  const topic = str(fields.topic);
  const via = obj(fields.via);
  const viaKind = kind === "person" ? str(via.kind) : undefined;
  const viaName = str(via.name)?.trim();
  return {
    kind: kind as Wire.OriginKind,
    ...(name ? { name } : {}),
    ...(topic ? { topic } : {}),
    ...(viaKind && VIA_KINDS.includes(viaKind) ? { via: { kind: viaKind as Wire.OriginViaKind, ...(viaName ? { name: viaName } : {}) } } : {}),
  };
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

/** Who wrote a message, in a reply's quote. */
export function senderName(message: Message): string {
  if (message.from === "agent") return message.origin?.name ?? "Agent";
  if (message.origin) {
    const { lead, name } = originLabel(message.origin);
    return name && message.origin.kind === "agent" ? name : name ? `${lead} ${name}` : lead;
  }
  return message.from === "owner" ? "You" : "Agent";
}

export function numericId(message: Message): number {
  return /^\d+$/.test(message.id) ? Number(message.id) : 0;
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

/** A chat row: one message, or a run of in-between responses shown folded, as the kit's rows give them. */
export type ChatRow = { id: string; message: Message } | { id: string; responses: Message[] };

/** The messages a row shows, oldest first. */
export function rowMessages(row: ChatRow): Message[] {
  return "responses" in row ? row.responses : [row.message];
}

/** The newest line a message says, as plain text: what a working agent is on. */
export function latestLine(message: Message): string {
  return kitLatestLine(message.responses?.at(-1) ?? message.text);
}

/** A text message without text, media, marks, or buttons. */
export function isBlank(message: Message): boolean {
  return (
    message.kind === "text" &&
    !message.marks?.length &&
    !message.pageMarks?.length &&
    !message.spoken?.length &&
    !message.text.trim() &&
    !message.responses?.length &&
    message.blobs.length === 0 &&
    message.buttons.length === 0
  );
}

/** Consecutive messages from one sender, a few minutes apart, on one day. */
export function sameRun(a: Message, b: Message): boolean {
  return (
    a.from === b.from &&
    // A prompt someone else sent is its own run.
    a.origin?.kind === b.origin?.kind &&
    a.origin?.name === b.origin?.name &&
    Math.abs(b.ts - a.ts) < 5 * 60 * 1000 &&
    new Date(a.ts).toDateString() === new Date(b.ts).toDateString() &&
    a.format !== "progress" &&
    b.format !== "progress"
  );
}

/**
 * When the running turn began, for the working line's elapsed time: the
 * worker's `started` whenever it says, since a turn a manager, a schedule, or
 * background work started has no owner prompt; else the newest owner prompt,
 * unless the agent finished a reply after it (a turn someone else started),
 * else `seen`, when this device first saw it run.
 */
export function turnStart(messages: readonly Message[], seen: number, started?: number): number {
  if (started !== undefined) return started;
  for (let i = messages.length - 1; i >= 0; i--) {
    const message = messages[i];
    if (isFinal(message)) return seen;
    if (message.from === "owner") return Math.min(message.ts, seen);
  }
  return seen;
}

/** A running turn's elapsed time: "12s", "1m 20s", "1h 3m". */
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

/** The workers each project's chats run on, by name, for the chats that name one. */
const groupWorkerCache = new WeakMap<Record<string, Topic>, Map<string, Set<string>>>();
export function groupWorkers(topics: Record<string, Topic>): Map<string, Set<string>> {
  let spread = groupWorkerCache.get(topics);
  if (spread) return spread;
  spread = new Map();
  for (const topic of Object.values(topics)) {
    if (!topic.group || !topic.worker) continue;
    let names = spread.get(topic.group);
    if (!names) spread.set(topic.group, (names = new Set()));
    names.add(topic.worker.name);
  }
  groupWorkerCache.set(topics, spread);
  return spread;
}

/** The worker a chat's row names, as iOS's: none while every chat runs on one worker, and
 *  none in a project whose chats all run on one, which its header names; the Master's always. */
export function rowWorkerName(topics: Record<string, Topic>, topic: Topic): string | undefined {
  if (!topic.worker || !onWorkers(topics)) return undefined;
  if (!topic.master && topic.group && (groupWorkers(topics).get(topic.group)?.size ?? 0) < 2) return undefined;
  return topic.worker.name;
}

/** The names of the other workers these chats run on, in order, for a project's row. */
export function workerNames(topics: readonly Topic[]): string[] {
  return [...new Set(topics.flatMap((topic) => (topic.worker ? [topic.worker.name] : [])))].sort();
}

/** The worker a chat's agent runs on while it is out of reach: the app is direct to another worker, or the coordinator does not hear it.
 *  `saved` is the worker the coordinator named for it, for a worker direct names none for another's chats. */
export function unreachableWorker(topic: { worker?: Wire.TopicWorker } | undefined, endpoints: { workerUnreachable(worker: string | undefined): boolean } | undefined, saved?: Wire.TopicWorker): Wire.TopicWorker | undefined {
  const worker = topic?.worker ?? (topic ? saved : undefined);
  return worker && endpoints?.workerUnreachable(worker.id) ? worker : undefined;
}
