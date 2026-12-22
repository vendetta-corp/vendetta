import { test, expect } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createConnection } from "node:net";
import type { Hooks, PluginInput } from "@opencode-ai/plugin";
import plugin from "../plugins/harness-opencode/integrations/opencode";
import type { QuestionRequest } from "@opencode-ai/sdk/v2/client";
import { kernel } from "../crates/harness/integrations/interactive";
import type { Identity, Question, Request as InteractiveRequest } from "../crates/harness/integrations/interactive";

type Reply = { ok: boolean; error?: string; rejected?: boolean; question?: Question | null; images_supported?: boolean; submitted?: boolean };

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
  pending: Map<string, QuestionRequest>;
  native: {
    calls: Array<{ method: string; path: string; body: unknown }>;
    headers: Headers[];
    statuses: Record<string, { type: "busy" | "idle" | "retry" }>;
    status?: () => Promise<Response>;
    list?: () => Promise<Response>;
    mutation?: () => Promise<Response>;
  };
  rpc: (request: Partial<InteractiveRequest> & Pick<InteractiveRequest, "op">) => Promise<Reply>;
  emit: (type: string, properties?: object) => Promise<void>;
  sibling: (directory: string) => Promise<Hooks>;
  state: () => Signal;
  /** Its history once `ready`: where its pane is, is asked of tmux meanwhile. */
  history: (ready?: (entries: HistoryEntry[]) => boolean) => Promise<HistoryEntry[]>;
};

/** The record of a terminal that shows no session its plugin knows of. */
const NONE = { session_id: "", state: "unknown", question_pending: false,
  detail: "OpenCode 1 takes messages once its first prompt is typed in its terminal" };

/** What `read` gives once it gives something: what another program answers first. */
async function until<T>(read: () => T | undefined | false): Promise<T> {
  const end = Date.now() + 5_000;
  for (;;) {
    let found: T | undefined | false;
    try { found = read(); } catch { /* Not written yet. */ }
    if (found) return found;
    if (Date.now() > end) throw new Error("It never came");
    await Bun.sleep(2);
  }
}

async function withPlugin(run: (fixture: Fixture) => Promise<void>, tmux: boolean | string = true) {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-opencode-test-"));
  const old = { XDG_STATE_HOME: process.env.XDG_STATE_HOME, TMUX: process.env.TMUX, TMUX_PANE: process.env.TMUX_PANE };
  process.env.XDG_STATE_HOME = dir;
  process.env.TMUX = tmux ? `${typeof tmux === "string" ? tmux : "/tmp/test-socket"},${process.pid},0` : "/tmp/broken,not-a-pid,0";
  process.env.TMUX_PANE = "%98";
  const metadata = new Map<string, { id: string; parentID?: string; title?: string }>();
  const lookup: Fixture["lookup"] = {};
  const forbidden: string[] = [];
  const pending = new Map<string, QuestionRequest>();
  const native: Fixture["native"] = { calls: [], headers: [], statuses: {} };
  const transport = {
    getConfig: () => ({
      baseUrl: "http://opencode.test",
      headers: new Headers({ authorization: "Basic fixture-credential", "x-opencode-directory": "/owned/project" }),
      fetch: async (request: Request) => {
        native.headers.push(request.headers);
        if (request.headers.get("authorization") !== "Basic fixture-credential")
          return new Response(null, { status: 401 });
        const path = new URL(request.url).pathname;
        const text = request.method === "POST" ? await request.text() : "";
        const body = text ? JSON.parse(text) : undefined;
        native.calls.push({ method: request.method, path, body });
        if (request.method === "GET" && path === "/question")
          return native.list ? native.list() : Response.json([...pending.values()]);
        if (request.method === "GET" && path === "/session/status")
          return native.status ? native.status() : Response.json(native.statuses);
        const question = /^\/question\/([^/]+)\/(reply|reject)$/.exec(path);
        if (request.method === "POST" && question) {
          pending.delete(decodeURIComponent(question[1]));
          return native.mutation ? native.mutation() : Response.json(true);
        }
        if (request.method === "POST" && /^\/session\/[^/]+\/prompt_async$/.test(path))
          return native.mutation ? native.mutation() : new Response(null, { status: 204 });
        if (request.method === "POST" && /^\/session\/[^/]+\/abort$/.test(path))
          return native.mutation ? native.mutation() : Response.json(true);
        forbidden.push(`${request.method} ${path}`);
        throw new Error("Unexpected native API");
      },
    }),
  };
  // Only metadata reads and the explicitly exercised native question/image API
  // are allowed. Permission calls still fail this fixture.
  const client = new Proxy({ _client: transport, session: new Proxy({
    get: async ({ path }: { path: { id: string } }) => lookup.get
      ? lookup.get(path.id) : { data: metadata.get(path.id) },
  }, { get(target, key) {
    if (key !== "get") {
      forbidden.push(`session.${String(key)}`);
      throw new Error("Only metadata reads are permitted");
    }
    return target.get;
  } }) }, { get(target, key) {
    if (key === "_client") return target._client;
    if (key === "session") return target.session;
    forbidden.push(`client.${String(key)}`);
    throw new Error("Unexpected SDK capability");
  } });
  const file = join(dir, "vendetta", `opencode-${process.pid}.json`);
  let hooks: Hooks | undefined;
  const siblings: Hooks[] = [];
  try {
    const input = { client, directory: "/owned/project" } as unknown as PluginInput;
    hooks = await plugin.server(input);
    // The published SDK Event union lags the actual permission/question events.
    const eventObserver = hooks.event as unknown as (input: { event: { type: string; properties: object } }) => Promise<void>;
    await run({ dir, file, hooks, metadata, lookup, pending, native,
      sibling: async directory => {
        const sibling = await plugin.server({ client, directory } as unknown as PluginInput);
        siblings.push(sibling);
        return sibling;
      },
      rpc: async request => {
        const signal: Signal = JSON.parse(readFileSync(file, "utf8"));
        const identity: Identity = { provider: signal.provider, pid: signal.pid,
          process_start: signal.process_start, session_id: signal.session_id };
        const path = join(dir, "vendetta", "interactive", `opencode-${process.pid}-${signal.process_start}.sock`);
        return new Promise<Reply>((resolve, reject) => {
          const socket = createConnection(path);
          let response = "";
          socket.setTimeout(3000, () => socket.destroy(new Error("RPC timed out")));
          // This bounds a real Unix-socket exchange; no delay is used to assert readiness.
          socket.on("connect", () => socket.write(JSON.stringify({ v: 1, identity, ...request }) + "\n"));
          socket.on("data", chunk => {
            response += chunk.toString();
            if (response.includes("\n")) { resolve(JSON.parse(response)); socket.destroy(); }
          });
          socket.on("error", reject);
          socket.on("end", () => { if (!response.includes("\n")) reject(new Error("Incomplete RPC response")); });
        });
      },
      emit: async (type, properties = {}) => { await eventObserver({ event: { type, properties } }); },
      state: () => JSON.parse(readFileSync(file, "utf8")),
      history: (ready = entries => entries.at(-1)!.activity === JSON.parse(readFileSync(file, "utf8")).activity) => until(() => {
        const historyDir = join(dir, "vendetta", "history");
        const name = readdirSync(historyDir).find(name => name.endsWith(".json"))!;
        const entries = JSON.parse(readFileSync(join(historyDir, name), "utf8"));
        return ready(entries) && entries;
      }),
    });
    expect(forbidden).toEqual([]);
  } finally {
    for (const sibling of siblings) await sibling.dispose?.();
    await hooks?.dispose?.();
    for (const [key, value] of Object.entries(old)) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
    rmSync(dir, { recursive: true, force: true });
  }
}

