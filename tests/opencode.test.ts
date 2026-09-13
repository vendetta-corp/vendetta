import { test, expect } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Hooks, PluginInput } from "@opencode-ai/plugin";
import plugin from "../integrations/opencode";

type Signal = {
  provider: string; pid: number; process_start: string; session_id: string;
  state: string; activity: string; detail: string; updated_ms: number;
};
type HistoryEntry = Signal & {
  server: string; pane: string; tmux_session: string; title: string; project: string; tab: string;
};
type Fixture = {
  dir: string;
  file: string;
  hooks: Hooks;
  metadata: Map<string, { id: string; parentID?: string; title?: string }>;
  lookup: { get?: (id: string) => Promise<unknown> };
  emit: (type: string, properties?: object) => Promise<void>;
  state: () => Signal;
  history: () => HistoryEntry[];
};

async function withPlugin(run: (fixture: Fixture) => Promise<void>, tmux = true) {
  const dir = mkdtempSync(join(tmpdir(), "muxscope-opencode-test-"));
  const old = { XDG_STATE_HOME: process.env.XDG_STATE_HOME, TMUX: process.env.TMUX, TMUX_PANE: process.env.TMUX_PANE };
  process.env.XDG_STATE_HOME = dir;
  process.env.TMUX = tmux ? `/tmp/test-socket,${process.pid},0` : "/tmp/broken,not-a-pid,0";
  process.env.TMUX_PANE = "%98";
  const metadata = new Map<string, { id: string; parentID?: string; title?: string }>();
  const lookup: Fixture["lookup"] = {};
  const forbidden: string[] = [];
  // Any SDK capability other than read-only session metadata is a test failure.
  const client = new Proxy({ session: new Proxy({
    get: async ({ path }: { path: { id: string } }) => lookup.get
      ? lookup.get(path.id) : { data: metadata.get(path.id) },
  }, { get(target, key) {
    if (key !== "get") {
      forbidden.push(`session.${String(key)}`);
      throw new Error("Only metadata reads are permitted");
    }
    return target.get;
  } }) }, { get(target, key) {
    if (key !== "session") {
      forbidden.push(`client.${String(key)}`);
      throw new Error("Only metadata reads are permitted");
    }
    return target.session;
  } });
  const file = join(dir, "muxscope", `opencode-${process.pid}.json`);
  let hooks: Hooks | undefined;
  try {
    // This fixture intentionally exposes only the SDK capability observers need.
    const input = { client } as unknown as PluginInput;
    hooks = await plugin(input);
    // The published SDK Event union lags the actual permission/question events.
    const eventObserver = hooks.event as unknown as (input: { event: { type: string; properties: object } }) => Promise<void>;
    await run({ dir, file, hooks, metadata, lookup,
      emit: async (type, properties = {}) => { await eventObserver({ event: { type, properties } }); },
      state: () => JSON.parse(readFileSync(file, "utf8")),
      history: () => {
        const historyDir = join(dir, "muxscope", "history");
        const name = readdirSync(historyDir).find(name => name.endsWith(".json"))!;
        return JSON.parse(readFileSync(join(historyDir, name), "utf8"));
      },
    });
    expect(forbidden).toEqual([]);
  } finally {
    await hooks?.dispose?.();
    for (const [key, value] of Object.entries(old)) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
    rmSync(dir, { recursive: true, force: true });
  }
}

test("opencode observes turn state and preserves concurrent permission/question precedence", async () => {
  await withPlugin(async ({ emit, state, history }) => {
    await emit("session.created", { info: { id: "root" } });
    expect(state().state).toBe("idle");
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    expect(state().state).toBe("running");
    await emit("question.asked", { id: "question1", sessionID: "root", questions: [] });
    await emit("question.asked", { id: "question2", sessionID: "root", questions: [] });
    expect(state().state).toBe("input");
    expect(state().activity).toBe("input");
    await emit("permission.asked", { id: "permission1", sessionID: "root" });
    await emit("permission.asked", { id: "permission2", sessionID: "root" });
    await emit("message.part.updated", { part: { type: "tool", sessionID: "root", callID: "other", state: { status: "completed" } } });
    await emit("session.status", { sessionID: "root", status: { type: "retry", attempt: 1, next: 42 } });
    expect(state().state).toBe("approval");
    await emit("permission.replied", { sessionID: "root", requestID: "unrelated", reply: "once" });
    await emit("permission.replied", { sessionID: "root", requestID: "permission1", reply: "once" });
    expect(state().state).toBe("approval");
    expect(state().activity).toBe("approval");
    await emit("permission.replied", { sessionID: "root", requestID: "permission2", reply: "reject" });
    expect(state().state).toBe("input");
    await emit("question.replied", { sessionID: "root", requestID: "question1", answers: [] });
    expect(state().state).toBe("input");
    await emit("question.rejected", { sessionID: "root", requestID: "question2" });
    expect(state().state).toBe("running");
    await emit("message.part.updated", { part: { type: "tool", sessionID: "root",
      state: { status: "error", error: "private recoverable failure" } } });
    expect(state().activity).toBe("working");
    await emit("session.error", { sessionID: "root", error: { name: "APIError", data: { message: "private failure" } } });
    const failed = state();
    expect(failed.state).toBe("input");
    expect(failed.activity).toBe("error");
    await emit("session.status", { sessionID: "root", status: { type: "idle" } });
    await emit("session.idle", { sessionID: "root" });
    await emit("message.part.updated", { part: { type: "tool", sessionID: "root", state: { status: "running" } } });
    expect(state()).toEqual(failed);
    await emit("session.status", { sessionID: "root", status: { type: "retry", attempt: 2, next: 43 } });
    expect(state().state).toBe("running");
    await emit("session.status", { sessionID: "root", status: { type: "idle" } });
    expect(state().state).toBe("input");
    expect(history().map(entry => entry.activity)).toEqual([
      "started", "working", "input", "approval", "input", "working", "error", "working", "completed",
    ]);
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    await emit("session.idle", { sessionID: "root" });
    expect(history().slice(-3).map(entry => entry.activity)).toEqual(["completed", "working", "completed"]);
  });
});

