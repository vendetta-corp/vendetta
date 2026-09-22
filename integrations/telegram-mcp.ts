import { spawn, type ChildProcessByStdio } from "node:child_process";
import type { Readable, Writable } from "node:stream";

export type Agent = {
  id: string;
  conversation_key: string;
  process_key: string;
  provider: string;
  session_id: string;
  title: string;
  state: "running" | "input" | "approval" | "idle" | "unknown";
  pid: number;
  project: string;
  cwd: string;
  pane: string;
  updated_ms: number | null;
};

export type MessageBatch = {
  cursor: string;
  messages: Array<{ id: string; text: string }>;
  supported: boolean;
  untrusted: true;
  has_more?: boolean;
  reset?: boolean;
};

export type MuxscopeClientOptions = {
  command: string;
  args: string[];
  env?: Record<string, string>;
  timeoutMs?: number;
  /** Response-only bound; requests always retain the server's 1 MiB limit. */
  maxFrameBytes?: number;
};

type Connection = {
  child: ChildProcessByStdio<Writable, Readable, null>;
  parts: Buffer[];
  bytes: number;
  done: boolean;
  pending?: {
    id: number;
    resolve: (value: unknown) => void;
    reject: (reason: Error) => void;
    timer: NodeJS.Timeout;
  };
};

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function bound(value: number | undefined, fallback: number, maximum: number): number {
  return typeof value === "number" && Number.isFinite(value) && value >= 1
    ? Math.min(Math.floor(value), maximum) : fallback;
}

/** One serialized newline-delimited MCP connection. Failed calls are never replayed. */
export class MuxscopeClient {
  private readonly timeout: number;
  private readonly frameLimit: number;
  private queue: Promise<unknown> = Promise.resolve();
  private connection?: Connection;
  private readonly terminations = new Set<Promise<void>>();
  private nextId = 1;
  private closed = false;

  constructor(private readonly options: MuxscopeClientOptions) {
    this.timeout = bound(options.timeoutMs, 30_000, 300_000);
    // The server returns both structured and JSON-text copies of each 256 KiB
    // transcript page; control-character escaping can expand them thirteenfold.
    this.frameLimit = bound(options.maxFrameBytes, 4 * 1024 * 1024, 4 * 1024 * 1024);
  }

  call<T>(name: string, args: Record<string, unknown> = {}): Promise<T> {
    const operation = this.queue.then(async () => {
      if (this.closed) throw new Error("MCP client is closed");
      if (!name) throw new Error("MCP protocol error");
      const connection = this.connection ?? await this.connect();
      const value = await this.request(connection, "tools/call", { name, arguments: args });
      if (!record(value)) throw new Error("MCP protocol error");
      if (value.isError) throw new Error("MCP tool failed");
      if (Object.hasOwn(value, "structuredContent")) return value.structuredContent as T;
      if (Array.isArray(value.content)) {
        for (const item of value.content) {
          if (!record(item) || item.type !== "text" || typeof item.text !== "string") continue;
          try { return JSON.parse(item.text) as T; } catch { /* Try the next text block. */ }
        }
      }
      throw new Error("MCP protocol error");
    });
    this.queue = operation.catch(() => undefined);
    return operation;
  }

  async close(): Promise<void> {
    this.closed = true;
    if (this.connection) this.fail(this.connection, new Error("MCP client is closed"));
    await Promise.all(this.terminations);
  }

  private async connect(): Promise<Connection> {
    const child = spawn(this.options.command, this.options.args, {
      env: { ...process.env, ...this.options.env },
      shell: false,
      stdio: ["pipe", "pipe", "ignore"],
      windowsHide: true,
    });
    const connection: Connection = { child, parts: [], bytes: 0, done: false };
    this.connection = connection;
    child.stdin.on("error", () => this.fail(connection, new Error("MCP connection failed")));
    child.stdout.on("error", () => this.fail(connection, new Error("MCP connection failed")));
    child.on("error", () => this.fail(connection, new Error("MCP connection failed")));
    child.stdout.on("data", (bytes: Buffer) => this.receive(connection, bytes));
    child.stdout.once("end", () => this.fail(connection, new Error("MCP connection ended")));
    child.once("close", () => this.fail(connection, new Error("MCP connection ended")));
    try {
      const initialized = await this.request(connection, "initialize", {
        protocolVersion: "2025-11-25", capabilities: {},
        clientInfo: { name: "muxscope", version: "1" },
      });
      if (!record(initialized) || initialized.protocolVersion !== "2025-11-25") {
        throw new Error("MCP protocol error");
      }
      this.send(connection, { jsonrpc: "2.0", method: "notifications/initialized", params: {} });
      return connection;
    } catch (cause) {
      this.fail(connection, new Error("MCP connection failed"));
      throw cause;
    }
  }