// Where there is no /proc, as on macOS, the worker's `vendetta process-identity` says.
test.each(["/proc", "vendetta"])("opencode journals only validated managed provenance and preserves physical identity (%s)", async (source) => {
  const oldKernel = { ...kernel };
  const standIn = mkdtempSync(join(tmpdir(), "vendetta-opencode-identity-"));
  const asked = join(standIn, "asked");
  if (source === "vendetta") {
    writeFileSync(join(standIn, "process-identity"), `#!${process.execPath}
const fs = require("node:fs");
fs.appendFileSync(${JSON.stringify(asked)}, process.argv.slice(2).join(" ") + "\\n");
const starts = {};
for (const pid of process.argv.slice(2)) {
  try { const stat = fs.readFileSync("/proc/" + pid + "/stat", "utf8"); starts[pid] = stat.slice(stat.lastIndexOf(")") + 1).trim().split(/\\s+/)[19]; }
  catch { starts[pid] = ""; }
}
console.log(JSON.stringify({ boot: fs.readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim(), starts }));
`, { mode: 0o700 });
    kernel.proc = join(standIn, "no-proc");
    kernel.argv = [join(standIn, "process-identity")];
  }
  try { await withPlugin(async ({ dir, emit, state, history }) => {
    const previousPath = process.env.PATH;
    const response = join(dir, "location");
    writeFileSync(join(dir, "tmux"), `#!/bin/sh
[ "$#" = 8 ] && [ "$1" = -u ] && [ "$2" = -S ] && [ "$3" = /tmp/test-socket ] &&
[ "$4" = display-message ] && [ "$5" = -p ] && [ "$6" = -t ] &&
[ "$7" = '$0:.%98' ] || exit 1
case "$8" in *'#{@vendetta_agents}'*) ;; *) exit 1;; esac
exec /bin/cat '${response}'
`, { mode: 0o700 });
    process.env.PATH = dir;
    const owner = "v1-12345678-1234-1234-1234-123456789abc";
    const stat = readFileSync(`/proc/${process.pid}/stat`, "utf8");
    const start = stat.slice(stat.lastIndexOf(")") + 1).trim().split(/\s+/)[19];
    const saved = { owner, project: "logical-project", pid: process.pid, start };
    const cases = [
      { physical: "renamed-project", owner, metadata: JSON.stringify(saved), expected: "renamed-project", managed: true },
      { physical: "ordinary-project", owner: "", metadata: "", expected: "ordinary-project" },
      { owner, metadata: JSON.stringify({ ...saved, pid: process.pid + 1 }), expected: "" },
      { owner, metadata: JSON.stringify({ ...saved, start: "0" }), expected: "" },
      { owner, metadata: JSON.stringify({ ...saved, owner: `${owner.slice(0, -1)}d` }), expected: "" },
      { owner: "not-an-owner", metadata: JSON.stringify({ ...saved, owner: "not-an-owner" }), expected: "" },
      { owner, metadata: "{broken", expected: "" },
      { owner, metadata: JSON.stringify({ ...saved, extra: true }), expected: "" },
      { owner, metadata: JSON.stringify({ ...saved, project: "bad\nproject" }), expected: "" },
      { owner, metadata: JSON.stringify(saved), pane: "%100", expected: "" },
      { owner, metadata: JSON.stringify(saved), session: "$1", expected: "" },
    ];
    try {
      for (const item of cases) {
        writeFileSync(response, [item.session ?? "$0", item.pane ?? "%98", item.physical ?? "physical",
          "2: agent", "OC | Agent title", String(process.pid), item.owner, item.metadata].join("\t") + "\n");
        await emit("session.created", { info: { id: "root" } });
        await emit("session.status", { sessionID: "root", status: { type: "busy" } });
        const now = (await history()).at(-1);
        expect(now).toMatchObject({ project: item.expected, tmux_session: "$0", pane: "%98",
          session_id: "root", activity: "working", managed: item.managed ?? false,
          title: item.session || item.pane ? "" : "Agent title" });
        expect(now).not.toHaveProperty("scope");
        await emit("session.idle", { sessionID: "root" });
        await history();
      }
      rmSync(response);
      await emit("session.status", { sessionID: "root", status: { type: "busy" } });
      expect(state().activity).toBe("working");
      expect((await history()).at(-1)).toMatchObject({ project: "", tmux_session: "$0", pane: "%98", activity: "working" });
      expect(state().process_start).toBe(start);
      const boot = readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
      expect((await history()).every((entry: { boot: string; server: string }) => entry.boot === boot
        && entry.server === `/tmp/test-socket,${process.pid},${start},${boot}`)).toBe(true);
      if (source === "vendetta") expect(readFileSync(asked, "utf8")).toContain(`${process.pid} ${process.pid}\n`);
    } finally {
      if (previousPath === undefined) delete process.env.PATH; else process.env.PATH = previousPath;
    }
  }); } finally {
    Object.assign(kernel, oldKernel);
    rmSync(standIn, { recursive: true, force: true });
  }
});


test("opencode names the turn by the prompt its assistant message answers, never a queued or older one", async () => {
  await withPlugin(async ({ emit, state }) => {
    await emit("session.created", { info: { id: "root" } });
    const user = (id: string) => emit("message.updated", { info: { id, sessionID: "root", role: "user" } });
    const reply = (id: string, parentID: string) =>
      emit("message.updated", { info: { id, sessionID: "root", role: "assistant", parentID } });
    const status = (type: string) => emit("session.status", { sessionID: "root", status: { type } });
    await user("msg_01");
    await status("busy");
    expect(state().turn).toBeUndefined();
    await reply("msg_02", "msg_01");
    expect(state()).toMatchObject({ state: "running", turn: "msg_01" });
    // A prompt queued while it runs does not rename it, and is no turn until answered.
    await user("msg_03");
    await emit("message.part.updated", { part: { type: "tool", sessionID: "root", callID: "c", state: { status: "running" } } });
    expect(state()).toMatchObject({ state: "running" });
    expect(state().turn).toBeUndefined();
    // An older user message updating again (its summary) is no newer prompt.
    await user("msg_01");
    await status("idle");
    await status("busy");
    expect(state().turn).toBeUndefined();
    // The queued prompt ran after an idle, so it is a prompt the spell ended on: its
    // reply names no turn, and a later prompt's does.
    await reply("msg_04", "msg_03");
    expect(state().turn).toBeUndefined();
    await user("msg_04a");
    await reply("msg_04b", "msg_04a");
    expect(state()).toMatchObject({ state: "running", turn: "msg_04a" });
    // A late reply to an older prompt does not rename it.
    await reply("msg_05", "msg_01");
    expect(state().turn).toBe("msg_04a");
    // A busy after an idle carries no id until a reply names one (a flicker goes loud).
    await status("idle");
    expect(state()).toMatchObject({ state: "input", turn: "msg_04a" });
    await status("busy");
    expect(state().state).toBe("running");
    expect(state().turn).toBeUndefined();
    // A late reply to the ended prompt does not name the new turn.
    await reply("msg_07", "msg_04a");
    expect(state().turn).toBeUndefined();
    await user("msg_08");
    await reply("msg_09", "msg_08");
    expect(state()).toMatchObject({ state: "running", turn: "msg_08" });
    await reply("msg_10", "msg_04a");
    expect(state().turn).toBe("msg_08");
    // Free text is no turn id.
    await reply("msg_06", "two words with PRIVATE text");
    expect(state().turn).toBe("msg_08");
  });
});