test("opencode excludes fresh and resumed child sessions without clobbering root waiting state", async () => {
  await withPlugin(async ({ emit, metadata, state }) => {
    metadata.set("root", { id: "root", title: "private title" });
    metadata.set("resumed-child", { id: "resumed-child", parentID: "root" });
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    await emit("permission.asked", { sessionID: "root", id: "permission" });
    const waiting = state();
    await emit("session.created", { info: { id: "fresh-child", parentID: "root" } });
    await Promise.all([
      emit("session.status", { sessionID: "resumed-child", status: { type: "busy" } }),
      emit("question.asked", { sessionID: "fresh-child", id: "child-question" }),
      emit("message.part.updated", { part: { type: "tool", sessionID: "resumed-child", state: { status: "completed" } } }),
      emit("session.error", { sessionID: "fresh-child", error: {} }),
      emit("session.idle", { sessionID: "resumed-child" }),
      emit("session.deleted", { info: { id: "fresh-child", parentID: "root" } }),
    ]);
    expect(state()).toEqual(waiting);
    await emit("permission.replied", { sessionID: "root", requestID: "permission", reply: "once" });
    expect(state().session_id).toBe("root");
    expect(state().state).toBe("running");
  });
});

test("opencode keeps session switches isolated and cannot resurrect deleted or disposed sessions", async () => {
  await withPlugin(async ({ emit, state, file, history, hooks }) => {
    await emit("session.created", { info: { id: "first" } });
    await emit("session.status", { sessionID: "first", status: { type: "busy" } });
    await emit("permission.asked", { sessionID: "first", id: "same-id" });
    await emit("session.created", { info: { id: "second" } });
    expect(state().session_id).toBe("second");
    expect(state().state).toBe("idle");
    await emit("session.status", { sessionID: "second", status: { type: "busy" } });
    await emit("question.asked", { sessionID: "second", id: "same-id" });
    await emit("session.updated", { info: { id: "first" } });
    await emit("question.replied", { sessionID: "first", requestID: "same-id", answers: [] });
    expect(state().session_id).toBe("second");
    expect(state().state).toBe("input");
    await emit("tui.session.select", { sessionID: "first" });
    expect(state().state).toBe("approval");
    await emit("session.deleted", { info: { id: "second" } });
    expect(state().session_id).toBe("first");
    await emit("session.error", { error: { name: "UnknownError" } });
    expect(state().state).toBe("approval");
    await emit("session.deleted", { info: { id: "first" } });
    expect(existsSync(file)).toBe(false);
    expect(history().at(-1).activity).toBe("stopped");
    await emit("session.status", { sessionID: "first", status: { type: "busy" } });
    await emit("session.updated", { info: { id: "first" } });
    expect(existsSync(file)).toBe(false);
    await emit("session.created", { info: { id: "third" } });
    expect(state().session_id).toBe("third");
    await hooks.dispose!();
    await emit("session.status", { sessionID: "third", status: { type: "busy" } });
    await emit("session.created", { info: { id: "fourth" } });
    expect(existsSync(file)).toBe(false);
  });
});

