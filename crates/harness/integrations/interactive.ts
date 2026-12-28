import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, lstatSync, mkdirSync, readFileSync, unlinkSync } from "node:fs";
import { createServer, type Socket } from "node:net";
import { homedir } from "node:os";
import { basename, dirname, join } from "node:path";

export /** The name of a directory's git root, or of the directory itself. */
function logicalProject(cwd: string): string {
  for (let directory = cwd; ; directory = dirname(directory)) {
    if (existsSync(join(directory, ".git"))) return basename(directory);
    if (dirname(directory) === directory) return basename(cwd);
  }
}

/** Where the kernel's process data comes from: Linux's /proc, read directly, or
 * elsewhere (macOS) the worker's own reading, `vendetta process-identity`. Tests
 * point it elsewhere. */
export const kernel = { proc: "/proc", argv: ["vendetta", "process-identity"] };

/** This boot and when each process started, as the worker identifies processes;
 * empty strings for what cannot be read, such as a process that is gone. */
export function processIdentity(pids: Array<number | string>): { boot: string; starts: Map<string, string> } {
  const ids = pids.map(String).filter(pid => /^[1-9]\d*$/.test(pid));
  const starts = new Map(ids.map(pid => [pid, ""]));
  let boot = "";
  if (existsSync(join(kernel.proc, "self/stat"))) {
    try { boot = readFileSync(join(kernel.proc, "sys/kernel/random/boot_id"), "utf8").trim(); } catch { /* Unknown boot. */ }
    for (const pid of ids) {
      try {
        const stat = readFileSync(join(kernel.proc, pid, "stat"), "utf8");
        starts.set(pid, stat.slice(stat.lastIndexOf(")") + 1).trim().split(/\s+/)[19] ?? "");
      } catch { /* Gone. */ }
    }
    return { boot, starts };
  }
  try {
    const answer = JSON.parse(execFileSync(kernel.argv[0], [...kernel.argv.slice(1), ...ids],
      { encoding: "utf8", timeout: 2000, stdio: ["ignore", "pipe", "ignore"] }));
    if (typeof answer?.boot === "string") boot = answer.boot;
    for (const pid of ids) {
      const start = answer?.starts?.[pid];
      if (typeof start === "string") starts.set(pid, start);
    }
  } catch { /* No vendetta on PATH: nothing known. */ }
  return { boot, starts };
}

/** An agent as its record names it; `session_id` is `""` while it shows no conversation. */
export type Identity = { provider: string; pid: number; process_start: string; session_id: string };
export type Question = {
  id: string;
  questions: Array<{
    id: string; question: string; header?: string;
    options: Array<{ label: string; description?: string; preview?: string }>;
    multi?: boolean; recommended?: number; custom?: boolean;
  }>;
};
export type Answer = { id: string; selected_options: string[]; custom_input?: string; note?: string };
export type Request = {
  v: 1; identity: Identity; op: "inspect" | "todos" | "commands" | "tools" | "answer" | "image" | "text" | "interrupt" | "end" | "approve" | "choice";
  question_id?: string; answers?: Answer[]; cancel?: boolean;
  images?: Array<{ mime_type: string; data: string }>; text?: string;
  approval_id?: string; allow?: boolean; model?: string; effort?: string;
  /** Send now: interrupt only while a message still waits for the turn. */
  held?: boolean;
  /** The id the message log has a `text` or `image` by. */
  request?: string;
};
/** The record a message sent under an id was stored as: `vendetta_harness::native::StoredRow`. */
export type StoredRow = { id: string; row: string; part: number };
/** A permission dialog that was answered: `vendetta_harness::native::DialogEnd`. */
export type DialogEnd = { call: string; tool: string; allowed: boolean; at_ms: number; owner: boolean };
/** The main loop's permission dialog the owner can answer: `vendetta_protocol::relayed::Approval`. */
export type Approval = {
  id: string; tool: string; input: Record<string, string>; full: Record<string, string>; whole: boolean; reason: string | null;
  /** The call that asks, by `callKey`. */
  call?: string;
};
/** A tool call as its line in the apps names it: `vendetta_harness::edits::key_of`. */
export const callKey = (id: string): string => `k${createHash("sha256").update(id).digest("hex").slice(0, 12)}`;
/** `question_call`: the call that asks it, by `callKey`. `replaced`: the integration on disk is no longer the one this process loaded,
 * and nothing is typed in its terminal; the worker restarts it once idle. */
