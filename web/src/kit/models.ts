// Local views of the app protocol's generated wire types (wire.ts).
import { cueHeading, cueWords } from "./cues";
import type { Cue } from "./vtt";
import type * as Wire from "./wire";
import { alertSound } from "./alerts";
import { type Timer, parseTimer } from "./timers";
import { elapsedText as kitElapsedText, originLabel as kitOriginLabel, speakable, toolCallLine, toolKind, withoutToolCalls } from "./rust";
import { type Ref, parseRefs } from "./references";
import { type ShareTo, type SharedFrom, parseShareTo, parseShared } from "./sharing";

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
const STATES: AgentState[] = ["running", "idle", "question", "approval", "starting", "unknown", "exited"];

export function agentState(value: unknown): AgentState {
  return STATES.includes(value as AgentState) ? (value as AgentState) : "unknown";
}

/** Whether a chat takes a prompt now: idle or at work, or exited, which a prompt resumes; never with a question or approval open. */
export function takesInput(state: AgentState): boolean {
  return state === "idle" || state === "running" || state === "exited";
}

/**
 * A chat's state as Simple mode shows it: working, a question, an approval,
 * or else ready. Whether its agent still runs is never shown: an exited
 * conversation resumes with the next message.
 */
export function simpleState(state: AgentState): AgentState {
  if (state === "running" || state === "starting") return "running";
  if (state === "question" || state === "approval") return state;
  return "idle";
}

/** A chat's machine as Simple shows it: a stopped one, which the next message starts, looks running. */
export function simpleMachine(machine: AgentMachine | undefined): AgentMachine | undefined {
  return machine?.state === "stopped" ? { ...machine, state: "running" } : machine;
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
  return state === "approval" || state === "question";
}

export const stateLabel: Record<AgentState, string> = {
  running: "Running",
  idle: "Ready",
  question: "Question waiting",
  approval: "Approval required",
  starting: "Starting…",
  unknown: "Unknown",
  exited: "Exited",
};

export interface ProjectGroup {
  id: string;
  name: string;
  /** A project another person shares: their display name. */
  sharedBy?: string;
  /** The project's machine, when it is a container project. */
  machine?: AgentMachine;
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
  /** When auto-delete will remove this stopped conversation, or an ephemeral one while it stays idle. */
  deletesMs?: number;
  /** The project machine the agent runs in; absent for the computer's own. */
  machine?: AgentMachine;
  /** The project file that declares the agent: it always runs, a stop pauses it. */
  declared?: Declared;
  /** Another person shares this chat: whose, with what role, and whether their Muxscope answers. */
  shared?: SharedFrom;
  /** Who this person shares the chat's project with. */
  shares?: ShareTo[];
}

export type Declared = Wire.Declared;

/** A topic's `declared`; one this client cannot read is none. */
export function parseDeclared(value: unknown): Declared | undefined {
  if (value === undefined || value === null) return undefined;
  const fields = obj(value);
  const folder = str(fields.folder);
  const id = str(fields.id);
  if (!folder || !id) return undefined;
  const failed = str(fields.failed);
  return { folder, id, paused: fields.paused === true, ...(failed ? { failed } : {}) };
}

/** A declared agent the owner can start: paused, or failed after a crash loop or an uncertain start. */
export const startable = (declared?: Declared): boolean => !!declared && (declared.paused || !!declared.failed);

export type AgentMachine = Wire.AgentMachine;
export type MachineState = Wire.MachineState;
const MACHINE_STATES: MachineState[] = ["running", "stopped", "unreachable", "unavailable"];

/**
 * An agent's project machine. A state this client does not know reads
 * unreachable, so the agent is never taken for the computer's own or for one
 * that takes input; a name Muxscope would never give is no machine.
 */
export function parseMachine(value: unknown): AgentMachine | undefined {
  if (value === undefined || value === null) return undefined;
  const fields = obj(value);
  const name = str(fields.name);
  if (!name || name.length > 63 || !/^[a-z0-9][a-z0-9_.-]*$/.test(name)) return undefined;
  const state = MACHINE_STATES.includes(fields.state as MachineState) ? (fields.state as MachineState) : "unreachable";
  return { name, state };
}