test("opencode keeps the turn through a retry and clears a late reply to a prompt that ended unanswered", async () => {
  await withPlugin(async ({ emit, state }) => {
    await emit("session.created", { info: { id: "root" } });
    const user = (id: string) => emit("message.updated", { info: { id, sessionID: "root", role: "user" } });
    const reply = (id: string, parentID: string) =>
      emit("message.updated", { info: { id, sessionID: "root", role: "assistant", parentID } });
    const status = (type: string) => emit("session.status", { sessionID: "root", status: { type } });
    await user("msg_01");
    await status("busy");
    await reply("msg_02", "msg_01");
    // A provider error and its retry are the same turn, and its later replies still name it.
    await emit("session.error", { sessionID: "root" });
    await status("retry");
    expect(state()).toMatchObject({ state: "running", turn: "msg_01" });
    await reply("msg_03", "msg_01");
    expect(state().turn).toBe("msg_01");
    await status("idle");
    await user("msg_05");
    // A prompt that ended unanswered: a late reply to it names no later turn.
    await status("busy");
    await status("idle");
    await status("busy");
    expect(state().turn).toBeUndefined();
    await reply("msg_06", "msg_05");
    expect(state().turn).toBeUndefined();
    await user("msg_07");
    await reply("msg_08", "msg_07");
    expect(state()).toMatchObject({ state: "running", turn: "msg_07" });
  });
});

test("opencode reads an aborted turn as interrupted, never as an error", async () => {
  await withPlugin(async ({ emit, state }) => {
    await emit("session.created", { info: { id: "root" } });
    const status = (type: string) => emit("session.status", { sessionID: "root", status: { type } });
    await status("busy");
    await emit("session.error", { sessionID: "root", error: { name: "MessageAbortedError", data: { message: "private" } } });
    expect(state()).toMatchObject({ state: "idle", detail: "Interrupted" });
    await status("idle");
    await emit("session.idle", { sessionID: "root" });
    expect(state()).toMatchObject({ state: "idle", detail: "Interrupted" });
    await status("busy");
    expect(state()).toMatchObject({ state: "running", detail: "Working" });
    await status("idle");
    expect(state()).toMatchObject({ state: "input", activity: "completed" });
  });
});

test("opencode reads a conversation too long as failed only when no compaction carries the turn on", async () => {
  await withPlugin(async ({ emit, state }) => {
    await emit("session.created", { info: { id: "root" } });
    const status = (type: string) => emit("session.status", { sessionID: "root", status: { type } });
    const reply = (id: string) => emit("message.updated", { info: { id, sessionID: "root", role: "assistant", parentID: "msg_01" } });
    const overflow = () => emit("session.error", { sessionID: "root", error: { name: "ContextOverflowError", data: { message: "private" } } });
    // Compacted: a newer reply follows.
    await status("busy"); await reply("msg_02"); await overflow(); await reply("msg_02");
    expect(state()).toMatchObject({ state: "running", activity: "working" });
    await reply("msg_03"); await status("idle");
    expect(state()).toMatchObject({ state: "input", activity: "completed" });
    // Not compacted: the turn ends on it.
    await status("busy"); await reply("msg_04"); await overflow(); await reply("msg_04"); await status("idle");
    expect(state()).toMatchObject({ state: "input", activity: "error",
      detail: "Agent error · the conversation is too long for the model" });
    await emit("session.idle", { sessionID: "root" });
    expect(state().activity).toBe("error");
    await status("busy"); await status("idle");
    expect(state().activity).toBe("completed");
  });
});

test("opencode says why a turn failed, in words of its own", async () => {
  await withPlugin(async ({ emit, state }) => {
    await emit("session.created", { info: { id: "root" } });
    for (const [name, statusCode, cause] of [["ProviderAuthError", undefined, "login refused, sign in again with /connect"],
      ["APIError", 401, "login refused, sign in again with /connect"], ["APIError", 429, "the provider takes no more requests for now"],
      ["APIError", 503, "the provider had an error of its own"], ["APIError", undefined, "needs attention"],
      ["MessageOutputLengthError", undefined, "the model's reply was too long"], ["UnknownError", undefined, "needs attention"]] as const) {
      await emit("session.status", { sessionID: "root", status: { type: "busy" } });
      expect(state()).not.toHaveProperty("auth_failed");
      await emit("session.error", { sessionID: "root", error: { name, data: { message: "private", statusCode } } });
      await emit("session.status", { sessionID: "root", status: { type: "idle" } });
      expect(state()).toMatchObject({ state: "input", activity: "error", detail: `Agent error · ${cause}` });
      expect("auth_failed" in state()).toBe(cause.startsWith("login"));
    }
  });
});

test("opencode names each end by its last reply's id, and what waits by its own", async () => {
  await withPlugin(async ({ emit, state }) => {
    const made = (kind: string, count: number) => `${kind}_${count.toString(16).padStart(12, "0")}AbCdEfGhIjKl09`;
    const status = (type: string) => emit("session.status", { sessionID: "root", status: { type } });
    const reply = (count: number) => emit("message.updated", { info: { id: made("msg", count), sessionID: "root", role: "assistant", parentID: "msg_01" } });
    await emit("session.created", { info: { id: "root" } });
    const seen = new Set<string>();
    const fresh = () => { const { events } = state() as { events?: string[] }; expect(events).toHaveLength(1);
      expect(seen.has(events![0])).toBe(false); seen.add(events![0]); };
    await status("busy"); await reply(1); await reply(2); await status("idle");
    fresh();
    await status("busy");
    await emit("permission.asked", { id: made("per", 1), sessionID: "root" });
    fresh();
    await emit("permission.replied", { sessionID: "root", requestID: made("per", 1) });
    await emit("question.asked", { id: made("que", 1), sessionID: "root", questions: [] });
    fresh();
    await emit("question.replied", { sessionID: "root", requestID: made("que", 1) });
    expect(state()).not.toHaveProperty("events");
    await reply(3); await status("idle");
    fresh();
    // One that ends before any reply is not the end the late word of an older reply is of.
    await status("busy"); await reply(3); await emit("session.error", { sessionID: "root", error: { name: "UnknownError" } });
    expect(state()).toMatchObject({ activity: "error" });
    expect(state()).not.toHaveProperty("events");
  });
});