export type Inspection = { question: Question | null; question_call?: string; images_supported: boolean; approvals?: Approval[]; replaced?: boolean;
  /** Set by one that takes a message's `request`: the records those became, and how dialogs ended, newest last. */
  rows?: StoredRow[]; dialog_ends?: DialogEnd[];
  /** What became of messages without a record, by the `request` they were sent under. */
  deliveries?: { id: string; state: "cancelled" }[] };
/** A sub-agent the session runs now, as the apps list it: `vendetta_harness::native::Subagent`. */
export type Subagent = {
  id: string; description: string; status: "pending" | "running" | "waiting";
  kind?: string; name?: string; model?: string; started_ms?: number; activity?: string;
  tools?: Array<{ name: string; detail?: string; done?: boolean }>;
};
export type TodoSnapshot = { phases: Array<{ name: string; items: Array<{ text: string; status: "pending" | "in_progress" | "done" | "blocked" | "abandoned" }> }> };
export type TodoInspection = { supported: boolean; todos: TodoSnapshot | null };
/** A slash command the provider runs when a message types it. */
export type Command = { name: string; description: string; source: string };
export type CommandInspection = { supported: boolean; commands: Command[] | null };
/** `ready`: once the worker can reach it, or it is certain that it never will. */
export type InteractiveBridge = { ready: Promise<void>; close(): void };
/** `moved`: the message started a conversation, which the agent shows now. */
type Submitted = "moved" | void;
type Options = {
  identity: () => Identity | null;
  inspect: () => Promise<Inspection> | Inspection;
  todos?: () => Promise<TodoInspection> | TodoInspection;
  /** The sub-agents the session runs now, read-only and display only. */
  subagents?: () => Promise<Subagent[]> | Subagent[];
  /** The provider's own slash commands, read-only. */
  commands?: () => Promise<CommandInspection> | CommandInspection;
  answer: (request: Request) => Promise<void>;
  image?: (request: Request) => Promise<Submitted>;
  /** Submit a text-only prompt through the provider's own input queue. */
  text?: (request: Request) => Promise<Submitted>;
  /** End the running turn, as Escape does; never with a question or approval open. */
  interrupt?: (request: Request) => Promise<void>;
  /** The worker stops this process next, and no other shows its session: end the work that
   * would go on without it, on a server. */
  end?: (request: Request) => Promise<void>;
  /** The owner's answer to the open permission dialog `inspect` names. */
  approve?: (request: Request) => Promise<void>;
  /** Move the session to `model`, `effort`, or both, from its next request. */
  choice?: (request: Request) => Promise<void>;
};

const MAX_BODY = 24 * 1024 * 1024;
type RejectionCode = "stale_identity" | "stale_question" | "invalid_question" | "invalid_answer" | "invalid_request" | "busy" | "idle" | "unsupported" | "unavailable" | "taken" | "terminal_draft";
const rejectionKey = Symbol.for("vendetta.interactive.rejection");
const rejectionHost = globalThis as typeof globalThis & {
  [rejectionKey]?: new (code: RejectionCode) => Error & { readonly code: RejectionCode };
};
const Rejected = rejectionHost[rejectionKey] ??= class extends Error {
  constructor(readonly code: RejectionCode) { super(code); }
};

/** Only use before native mutation dispatch; SDK errors must never carry this marker. */
export function rejection(code: RejectionCode): Error { return new Rejected(code); }