/** A machine agent that takes no input now: its machine is stopped, out of reach, or its runtime is unusable. */
export const machineDown = (machine?: AgentMachine): boolean => !!machine && machine.state !== "running";

const REFUSALS: Wire.Refusal[] = [
  "machine_stopped",
  "machine_unreachable",
  "machine_unavailable",
  "machine_unsupported",
  "machine_busy",
  "share_none",
  "sharer_only",
  "share_revoked",
  "peer_unreachable",
  "peer_unsupported",
  "not_container",
  "not_git",
  "admin_only",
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

function parsePins(value: unknown): Pin[] {
  return arr(value).flatMap((entry): Pin[] => {
    const fields = obj(entry);
    const page = str(fields.page);
    const blob = str(fields.blob);
    return page && blob ? [{ page, blob, title: str(fields.title)?.trim() || page }] : [];
  });
}

/** One tool call, as Claude Code shows it: `⏺ Bash(cargo test)`. */
export interface ToolCall {
  name: string;
  /** Its most telling input, on one line. */
  detail?: string;
  /** Its result arrived: no call is open, and this was the turn's newest. */
  done?: true;
}

function parseTools(value: unknown): ToolCall[] {
  return arr(value).flatMap((entry): ToolCall[] => {
    const fields = obj(entry);
    const name = str(fields.name)?.trim();
    const detail = str(fields.detail)?.trim();
    if (!name) return [];
    const call: ToolCall = detail ? { name, detail } : { name };
    return [fields.done === true ? { ...call, done: true } : call];
  });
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

/** A tool call as Claude Code writes it: `Bash(cargo test)`. */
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

/** The newest tool call in a text, as words without its line's mark. */
function newestToolText(text: string): string {
  for (const line of text.split(/\r?\n/).reverse()) {
    const call = parseToolLine(line);
    if (call) return toolText(call);
  }
  return "";
}

/** A chat's picture: an emoji, or an image blob `fetch` returns. */
export type Avatar = { emoji: string } | { image: string };

/** Exactly one of an emoji or an image; anything else is no picture. */
export function parseAvatar(value: unknown): Avatar | undefined {
  const fields = obj(value);
  const emoji = str(fields.emoji);
  const image = str(fields.image);
  if (emoji && !image) return { emoji };
  if (image && !emoji) return { image };
  return undefined;
}

export function fromWireTopic(topic: Wire.Topic): Topic {
  const avatar = parseAvatar(topic.avatar);
  const tools = parseTools(topic.tools);
  const pins = parsePins(topic.pins);
  const machine = parseMachine(topic.machine);
  const declared = parseDeclared(topic.declared);
  const shared = parseShared(topic.shared);
  const shares = parseShareTo(topic.shares);
  return {
    id: topic.id,
    title: topic.title,
    state: topic.state,
    group: topic.group,
    master: topic.master,
    manager: topic.manager === true,
    ...(topic.managers?.length ? { managers: [...topic.managers] } : {}),
    read: Number(topic.read) || 0,
    createdMs: topic.created_ms,
    muted: topic.muted === true,
    kept: topic.kept === true,
    ephemeral: topic.ephemeral === true,
    reloadPending: topic.reload_pending,
    ...((topic.ephemeral === true || (topic.state === "exited" && !topic.kept)) && typeof topic.deletes_ms === "number" ? { deletesMs: topic.deletes_ms } : {}),
    ...(machine ? { machine } : {}),
    ...(declared ? { declared } : {}),
    ...(shared ? { shared } : {}),
    ...(shares.length && !shared ? { shares } : {}),
    ...(avatar ? { avatar } : {}),
    ...(tools.length ? { tools } : {}),
    ...(pins.length ? { pins } : {}),
  };
}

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
  return blob.width && blob.height ? blob.width / blob.height : undefined;
}

export interface Choice {
  text: string;
  data: string;
  role?: Wire.ButtonRole;
}

/** Literal text with bold UTF-16 ranges. */
export interface Styled {
  text: string;
  bold: [number, number][];
}

/** An `@Name` an owner message names: the link it opens and where the shown text has it, in UTF-16 offsets. */
export interface MentionLink {
  name: string;
  kind: "agent" | "task" | "photo";
  /** The agent's conversation key, the task's ID, or the photo's place among the message's attachments. */
  id: string;
  /** `muxscope://conversation/HASH` for an agent's chat, `muxscope://task/ID` for a task, `muxscope://photo/N` for the message's own photo. */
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
  footer?: Styled;
  /** Each separate agent response of a running turn. */
  responses?: string[];
  /** Which `responses` are the agent's thinking, by index. */
  thinking?: number[];
  /** The agent's todo list during a turn. */
  plan?: Wire.Plan;
  /** A question menu as a card; `resolved` once it takes no more answers. */
  question?: Wire.Question;
  /** On the receipt of an answer the agent took: each question with what was picked or typed. */
  answered?: Answered;
  /** A permission dialog, on the message holding its buttons: the call it asks about, and how it ended. */
  approval?: Wire.Approval;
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
  error?: string;
  /** Why the worker refused it, on a `rejected` one; several reasons on their own lines. */
  reason?: string;
  /** The worker refused it for the agent's project machine: `error` says why, and sending it again would not help. */
  refusal?: Wire.Refusal;
  /** Read back from the agent's transcript: never unread, and a live copy wins. */
  history?: boolean;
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
  /** The `muxscope://conversation/…` links in the text, with the chat each names. */
  refs?: Ref[];
  /** Who sent an owner-side message in the owner's place: never the owner's own, so no delivery or receipt. */
  origin?: Origin;
  /** What it reads aloud: the prose of its text, or of each response. */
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
    footer: message.footer && { text: message.footer.text, bold: message.footer.bold ?? [] },
    responses: message.responses,
    thinking: message.responses && message.thinking?.length ? message.thinking : undefined,
    plan: message.plan,
    question: message.question,
    ...(answered ? { answered } : {}),
    ...(message.approval ? { approval: message.approval } : {}),
    buttons: message.buttons ?? [],
    replyPrompt: message.reply_prompt ?? false,
    replyTo: message.reply_to,
    blobs: (message.blobs ?? []).map(fromWireBlob),
    clientId: message.client_id,
    edited: message.edited,
    delivery: origin ? undefined : (message.outcome ?? (own ? "queued" : undefined)),
    receipt: own ? message.receipt : undefined,
    ...(own && message.outcome === "rejected" && message.reason ? { reason: message.reason } : {}),
    ...(message.marks?.length ? { marks: message.marks, marked: message.marked ?? [] } : {}),
    ...(message.spoken?.length ? { spoken: message.spoken } : {}),
    ...(message.page_marks?.length ? { pageMarks: message.page_marks } : {}),
    history: history || undefined,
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

/** A running turn's change at its end, applied to the copy at its `base`. */
export function applyProgress(message: Message, delta: Wire.ProgressDelta): Message {
  const keep = <T>(list: T[] | undefined, more: T[]) => [...(list ?? []).slice(0, delta.from), ...more];
  const responses = keep(message.responses, delta.responses);
  return {
    ...message,
    responses,
    same: keep(message.same, delta.same),
    thinking: delta.thinking?.length ? delta.thinking : undefined,
    links: delta.links,
    refs: parseRefs(delta.refs),
    ...(delta.plan_unchanged
      ? {}
      : { plan: delta.plan, footer: delta.footer && { text: delta.footer.text, bold: delta.footer.bold ?? [] } }),
    rev: delta.rev,
    edited: delta.edited,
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

const ORIGIN_KINDS: readonly string[] = ["agent", "worker", "schedule", "dictation", "person", "plugin"] satisfies Wire.OriginKind[];
const VIA_KINDS: readonly string[] = ["app", "chooser", "agent", "dictation", "schedule"] satisfies Wire.OriginViaKind[];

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

/** Who wrote a message, in a reply's quote. */
export function senderName(message: Message): string {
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

/** Photos and videos alone, with nothing else to show: runs of them group into one album. */
export function isImagesOnly(message: Message): boolean {
  const pictures = message.blobs.filter((blob) => blob.mime.startsWith("image/") || blob.mime.startsWith("video/"));
  return (
    (message.kind === "image" || message.kind === "video" || message.kind === "album") &&
    !message.text &&
    message.buttons.length === 0 &&
    !message.replyTo &&
    pictures.length > 0 &&
    pictures.length === message.blobs.length
  );
}

/** The status and plan that remain of progress once its responses are shown. */
export function isStatus(message: Message): boolean {
  return message.format === "progress" && !message.text;
}

/** Whether a message's response is the agent's thinking. */
export function isThinking(message: Message, index: number): boolean {
  return !!message.thinking?.includes(index);
}

/** What a turn said: its responses that are not thinking. */
export function said(message: Message): string[] {
  return (message.responses ?? []).filter((_, index) => !isThinking(message, index));
}

/** withoutToolCalls's results by text, as each render asks again; the oldest go first past 2,000. */
const untooled = new Map<string, string>();

/** A response without its tool-call lines (`⏺ Bash(cargo test)`); empty when it held only those. */
export function withoutTools(text: string): string {
  if (!text.includes("\u23FA")) return text;
  let value = untooled.get(text);
  if (value === undefined) {
    value = withoutToolCalls(text);
    if (untooled.size >= 2000) untooled.delete(untooled.keys().next().value as string);
    untooled.set(text, value);
  }
  return value;
}

/**
 * How the chat shows a message. Each response of a running turn becomes its
 * own agent message, followed by the status and plan. Thinking is plain text,
 * and left out entirely when it is hidden; hidden tool calls leave a response
 * without its tool lines, or out when it held only those.
 */
export function displayed(message: Message, showThinking = true, showToolCalls = true): Message[] {
  if (!message.responses?.length) return [message];
  const shown: Message[] = message.responses.flatMap((said, index): Message[] => {
    const thought = isThinking(message, index);
    if (thought && !showThinking) return [];
    const text = showToolCalls || thought ? said : withoutTools(said);
    if (!text) return [];
    return [
      {
        ...message,
        id: `${message.id}~${index}`,
        text,
        format: thought ? "plain" : "markdown",
        responses: undefined,
        thinking: undefined,
        plan: undefined,
        footer: undefined,
        buttons: [],
        step: true,
        thought: thought || undefined,
      },
    ];
  });
  shown.push({ ...message, text: "", responses: undefined, thinking: undefined });
  return shown;
}

/** Shown between a prompt and its final reply: a turn's response or live progress. */
export function isInBetween(message: Message): boolean {
  return message.step === true || (message.format === "progress" && !!message.text);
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

/** A chat row: one message, or a run of in-between responses shown folded. */
export type ChatRow = { id: string; message: Message } | { id: string; responses: Message[] };

/** Runs of in-between responses fold into one row; everything else stays a message. */
export function foldingResponses(messages: Message[]): ChatRow[] {
  const rows: ChatRow[] = [];
  for (const message of messages) {
    const last = rows[rows.length - 1];
    if (!isInBetween(message)) rows.push({ id: message.id, message });
    else if (last && "responses" in last) last.responses.push(message);
    else rows.push({ id: `responses-${message.id}`, responses: [message] });
  }
  return rows;
}

/**
 * Where a chat's window starts so it draws `rows` rows: counted as the chat draws
 * them, so a message that shows nothing (a status, hidden thinking or tool calls)
 * takes no room, and with `fold` a run of in-between responses is one row however
 * long. 0 when the whole chat fits, so "Show earlier" shows only when an older
 * row really exists.
 */
export function windowStart(list: readonly Message[], rows: number, show: (message: Message) => Message[], fold: boolean): number {
  let counted = 0;
  // Counting back from the newest: whether the row last counted is a run of in-between responses.
  let inRun = false;
  for (let i = list.length - 1; i >= 0; i--) {
    const shown = show(list[i]).filter((m) => !isStatus(m));
    for (let j = shown.length - 1; j >= 0; j--) {
      const between = fold && isInBetween(shown[j]);
      if (!between || !inRun) counted++;
      inRun = between;
    }
    if (counted > rows) return i + 1;
  }
  return 0;
}

/** How many rows `list` draws from `from` on, counted as `windowStart` counts them. */
export function rowsFrom(list: readonly Message[], from: number, show: (message: Message) => Message[], fold: boolean): number {
  let counted = 0;
  let inRun = false;
  for (let i = list.length - 1; i >= from; i--) {
    const shown = show(list[i]).filter((m) => !isStatus(m));
    for (let j = shown.length - 1; j >= 0; j--) {
      const between = fold && isInBetween(shown[j]);
      if (!between || !inRun) counted++;
      inRun = between;
    }
  }
  return counted;
}

/** The messages a row shows, oldest first. */
export function rowMessages(row: ChatRow): Message[] {
  return "responses" in row ? row.responses : [row.message];
}

/** The newest line a message says, as plain text: what a working agent is on. */
export function latestLine(message: Message): string {
  const text = message.responses?.length ? (said(message).at(-1) ?? "") : message.text;
  // Quoted reasoning counts too, without its quote marks.
  const lines = text.split(/\r?\n/).map((line) => line.replace(/^[> ]+/, ""));
  const line = [...lines].reverse().find((line) => line) ?? "";
  return line.replaceAll("**", "").replaceAll("`", "").trim();
}

/** The prose an agent's text reads aloud, if any, derived when it is read:
 *  of its text, or of each response of a running turn. */
export function spoken(message: Message): string {
  if (message.from !== "agent" || message.kind !== "text" || message.thought) return "";
  const parts = message.format === "progress" ? said(message) : [message.text];
  return parts.map(speakableOf).filter(Boolean).join(" ");
}

/** speakable's results by text, as each row asks on every render; the oldest go first past 2,000. */
const speakables = new Map<string, string>();

function speakableOf(text: string): string {
  let value = speakables.get(text);
  if (value === undefined) {
    value = speakable(text);
    if (speakables.size >= 2000) speakables.delete(speakables.keys().next().value as string);
    speakables.set(text, value);
  }
  return value;
}

/**
 * Runs of image-only messages from one sender become one album, so photos sent
 * one after another share a single block. Anything else in between starts a new one.
 */
export function groupingImages(messages: Message[]): Message[] {
  const grouped: Message[] = [];
  for (const message of messages) {
    const last = grouped[grouped.length - 1];
    if (
      last &&
      isImagesOnly(message) &&
      isImagesOnly(last) &&
      last.from === message.from &&
      !last.delivery &&
      !message.delivery
    ) {
      grouped[grouped.length - 1] = { ...last, kind: "album", blobs: [...last.blobs, ...message.blobs], ts: message.ts };
    } else {
      grouped.push(message);
    }
  }
  return grouped;
}

/** What sending a prompt the agent dropped again sends: its text, or a voice note's transcript, as text. */
export function resendText(message: Message): string {
  return (message.kind === "voice" ? message.transcript ?? "" : message.text).trim();
}

/** A one-line preview for lists and notifications. */
export function preview(message: Message): string {
  switch (message.kind) {
    case "image":
      return message.text ? `Photo: ${message.text}` : "Photo";
    case "video":
      return message.text ? `Video: ${message.text}` : "Video";
    case "album":
      return message.text || `${message.blobs.length} attachments`;
    case "audio":
      return message.blobs[0]?.fileName ?? "Audio";
    case "speech":
      return "Spoken reply";
    case "voice":
      return message.transcript ? `Voice: ${message.transcript}` : "Voice message";
    case "document":
      return message.blobs[0]?.fileName ?? "Document";
    case "text": {
      // Thinking is never a preview: a turn that has only thought says so.
      if (onlyThought(message)) return "Thinking…";
      // Nor are tool calls: they are for the chat, which may hide them.
      const text = message.responses?.length
        ? (said(message)
            .map(withoutTools)
            .filter((t) => t.trim())
            .at(-1) ?? "")
        : message.format === "progress"
          ? withoutTools(message.text)
          : message.text;
      const line = text.split(/\r?\n/).find((l) => l.trim()) ?? "";
      return line.replaceAll("**", "").replaceAll("`", "").replace(/^#+\s*/, "").trim();
    }
  }
}

/** Whether a message, or a turn, has said nothing but its thinking. */
export function onlyThought(message: Message): boolean {
  return message.kind === "text" && (!!message.thought || (!!message.responses?.length && said(message).length === 0));
}

/**
 * What a chat's row says under its title: its newest message, else its state.
 * A turn that only thought reads "Thinking…" while the agent runs, and the
 * agent's state once it stopped without a word, as after an interrupt.
 */
export function rowPreview(latest: Message | undefined, state: AgentState): string {
  if (!latest || state === "starting" || (state !== "running" && onlyThought(latest))) return stateLabel[state];
  // A turn that has only called tools says the newest call, without its mark.
  return preview(latest) || newestToolText(latest.responses?.length ? (said(latest).at(-1) ?? "") : latest.text);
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
    message.buttons.length === 0 &&
    !message.footer &&
    !message.plan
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

/** Seconds as m:ss.s, for a mark's time. */
function at(ms: number): string {
  const tenths = Math.floor(ms / 100);
  const minutes = Math.floor(tenths / 600);
  const seconds = ((tenths % 600) / 10).toFixed(1).padStart(4, "0");
  return `${minutes}:${seconds}`;
}

/**
 * One mark as plain text: what it marks, where, what the owner suggested, and
 * the note, typed and spoken. Drawing marks over their media is the app's. A
 * cue mark says what it does on which track, then the words, current (from
 * `cues`, the loaded tracks) → suggested.
 */
export function markLine(mark: Wire.Mark, marked: Wire.BlobRef[], spoken?: Wire.Spoken[], cues?: Record<string, Cue[] | undefined>): string {
  const blob = marked.find((b) => b.id === mark.blob);
  const said = spoken?.find((s) => s.mark === mark.number)?.transcript;
  if (mark.track !== undefined) {
    const track = blob?.subtitles?.find((t) => t.id === mark.track);
    const current = cues?.[mark.track]?.find((cue) => cue.number === mark.cue)?.text;
    const parts = [`${mark.number}. ${cueHeading(mark, track)}`];
    const words = cueWords(mark, current);
    if (words) parts.push(words);
    if (mark.note) parts.push(mark.note);
    if (said) parts.push(`🎤 ${said}`);
    return parts.join(" — ");
  }
  const name = blob?.file_name ?? (blob?.mime.startsWith("video/") ? "Video" : blob?.mime.startsWith("audio/") ? "Audio" : "Photo");
  let where: string;
  if (mark.at_ms !== undefined) {
    where = `At ${at(mark.at_ms)}`;
  } else if (mark.start_ms !== undefined && mark.end_ms !== undefined) {
    where = `${at(mark.start_ms)}–${at(mark.end_ms)}`;
  } else {
    where = "A region";
  }
  const parts = [`${mark.number}. ${name} · ${where}`];
  if (mark.suggest !== undefined) parts.push(`“${mark.suggest}”`);
  if (mark.note) parts.push(mark.note);
  if (said) parts.push(`🎤 ${said}`);
  return parts.join(" — ");
}

/**
 * The shown messages an "Interrupted" mark goes under: each interrupted
 * message's own place, or, for one not shown (the working line's status),
 * the last shown message at or before it.
 */
export function interruptedAt(all: readonly Message[], shown: readonly Message[]): Set<string> {
  const ids = new Set<string>();
  for (const message of all) {
    if (!message.interrupted) continue;
    const at = [...shown].reverse().find((m) => m.id === message.id || m.ts <= message.ts);
    if (at) ids.add(at.id);
  }
  return ids;
}

/**
 * When the running turn began, for the working line's elapsed time: the
 * newest owner prompt, unless the agent finished a reply after it (a turn
 * someone else started), else `seen`, when this device first saw it run.
 */
export function turnStart(messages: readonly Message[], seen: number): number {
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