test("opencode tells of a session left for another while it worked, until it is done", async () => {
  await withPlugin(async ({ emit, state, history }) => {
    const status = (sessionID: string, type: string) => emit("session.status", { sessionID, status: { type } });
    await emit("session.created", { info: { id: "idle", title: "Never worked" } });
    await emit("session.created", { info: { id: "first", title: "The first" } });
    await status("first", "busy");
    await emit("session.created", { info: { id: "second", title: "The second" } });
    await emit("question.asked", { id: "question", sessionID: "first", questions: [] });
    await emit("question.replied", { sessionID: "first", requestID: "question" });
    await status("first", "idle");
    await emit("session.idle", { sessionID: "first" });
    await emit("session.updated", { info: { id: "first", title: "Renamed" } });
    await emit("session.updated", { info: { id: "idle", title: "Never worked" } });
    const entries: any[] = await history(entries => entries.some(entry => entry.session_id === "first" && entry.activity === "completed"));
    const of = (id: string) => entries.filter(entry => entry.session_id === id).map(entry => entry.activity);
    expect(of("first")).toEqual(["started", "working", "input", "working", "completed"]);
    expect(entries.filter(entry => entry.session_id === "first").slice(2).map(entry => entry.title)).toEqual(Array(3).fill("The first"));
    expect(of("idle")).toEqual(["started"]);
    expect(state()).toMatchObject({ session_id: "second", activity: "started" });
  });
});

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
    expect((await history()).map(entry => entry.activity)).toEqual([
      "started", "working", "input", "approval", "input", "working", "error", "working", "completed",
    ]);
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    await emit("session.idle", { sessionID: "root" });
    expect((await history(entries => entries.length === 11)).slice(-3).map(entry => entry.activity)).toEqual(["completed", "working", "completed"]);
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
    expect(state()).toMatchObject(NONE);
    await history(entries => entries.at(-1)!.activity === "stopped");
    await emit("session.status", { sessionID: "first", status: { type: "busy" } });
    await emit("session.updated", { info: { id: "first" } });
    expect(state()).toMatchObject(NONE);
    await emit("session.created", { info: { id: "third" } });
    expect(state().session_id).toBe("third");
    await hooks.dispose!();
    await emit("session.status", { sessionID: "third", status: { type: "busy" } });
    await emit("session.created", { info: { id: "fourth" } });
    expect(existsSync(file)).toBe(false);
  });
});

test("opencode says why it takes no message before its first prompt, and never over another project's session", async () => {
  await withPlugin(async ({ emit, state, rpc, sibling, dir, file, hooks }) => {
    expect(state()).toMatchObject({ provider: "opencode", pid: process.pid, ...NONE });
    expect(existsSync(join(dir, "vendetta/history"))).toBe(false);
    expect(existsSync(join(dir, "vendetta/interactive"))).toBe(false);
    await emit("session.created", { info: { id: "root" } });
    expect(state()).toMatchObject({ session_id: "root", state: "idle", detail: "Ready for a prompt" });
    expect(await rpc({ op: "inspect" })).toMatchObject({ ok: true, question: null });
    const other = await sibling("/second/project");
    expect(state().session_id).toBe("root");
    await other.dispose!();
    expect(state().session_id).toBe("root");
    await hooks.dispose!();
    expect(existsSync(file)).toBe(false);
  });
});

test("opencode survives missing metadata, hung lookups, and independent state/history failures", async () => {
  await withPlugin(async ({ emit, state, dir, file, lookup, history }) => {
    lookup.get = async () => { throw new Error("metadata unavailable"); };
    await emit("session.status", { sessionID: "unknown", status: { type: "busy" } });
    expect(state()).toMatchObject(NONE);
    await emit("session.created", { info: { id: "root" } });
    lookup.get = async () => Promise.withResolvers<unknown>().promise;
    await Promise.all([
      emit("session.status", { sessionID: "hung", status: { type: "busy" } }),
      emit("session.status", { sessionID: "root", status: { type: "busy" } }),
    ]);
    expect(state().session_id).toBe("root");
    expect(state().state).toBe("running");
    const stateDir = join(dir, "vendetta");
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
    // What could not be written meanwhile is kept until it can.
    rmSync(join(stateDir, "history"));
    await emit("session.status", { sessionID: "root", status: { type: "idle" } });
    expect((await history()).slice(-3).map(entry => entry.activity)).toEqual(["approval", "working", "completed"]);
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
    const turns = async (count: number) => {
      for (let i = 0; i < count; i++) {
        await emit("session.status", { sessionID: "root", status: { type: "busy" } });
        await emit("session.status", { sessionID: "root", status: { type: "idle" } });
      }
    };
    // Each entry asks tmux and git, so a turn's two, as written, fill the
    // history near its bound; the turns after them pass it.
    await turns(1);
    const turn = (await history(entries => entries.length === 3)).slice(-2);
    const [name] = readdirSync(join(dir, "vendetta", "history"));
    writeFileSync(join(dir, "vendetta", "history", name), JSON.stringify(Array.from({ length: 125 }, () => turn).flat()));
    await turns(2);
    await history(entries => entries.length === 254);
    await turns(3);
    const ended = state().updated_ms;
    const entries = await history(entries => entries.at(-1)!.state === "input" && entries.at(-1)!.updated_ms === ended);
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
    expect(JSON.stringify(await history())).not.toContain(secret);
    expect(state().provider).toBe("opencode");
    expect(state().pid).toBe(process.pid);
    const processStat = readFileSync(`/proc/${process.pid}/stat`, "utf8");
    expect(state().process_start).toBe(processStat.slice(processStat.lastIndexOf(")") + 1).trim().split(/\s+/)[19]);
    const boot = readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
    expect((await history()).every(entry => entry.boot === boot && entry.server === `/tmp/test-socket,${process.pid},${entry.process_start},${boot}`
      && entry.pane === "%98" && entry.tmux_session === "$0")).toBe(true);
    expect(statSync(file).mode & 0o777).toBe(0o600);
    const historyDir = join(dir, "vendetta", "history");
    expect(statSync(join(dir, "vendetta")).mode & 0o777).toBe(0o700);
    expect(statSync(historyDir).mode & 0o777).toBe(0o700);
    expect(readdirSync(historyDir).every(name => name.endsWith(".json") && (statSync(join(historyDir, name)).mode & 0o777) === 0o600)).toBe(true);
  });
  // Some 280 records written one after another: seconds on a loaded host.
}, 30_000);

test("opencode journals history without tmux metadata", async () => {
  await withPlugin(async ({ emit, state, dir }) => {
    await emit("session.created", { info: { id: "root" } });
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    expect(state().state).toBe("running");
    const historyDir = join(dir, "vendetta", "history");
    const entries = readdirSync(historyDir).flatMap(name => JSON.parse(readFileSync(join(historyDir, name), "utf8")));
    const boot = readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
    expect(entries.length).toBeGreaterThan(0);
    expect(entries.every(entry => entry.boot === boot && entry.server === "" && entry.pane === ""
      && entry.tmux_session === "" && entry.project !== "")).toBe(true);
  }, false);
});

function nativeQuestion(id = "question", sessionID = "root"): QuestionRequest {
  return { id, sessionID, tool: { messageID: "message", callID: "call" }, questions: [
    { question: "Choose a color", header: "Color", options: [
      { label: "Red", description: "Warm" }, { label: "Blue", description: "Cool" },
    ], multiple: true, custom: true },
    { question: "Choose a shape", header: "Shape", options: [
      { label: "Circle", description: "Round" }, { label: "Square", description: "Angular" },
    ], custom: false },
  ] };
}