/** A failed provider read cannot have submitted this mutation. Redact its details. */
export function preflightRejection(error: unknown): Error {
  return error instanceof Rejected ? error : rejection("unavailable");
}
const record = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const text = (value: unknown, bytes: number): value is string => typeof value === "string" && Buffer.byteLength(value) <= bytes;
const named = (value: unknown) => value === undefined || typeof value === "string" && /^[a-f0-9]{32}$/.test(value);
const keys = (value: Record<string, unknown>, allowed: string[]) => Object.keys(value).every(key => allowed.includes(key));

function validIdentity(value: unknown): value is Identity {
  return record(value) && keys(value, ["provider", "pid", "process_start", "session_id"])
    && typeof value.provider === "string" && /^(omp|opencode)$/.test(value.provider)
    && Number.isSafeInteger(value.pid) && (value.pid as number) > 0
    && typeof value.process_start === "string" && /^\d{1,32}$/.test(value.process_start)
    && text(value.session_id, 4096);
}

function sameIdentity(a: Identity | null, b: Identity): boolean {
  return a !== null && a.provider === b.provider && a.pid === b.pid
    && a.process_start === b.process_start && a.session_id === b.session_id;
}

function validRequest(value: unknown): value is Request {
  if (!record(value) || value.v !== 1 || !validIdentity(value.identity)) return false;
  if (value.op === "inspect" || value.op === "todos" || value.op === "commands" || value.op === "tools" || value.op === "end") return keys(value, ["v", "identity", "op"]);
  if (value.op === "interrupt") return keys(value, ["v", "identity", "op", "held"]) && (value.held === undefined || typeof value.held === "boolean");
  if (value.op === "answer") {
    if (!keys(value, ["v", "identity", "op", "question_id", "answers", "cancel"])
      || typeof value.question_id !== "string" || !/^[a-f0-9]{32}$/.test(value.question_id)
      || (value.cancel !== undefined && typeof value.cancel !== "boolean")) return false;
    if (value.cancel === true) return value.answers === undefined;
    return Array.isArray(value.answers) && value.answers.length > 0 && value.answers.length <= 16
      && value.answers.every(answer => record(answer) && keys(answer, ["id", "selected_options", "custom_input", "note"])
        && text(answer.id, 4096) && Array.isArray(answer.selected_options) && answer.selected_options.length <= 16
        && answer.selected_options.every(label => text(label, 512) && [...label].length <= 128)
        && (answer.custom_input === undefined || text(answer.custom_input, 16 * 1024))
        && (answer.note === undefined || text(answer.note, 16 * 1024)));
  }
  if (value.op === "approve") {
    return keys(value, ["v", "identity", "op", "approval_id", "allow"])
      && typeof value.approval_id === "string" && /^[a-f0-9]{32}$/.test(value.approval_id)
      && typeof value.allow === "boolean";
  }
  if (value.op === "choice") {
    const word = (item: unknown) => typeof item === "string" && item.length > 0 && item.length <= 256
      && !item.startsWith("-") && !/[\s\p{Cc}]/u.test(item);
    return keys(value, ["v", "identity", "op", "model", "effort"])
      && (value.model !== undefined || value.effort !== undefined)
      && (value.model === undefined || word(value.model)) && (value.effort === undefined || word(value.effort));
  }
  if (value.op === "text") {
    return keys(value, ["v", "identity", "op", "text", "request"]) && named(value.request) && text(value.text, 64 * 1024)
      && (value.text as string).trim().length > 0;
  }
  if (value.op !== "image" || !keys(value, ["v", "identity", "op", "images", "text", "request"]) || !named(value.request)
    || !Array.isArray(value.images) || value.images.length < 1 || value.images.length > 10
    || (value.text !== undefined && !text(value.text, 64 * 1024))) return false;
  let bytes = 0;
  for (const image of value.images) {
    if (!record(image) || !keys(image, ["mime_type", "data"])
      || !["image/png", "image/jpeg", "image/webp"].includes(image.mime_type as string)
      || !text(image.data, Math.ceil(8 * 1024 * 1024 / 3) * 4)
      || !image.data.length || image.data.length % 4 !== 0
      || !/^[A-Za-z0-9+/]+={0,2}$/.test(image.data)) return false;
    const data = Buffer.from(image.data, "base64");
    if (!data.length || data.length > 8 * 1024 * 1024 || data.toString("base64") !== image.data) return false;
    bytes += data.length;
    if (bytes > 16 * 1024 * 1024) return false;
    const valid = image.mime_type === "image/png" ? data.subarray(0, 8).equals(Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]))
      : image.mime_type === "image/jpeg" ? data[0] === 255 && data[1] === 216 && data[2] === 255
      : data.toString("ascii", 0, 4) === "RIFF" && data.toString("ascii", 8, 12) === "WEBP";
    if (!valid) return false;
  }
  return true;
}