test("opencode survives missing metadata, hung lookups, and independent state/history failures", async () => {
  await withPlugin(async ({ emit, state, dir, file, lookup }) => {
    lookup.get = async () => { throw new Error("metadata unavailable"); };
    await emit("session.status", { sessionID: "unknown", status: { type: "busy" } });
    expect(existsSync(file)).toBe(false);
    await emit("session.created", { info: { id: "root" } });
    lookup.get = async () => Promise.withResolvers<unknown>().promise;
    await Promise.all([
      emit("session.status", { sessionID: "hung", status: { type: "busy" } }),
      emit("session.status", { sessionID: "root", status: { type: "busy" } }),
    ]);
    expect(state().session_id).toBe("root");
    expect(state().state).toBe("running");
    const stateDir = join(dir, "muxscope");
    rmSync(stateDir, { recursive: true });
    writeFileSync(stateDir, "not a directory");
    await emit("permission.asked", { sessionID: "root", id: "approval" });
    expect(existsSync(file)).toBe(false);
    rmSync(stateDir);
    mkdirSync(stateDir);
    writeFileSync(join(stateDir, "history"), "not a directory");
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    expect(state().state).toBe("approval");
    await emit("permission.replied", { sessionID: "root", requestID: "approval", reply: "once" });
    expect(state().state).toBe("running");
  });
});

test("opencode discards an in-flight resumed session when the plugin is disposed", async () => {
  await withPlugin(async ({ emit, lookup, hooks, file }) => {
    const metadata = Promise.withResolvers<unknown>();
    const entered = Promise.withResolvers<void>();
    lookup.get = async () => { entered.resolve(); return metadata.promise; };
    const pending = emit("session.status", { sessionID: "resumed", status: { type: "busy" } });
    await entered.promise;
    await hooks.dispose!();
    metadata.resolve({ data: { id: "resumed" } });
    await pending;
    expect(existsSync(file)).toBe(false);
  });
});

test("opencode bounds private history and persists only content-free process and status fields", async () => {
  await withPlugin(async ({ emit, state, file, dir, history }) => {
    const secret = "PRIVATE USER CONTENT";
    await emit("session.created", { info: { id: "root", title: secret, directory: secret } });
    const initial = state();
    await emit("session.created", { info: { id: { text: secret } } });
    await emit("session.status", { sessionID: { text: secret }, status: { type: "busy" } });
    await emit("permission.asked", { sessionID: "root", id: { text: secret } });
    expect(state()).toEqual(initial);
    for (let i = 0; i < 140; i++) {
      await emit("session.status", { sessionID: "root", status: { type: "busy" } });
      await emit("session.status", { sessionID: "root", status: { type: "idle" } });
    }
    const entries = history();
    expect(entries).toHaveLength(256);
    expect(entries[0].state).toBe("running");
    expect(entries.at(-1).state).toBe("input");
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    await emit("message.updated", { info: { sessionID: "root", role: "user", content: secret } });
    await emit("message.part.updated", { part: { type: "text", sessionID: "root", text: secret } });
    await emit("message.part.updated", { part: { type: "tool", sessionID: "root", tool: secret,
      state: { status: "running", input: { command: secret }, title: secret, metadata: { secret } } } });
    await emit("question.asked", { sessionID: "root", id: "question", questions: [{ question: secret }] });
    await emit("permission.asked", { sessionID: "root", id: "permission", permission: secret, patterns: [secret], metadata: { secret } });
    await emit("permission.replied", { sessionID: "root", requestID: "permission", reply: "reject", message: secret });
    await emit("question.replied", { sessionID: "root", requestID: "question", answers: [[secret]] });
    await emit("session.status", { sessionID: "root", status: { type: "retry", message: secret, attempt: 1, next: 100 } });
    await emit("session.error", { sessionID: "root", error: { name: secret, data: { message: secret, responseBody: secret } } });
    expect(JSON.stringify(state())).not.toContain(secret);
    expect(JSON.stringify(history())).not.toContain(secret);
    expect(state().provider).toBe("opencode");
    expect(state().pid).toBe(process.pid);
    const processStat = readFileSync(`/proc/${process.pid}/stat`, "utf8");
    expect(state().process_start).toBe(processStat.slice(processStat.lastIndexOf(")") + 1).trim().split(/\s+/)[19]);
    const boot = readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
    expect(history().every(entry => entry.server === `/tmp/test-socket,${process.pid},${entry.process_start},${boot}`
      && entry.pane === "%98" && entry.tmux_session === "$0")).toBe(true);
    expect(statSync(file).mode & 0o777).toBe(0o600);
    const historyDir = join(dir, "muxscope", "history");
    expect(statSync(join(dir, "muxscope")).mode & 0o777).toBe(0o700);
    expect(statSync(historyDir).mode & 0o777).toBe(0o700);
    expect(readdirSync(historyDir).every(name => name.endsWith(".json") && (statSync(join(historyDir, name)).mode & 0o777) === 0o600)).toBe(true);
  });
});

test("opencode still publishes without usable tmux metadata", async () => {
  await withPlugin(async ({ emit, state, dir }) => {
    await emit("session.created", { info: { id: "root" } });
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    expect(state().state).toBe("running");
    expect(existsSync(join(dir, "muxscope", "history"))).toBe(false);
  }, false);
});