test("opencode uses native question reply in source order without persisting question content", async () => {
  await withPlugin(async ({ emit, pending, rpc, native, state, history }) => {
    await emit("session.created", { info: { id: "root" } });
    const question = nativeQuestion();
    pending.set(question.id, question);
    await emit("question.asked", question);
    const inspected = await rpc({ op: "inspect" });
    expect(inspected.ok).toBe(true);
    expect(inspected.question!.id).not.toBe(question.id);
    const answer = { op: "answer" as const, question_id: inspected.question!.id, answers: [
      { id: "0", selected_options: ["Blue", "Red"], custom_input: "Green" },
      { id: "1", selected_options: ["Circle"] },
    ] };
    expect((await rpc(answer)).ok).toBe(true);
    expect(native.calls.filter(call => call.method === "POST")).toEqual([
      { method: "POST", path: "/question/question/reply", body: { answers: [["Red", "Blue", "Green"], ["Circle"]] } },
    ]);
    expect((await rpc(answer)).ok).toBe(false);
    expect(native.calls.filter(call => call.method === "POST")).toHaveLength(1);
    expect(JSON.stringify([state(), await history()])).not.toContain("Choose a color");
  });
});

test("opencode rejects wrong-session and locally completed question nonces", async () => {
  await withPlugin(async ({ emit, pending, rpc, native, state }) => {
    await emit("session.created", { info: { id: "root" } });
    pending.set("child", nativeQuestion("child", "child"));
    expect((await rpc({ op: "inspect" })).question).toBeNull();
    const question = nativeQuestion();
    pending.set(question.id, question);
    await emit("question.asked", question);
    const first = (await rpc({ op: "inspect" })).question!;
    const wrongIdentity = { provider: "opencode", pid: process.pid,
      process_start: state().process_start, session_id: "child" };
    expect((await rpc({ op: "answer", identity: wrongIdentity, question_id: first.id, cancel: true })).ok).toBe(false);
    await emit("question.replied", { sessionID: "root", requestID: question.id, answers: [["Red"], ["Circle"]] });
    expect((await rpc({ op: "answer", question_id: first.id, cancel: true })).ok).toBe(false);
    expect((await rpc({ op: "inspect" })).question).toBeNull();
    pending.delete(question.id);
    pending.set("second", nativeQuestion("second"));
    const second = (await rpc({ op: "inspect" })).question!;
    await emit("session.created", { info: { id: "other-root" } });
    expect((await rpc({ op: "answer", question_id: second.id, cancel: true })).ok).toBe(false);
    await emit("tui.session.select", { sessionID: "root" });
    const resumed = (await rpc({ op: "inspect" })).question!;
    expect(resumed.id).not.toBe(second.id);
    expect(native.calls.some(call => call.method === "POST")).toBe(false);
  });
});