/** Reject unrepresentable dialogs rather than silently changing their meaning. */
export function boundedQuestion(question: Question): boolean {
  if (!/^[a-f0-9]{32}$/.test(question.id) || question.questions.length < 1 || question.questions.length > 16) return false;
  const ids = new Set<string>();
  for (const item of question.questions) {
    if (!text(item.id, 4096) || !item.id || ids.has(item.id) || !text(item.question, 64 * 1024)
      || item.options.length > 16 || (item.header !== undefined && !text(item.header, 64 * 1024))
      || (item.recommended !== undefined && (!Number.isInteger(item.recommended) || item.recommended < 0 || item.recommended >= item.options.length))) return false;
    ids.add(item.id);
    const labels = new Set<string>();
    for (const option of item.options) {
      if (typeof option.label !== "string" || !option.label || option.label.length > 256 || [...option.label].length > 128 || labels.has(option.label)
        || (option.description !== undefined && !text(option.description, 64 * 1024))
        || (option.preview !== undefined && !text(option.preview, 64 * 1024))) return false;
      labels.add(option.label);
    }
  }
  return Buffer.byteLength(JSON.stringify(question)) <= 64 * 1024;
}

// The most arguments an approval says, and the bytes their names and texts take together.
const MAX_ARGUMENTS = 32;
const MAX_ARGUMENT_BYTES = 16 * 1024;

/** An argument as the owner reads it: a text with its lines, anything else as JSON, a control
 * character by its code. Null for what neither can say. */
function argumentText(value: unknown): string | null {
  let text: string | undefined;
  if (typeof value === "string") text = value;
  else {
    try {
      text = JSON.stringify(value);
      if (text && text.length > 80) text = JSON.stringify(value, null, 2);
    } catch { return null; }
  }
  return text?.toWellFormed().replace(/\r\n/g, "\n")
    .replace(/[^\P{Cc}\n\t]/gu, c => `\\x${c.charCodeAt(0).toString(16).padStart(2, "0")}`) ?? null;
}

/** What a call does, for the owner deciding from an app: `full` holds its arguments and `whole`
 * says none of them is missing or cut. What doesn't fit is cut from the longest. */
export function approvalArguments(input: Array<[string, unknown]>): Pick<Approval, "full" | "whole"> {
  const said: Array<[string, string]> = [];
  let whole = true;
  for (const [name, value] of input) {
    const text = argumentText(value);
    if (text !== null && name && name.length <= 64 && name.isWellFormed() && !/\p{Cc}/u.test(name)) said.push([name, text]);
    else whole = false;
  }
  said.sort(([, a], [, b]) => a.length - b.length);
  const full: Array<[string, string]> = [];
  let left = MAX_ARGUMENT_BYTES;
  for (const [name, text] of said) {
    left -= Buffer.byteLength(name);
    const size = Buffer.byteLength(text);
    if (size <= left && full.length < MAX_ARGUMENTS) {
      full.push([name, text]);
      left -= size;
      continue;
    }
    whole = false;
    if (left <= 3 || full.length >= MAX_ARGUMENTS) break;
    // Room for the mark of the cut, three bytes.
    const { read } = new TextEncoder().encodeInto(text, new Uint8Array(left - 3));
    full.push([name, `${text.slice(0, read)}\u2026`]);
    break;
  }
  // Not by assigning: an argument may be named `__proto__`.
  return { full: Object.fromEntries(full), whole };
}