  private request(connection: Connection, method: string, params: Record<string, unknown>): Promise<unknown> {
    if (this.closed || connection.done) return Promise.reject(new Error("MCP connection ended"));
    const id = this.nextId++;
    const { promise, resolve, reject } = Promise.withResolvers<unknown>();
    const timer = setTimeout(() => this.fail(connection, new Error("MCP response timed out")), this.timeout);
    connection.pending = { id, resolve, reject, timer };
    try { this.send(connection, { jsonrpc: "2.0", id, method, params }); }
    catch { this.fail(connection, new Error("MCP protocol error")); }
    return promise;
  }

  private send(connection: Connection, message: Record<string, unknown>): void {
    if (this.closed || connection.done) throw new Error("MCP connection ended");
    const json = JSON.stringify(message);
    if (Buffer.byteLength(json) > 1024 * 1024) throw new Error("MCP protocol error");
    connection.child.stdin.write(`${json}\n`, (cause) => {
      if (cause) this.fail(connection, new Error("MCP connection failed"));
    });
  }

  private receive(connection: Connection, bytes: Buffer): void {
    let start = 0;
    while (!connection.done && start < bytes.length) {
      const end = bytes.indexOf(10, start);
      const part = bytes.subarray(start, end < 0 ? bytes.length : end);
      connection.bytes += part.length;
      if (connection.bytes > this.frameLimit) {
        this.fail(connection, new Error("MCP protocol error"));
        return;
      }
      // Copy only fragments retained across data events; complete frames are zero-copy.
      if (end < 0) {
        connection.parts.push(Buffer.from(part));
        return;
      }
      const frame = connection.parts.length
        ? Buffer.concat([...connection.parts, part], connection.bytes) : part;
      connection.parts = [];
      connection.bytes = 0;
      this.response(connection, frame);
      start = end + 1;
    }
  }

  private response(connection: Connection, frame: Buffer): void {
    let value: unknown;
    try { value = JSON.parse(frame.toString("utf8")); }
    catch { this.fail(connection, new Error("MCP protocol error")); return; }
    if (!record(value) || value.jsonrpc !== "2.0") {
      this.fail(connection, new Error("MCP protocol error"));
      return;
    }
    if (!Object.hasOwn(value, "id") && typeof value.method === "string") return;
    if (typeof value.method === "string" ||
        !(typeof value.id === "string" || (typeof value.id === "number" && Number.isSafeInteger(value.id)))) {
      this.fail(connection, new Error("MCP protocol error"));
      return;
    }
    const pending = connection.pending;
    if (!pending || pending.id !== value.id) return;
    connection.pending = undefined;
    clearTimeout(pending.timer);
    if (Object.hasOwn(value, "result") === Object.hasOwn(value, "error")) {
      pending.reject(new Error("MCP protocol error"));
    } else if (Object.hasOwn(value, "error")) {
      pending.reject(new Error("MCP request failed"));
    } else pending.resolve(value.result);
  }

  private fail(connection: Connection, reason: Error): void {
    if (connection.done) return;
    connection.done = true;
    if (this.connection === connection) this.connection = undefined;
    if (connection.pending) {
      clearTimeout(connection.pending.timer);
      connection.pending.reject(reason);
      connection.pending = undefined;
    }
    connection.parts = [];
    connection.child.stdin.destroy();
    const child = connection.child;
    const { promise: termination, resolve } = Promise.withResolvers<void>();
    if (child.exitCode !== null || child.signalCode !== null) { resolve(); return; }
    let force: NodeJS.Timeout | undefined;
    let deadline: NodeJS.Timeout | undefined;
    const finish = () => { clearTimeout(force); clearTimeout(deadline); resolve(); };
    child.once("close", finish);
    child.kill();
    force = setTimeout(() => {
      child.kill("SIGKILL");
      deadline = setTimeout(finish, 500);
    }, 1_000);
    this.terminations.add(termination);
    void termination.then(() => this.terminations.delete(termination));
  }
}