test("opencode re-lists exact native tool identity and never dispatches stale answers", async () => {
  await withPlugin(async ({ emit, pending, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    const question = nativeQuestion();
    pending.set(question.id, question);
    const first = (await rpc({ op: "inspect" })).question!;
    pending.set(question.id, { ...question, tool: { messageID: "different", callID: "call" } });
    expect(await rpc({ op: "answer", question_id: first.id, cancel: true })).toMatchObject({ ok: false, rejected: true });
    const second = (await rpc({ op: "inspect" })).question!;
    pending.delete(question.id);
    expect((await rpc({ op: "answer", question_id: second.id, cancel: true })).ok).toBe(false);
    expect(native.calls.some(call => call.method === "POST")).toBe(false);
  });
});

test("opencode validates native choices, blocks approvals, and uses question reject only", async () => {
  await withPlugin(async ({ emit, pending, rpc, native, state }) => {
    await emit("session.created", { info: { id: "root" } });
    pending.set("question", nativeQuestion());
    const question = (await rpc({ op: "inspect" })).question!;
    const base = { op: "answer" as const, question_id: question.id };
    const invalid = [
      [{ id: "0", selected_options: ["Unknown"] }, { id: "1", selected_options: ["Circle"] }],
      [{ id: "0", selected_options: ["Red", "Red"] }, { id: "1", selected_options: ["Circle"] }],
      [{ id: "0", selected_options: [] }, { id: "1", selected_options: [], custom_input: "Triangle" }],
      [{ id: "0", selected_options: [] }, { id: "1", selected_options: ["Circle", "Square"] }],
      [{ id: "1", selected_options: [] }, { id: "0", selected_options: ["Circle"] }],
      [{ id: "0", selected_options: ["Red"], note: "Unsupported note" }, { id: "1", selected_options: ["Circle"] }],
    ];
    for (const answers of invalid) expect((await rpc({ ...base, answers })).ok).toBe(false);
    await emit("permission.asked", { sessionID: "root", id: "approval" });
    expect(await rpc({ ...base, cancel: true })).toMatchObject({ ok: false, rejected: true });
    expect((await rpc({ op: "inspect" })).question).toBeNull();
    expect(state().state).toBe("approval");
    await emit("permission.replied", { sessionID: "root", requestID: "approval", reply: "once" });
    const fresh = (await rpc({ op: "inspect" })).question!;
    expect((await rpc({ op: "answer", question_id: fresh.id, cancel: true })).ok).toBe(true);
    expect(native.calls.filter(call => call.method === "POST")).toEqual([
      { method: "POST", path: "/question/question/reject", body: undefined },
    ]);
  });
});

test("opencode fails closed on oversized questions and transport failure without blocking local events", async () => {
  await withPlugin(async ({ emit, pending, rpc, native, state }) => {
    await emit("session.created", { info: { id: "root" } });
    const oversized = nativeQuestion();
    oversized.questions[0].options[0].label = "a".repeat(129);
    pending.set(oversized.id, oversized);
    expect((await rpc({ op: "inspect" })).question).toBeNull();
    native.list = async () => { throw new Error("private server failure"); };
    const result = await rpc({ op: "inspect" });
    expect(result.ok).toBe(false);
    expect(JSON.stringify(result)).not.toContain("private server failure");
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    expect(state().state).toBe("running");
    expect(native.calls.some(call => call.method === "POST")).toBe(false);
  });
});

test("opencode sends images and literal captions to the same idle or running native session", async () => {
  await withPlugin(async ({ emit, rpc, native, state }) => {
    await emit("session.created", { info: { id: "root" } });
    const image = { mime_type: "image/png", data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jB1sAAAAASUVORK5CYII=" };
    const second = { mime_type: "image/jpeg", data: "/9j/2Q==" };
    const request = { op: "image" as const, images: [image], text: "/literal caption\nWhat is in this image?" };
    expect(await rpc(request)).toMatchObject({ ok: true, submitted: true });
    // A native busy status is safe even before the observer receives its event.
    native.statuses.root = { type: "busy" };
    request.images.push(second);
    expect(await rpc(request)).toMatchObject({ ok: true, submitted: true });
    await emit("session.status", { sessionID: "root", status: { type: "retry" } });
    native.statuses.root = { type: "retry" };
    expect(await rpc(request)).toMatchObject({ ok: true, submitted: true });
    expect(state()).toMatchObject({ session_id: "root", state: "running" });
    const submission = {
      method: "POST", path: "/session/root/prompt_async", body: { parts: [
        { type: "text", text: request.text },
        { type: "file", mime: image.mime_type, url: `data:${image.mime_type};base64,${image.data}` },
      ] },
    };
    const batch = {
      ...submission, body: { parts: [...submission.body.parts,
        { type: "file", mime: second.mime_type, url: `data:${second.mime_type};base64,${second.data}` },
      ] },
    };
    expect(native.calls.filter(call => call.method === "POST")).toEqual([submission, batch, batch]);
  });
});

test("opencode rejects invalid and legacy image batches before native API dispatch", async () => {
  await withPlugin(async ({ emit, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    const image = { mime_type: "image/png", data: "iVBORw0KGgo=" };
    const bytes = Buffer.alloc(8 * 1024 * 1024);
    Buffer.from(image.data, "base64").copy(bytes);
    const maximum = { ...image, data: bytes.toString("base64") };
    const invalid = [
      { image }, { images: [image], image }, { images: [] },
      { images: Array(11).fill(image) },
      { images: [...Array(9).fill(image), { ...image, data: "not base64" }] },
      { images: [image, { ...image, mime_type: "image/jpeg" }] },
      { images: [image, { ...image, data: "not base64" }] },
      { images: [maximum, maximum, image] },
    ];
    for (const payload of invalid) {
      expect(await rpc({ op: "image", ...payload }))
        .toMatchObject({ ok: false, error: "invalid_request", rejected: true });
    }
    expect(native.calls).toEqual([]);
  });
});

test("opencode submits ten distinct ordered images and literal text in one native prompt", async () => {
  await withPlugin(async ({ emit, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    const images = Array.from({ length: 10 }, (_, index) => ({
      mime_type: "image/png",
      data: Buffer.concat([Buffer.from("iVBORw0KGgo=", "base64"), Buffer.from([index])]).toString("base64"),
    }));
    const text = "/literal caption\nTen photos in their original order.";
    expect(await rpc({ op: "image", images, text })).toMatchObject({ ok: true, submitted: true });
    expect(native.calls.filter(call => call.method === "POST")).toEqual([{
      method: "POST", path: "/session/root/prompt_async",
      body: { parts: [
        { type: "text", text },
        ...images.map(image => ({
          type: "file", mime: image.mime_type, url: `data:${image.mime_type};base64,${image.data}`,
        })),
      ] },
    }]);
  });
});

test("opencode blocks images for native and observed questions and permissions while running", async () => {
  await withPlugin(async ({ emit, pending, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    native.statuses.root = { type: "busy" };
    const request = { op: "image" as const, images: [{ mime_type: "image/png", data: "iVBORw0KGgo=" }] };
    pending.set("question", nativeQuestion());
    expect(await rpc(request)).toMatchObject({ ok: false, error: "busy", rejected: true });
    pending.clear();
    await emit("question.asked", { sessionID: "root", id: "question" });
    expect(await rpc(request)).toMatchObject({ ok: false, error: "busy", rejected: true });
    await emit("question.replied", { sessionID: "root", requestID: "question" });
    await emit("permission.asked", { sessionID: "root", id: "approval" });
    expect(await rpc(request)).toMatchObject({ ok: false, error: "busy", rejected: true });
    expect(native.calls.some(call => call.method === "POST")).toBe(false);
    await emit("permission.replied", { sessionID: "root", requestID: "approval" });
    expect(await rpc(request)).toMatchObject({ ok: true, submitted: true });
  });
});

test.each(["approval", "question", "switch", "turn-end"] as const)(
  "opencode rejects an image when a %s race wins before dispatch", async change => {
    await withPlugin(async ({ emit, rpc, native }) => {
      await emit("session.created", { info: { id: "root" } });
      await emit("session.status", { sessionID: "root", status: { type: "busy" } });
      native.statuses.root = { type: "busy" };
      const entered = Promise.withResolvers<void>();
      const release = Promise.withResolvers<Response>();
      native.list = () => { entered.resolve(); return release.promise; };
      const sending = rpc({ op: "image", images: [{ mime_type: "image/png", data: "iVBORw0KGgo=" }] });
      await entered.promise;
      if (change === "approval") await emit("permission.asked", { sessionID: "root", id: "approval" });
      if (change === "question") await emit("question.asked", { sessionID: "root", id: "question" });
      if (change === "switch") await emit("session.created", { info: { id: "other-root" } });
      if (change === "turn-end") await emit("session.idle", { sessionID: "root" });
      release.resolve(Response.json([]));
      expect(await sending).toMatchObject({ ok: false, rejected: true });
      expect(native.calls.some(call => call.method === "POST")).toBe(false);
    });
  },
);

test("opencode accepts an idle-to-running race without interrupting the native turn", async () => {
  await withPlugin(async ({ emit, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    native.list = async () => {
      await emit("session.status", { sessionID: "root", status: { type: "busy" } });
      return Response.json([]);
    };
    expect(await rpc({ op: "image", images: [{ mime_type: "image/png", data: "iVBORw0KGgo=" }] }))
      .toMatchObject({ ok: true, submitted: true });
    expect(native.calls.filter(call => call.method === "POST").map(call => call.path))
      .toEqual(["/session/root/prompt_async"]);
  });
});

test.each([null, [], { root: null }, { root: {} }, { root: { type: "unknown" } }, { root: { type: ["busy"] } }].map(status => [status]))(
  "opencode rejects malformed native image status %j", async status => {
    await withPlugin(async ({ emit, rpc, native }) => {
      await emit("session.created", { info: { id: "root" } });
      native.status = async () => Response.json(status);
      expect(await rpc({ op: "image", images: [{ mime_type: "image/png", data: "iVBORw0KGgo=" }] }))
        .toMatchObject({ ok: false, error: "unavailable", rejected: true });
      expect(native.calls.some(call => call.method === "POST")).toBe(false);
    });
  },
);

test("opencode rejects unavailable native image status before dispatch", async () => {
  await withPlugin(async ({ emit, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    native.status = async () => { throw new Error("PRIVATE STATUS ERROR"); };
    expect(await rpc({ op: "image", images: [{ mime_type: "image/png", data: "iVBORw0KGgo=" }] }))
      .toMatchObject({ ok: false, error: "unavailable", rejected: true });
    expect(native.calls.some(call => call.method === "POST")).toBe(false);
  });
});

test("opencode revokes in-flight answers when a local reply or root switch wins", async () => {
  await withPlugin(async ({ emit, pending, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    pending.set("question", nativeQuestion());
    const first = (await rpc({ op: "inspect" })).question!;
    const entered = Promise.withResolvers<void>();
    const release = Promise.withResolvers<Response>();
    native.list = () => { entered.resolve(); return release.promise; };
    const answering = rpc({ op: "answer", question_id: first.id, cancel: true });
    await entered.promise;
    await emit("question.replied", { sessionID: "root", requestID: "question", answers: [] });
    release.resolve(Response.json([...pending.values()]));
    expect((await answering).ok).toBe(false);
    native.list = undefined;
    pending.clear();
    pending.set("next", nativeQuestion("next"));
    const next = (await rpc({ op: "inspect" })).question!;
    const enteredAgain = Promise.withResolvers<void>();
    const releaseAgain = Promise.withResolvers<Response>();
    native.list = () => { enteredAgain.resolve(); return releaseAgain.promise; };
    const switching = rpc({ op: "answer", question_id: next.id, cancel: true });
    await enteredAgain.promise;
    await emit("session.created", { info: { id: "other-root" } });
    releaseAgain.resolve(Response.json([...pending.values()]));
    expect((await switching).ok).toBe(false);
    expect(native.calls.some(call => call.method === "POST")).toBe(false);
  });
});

test.each(["answer", "image"] as const)("opencode retains an unknown %s outcome after an accepted POST times out", async op => {
  await withPlugin(async ({ emit, pending, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    pending.set("question", nativeQuestion());
    const question = (await rpc({ op: "inspect" })).question!;
    if (op === "image") pending.clear();
    const accepted = Promise.withResolvers<void>();
    const receipt = Promise.withResolvers<Response>();
    native.mutation = () => { accepted.resolve(); return receipt.promise; };
    const request = op === "answer"
      ? { op, question_id: question.id, cancel: true }
      : { op, images: [{ mime_type: "image/png", data: "iVBORw0KGgo=" },
        { mime_type: "image/jpeg", data: "/9j/2Q==" }], text: "PRIVATE CAPTION" };
    const result = rpc(request);
    await accepted.promise;
    try {
      expect(await rpc(request)).toMatchObject({ ok: false, error: "busy", rejected: true });
      expect(await result).toMatchObject({ ok: false, error: "internal", rejected: false });
      if (op === "image") {
        await emit("session.status", { sessionID: "root", status: { type: "busy" } });
        native.statuses.root = { type: "busy" };
      }
      expect(await rpc(request)).toMatchObject({ ok: false, rejected: true });
      expect(native.calls.filter(call => call.method === "POST")).toHaveLength(1);
      expect(pending.has("question")).toBe(false);
    } finally { receipt.resolve(op === "answer" ? Response.json(true) : new Response(null, { status: 204 })); }
  });
});

test.each(["answer", "image"] as const)("opencode does not classify matching-string SDK %s exceptions as preflight rejection", async op => {
  await withPlugin(async ({ emit, pending, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    pending.set("question", nativeQuestion());
    const question = (await rpc({ op: "inspect" })).question!;
    if (op === "image") pending.clear();
    native.mutation = async () => { throw new Error("stale_question"); };
    const request = op === "answer"
      ? { op, question_id: question.id, cancel: true }
      : { op, images: [{ mime_type: "image/png", data: "iVBORw0KGgo=" },
        { mime_type: "image/jpeg", data: "/9j/2Q==" }] };
    expect(await rpc(request)).toMatchObject({ ok: false, error: "internal", rejected: false });
    if (op === "image") {
      await emit("session.status", { sessionID: "root", status: { type: "busy" } });
      native.statuses.root = { type: "busy" };
    }
    expect(await rpc(request)).toMatchObject({ ok: false, rejected: true });
    expect(native.calls.filter(call => call.method === "POST")).toHaveLength(1);
  });
});

test("opencode preserves authenticated SDK Headers and the selected directory", async () => {
  await withPlugin(async ({ emit, pending, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    pending.set("question", nativeQuestion());
    const question = (await rpc({ op: "inspect" })).question!;
    expect(await rpc({ op: "answer", question_id: question.id, cancel: true })).toMatchObject({ ok: true, submitted: true });
    expect(native.headers.every(headers => headers.get("authorization") === "Basic fixture-credential"
      && headers.get("x-opencode-directory") === "/owned/project")).toBe(true);
  });
});

test("opencode shares one native listener across directory owners and closes only its own registration", async () => {
  await withPlugin(async ({ emit, pending, rpc, native, sibling, hooks, state, dir }) => {
    await emit("session.created", { info: { id: "root" } });
    pending.set("first", nativeQuestion("first"));
    const first = (await rpc({ op: "inspect" })).question!;
    const other = await sibling("/second/project");
    const otherEvent = other.event as unknown as (value: { event: { type: string; properties: object } }) => Promise<void>;
    await otherEvent({ event: { type: "session.created", properties: { info: { id: "second" } } } });
    pending.set("second", nativeQuestion("second", "second"));
    const second = (await rpc({ op: "inspect" })).question!;
    expect(second.id).not.toBe(first.id);
    expect(readdirSync(join(dir, "vendetta", "interactive"))).toHaveLength(1);
    await hooks.dispose!();
    expect(state().session_id).toBe("second");
    expect(await rpc({ op: "answer", question_id: second.id, cancel: true })).toMatchObject({ ok: true, submitted: true });
    expect(native.calls.filter(call => call.method === "POST")).toEqual([
      { method: "POST", path: "/question/second/reject", body: undefined },
    ]);
    expect(native.headers.at(-1)!.get("x-opencode-directory")).toBe("/second/project");
    await other.dispose!();
    expect(readdirSync(join(dir, "vendetta", "interactive"))).toEqual([]);
  });
});

test("opencode missing native acceptance receipt remains unknown, while read failures are pre-dispatch rejection", async () => {
  await withPlugin(async ({ emit, pending, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    pending.set("question", nativeQuestion());
    const question = (await rpc({ op: "inspect" })).question!;
    native.list = async () => { throw new Error("PRIVATE PROVIDER ERROR"); };
    expect(await rpc({ op: "answer", question_id: question.id, cancel: true }))
      .toMatchObject({ ok: false, error: "unavailable", rejected: true });
    expect(native.calls.some(call => call.method === "POST")).toBe(false);
    native.list = undefined;
    native.mutation = async () => Response.json(false);
    expect(await rpc({ op: "answer", question_id: question.id, cancel: true }))
      .toMatchObject({ ok: false, error: "internal", rejected: false });
    expect(native.calls.filter(call => call.method === "POST")).toHaveLength(1);
  });
});

test("opencode changes of owner after native dispatch produce unknown outcomes, not rejection", async () => {
  await withPlugin(async ({ emit, pending, rpc, native }) => {
    await emit("session.created", { info: { id: "root" } });
    pending.set("question", nativeQuestion());
    const question = (await rpc({ op: "inspect" })).question!;
    native.mutation = async () => {
      await emit("session.created", { info: { id: "other-root" } });
      return Response.json(true);
    };
    expect(await rpc({ op: "answer", question_id: question.id, cancel: true }))
      .toMatchObject({ ok: false, error: "internal", rejected: false });
    expect(native.calls.filter(call => call.method === "POST")).toHaveLength(1);
  });
});

test("opencode interrupts only a busy root session with no question or permission, through the native abort", async () => {
  await withPlugin(async ({ emit, rpc, native, pending }) => {
    await emit("session.created", { info: { id: "root" } });
    expect(await rpc({ op: "interrupt" })).toMatchObject({ ok: false, rejected: true, error: "idle" });
    native.statuses.root = { type: "idle" };
    expect(await rpc({ op: "interrupt" })).toMatchObject({ ok: false, rejected: true, error: "idle" });
    native.statuses.root = { type: "busy" };
    await emit("session.status", { sessionID: "root", status: { type: "busy" } });
    await emit("permission.asked", { id: "permission", sessionID: "root" });
    expect(await rpc({ op: "interrupt" })).toMatchObject({ ok: false, rejected: true, error: "busy" });
    await emit("permission.replied", { requestID: "permission", sessionID: "root" });
    pending.set("question", { id: "question", sessionID: "root", questions: [] } as unknown as QuestionRequest);
    expect(await rpc({ op: "interrupt" })).toMatchObject({ ok: false, rejected: true, error: "busy" });
    pending.delete("question");
    expect(native.calls.filter(call => call.method === "POST")).toEqual([]);
    expect(await rpc({ op: "interrupt" })).toMatchObject({ ok: true, submitted: true });
    expect(native.calls.filter(call => call.method === "POST"))
      .toEqual([{ method: "POST", path: "/session/root/abort", body: undefined }]);
    native.mutation = async () => Response.json(false);
    expect(await rpc({ op: "interrupt" })).toMatchObject({ ok: false, rejected: false, error: "internal" });
  });
});

test("opencode adds the owner's workflows to a root session's system prompt, never a subagent's", async () => {
  // A stand-in `vendetta workflow mine --json`, counting its reads.
  const bin = mkdtempSync(join(tmpdir(), "vendetta-opencode-workflows-"));
  writeFileSync(join(bin, "vendetta"), `#!/bin/sh\necho "$*" >> ${join(bin, "reads")}\nprintf '%s\\n' '{"text":"## careful\\nReview first."}'\n`, { mode: 0o755 });
  const path = process.env.PATH;
  process.env.PATH = `${bin}:${path}`;
  try {
    await withPlugin(async ({ hooks, metadata }) => {
      metadata.set("root", { id: "root" });
      metadata.set("child", { id: "child", parentID: "root" });
      const transform = (hooks as Record<string, Function>)["experimental.chat.system.transform"];
      const root = { system: ["Base."] };
      await transform({ sessionID: "root" }, root);
      expect(root.system).toEqual(["Base.", "## careful\nReview first."]);
      await transform({ sessionID: "root" }, root);
      expect(root.system).toHaveLength(2);
      const child = { system: ["Base."] };
      await transform({ sessionID: "child" }, child);
      expect(child.system).toEqual(["Base."]);
      await transform({}, child);
      expect(child.system).toEqual(["Base."]);
      expect(readFileSync(join(bin, "reads"), "utf8")).toBe("workflow mine --json\n");
    });
  } finally {
    process.env.PATH = path;
    rmSync(bin, { recursive: true });
  }
});

test("opencode reads the registered folders from a test's own home when VENDETTA_TEST_HARNESS_HOME names one", async () => {
  await withPlugin(async ({ hooks, dir }) => {
    const home = join(dir, "test-home");
    const folder = join(dir, "state/tools/host/shared");
    mkdirSync(join(home, ".config/opencode/plugins/.vendetta"), { recursive: true });
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(home, ".config/opencode/plugins/.vendetta/tools.json"), JSON.stringify({ dirs: [folder] }));
    const old = process.env.VENDETTA_TEST_HARNESS_HOME;
    const config = process.env.OPENCODE_CONFIG_DIR;
    process.env.VENDETTA_TEST_HARNESS_HOME = home;
    process.env.OPENCODE_CONFIG_DIR = join(dir, "elsewhere");
    try {
      const load = hooks.config as unknown as (config: Record<string, unknown>) => Promise<void>;
      const owners: Record<string, any> = {};
      await load(owners);
      expect(owners.skills.paths).toEqual([join(folder, "skills")]);
    } finally {
      if (old === undefined) delete process.env.VENDETTA_TEST_HARNESS_HOME; else process.env.VENDETTA_TEST_HARNESS_HOME = old;
      if (config === undefined) delete process.env.OPENCODE_CONFIG_DIR; else process.env.OPENCODE_CONFIG_DIR = config;
    }
  });
});

test("opencode reads the registered folders from a test's own home when VENDETTA_TEST_HARNESS_HOME names one", async () => {
  await withPlugin(async ({ hooks, dir }) => {
    const home = join(dir, "test-home");
    const folder = join(dir, "state/tools/host/shared");
    mkdirSync(join(home, ".config/opencode/plugins/.vendetta"), { recursive: true });
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(home, ".config/opencode/plugins/.vendetta/tools.json"), JSON.stringify({ dirs: [folder] }));
    const old = process.env.VENDETTA_TEST_HARNESS_HOME;
    const config = process.env.OPENCODE_CONFIG_DIR;
    process.env.VENDETTA_TEST_HARNESS_HOME = home;
    process.env.OPENCODE_CONFIG_DIR = join(dir, "elsewhere");
    try {
      const load = hooks.config as unknown as (config: Record<string, unknown>) => Promise<void>;
      const owners: Record<string, any> = {};
      await load(owners);
      expect(owners.skills.paths).toEqual([join(folder, "skills")]);
    } finally {
      if (old === undefined) delete process.env.VENDETTA_TEST_HARNESS_HOME; else process.env.VENDETTA_TEST_HARNESS_HOME = old;
      if (config === undefined) delete process.env.OPENCODE_CONFIG_DIR; else process.env.OPENCODE_CONFIG_DIR = config;
    }
  });
});

test("opencode adds each registered folder's skills and gateway entry at load, and never replaces the owner's", async () => {
  await withPlugin(async ({ hooks, dir }) => {
    const config = join(dir, "config");
    const folder = join(dir, "state/tools/host/shared");
    mkdirSync(join(config, "plugins/.vendetta"), { recursive: true });
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(folder, ".mcp.json"), JSON.stringify({ mcpServers: { vendetta: { type: "stdio", command: "/bin/vendetta", args: ["mcp-bridge", "/run/s.sock"] } } }));
    writeFileSync(join(config, "plugins/.vendetta/tools.json"), JSON.stringify({ dirs: [folder, "relative", 3] }));
    const old = process.env.OPENCODE_CONFIG_DIR;
    const testHome = process.env.VENDETTA_TEST_HARNESS_HOME;
    delete process.env.VENDETTA_TEST_HARNESS_HOME;
    process.env.OPENCODE_CONFIG_DIR = config;
    try {
      const load = hooks.config as unknown as (config: Record<string, unknown>) => Promise<void>;
      const owners: Record<string, any> = { skills: { paths: ["/owner/skills"] }, mcp: { brave: { type: "remote", url: "https://b.example/mcp" } } };
      await load(owners);
      expect(owners.skills.paths).toEqual(["/owner/skills", join(folder, "skills")]);
      expect(owners.mcp.brave.url).toBe("https://b.example/mcp");
      expect(owners.mcp.vendetta).toEqual({ type: "local", command: ["/bin/vendetta", "mcp-bridge", "/run/s.sock"], enabled: true });
      // Loading again adds nothing twice, and an owner's own `vendetta` entry stays.
      await load(owners);
      expect(owners.skills.paths).toHaveLength(2);
      const own: Record<string, any> = { mcp: { vendetta: { type: "remote", url: "https://mine.example/mcp" } } };
      await load(own);
      expect(own.mcp.vendetta.url).toBe("https://mine.example/mcp");
      // Nothing registered: the config stands as it is.
      rmSync(join(config, "plugins/.vendetta/tools.json"));
      const untouched: Record<string, any> = { model: "x" };
      await load(untouched);
      expect(untouched).toEqual({ model: "x" });
    } finally {
      if (old === undefined) delete process.env.OPENCODE_CONFIG_DIR; else process.env.OPENCODE_CONFIG_DIR = old;
      if (testHome !== undefined) process.env.VENDETTA_TEST_HARNESS_HOME = testHome;
    }
  });
});