/** An approval as the worker takes it (`Approval::validate`). */
export function boundedApproval(value: unknown): value is Approval {
  const flat = (text: unknown, chars: number) => typeof text === "string" && [...text].length <= chars && !/\p{Cc}/u.test(text);
  const block = (text: unknown) => typeof text === "string" && !/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/.test(text);
  if (!record(value) || !keys(value, ["id", "tool", "input", "full", "whole", "reason", "call"])) return false;
  const { id, tool, input, full, whole, reason } = value;
  return typeof id === "string" && /^[a-f0-9]{32}$/.test(id) && typeof tool === "string" && !!tool && flat(tool, 128)
    && record(input) && Object.keys(input).length <= 16
    && Object.entries(input).every(([key, text]) => !!key && flat(key, 64) && flat(text, 200))
    && record(full) && Object.keys(full).length <= MAX_ARGUMENTS
    && Object.entries(full).every(([key, text]) => !!key && flat(key, 64) && block(text))
    && Object.entries(full).reduce((bytes, [key, text]) => bytes + Buffer.byteLength(`${key}${text}`), 0) <= MAX_ARGUMENT_BYTES
    && typeof whole === "boolean" && (reason === null || flat(reason, 300))
    && (value.call === undefined || typeof value.call === "string" && /^k[a-f0-9]{12}$/.test(value.call));
}

/** Validate the entire native snapshot; never export a truncated plan. */
const MAX_SUBAGENTS = 16;
const line = (value: unknown, chars: number): string | undefined => {
  if (typeof value !== "string") return undefined;
  const text = value.split(/\s+/).filter(Boolean).join(" ");
  if (!text) return undefined;
  const all = [...text];
  return all.length <= chars ? text : all.slice(0, chars - 1).join("").trimEnd() + "\u2026";
};
/** What the worker takes of a bridge's sub-agents: each field clipped, a row
 * without an id or task left out, at most sixteen. */
export function boundedSubagents(value: unknown): Subagent[] {
  if (!Array.isArray(value)) return [];
  const rows: Subagent[] = [];
  for (const item of value) {
    if (rows.length >= MAX_SUBAGENTS) break;
    if (!record(item)) continue;
    const id = typeof item.id === "string" && item.id.length <= 128 ? item.id : "";
    const description = line(item.description, 300);
    const status = item.status === "pending" || item.status === "waiting" ? item.status : item.status === "running" ? "running" : null;
    if (!id || !description || !status) continue;
    const row: Subagent = { id, description, status };
    for (const key of ["kind", "name", "model"] as const) { const text = line(item[key], 64); if (text) row[key] = text; }
    const activity = line(item.activity, 300);
    if (activity && activity !== description) row.activity = activity;
    if (Number.isSafeInteger(item.started_ms) && (item.started_ms as number) > 0) row.started_ms = item.started_ms as number;
    const tools = Array.isArray(item.tools) ? item.tools.flatMap(tool => {
      const name = record(tool) ? line(tool.name, 64) : undefined;
      if (!record(tool) || !name) return [];
      const detail = line(tool.detail, 200);
      return [{ name, ...(detail ? { detail } : {}), ...(tool.done === true ? { done: true } : {}) }];
    }).slice(-4) : [];
    if (tools.length) row.tools = tools;
    rows.push(row);
  }
  return rows;
}

