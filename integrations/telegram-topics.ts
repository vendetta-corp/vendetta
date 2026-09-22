import { chmodSync, closeSync, fsyncSync, lstatSync, mkdirSync, openSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { randomUUID } from "node:crypto";
import type { Agent, MessageBatch } from "./telegram-mcp.ts";

type Rpc = { call<T>(name: string, args?: Record<string, unknown>): Promise<T> };
type Pending = { kind: "create" | "reply" | "notice" | "input" | "interrupt"; message?: string; chunk?: number };
type Topic = {
  key: string;
  processKey: string;
  sessionKnown: boolean;
  threadId?: number;
  name: string;
  closed: boolean;
  closing?: boolean;
  superseded?: boolean;
  state?: Agent["state"];
  cursor?: string;
  supported?: boolean;
  progress?: Array<{ id: string; chunks: number; rendering?: "html" }>;
  pending?: Pending;
  lastUpdate: number;
};
type State = { version: 1; botId: number; ownerId: number; topics: Topic[] };
export type TopicRouterOptions = {
  statePath: string;
  ownerId: number;
  botId: number;
  masterPid: number;
  mcp: Rpc;
  telegram: { call<T>(method: string, params: Record<string, unknown>): Promise<T> };
  renderReply: (markdown: string) => Array<{ text: string; parseMode?: "HTML" }>;
  notify: (text: string) => void;
};

// Unknown future Telegram service/media fields are never provider prompts.
const TEXT_FIELDS: Record<string, true> = {
  message_id: true, message_thread_id: true, date: true, chat: true, from: true,
  text: true, entities: true, is_topic_message: true, reply_to_message: true,
  quote: true, external_reply: true, reply_to_story: true, forward_origin: true,
  forward_from: true, forward_from_chat: true, forward_from_message_id: true,
  forward_signature: true, forward_sender_name: true, forward_date: true,
  has_protected_content: true, link_preview_options: true,
};

function object(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}
function positive(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) > 0;
}
function agentState(value: unknown): value is Agent["state"] {
  return value === "running" || value === "input" || value === "approval" || value === "idle" || value === "unknown";
}
function text(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

// Telegram limits are UTF-16 code units. Never split a surrogate pair.
function chunks(value: string, limit: number): string[] {
  const result: string[] = [];
  for (let start = 0; start < value.length;) {
    let end = Math.min(start + limit, value.length);
    if (end < value.length && /[\uD800-\uDBFF]/.test(value[end - 1])) end -= 1;
    result.push(value.slice(start, end));
    start = end;
  }
  return result;
}

function validState(value: unknown, botId: number, ownerId: number): value is State {
  if (!object(value) || value.version !== 1 || value.botId !== botId || value.ownerId !== ownerId ||
      !Array.isArray(value.topics) || Object.keys(value).some(key => !["version", "botId", "ownerId", "topics"].includes(key))) return false;
  const keys = new Set<string>();
  const threads = new Set<number>();
  for (const topic of value.topics) {
    if (!object(topic) || !text(topic.key) || keys.has(topic.key) || !text(topic.processKey) ||
        typeof topic.sessionKnown !== "boolean" || !text(topic.name) || topic.name.length > 128 ||
        typeof topic.closed !== "boolean" || !Number.isSafeInteger(topic.lastUpdate) || (topic.lastUpdate as number) < -1 ||
        (topic.threadId !== undefined && (!positive(topic.threadId) || threads.has(topic.threadId))) ||
        (topic.superseded !== undefined && typeof topic.superseded !== "boolean") ||
        (topic.closing !== undefined && typeof topic.closing !== "boolean") ||
        (topic.state !== undefined && !agentState(topic.state)) ||
        (topic.cursor !== undefined && (typeof topic.cursor !== "string" || topic.cursor.length > 8192)) ||
        (topic.supported !== undefined && typeof topic.supported !== "boolean") ||
        Object.keys(topic).some(key => !["key", "processKey", "sessionKnown", "threadId", "name", "closed", "closing", "superseded", "state", "cursor", "supported", "progress", "pending", "lastUpdate"].includes(key))) return false;
    if (topic.progress !== undefined && (!Array.isArray(topic.progress) || topic.progress.some(item =>
      !object(item) || !text(item.id) || !Number.isSafeInteger(item.chunks) || (item.chunks as number) < 0 ||
      (item.rendering !== undefined && item.rendering !== "html") ||
      Object.keys(item).some(key => key !== "id" && key !== "chunks" && key !== "rendering")))) return false;
    if (topic.pending !== undefined && (!object(topic.pending) ||
        !["create", "reply", "notice", "input", "interrupt"].includes(String(topic.pending.kind)) ||
        (topic.pending.message !== undefined && !text(topic.pending.message)) ||
        (topic.pending.chunk !== undefined && (!Number.isSafeInteger(topic.pending.chunk) || (topic.pending.chunk as number) < 0)) ||
        Object.keys(topic.pending).some(key => !["kind", "message", "chunk"].includes(key)))) return false;
    if (topic.threadId === undefined && (!object(topic.pending) || topic.pending.kind !== "create")) return false;
    keys.add(topic.key);
    if (positive(topic.threadId)) threads.add(topic.threadId);
  }
  return true;
}

/** Durable metadata only. All live MCP handles and message text stay in memory. */
export class TopicRouter {
  private state: State;
  private broken = false;
  private stopped = false;
  private queue: Promise<unknown> = Promise.resolve();
  private readonly handles = new Map<string, Agent>();
  private readonly warnings = new Set<string>();

  constructor(private readonly options: TopicRouterOptions) {
    this.state = { version: 1, botId: options.botId, ownerId: options.ownerId, topics: [] };
    try {
      if (!positive(options.botId) || !positive(options.ownerId)) throw new Error("Invalid Telegram scope");
      const stat = lstatSync(options.statePath);
      if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 8 * 1024 * 1024) throw new Error("Invalid topic metadata");
      const value: unknown = JSON.parse(readFileSync(options.statePath, "utf8"));
      if (!validState(value, options.botId, options.ownerId)) throw new Error("Invalid topic metadata");
      chmodSync(options.statePath, 0o600);
      this.state = value;
    } catch (cause) {
      if (!(object(cause) && cause.code === "ENOENT") || !positive(options.botId) || !positive(options.ownerId)) {
        this.broken = true;
        this.warn("state", "Worker topic metadata is invalid; routing is disabled. Restore the existing map before restarting; it has not been overwritten.");
      }
    }
    for (const topic of this.state.topics) {
      if (topic.pending) this.warn(topic.key, "A worker topic has an uncertain delivery. Inspect Telegram and the worker terminal before manually recovering its metadata; it will not be retried.");
    }
  }

  stop(): void { this.stopped = true; }

  reconcile(): Promise<void> {
    return this.serialize(async () => {
      this.active();
      const agents = await this.discover(); // A failed discovery never implies absence.
      const byKey = new Map<string, Agent[]>();
      const byProcess = new Map<string, Agent[]>();
      for (const agent of agents) {
        byKey.set(agent.conversation_key, [...(byKey.get(agent.conversation_key) ?? []), agent]);
        byProcess.set(agent.process_key, [...(byProcess.get(agent.process_key) ?? []), agent]);
      }
      for (const [key, matches] of byKey) {
        this.active();
        const agent = matches[0];
        if (matches.length !== 1 || byProcess.get(agent.process_key)!.length !== 1) {
          this.warn(`duplicate:${key}`, "Multiple live workers share a conversation identity; its topic is blocked until the ambiguity is resolved.");
          continue;
        }
        try {
          let topic = this.state.topics.find(item => item.key === key);
          const provisional = agent.session_id ? this.state.topics.find(item =>
            !item.sessionKnown && !item.superseded && item.processKey === agent.process_key && item.key !== key) : undefined;
          if (provisional) {
            if (provisional.pending) continue;
            if (topic) {
              await this.archive(provisional);
              provisional.superseded = true;
              this.save();
            } else {
              const old = this.handles.get(provisional.key);
              if (old) await this.drain(provisional, old);
              this.handles.delete(provisional.key);
              provisional.key = key;
              provisional.sessionKnown = true;
              delete provisional.cursor;
              delete provisional.supported;
              delete provisional.progress;
              this.save();
              topic = provisional;
            }
          }
          const name = `${agent.project || agent.provider} / ${agent.title || agent.provider}`
            .replace(/[\x00-\x1f\x7f]/g, " ").slice(0, 128).replace(/[\uD800-\uDBFF]$/, "");
          if (!topic) {
            topic = { key, processKey: agent.process_key, sessionKnown: Boolean(agent.session_id), name,
              closed: false, lastUpdate: -1, pending: { kind: "create" } };
            this.state.topics.push(topic);
            this.save(); // Persist intent before an at-most-once create.
            const created = await this.telegram<{ message_thread_id: number }>("createForumTopic", { name });
            if (!object(created) || !positive(created.message_thread_id)) throw new Error("Invalid created topic");
            topic.threadId = created.message_thread_id;
            delete topic.pending;
            this.save();
          }
          if (topic.pending || topic.superseded) continue;
          this.handles.set(key, agent);
          if (topic.closed) {
            await this.telegram("reopenForumTopic", { message_thread_id: topic.threadId });
            topic.closed = false;
            delete topic.closing;
            this.save();
            await this.notice(topic, "Worker resumed in this conversation.");
          }
          if (topic.name !== name) {
            await this.telegram("editForumTopic", { message_thread_id: topic.threadId, name });
            topic.name = name;
            this.save();
          }
          const previous = topic.state;
          topic.processKey = agent.process_key;
          topic.sessionKnown = Boolean(agent.session_id);
          try { await this.drain(topic, agent); }
          catch {
            if (topic.pending || this.stopped || this.broken) throw new Error("Worker delivery paused");
            this.warn(`messages:${key}`, "Structured replies are temporarily unavailable; the saved cursor is unchanged.");
          }
          if (previous !== agent.state) {
            topic.state = agent.state;
            this.save();
            await this.notice(topic, this.status(agent.state));
            if (previous !== undefined && topic.supported === false && (agent.state === "idle" || agent.state === "input")) {
              await this.snapshot(topic, agent);
            }
          }
        } catch {
          this.warn(`sync:${key}`, "Worker topic sync paused. Inspect connectivity or uncertain delivery metadata; no non-idempotent operation will be replayed.");
        }
      }
      for (const topic of this.state.topics) {
        if (!byKey.has(topic.key) && !topic.closed && !topic.superseded && !topic.pending) {
          // A still-live provisional process must not close because metadata changed
          // to an ambiguous identity that we deliberately refused to migrate.
          if (byProcess.has(topic.processKey)) continue;
          try { await this.archive(topic); }
          catch { this.warn(`close:${topic.key}`, "Worker topic remains open because final replies could not be safely drained."); }
        }
      }
    });
  }

  handleUpdate(update: unknown): Promise<boolean> {
    return this.serialize(async () => {
      if (!object(update)) return false;
      const message = update.message ?? update.edited_message ?? update.channel_post ?? update.edited_channel_post ??
        (object(update.callback_query) ? update.callback_query.message : undefined);
      if (!object(message) || !positive(message.message_thread_id)) return false;
      const topic = this.state.topics.find(item => item.threadId === message.message_thread_id);
      if (!topic && !this.broken) return false;
      // When the map is corrupt we cannot safely classify a topic. The adapter
      // excludes its own Master target before this hook.
      if (this.broken || this.stopped) return true;
      if (!topic) return true;
      if (!object(message.chat) || message.chat.id !== this.options.ownerId || message.chat.type !== "private" ||
          !object(message.from) || message.from.id !== this.options.ownerId || message.from.is_bot !== false || message.sender_chat) return true;
      if (!Number.isSafeInteger(update.update_id) || (update.update_id as number) < 0) return true;
      if ((update.update_id as number) <= topic.lastUpdate) return true;
      try {
        topic.lastUpdate = update.update_id as number;
        this.save(); // Claim updates durably before reads or mutations.
        if (update.message !== message || typeof message.text !== "string" || !message.text.trim() ||
            Object.keys(message).some(key => !Object.hasOwn(TEXT_FIELDS, key))) return true;
        if (topic.pending || topic.superseded) {
          this.warn(topic.key, "This worker topic is blocked by uncertain delivery or a replaced provisional topic. Use the worker terminal to inspect it.");
          return true;
        }
        const prompt = message.text;
        const command = prompt.trimStart().startsWith("/") ? prompt.trim() : undefined;
        if (command && command !== "/status" && command !== "/read" && command !== "/stop") {
          await this.notice(topic, "Unknown worker command. Use /status, /read, or /stop.");
          return true;
        }
        const agent = await this.target(topic);
        const snapshot = await this.read(agent);
        if (command === "/status") {
          await this.notice(topic, this.status(agent.state));
          return true;
        }
        if (command === "/read") {
          await this.notice(topic, `Terminal snapshot (untrusted; not a completed assistant reply):\n${snapshot.text || "(empty)"}`);
          return true;
        }
        // Reading can race provider exit, resume, metadata changes, or a new turn.
        const current = await this.target(topic);
        if (current.id !== agent.id || current.process_key !== agent.process_key) {
          await this.notice(topic, "Worker changed while reading; nothing was sent. Inspect /status before retrying.");
          return true;
        }
        if (current.state === "approval" || current.state === "unknown") {
          await this.notice(topic, this.status(current.state));
          return true;
        }
        if (command === "/stop") {
          if (current.state !== "running") {
            await this.notice(topic, "Worker is not running; no interrupt was sent.");
            return true;
          }
          topic.pending = { kind: "interrupt" };
          this.save();
          const result = await this.mcp<{ id: string; interrupt_sent: boolean }>("interrupt_agent", { id: current.id });
          if (result.id !== current.id || result.interrupt_sent !== true) throw new Error("Invalid interrupt receipt");
          delete topic.pending;
          this.save();
          await this.notice(topic, "Interrupt sent. This is not approval of any terminal prompt.");
        } else if (current.state === "running") {
          await this.notice(topic, "Worker is busy. Wait for its reply or use /stop to interrupt; your message was not sent.");
        } else {
          topic.pending = { kind: "input" };
          this.save();
          const result = await this.mcp<{ id: string; submitted: boolean }>("send_message", { id: current.id, text: prompt });
          if (result.id !== current.id || result.submitted !== true) throw new Error("Invalid send receipt");
          delete topic.pending;
          this.save();
        }
      } catch {
        this.warn(`input:${topic.key}`, "Worker topic operation failed or its outcome is uncertain. Inspect the worker terminal before retrying; the update will not be replayed.");
      }
      return true; // Owned failures must never become Master prompts.
    }).catch(() => true);
  }

  private serialize<T>(operation: () => Promise<T>): Promise<T> {
    const result = this.queue.then(operation);
    this.queue = result.catch(() => undefined);
    return result;
  }

  private active(): void {
    if (this.stopped || this.broken) throw new Error(this.broken ? "Worker topic metadata is invalid" : "Worker topic router stopped");
  }

  private warn(key: string, message: string): void {
    if (this.warnings.has(key) || this.stopped) return;
    this.warnings.add(key);
    try { this.options.notify(message); } catch { /* UI notifications cannot affect delivery. */ }
  }

  private save(): void {
    if (this.broken) throw new Error("Worker topic metadata is invalid");
    const directory = dirname(this.options.statePath);
    const temporary = `${this.options.statePath}.${randomUUID()}.tmp`;
    let fd: number | undefined;
    try {
      mkdirSync(directory, { recursive: true, mode: 0o700 });
      fd = openSync(temporary, "wx", 0o600);
      writeFileSync(fd, JSON.stringify(this.state));
      fsyncSync(fd);
      closeSync(fd);
      fd = undefined;
      renameSync(temporary, this.options.statePath);
      fd = openSync(directory, "r");
      fsyncSync(fd);
    } catch {
      this.broken = true;
      throw new Error("Worker topic metadata could not be saved; routing disabled");
    } finally {
      if (fd !== undefined) closeSync(fd);
      try { unlinkSync(temporary); } catch { /* Successful rename leaves no temporary file. */ }
    }
  }

  private async mcp<T>(name: string, args?: Record<string, unknown>): Promise<T> {
    this.active();
    return this.options.mcp.call<T>(name, args);
  }

  private async telegram<T>(method: string, params: Record<string, unknown>): Promise<T> {
    this.active();
    return this.options.telegram.call<T>(method, { ...params, chat_id: this.options.ownerId });
  }

  private async discover(): Promise<Agent[]> {
    const result = await this.mcp<{ agents: Agent[] }>("list_agents");
    this.active();
    if (!object(result) || !Array.isArray(result.agents) || result.agents.some(agent =>
      !object(agent) || !text(agent.id) || !text(agent.conversation_key) || !text(agent.process_key) ||
      !positive(agent.pid) || !text(agent.provider) || !agentState(agent.state) || typeof agent.title !== "string" ||
      typeof agent.project !== "string" || typeof agent.session_id !== "string")) throw new Error("Invalid worker discovery");
    return result.agents.filter(agent => agent.pid !== this.options.masterPid);
  }

  private async target(topic: Topic): Promise<Agent> {
    const agents = await this.discover();
    const matches = agents.filter(agent => agent.conversation_key === topic.key);
    if (matches.length !== 1 || agents.filter(agent => agent.process_key === matches[0].process_key).length !== 1) {
      throw new Error("Worker topic target is absent or ambiguous");
    }
    this.handles.set(topic.key, matches[0]);
    return matches[0];
  }

  private async read(agent: Agent): Promise<{ text: string }> {
    const result = await this.mcp<{ id: string; text: string }>("read_agent", { id: agent.id });
    this.active();
    if (!object(result) || result.id !== agent.id || typeof result.text !== "string") throw new Error("Stale worker snapshot");
    return result;
  }

  private status(state: Agent["state"]): string {
    if (state === "approval") return "Worker needs approval. Review and approve only in its provider terminal; Telegram cannot approve or bypass it.";
    if (state === "unknown") return "Worker state is unknown. Inspect its provider terminal; Telegram input and interrupts are blocked.";
    if (state === "running") return "Worker is running.";
    if (state === "input") return "Worker is waiting for input. Reply here to send it a message.";
    return "Worker is idle. Reply here to send it a message.";
  }

  private async notice(topic: Topic, value: string): Promise<void> {
    for (const part of chunks(value, 4000)) {
      this.active();
      topic.pending = { kind: "notice" };
      this.save();
      await this.telegram("sendMessage", { message_thread_id: topic.threadId, text: part, link_preview_options: { is_disabled: true } });
      delete topic.pending;
      this.save();
    }
  }

  private async snapshot(topic: Topic, agent: Agent): Promise<void> {
    const snapshot = await this.read(agent);
    await this.notice(topic, `Terminal snapshot (untrusted; structured replies unsupported):\n${snapshot.text || "(empty)"}`);
  }

  private async drain(topic: Topic, agent: Agent): Promise<void> {
    if (!agent.session_id && (agent.provider === "omp" || agent.provider === "codex")) return;
    for (;;) {
      this.active();
      if (topic.pending) throw new Error("Uncertain worker delivery");
      const baseline = topic.cursor === undefined;
      const batch = await this.mcp<MessageBatch>("read_agent_messages", {
        id: agent.id, ...(baseline ? {} : { cursor: topic.cursor }),
      });
      this.active();
      if (!object(batch) || typeof batch.cursor !== "string" || batch.cursor.length > 8192 ||
          typeof batch.supported !== "boolean" || batch.untrusted !== true || !Array.isArray(batch.messages) ||
          (batch.has_more !== undefined && typeof batch.has_more !== "boolean") ||
          (batch.reset !== undefined && typeof batch.reset !== "boolean") ||
          batch.messages.some(message => !object(message) || !text(message.id) || typeof message.text !== "string") ||
          new Set(batch.messages.map(message => message.id)).size !== batch.messages.length) throw new Error("Invalid worker message batch");
      topic.supported = batch.supported;
      if (baseline || !batch.supported) {
        if (topic.progress?.length) throw new Error("Structured replies changed during partial delivery");
        topic.cursor = batch.cursor;
        this.save();
        return; // Baseline responses never replay historical text.
      }
      if (batch.reset && topic.progress?.length) throw new Error("Transcript reset during partial delivery");
      if (topic.progress?.some(progress => !batch.messages.some(message => message.id === progress.id))) {
        throw new Error("Transcript changed during partial delivery");
      }
      for (const message of batch.messages) {
        const parts = this.options.renderReply(message.text);
        topic.progress ??= [];
        let progress = topic.progress.find(item => item.id === message.id);
        if (!progress) { progress = { id: message.id, chunks: 0, rendering: "html" }; topic.progress.push(progress); }
        if (progress.rendering !== "html") throw new Error("Reply rendering changed during partial delivery");
        if (progress.chunks > parts.length) throw new Error("Completed message changed during delivery");
        for (let index = progress.chunks; index < parts.length; index += 1) {
          this.active();
          topic.pending = { kind: "reply", message: message.id, chunk: index };
          this.save();
          await this.telegram("sendMessage", {
            message_thread_id: topic.threadId, text: parts[index].text,
            parse_mode: parts[index].parseMode, link_preview_options: { is_disabled: true },
          });
          progress.chunks = index + 1;
          delete topic.pending;
          this.save();
        }
      }
      const previous = topic.cursor;
      topic.cursor = batch.cursor;
      delete topic.progress;
      this.save();
      if (!batch.has_more) return;
      if (batch.cursor === previous) throw new Error("Worker message cursor did not advance");
    }
  }

  private async archive(topic: Topic): Promise<void> {
    if (topic.closed) return;
    if (topic.pending) throw new Error("Uncertain worker delivery");
    const agent = this.handles.get(topic.key);
    if (agent) await this.drain(topic, agent);
    if (!topic.closing) {
      topic.closing = true;
      this.save();
      await this.notice(topic, "Worker is no longer live. This conversation topic is archived and will reopen if it resumes.");
    }
    await this.telegram("closeForumTopic", { message_thread_id: topic.threadId });
    topic.closed = true;
    this.save();
    this.handles.delete(topic.key);
  }
}