export function boundedTodos(value: unknown): value is TodoSnapshot {
  if (!record(value) || !keys(value, ["phases"]) || !Array.isArray(value.phases) || value.phases.length > 256) return false;
  let count = 0;
  for (const phase of value.phases) {
    if (!record(phase) || !keys(phase, ["name", "items"]) || !text(phase.name, 64 * 1024) || !Array.isArray(phase.items)) return false;
    count += phase.items.length;
    if (count > 256 || !phase.items.every(item => record(item) && keys(item, ["text", "status"])
      && text(item.text, 64 * 1024) && ["pending", "in_progress", "done", "blocked", "abandoned"].includes(item.status as string))) return false;
  }
  return Buffer.byteLength(JSON.stringify(value)) <= 64 * 1024;
}

const MAX_COMMANDS = 512;
const MAX_COMMAND_BYTES = 400 * 1024;

/** Commands as Vendetta takes them: one word a message can type, a one-line
 * description of at most 240 characters, the first of each name. */
export function boundedCommands(value: unknown): Command[] | null {
  if (!Array.isArray(value)) return null;
  const seen = new Set<string>();
  const commands: Command[] = [];
  for (const entry of value) {
    if (commands.length >= MAX_COMMANDS) break;
    if (!record(entry)) continue;
    const { name, description, source } = entry;
    if (typeof name !== "string" || !name || name.startsWith("/") || /[\s\p{Cc}\p{Z}]/u.test(name)
      || Buffer.byteLength(name) > 128 || seen.has(name)
      || typeof source !== "string" || !source || source.length > 32) continue;
    seen.add(name);
    const line = (typeof description === "string" ? description : "").split(/\s+/).filter(Boolean).join(" ");
    const chars = [...line];
    commands.push({ name, source,
      description: chars.length <= 240 ? line : chars.slice(0, 239).join("").trimEnd() + "\u2026" });
  }
  while (commands.length && Buffer.byteLength(JSON.stringify(commands)) > MAX_COMMAND_BYTES) commands.pop();
  return commands;
}

type Listener = { registrations: Map<object, Options>; ready: Promise<void>; close(): void };
const listenersKey = Symbol.for("vendetta.interactive.listeners");
const bridgeHost = globalThis as typeof globalThis & { [listenersKey]?: Map<string, Listener> };
const listeners = bridgeHost[listenersKey] ??= new Map<string, Listener>();

/** One request per connection; no sensitive content is written to disk or logs. */
export function createInteractiveBridge(options: Options): InteractiveBridge {
  let initial: Identity | null;
  const none = { ready: Promise.resolve(), close() {} };
  try { initial = options.identity(); } catch { return none; }
  if (!validIdentity(initial) || initial.pid !== process.pid) return none;
  const directory = join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "vendetta", "interactive");
  const path = join(directory, `${initial.provider}-${initial.pid}-${initial.process_start}.sock`);
  const registration = {};
  const existing = listeners.get(path);
  if (existing) {
    existing.registrations.set(registration, options);
    return { ready: existing.ready, close() {
      existing.registrations.delete(registration);
      if (!existing.registrations.size) existing.close();
    } };
  }
  const registrations = new Map([[registration, options]]);
  let settle = () => {};
  const ready = new Promise<void>(resolve => { settle = resolve; });
  const listener: Listener = { registrations, ready, close };
  listeners.set(path, listener);
  const connections = new Set<Socket>();
  let closed = false;
  let inFlight = 0;
  let inode: { dev: number; ino: number } | undefined;
  const server = createServer(socket => {
    if (closed || connections.size >= 16 || inFlight >= 16) { socket.destroy(); return; }
    connections.add(socket);
    socket.unref();
    socket.setTimeout(5_000, () => socket.destroy());
    const lifetime = setTimeout(() => socket.destroy(), 15_000);
    lifetime.unref();
    let size = 0;
    let handled = false;
    const chunks: Buffer[] = [];
    socket.on("error", () => socket.destroy());
    socket.on("close", () => { clearTimeout(lifetime); connections.delete(socket); chunks.length = 0; });
    socket.on("data", chunk => {
      if (handled) { socket.destroy(); return; }
      size += chunk.length;
      if (size > MAX_BODY || chunks.length >= 2048) { socket.destroy(); return; }
      const newline = chunk.indexOf(10);
      if (newline < 0) { chunks.push(chunk); return; }
      handled = true;
      // Nothing more is read, and the answer may take longer: the lifetime bounds it.
      socket.setTimeout(0);
      if (newline !== chunk.length - 1) { socket.destroy(); return; }
      chunks.push(chunk.subarray(0, newline));
      const body = Buffer.concat(chunks);
      chunks.length = 0;
      inFlight++;
      void handle(body, socket).catch(() => socket.destroy()).finally(() => { inFlight--; });
    });
  });

  async function handle(body: Buffer, socket: Socket) {
    let identity = initial!;
    let enteredAdapter = false;
    let adapter: Options | undefined;
    let adapterKey: object | undefined;
    try {
      const value: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(body));
      if (!validRequest(value)) throw rejection("invalid_request");
      identity = value.identity;
      if (closed) throw rejection("stale_identity");
      for (const [key, candidate] of registrations) {
        let current: Identity | null;
        try { current = candidate.identity(); } catch { continue; }
        if (!sameIdentity(current, identity)) continue;
        if (adapter) throw rejection("stale_identity");
        adapter = candidate;
        adapterKey = key;
      }
      if (!adapter || !adapterKey) throw rejection("stale_identity");
      if (value.op === "commands") {
        const result = adapter.commands ? await adapter.commands() : { supported: false, commands: null };
        if (closed || registrations.get(adapterKey) !== adapter
          || !sameIdentity(adapter.identity(), identity)) throw rejection("stale_identity");
        const commands = result.supported ? boundedCommands(result.commands) : null;
        if (typeof result.supported !== "boolean" || (result.supported && commands === null)) throw rejection("unavailable");
        if (!socket.destroyed) socket.end(JSON.stringify({ v: 1, identity, ok: true,
          images_supported: !!adapter.image, supported: result.supported, commands }) + "\n");
      } else if (value.op === "tools") {
        const subagents = adapter.subagents ? boundedSubagents(await adapter.subagents()) : [];
        if (closed || registrations.get(adapterKey) !== adapter
          || !sameIdentity(adapter.identity(), identity)) throw rejection("stale_identity");
        if (!socket.destroyed) socket.end(JSON.stringify({ v: 1, identity, ok: true,
          images_supported: !!adapter.image, tools: [], subagents }) + "\n");
      } else if (value.op === "todos") {
        const result = adapter.todos ? await adapter.todos() : { supported: false, todos: null };
        if (closed || registrations.get(adapterKey) !== adapter
          || !sameIdentity(adapter.identity(), identity)) throw rejection("stale_identity");
        if (typeof result.supported !== "boolean" || (!result.supported && result.todos !== null)
          || (result.todos !== null && !boundedTodos(result.todos))) throw rejection("unavailable");
        if (!socket.destroyed) socket.end(JSON.stringify({ v: 1, identity, ok: true,
          images_supported: !!adapter.image, supported: result.supported, todos: result.todos }) + "\n");
      } else if (value.op !== "inspect") {
        const handler = value.op === "answer" ? adapter.answer : value.op === "text" ? adapter.text
          : value.op === "interrupt" ? adapter.interrupt : value.op === "end" ? adapter.end : value.op === "approve" ? adapter.approve
          : value.op === "choice" ? adapter.choice : adapter.image;
        if (!handler) throw rejection("unsupported");
        // No await between this check and adapter entry. Async adapters must repeat
        // their own identity/pending checks after their final provider read.
        if (!sameIdentity(adapter.identity(), identity)) throw rejection("stale_identity");
        enteredAdapter = true;
        const moved = await handler(value) === "moved";
        if (closed || registrations.get(adapterKey) !== adapter
          || !moved && !sameIdentity(adapter.identity(), identity)) throw new Error("internal");
        if (!socket.destroyed) socket.end(JSON.stringify({ v: 1, identity, ok: true, images_supported: !!adapter.image, text_supported: !!adapter.text, submitted: true }) + "\n");
      } else {
        const inspection = await adapter.inspect();
        if (closed || registrations.get(adapterKey) !== adapter
          || !sameIdentity(adapter.identity(), identity)) throw rejection("stale_identity");
        if (inspection.question !== null && !boundedQuestion(inspection.question)) throw rejection("invalid_question");
        const question = inspection.question;
        // An approval the worker would refuse is left out: the terminal still answers it.
        const approvals = adapter.approve ? (inspection.approvals ?? []).filter(boundedApproval) : [];
        if (!socket.destroyed) socket.end(JSON.stringify({ v: 1, identity, ok: true, question,
          ...(question && inspection.question_call ? { question_call: inspection.question_call } : {}),
          images_supported: !!adapter.image && inspection.images_supported, text_supported: !!adapter.text,
          ...(adapter.choice ? { choice_supported: true } : {}), ...(approvals.length ? { approvals } : {}),
          ...(inspection.rows ? { takes_ids: true, rows: inspection.rows } : {}),
          ...(inspection.deliveries?.length ? { deliveries: inspection.deliveries } : {}),
          ...(inspection.dialog_ends?.length ? { dialog_ends: inspection.dialog_ends } : {}),
          ...(inspection.replaced === true ? { replaced: true } : {}) }) + "\n");
      }
    } catch (error) {
      const failure = enteredAdapter ? error : preflightRejection(error);
      const rejected = failure instanceof Rejected;
      const code = rejected ? failure.code : "internal";
      if (!socket.destroyed) socket.end(JSON.stringify({ v: 1, identity, ok: false, error: code, rejected, images_supported: !!adapter?.image }) + "\n");
    }
  }

  function removeOwnedSocket() {
    if (!inode) return;
    try {
      const current = lstatSync(path);
      if (current.isSocket() && current.dev === inode.dev && current.ino === inode.ino) unlinkSync(path);
    } catch { /* Already removed. */ }
    inode = undefined;
  }
  function close() {
    if (closed) return;
    closed = true;
    settle();
    if (listeners.get(path) === listener) listeners.delete(path);
    registrations.clear();
    process.off("exit", removeOwnedSocket);
    for (const socket of connections) socket.destroy();
    try { server.close(); } catch { /* The listener may not have opened. */ }
    removeOwnedSocket();
  }
  server.on("error", close);
  try {
    for (const folder of [join(directory, ".."), directory]) {
      mkdirSync(folder, { recursive: true, mode: 0o700 });
      const stat = lstatSync(folder);
      if (!stat.isDirectory() || stat.uid !== process.getuid?.() || (stat.mode & 0o077) !== 0) throw new Error("unsafe_directory");
    }
    // Never unlink a pre-existing pathname, even a socket owned by this UID.
    try { lstatSync(path); close(); return { ready, close }; } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
    server.listen(path, () => {
      try {
        const stat = lstatSync(path);
        if (!stat.isSocket() || stat.uid !== process.getuid?.()) throw new Error("unsafe_socket");
        inode = { dev: stat.dev, ino: stat.ino };
        if (closed) { removeOwnedSocket(); return; }
        chmodSync(path, 0o600);
        settle();
      } catch { close(); }
    });
    server.unref();
    process.once("exit", removeOwnedSocket);
  } catch { close(); }
  return { ready, close() {
    registrations.delete(registration);
    if (!registrations.size) close();
  } };
}
