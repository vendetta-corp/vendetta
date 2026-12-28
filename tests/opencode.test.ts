import { afterEach, expect, test } from "bun:test";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createConnection } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { Subprocess } from "bun";
import plugin from "../plugins/harness-opencode/integrations/opencode";
import terminalPlugin from "../plugins/harness-opencode/integrations/vendetta/tui";
import type { Identity } from "../crates/harness/integrations/interactive";
import type { Message, Session, State } from "./fixtures/opencode_terminal";

type Reply = { ok: boolean; error?: string; question?: any };
type Signal = Identity & { state: string; activity: string; detail: string; question_pending: boolean; updated_ms: number; turn?: string; background?: object[] };
type Call = { method: string; input: any };

const root = resolve(import.meta.dir, "..");
const ends: (() => Promise<void> | void)[] = [];
afterEach(async () => { for (const end of ends.splice(0).reverse()) await end(); });

function folder(name: string): string {
  const dir = mkdtempSync(join(tmpdir(), `vendetta-opencode-${name}-`));
  ends.push(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

/** The records in the state folder `dir`, by file name. */
const records = (dir: string): Record<string, Signal> => Object.fromEntries(
  (existsSync(join(dir, "vendetta")) ? readdirSync(join(dir, "vendetta")) : []).filter(name => name.endsWith(".json"))
    .map(name => [name, JSON.parse(readFileSync(join(dir, "vendetta", name), "utf8"))]));

/** A terminal, a process of its own, whose service has `state`. */
async function terminal(dir: string, state: State, names: string[] = [], env: Record<string, string> = {}) {
  const waiting: (() => void)[] = [];
  const calls: Call[] = [], reads: Call[] = [], early: string[] = [];
  const child: Subprocess = Bun.spawn([process.execPath, "--preload", join(root, "tests/interactive-helper.ts"),
    join(root, "tests/fixtures/opencode_terminal.ts"), JSON.stringify(state), ...names], {
    cwd: dir, stdio: ["ignore", "inherit", "inherit"],
    env: { ...process.env, XDG_STATE_HOME: dir, TMUX: "", TMUX_PANE: "", VENDETTA_TEST_OPENCODE_NAME_MS: "20", ...env },
    ipc: (message: any) => { if (message.call) calls.push({ method: message.call, input: message.input });
      else if (message.read) reads.push({ method: message.read, input: message.input }); else { early.push(...message.early ?? []); waiting.shift()?.(); } },
  });
  ends.push(async () => { child.kill(); await child.exited; });
  await new Promise<void>(done => waiting.push(done));
  /** Sends `message`, taken once this resolves. */
  const send = (message: Message) => new Promise<void>(done => { waiting.push(done); child.send(message); });
  const mine = () => Object.entries(records(dir)).filter(([, record]) => record.pid === child.pid);
  const signal = (): Signal => { const found = mine(); expect(found).toHaveLength(1); return found[0][1]; };
  return {
    pid: child.pid, calls, reads, early, send, signal, files: () => mine().map(([name]) => name),
    show: (next: State) => send({ state: next }),
    stop: async () => { child.send({ stop: true }); expect(await child.exited).toBe(0); },
    /** One request on its private channel, as the worker makes it. */
    ask: (op: string, request: object = {}, as?: Partial<Identity>) => new Promise<Reply>((done, failed) => {
      const { provider, pid, process_start, session_id } = signal();
      const socket = createConnection(join(dir, "vendetta/interactive", `opencode-${pid}-${process_start}.sock`));
      let response = "";
      socket.setTimeout(3000, () => socket.destroy(new Error("RPC timed out")));
      socket.on("connect", () => socket.write(JSON.stringify({ v: 1, op,
        identity: { provider, pid, process_start, session_id, ...as }, ...request }) + "\n"));
      socket.on("data", chunk => {
        response += chunk;
        if (response.includes("\n")) { done(JSON.parse(response)); socket.destroy(); }
      });
      socket.on("error", failed);
      socket.on("end", () => { if (!response.includes("\n")) failed(new Error("Incomplete RPC response")); });
    }),
  };
}

const showing = (sessionID: string, sessions: Record<string, Session>): State => ({ route: { type: "session", sessionID }, sessions });
const user = (id: string) => ({ type: "user", id });
/** An id as the server makes them. */
const made = (kind: string, count: number) => `${kind}_${count.toString(16).padStart(12, "0")}AbCdEfGhIjKl09`;
const idle = (outcome: string, created = 1, error?: string) => ({ type: "idle", id: made("msg", created), outcome, time: { created },
  ...(error ? { error: { type: error, message: "The model refused the SECRET" } } : {}) });
const reply = (extra: object = {}) => ({ type: "assistant", id: "msg_reply", content: [], ...extra });
/** A picture, as a request carries it. */
const data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
/** A question as the `question` tool asks it in 2.6.6. */
const question = (id: string, sessionID: string) => ({ id, sessionID, metadata: { kind: "question" }, fields: [
  { key: "q0", type: "string", title: "Colour", description: "Pick a colour", custom: true,
    options: [{ value: "Red", label: "Red", description: "warm" }, { value: "Blue", label: "Blue", description: "cold" }] },
  { key: "q1", type: "multiselect", title: "Sizes", description: "Pick sizes", custom: false,
    options: [{ value: "S", label: "S" }, { value: "L", label: "L" }] }] });

// OpenCode 1 takes a default export with `id` and `server`; OpenCode 2, `id` and `setup`.
test("OpenCode 2 loads both parts, and OpenCode 1 the one that says it is too old", () => {
  const kinds = (loaded: object) => Object.fromEntries(Object.entries(loaded).map(([key, value]) => [key, typeof value]));
  expect(kinds(plugin)).toEqual({ id: "string", server: "function", setup: "function" });
  expect(kinds(terminalPlugin)).toEqual({ id: "string", setup: "function" });
  expect(terminalPlugin.id).not.toBe(plugin.id);
});

test("OpenCode 1 is told as too old", async () => {
  const dir = folder("old"), kept = process.env.XDG_STATE_HOME;
  ends.push(() => { if (kept === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = kept; });
  process.env.XDG_STATE_HOME = dir;
  expect(await plugin.server()).toEqual({});
  expect(Object.values(records(dir))).toMatchObject([{ provider: "opencode", pid: process.pid, session_id: "",
    state: "unknown", detail: "Needs OpenCode 2: this is OpenCode 1" }]);
});

test("two terminals of one service in one folder keep their own session, state, question, and prompt", async () => {
  const dir = folder("two");
  // The service holds both sessions; each terminal sees both.
  const sessions: Record<string, Session> = {
    ses_a: { running: true, messages: [user("msg_a")] },
    ses_b: { forms: [question("frm_b", "ses_b")] },
  };
  const a = await terminal(dir, showing("ses_a", sessions));
  const b = await terminal(dir, showing("ses_b", sessions));
  expect(Object.keys(records(dir)).sort()).toEqual([`${a.pid}-ses_a.json`, `${b.pid}-ses_b.json`].sort());
  expect(a.signal()).toMatchObject({ provider: "opencode", pid: a.pid, session_id: "ses_a", state: "running" });
  expect(a.signal()).not.toHaveProperty("question_pending");
  expect(b.signal()).toMatchObject({ provider: "opencode", pid: b.pid, session_id: "ses_b", state: "input", question_pending: true });

  expect((await a.ask("inspect")).question).toBeNull();
  const asked = (await b.ask("inspect")).question;
  expect(asked.questions.map((each: any) => each.question)).toEqual(["Pick a colour", "Pick sizes"]);
  const answers = [{ id: "q0", selected_options: ["Blue"] }, { id: "q1", selected_options: ["S", "L"] }];
  expect(await a.ask("answer", { question_id: asked.id, answers })).toMatchObject({ ok: false, error: "stale_question" });
  expect(await a.ask("text", { text: "for b" }, { session_id: "ses_b" })).toMatchObject({ ok: false, error: "stale_identity" });
  expect(await a.ask("interrupt", {}, { session_id: "ses_b" })).toMatchObject({ ok: false, error: "stale_identity" });
  expect(a.calls).toEqual([]);

  expect(await a.ask("text", { text: "for a" })).toMatchObject({ ok: true });
  expect(a.calls).toMatchObject([{ method: "prompt", input: { sessionID: "ses_a", text: "for a", files: [] } }]);
  expect(await b.ask("answer", { question_id: asked.id, answers })).toMatchObject({ ok: true });
  expect(b.calls).toEqual([{ method: "form.reply",
    input: { sessionID: "ses_b", formID: "frm_b", answer: { q0: "Blue", q1: ["S", "L"] } } }]);
  expect(b.signal()).not.toHaveProperty("question_pending");

  // One that ends takes only its own record along.
  await a.stop();
  expect(Object.keys(records(dir))).toEqual([`${b.pid}-ses_b.json`]);
  expect(await b.ask("text", { text: "still here" })).toMatchObject({ ok: true });
});

test("a terminal names no session until one is certain, and a switch leaves the last one behind", async () => {
  const dir = folder("switch");
  const held = { ses_a: { running: true }, ses_child: { parentID: "ses_a", running: true }, ses_lost: { parentID: "ses_gone" } };
  const at = await terminal(dir, { route: { type: "home" }, sessions: held });
  const none = { session_id: "", state: "idle", detail: "Ready for a prompt" };
  expect(at.signal()).toMatchObject(none);
  // Not loaded yet, or a subagent whose root is unknown: no session, and no message is taken for one.
  for (const unknown of ["ses_new", "ses_lost"]) {
    await at.show(showing(unknown, held));
    expect(at.signal()).toMatchObject({ session_id: "", state: "unknown", detail: "Which conversation it shows is not known yet" });
    expect(await at.ask("text", { text: "early" })).toMatchObject({ ok: false, rejected: true, error: "stale_identity" });
  }
  // A subagent's page is its root's.
  await at.show(showing("ses_child", held));
  expect(at.signal()).toMatchObject({ session_id: "ses_a", state: "running" });
  // A plugin's page covers the session it was opened from.
  await at.show({ route: { type: "plugin" }, sessions: held });
  expect(at.signal()).toMatchObject({ session_id: "ses_a", state: "running" });
  const before = at.signal();
  await at.show(showing("ses_b", { ...held, ses_b: { forms: [question("frm_b", "ses_b")] } }));
  expect(at.files()).toEqual([`${at.pid}-ses_b.json`]);
  expect(await at.ask("text", { text: "late" }, { session_id: before.session_id })).toMatchObject({ ok: false, error: "stale_identity" });
  // Its question goes with it.
  const asked = (await at.ask("inspect")).question;
  await at.show(showing("ses_a", { ses_a: {}, ses_b: { forms: [question("frm_b", "ses_b")] } }));
  expect(await at.ask("answer", { question_id: asked.id, cancel: true })).toMatchObject({ ok: false, error: "stale_question" });
  // `/new`.
  await at.show({ route: { type: "home" }, sessions: held });
  expect(at.signal()).toMatchObject(none);
  expect(at.files()).toHaveLength(1);
  expect(at.calls).toEqual([]);
});

test("a terminal started for a session records nothing until it is loaded", async () => {
  const dir = folder("loading");
  const at = await terminal(dir, showing("ses_a", {}));
  expect(records(dir)).toEqual({});
  await at.show(showing("ses_a", { ses_a: {} }));
  expect(at.signal()).toMatchObject({ session_id: "ses_a" });
});

test("a turn reads running, complete, failed, or interrupted, named by the prompt it answers", async () => {
  const at = await terminal(folder("turn"), showing("ses_a", { ses_a: { messages: [user("msg_old"), reply(), idle("failed")] } }));
  // Ended before this terminal was started.
  expect(at.signal()).toMatchObject({ activity: "started", detail: "Ready for a prompt" });
  const tool = { type: "tool", state: { status: "running" } };
  const show = async (session: Session) => { await at.show(showing("ses_a", { ses_a: session })); return at.signal(); };
  expect(await show({ running: true, messages: [user("msg_1"), reply({ content: [tool] })] }))
    .toMatchObject({ state: "running", activity: "working", detail: "Tool running", turn: "msg_1" });
  expect(await show({ running: true, messages: [user("msg_1"), reply({ retry: {} })] }))
    .toMatchObject({ detail: "Retrying provider request", turn: "msg_1" });
  // A prompt with no reply yet is not the last one's turn.
  expect(await show({ running: true, messages: [user("msg_1"), reply(), user("msg_2")] })).not.toHaveProperty("turn");
  const complete = { state: "input", activity: "completed", detail: "Turn complete · ready for you" };
  const failed = { state: "input", activity: "error", detail: "Agent error · needs attention" };
  // The session's own outcome is the turn's before it, until the terminal has asked for it again.
  expect(await show({ outcome: "failed", messages: [user("msg_1"), reply(), idle("succeeded")] }))
    .toMatchObject({ ...complete, turn: "msg_1" });
  expect(await show({ outcome: "succeeded", messages: [user("msg_1"), reply(), idle("failed")] })).toMatchObject(failed);
  // A model that refuses its first request leaves no reply.
  expect(await show({ messages: [user("msg_1"), reply(), idle("succeeded"), user("msg_2"), idle("failed")] })).toMatchObject(failed);
  const interrupted = { state: "idle", activity: "started", detail: "Interrupted" };
  expect(await show({ outcome: "failed", messages: [user("msg_1"), reply(), idle("interrupted")] })).toMatchObject(interrupted);
  // Its server shut down, and leaves no word of the turn's end.
  expect(await show({ outcome: "succeeded", messages: [user("msg_0"), idle("succeeded"), user("msg_1"), reply()] })).toMatchObject(interrupted);
});

test("a failed turn says why, in words of its own, and one its login failed is marked", async () => {
  const dir = folder("causes");
  const at = await terminal(dir, showing("ses_a", { ses_a: {} }));
  const turn = [user("msg_1"), reply()];
  for (const [index, [type, cause, refused]] of ([["provider.auth", "login refused, sign in again with /connect", true],
    ["provider.quota", "the model's account is out of credit"], ["compaction.failed", "the conversation could not be shortened to fit the model"],
    ["provider.unknown", "needs attention"], ["toString", "needs attention"]] as const).entries()) {
    await at.show(showing("ses_a", { ses_a: { running: true, messages: turn } }));
    await at.show(showing("ses_a", { ses_a: { messages: [...turn, idle("failed", index + 1, type)] } }));
    const signal: any = at.signal();
    expect(signal).toMatchObject({ activity: "error", detail: `Agent error · ${cause}` });
    expect(signal.auth_failed).toEqual(refused ? { login_renewed: false } : undefined);
  }
  await at.show(showing("ses_a", { ses_a: { running: true, messages: turn } }));
  expect(at.signal()).not.toHaveProperty("auth_failed");
  expect(JSON.stringify(records(dir))).not.toContain("SECRET");
});

test("a prompt whose turn has not begun leaves how the last one ended", async () => {
  const at = await terminal(folder("waiting"), showing("ses_a", { ses_a: {} }));
  const show = async (session: Session) => { await at.show(showing("ses_a", { ses_a: session })); return at.signal(); };
  for (const [outcome, detail] of [["succeeded", "Turn complete · ready for you"], ["failed", "Agent error · needs attention"], ["interrupted", "Interrupted"]]) {
    const turn = [user("msg_1"), reply()];
    await show({ running: true, messages: turn });
    const ended = await show({ messages: [...turn, idle(outcome)] });
    expect(ended).toMatchObject({ detail, turn: "msg_1" });
    const next = [...turn, idle(outcome), user("msg_2")];
    // The very record: the turn it names and when it ended too.
    expect(await show({ messages: next })).toEqual(ended);
    expect(await show({ messages: [...next, user("msg_3")] })).toEqual(ended);
    expect(await show({ running: true, messages: next })).toMatchObject({ activity: "working", detail: "Working" });
    // Its server shut down before a reply.
    expect(await show({ messages: next })).toMatchObject({ activity: "started", detail: "Interrupted" });
  }
});

test("a first turn over before its session shows still reads complete", async () => {
  const at = await terminal(folder("quick"), { route: { type: "home" }, sessions: {} });
  await at.send({ started: "ses_quick" });
  await at.show(showing("ses_quick", { ses_quick: { messages: [user("msg_1"), reply(), idle("succeeded")] } }));
  expect(at.signal()).toMatchObject({ session_id: "ses_quick", activity: "completed" });
});

test("a turn that ended keeps the time it did while what it left in the background runs", async () => {
  const session = (running: boolean, jobs: State["jobs"]): State => ({ ...showing("ses_a", {
    ses_a: { running, messages: [user("msg_1"), reply(), ...(running ? [] : [idle("succeeded")])] },
    ses_child: { parentID: "ses_a" }, ses_b: {} }), jobs });
  const at = await terminal(folder("background"), session(true, []));
  const shell = { id: "job_1", sessionID: "ses_a", kind: "shell", shellID: "sh_1" };
  await at.show(session(false, [shell, { id: "job_2", sessionID: "ses_child", kind: "subagent" },
    { id: "job_3", sessionID: "ses_a", kind: "image" }, { ...shell, id: "job_4", persistent: true },
    { ...shell, id: "job_5", sessionID: "ses_b" }]));
  const ended = at.signal();
  expect(ended).toMatchObject({ state: "input", activity: "completed", background: [{ id: "job_1", kind: "shell" },
    { id: "job_2", kind: "subagent" }, { id: "job_3", kind: "task" }, { id: "job_4", kind: "shell", serving: true }] });
  // A later time than the turn's end, so keeping that shows.
  while (Date.now() <= ended.updated_ms + 1) await new Promise(setImmediate);
  await at.show(session(false, [shell]));
  expect(at.signal()).toEqual({ ...ended, background: [{ id: "job_1", kind: "shell" }] });
  await at.show(session(false, []));
  const { background, ...left } = ended;
  expect(at.signal()).toEqual(left);
});

test("a subagent that works on after the turn is background work, once, and none while the turn runs", async () => {
  const show = (running: boolean, child: boolean, jobs: State["jobs"]): State => ({ ...showing("ses_a", {
    ses_a: { running, messages: [user("msg_1"), reply(), ...(running ? [] : [idle("succeeded")])] },
    ses_child: { parentID: "ses_a", running: child }, ses_b: { running: true } }), jobs });
  const at = await terminal(folder("woken"), show(true, true, []));
  expect(at.signal()).not.toHaveProperty("background");
  const job = { id: "job_1", sessionID: "ses_a", kind: "subagent", childSessionID: "ses_child" };
  await at.show(show(false, true, [job]));
  expect(at.signal().background).toEqual([{ id: "job_1", kind: "subagent" }]);
  await at.show(show(false, true, []));
  expect(at.signal().background).toEqual([{ id: "ses_child", kind: "subagent" }]);
  await at.show(show(false, false, []));
  expect(at.signal()).not.toHaveProperty("background");
});

test("what a subagent runs keeps its turn working before the terminal has loaded that subagent", async () => {
  const turn = [user("msg_1"), reply()];
  const ended = { messages: [...turn, idle("succeeded")] };
  // The terminal lists its job as a session's of its own.
  const job = { id: "job_1", sessionID: "ses_grandchild", kind: "shell" };
  const at = await terminal(folder("unloaded"), { ...showing("ses_a", { ses_a: { running: true, messages: turn } }), jobs: [job] });
  for (const [sessionID, parentID] of [["ses_other", "ses_b"], ["ses_new"], ["ses_child", "ses_a"], ["ses_grandchild", "ses_child"]])
    await at.send({ created: { sessionID, parentID } });
  await at.show({ ...showing("ses_a", { ses_a: ended, ses_other: { running: true } }), jobs: [job, { ...job, id: "job_2", sessionID: "ses_other" }] });
  expect(at.signal().background).toEqual([{ id: "job_1", kind: "shell" }]);
  await at.show({ ...showing("ses_a", { ses_a: ended, ses_grandchild: { running: true } }), jobs: [] });
  expect(at.signal().background).toEqual([{ id: "ses_grandchild", kind: "subagent" }]);
  await at.show(showing("ses_a", { ses_a: ended }));
  expect(at.signal()).not.toHaveProperty("background");
});

test("a background command is told of with its process, except on a paired machine, where that is none here", async () => {
  const at = await terminal(folder("paired"), { ...showing("ses_a", { ses_a: { messages: [user("msg_1"), reply(), idle("succeeded")] } }),
    jobs: [1, 2].map(id => ({ id: `job_${id}`, sessionID: "ses_a", kind: "shell", shellID: `sh_${id}` })),
    shells: [{ id: "sh_1", status: "running", pid: 71, file: "builder:/tmp/sh_1.out", metadata: {} },
      { id: "sh_2", status: "running", pid: 72, file: "/tmp/sh_2.out", metadata: {} }] });
  expect(at.signal().background).toEqual([{ id: "job_1", kind: "shell" }, { id: "job_2", kind: "shell", commands: [72] }]);
});

test("a permission, a subagent's too, is shown and never answered or typed past", async () => {
  const dir = folder("permission");
  const at = await terminal(dir, showing("ses_a", {
    ses_a: { running: true, forms: [question("frm_a", "ses_a")] },
    ses_child: { parentID: "ses_a", running: true, permissions: [{ id: "per_1", action: "bash", resources: ["rm -rf SECRET"] }] },
  }));
  expect(at.signal()).toMatchObject({ state: "approval", activity: "approval" });
  expect((await at.ask("inspect")).question).toBeNull();
  for (const request of [["text", { text: "PROMPT" }], ["interrupt", {}]] as const)
    expect(await at.ask(...request)).toMatchObject({ ok: false, error: "busy" });
  expect(await at.ask("answer", { question_id: "0".repeat(32), cancel: true })).toMatchObject({ ok: false, error: "stale_question" });
  expect(at.calls).toEqual([]);
  const kept = JSON.stringify(records(dir));
  for (const secret of ["SECRET", "Pick a colour", "PROMPT"]) expect(kept).not.toContain(secret);
});

test("a question is cancelled, refused once it changed, and left to the terminal when it cannot be shown whole", async () => {
  const form = question("frm_a", "ses_child");
  const waiting = (forms: any[]) => showing("ses_a", { ses_a: { running: true }, ses_child: { parentID: "ses_a", forms } });
  const at = await terminal(folder("question"), waiting([form]));
  let asked = (await at.ask("inspect")).question;
  await at.show(waiting([{ ...form, fields: form.fields.slice(0, 1) }]));
  expect(await at.ask("answer", { question_id: asked.id, cancel: true })).toMatchObject({ ok: false, error: "stale_question" });
  asked = (await at.ask("inspect")).question;
  expect(asked.questions).toHaveLength(1);
  expect(await at.ask("answer", { question_id: asked.id, cancel: true })).toMatchObject({ ok: true });
  expect(at.calls).toEqual([{ method: "form.cancel", input: { sessionID: "ses_child", formID: "frm_a" } }]);
  for (const other of [{ ...form, metadata: { kind: "login" } },
    { ...form, fields: [...form.fields, { key: "secret", type: "number", title: "Code" }] }]) {
    await at.show(waiting([other]));
    expect(at.signal()).toMatchObject({ state: "input" });
    expect((await at.ask("inspect")).question).toBeNull();
    expect(await at.ask("text", { text: "x" })).toMatchObject({ ok: false, error: "busy" });
  }
});

test("a stopped terminal ends what its session runs, whatever that waits on, and never another's", async () => {
  const at = await terminal(folder("end"), { ...showing("ses_a", {
    ses_a: { running: true, permissions: [{}] },
    ses_child: { parentID: "ses_a", running: true, forms: [question("frm_c", "ses_child")] },
    ses_done: { parentID: "ses_a" },
    ses_b: { running: true },
  }), jobs: [{ id: "job_1", sessionID: "ses_child" }], shells: [
    { id: "sh_mine", status: "running", metadata: { sessionID: "ses_a" } }, { id: "sh_over", status: "exited", metadata: { sessionID: "ses_a" } },
    { id: "sh_theirs", status: "running", metadata: { sessionID: "ses_b" } }, { id: "sh_none", status: "running", metadata: {} }] });
  expect(await at.ask("end", {}, { session_id: "ses_b" })).toMatchObject({ ok: false, error: "stale_identity" });
  expect(at.calls).toEqual([]);
  expect(await at.ask("end")).toMatchObject({ ok: true });
  const stop = (sessionID: string) => ({ method: "interrupt", input: { sessionID } });
  // Its own first, so it starts nothing more, and last, so nothing that ended wakes it.
  expect(at.calls).toEqual([stop("ses_a"), stop("ses_child"),
    { method: "job.cancel", input: { id: "job_1", quiet: true } },
    { method: "shell.remove", input: { id: "sh_mine", location: { directory: "/w/app" } } }, stop("ses_a")]);
  expect(at.reads.find(read => read.method === "job.list")!.input).toEqual({ sessionID: "ses_a", descendants: true, status: "running" });

  const without = await terminal(folder("end-without"), { ...showing("ses_a", { ses_a: { running: true } }),
    shells: [{ id: "sh_mine", status: "running", metadata: { sessionID: "ses_a" } }] });
  expect(await without.ask("end")).toMatchObject({ ok: true });
  expect(without.calls.map(each => each.method)).toEqual(["interrupt", "shell.remove", "interrupt"]);
});

test("a message to a terminal that shows no session starts one there, which it shows, and only one", async () => {
  const at = await terminal(folder("first"), { route: { type: "home" }, sessions: { ses_a: { running: true } } });
  expect(await at.ask("inspect")).toMatchObject({ ok: true, question: null });
  expect(await at.ask("interrupt")).toMatchObject({ ok: false, error: "idle" });
  const [one, two] = await Promise.all([at.ask("text", { text: "first" }), at.ask("text", { text: "second" })]);
  expect(one).toMatchObject({ ok: true });
  expect(two).toMatchObject({ ok: false, rejected: true });
  expect(at.calls).toEqual([
    { method: "create", input: { location: { directory: "/w/app" } } },
    { method: "navigate", input: { type: "session", sessionID: "ses_new" } },
    { method: "command", input: { sessionID: "ses_new", name: "vendetta.none", text: "" } },
    { method: "switchModel", input: { sessionID: "ses_new", model: { providerID: "p", id: "m", variant: "high" } } },
    { method: "prompt", input: { id: expect.any(String), sessionID: "ses_new", text: "first", files: [] } }]);
  expect(at.signal()).toMatchObject({ session_id: "ses_new" });
  // One the service cannot create was never sent, so it may be sent again.
  const refused = await terminal(folder("refused"), { route: { type: "home" }, sessions: {} });
  await refused.send({ fail: "create" });
  expect(await refused.ask("text", { text: "first" })).toMatchObject({ ok: false, rejected: true, error: "unavailable" });
  expect(refused.signal()).toMatchObject({ session_id: "", state: "idle" });
  refused.calls.length = 0;
  // Stopped, it has nothing to end.
  expect(await refused.ask("end")).toMatchObject({ ok: true });
  expect(refused.calls).toEqual([]);
});

test("a first message waits for the service to load, and goes to the model chosen there", async () => {
  const home = { route: { type: "home" }, sessions: {}, model: ["hosted", "free"], later: ["mine", "m"] };
  const at = await terminal(folder("cold"), home, [], { VENDETTA_TEST_OPENCODE_ANSWER_MS: "150" });
  await at.send({ hold: "command" });
  // Whether it arrives is not known when its request is answered, so it is not sent again meanwhile.
  expect(await at.ask("text", { text: "first" })).toMatchObject({ ok: false, error: "internal", rejected: false });
  await at.send({});
  expect(at.signal()).toMatchObject({ session_id: "ses_new", state: "running", detail: "OpenCode is still loading" });
  expect(await at.ask("text", { text: "second" })).toMatchObject({ ok: false, rejected: true, error: "busy" });
  expect(at.calls.map(({ method }) => method)).toEqual(["create", "navigate", "command"]);
  await at.send({ hold: "" });
  expect(at.calls.slice(3)).toEqual([
    { method: "switchModel", input: { sessionID: "ses_new", model: { providerID: "mine", id: "m" } } },
    { method: "prompt", input: { id: expect.any(String), sessionID: "ses_new", text: "first", files: [] } }]);
  await at.send({});
  expect(at.signal()).toMatchObject({ session_id: "ses_new", state: "idle" });
  // One the service picks by itself is not switched to.
  const own = await terminal(folder("own-model"), { ...home, own: ["mine", "m"] });
  expect(await own.ask("text", { text: "first" })).toMatchObject({ ok: true });
  expect(own.calls.map(({ method }) => method)).toEqual(["create", "navigate", "command", "prompt"]);
});

test("a message never takes the start screen away from text its owner has not sent", async () => {
  const home = { route: { type: "home" }, sessions: {} };
  const refused = { ok: false, rejected: true, error: "terminal_draft" };
  const at = await terminal(folder("draft"), { ...home, draft: true });
  for (const [op, request] of [["text", { text: "first" }], ["image", { text: "look", images: [{ mime_type: "image/png", data }] }]] as const)
    expect(await at.ask(op, request)).toMatchObject(refused);
  expect(at.calls).toEqual([]);
  // Begun while the session was created: nothing is left of that.
  await at.show({ ...home, typed: true });
  expect(await at.ask("text", { text: "first" })).toMatchObject(refused);
  expect(at.calls.map(({ method }) => method)).toEqual(["create", "remove"]);
  expect(at.calls[1].input).toEqual({ sessionID: "ses_new" });
  expect(at.signal()).toMatchObject({ session_id: "", state: "idle" });
  // In a session it stays where it is.
  at.calls.length = 0;
  await at.show({ ...showing("ses_a", { ses_a: {} }), draft: true });
  expect(await at.ask("text", { text: "next" })).toMatchObject({ ok: true });
  expect(at.calls.map(({ method }) => method)).toEqual(["prompt"]);
});

test("one request finds the questions of a session with many subagents", async () => {
  const children = Object.fromEntries(Array.from({ length: 40 }, (_, index) => [`ses_${index}`, { parentID: "ses_a" }]));
  const at = await terminal(folder("many"), showing("ses_a", { ses_a: {}, ...children,
    ses_39: { parentID: "ses_a", forms: [question("frm_child", "ses_39")] }, ses_b: { forms: [question("frm_b", "ses_b")] } }));
  expect((await at.ask("inspect")).question).toMatchObject({ questions: [{}, {}] });
  expect(at.reads).toEqual([{ method: "form.list", input: { location: { directory: "/w/app" } } }]);
});

test("images go with their prompt, an interrupt only to a running turn, and a lost answer is no refusal", async () => {
  const at = await terminal(folder("input"), showing("ses_a", { ses_a: {} }));
  expect(await at.ask("image", { text: "look", images: [{ mime_type: "image/png", data }] })).toMatchObject({ ok: true });
  expect(at.calls.splice(0)).toEqual([{ method: "prompt",
    input: { id: expect.stringMatching(/^msg_[0-9a-f]{26}$/), sessionID: "ses_a", text: "look", files: [{ uri: `data:image/png;base64,${data}` }] } }]);
  expect(await at.ask("interrupt")).toMatchObject({ ok: false, error: "idle" });
  await at.show(showing("ses_a", { ses_a: { running: true } }));
  expect(await at.ask("interrupt")).toMatchObject({ ok: true });
  expect(at.calls.splice(0)).toEqual([{ method: "interrupt", input: { sessionID: "ses_a", resume: true } }]);
  await at.send({ fail: "prompt" });
  expect(await at.ask("text", { text: "maybe" })).toMatchObject({ ok: false, error: "internal", rejected: false });
  // Asked again under one id, which OpenCode takes once.
  expect(at.calls.map(({ method }) => method)).toEqual(["prompt", "prompt", "prompt"]);
  expect(new Set(at.calls.map(({ input }) => input.id)).size).toBe(1);
});

test("a terminal is told of only once it takes messages", async () => {
  const at = await terminal(folder("early"), showing("ses_a", { ses_a: {} }));
  expect(at.early).toEqual([]);
  expect(at.signal()).toMatchObject({ session_id: "ses_a", state: "idle" });
});

test("a terminal whose process cannot be named at first is told of once it can", async () => {
  const dir = folder("unnamed"), names = join(dir, "names");
  writeFileSync(names, `#!/bin/sh\n[ -e "${dir}/ready" ] || { echo >> "${dir}/asked"; exit 1; }\nprintf '{"boot":"b","starts":{"%s":"7"}}' "$1"\n`);
  chmodSync(names, 0o755);
  const at = await terminal(dir, showing("ses_a", { ses_a: {} }), [names]);
  expect(records(dir)).toEqual({});
  await at.show(showing("ses_a", { ses_a: { running: true } }));
  writeFileSync(join(dir, "ready"), "");
  for (const end = Date.now() + 5000; !Object.keys(records(dir)).length && Date.now() < end;) await Bun.sleep(5);
  expect(at.signal()).toMatchObject({ session_id: "ses_a", state: "running", process_start: "7" });
  // What it shows is followed from then on, and it takes messages.
  await at.show(showing("ses_b", { ses_b: {} }));
  expect(at.signal()).toMatchObject({ session_id: "ses_b" });
  expect(await at.ask("text", { text: "hello" })).toMatchObject({ ok: true });
});

test("a state folder that cannot be written leaves the terminal running", async () => {
  const dir = folder("unwritable");
  writeFileSync(join(dir, "vendetta"), "");
  const at = await terminal(dir, showing("ses_a", { ses_a: { running: true } }));
  await at.show(showing("ses_b", { ses_b: {} }));
  await at.stop();
});

test("a status that cannot be written leaves no session behind that the terminal has left", async () => {
  const dir = folder("full");
  const at = await terminal(dir, showing("ses_a", { ses_a: { running: true } }));
  // As on a full disk: the next record cannot take its place.
  mkdirSync(join(dir, "vendetta", `${at.pid}-ses_b.json`));
  await at.show(showing("ses_b", { ses_b: {} }));
  expect(existsSync(join(dir, "vendetta", `${at.pid}-ses_a.json`))).toBe(false);
  rmSync(join(dir, "vendetta", `${at.pid}-ses_b.json`), { recursive: true });
  await at.show(showing("ses_b", { ses_b: {} }));
  expect(at.signal()).toMatchObject({ session_id: "ses_b" });
});

/** The plugin in OpenCode's service, over the parts of its context it uses. */
async function service(dir: string, sessions: Record<string, { parentID?: string }>, owners: { skill?: any; server?: any } = {}) {
  const kept = { XDG_CONFIG_HOME: process.env.XDG_CONFIG_HOME, OPENCODE_CONFIG_DIR: process.env.OPENCODE_CONFIG_DIR,
    VENDETTA_TEST_HARNESS_HOME: process.env.VENDETTA_TEST_HARNESS_HOME, PATH: process.env.PATH };
  delete process.env.VENDETTA_TEST_HARNESS_HOME;
  process.env.OPENCODE_CONFIG_DIR = join(dir, "config");
  process.env.PATH = `${dir}:${process.env.PATH}`;
  ends.push(() => { for (const [key, value] of Object.entries(kept)) if (value === undefined) delete process.env[key]; else process.env[key] = value; });
  mkdirSync(join(dir, "config/plugins/.vendetta"), { recursive: true });
  const hooks: Record<string, (event: any) => Promise<void>> = {};
  const reloads: string[] = [];
  /** Those whose reload never ends. */
  const slow: Record<string, boolean> = {};
  const keeps = (name: string, first: Record<string, any>) => {
    let edit = (_: any) => {};
    let held: Record<string, any> = {};
    const run = () => { held = { ...first }; edit({ get: (id: string) => held[id],
      add: (skill: any) => { held[skill.id] = skill; }, set: (id: string, value: any) => { held[id] = value; } }); };
    return { held: () => held, domain: { transform: async (next: typeof edit) => { edit = next; run(); },
      reload: async () => { reloads.push(name); run(); if (slow[name]) await new Promise(() => {}); } } };
  };
  const skill = keeps("skill", owners.skill ? { [owners.skill.id]: owners.skill } : {});
  const mcp = keeps("mcp", owners.server ? { vendetta: owners.server } : {});
  await plugin.setup({ skill: skill.domain, mcp: mcp.domain, session: {
    get: async ({ sessionID }: { sessionID: string }) => sessions[sessionID],
    hook: (name: string, run: (event: any) => Promise<void>) => { hooks[name] = run; } } });
  return { hooks, reloads, slow, skills: skill.held, servers: mcp.held };
}

test("the service adds an agent's own workflows to its root session, never a subagent's or another's", async () => {
  const dir = folder("workflows");
  writeFileSync(join(dir, "vendetta"),
    `#!/bin/sh\necho "$* $OPENCODE_SESSION_ID" >> ${join(dir, "reads")}\nprintf '{"text":"for %s"}\\n' "$OPENCODE_SESSION_ID"\n`);
  chmodSync(join(dir, "vendetta"), 0o755);
  const { hooks } = await service(dir, { ses_a: {}, ses_b: {}, ses_child: { parentID: "ses_a" } });
  const system = async (sessionID: string) => {
    const event = { sessionID, system: [{ type: "text", text: "Base." }] };
    await hooks.context(event);
    return event.system.map(part => part.text);
  };
  expect(await system("ses_a")).toEqual(["Base.", "for ses_a"]);
  expect(await system("ses_b")).toEqual(["Base.", "for ses_b"]);
  expect(await system("ses_a")).toEqual(["Base.", "for ses_a"]);
  expect(await system("ses_child")).toEqual(["Base."]);
  expect(await system("ses_unknown")).toEqual(["Base."]);
  expect(readFileSync(join(dir, "reads"), "utf8")).toBe("workflow mine --json ses_a\nworkflow mine --json ses_b\n");
});

test("the service adds the registered skills and gateway, reads a change before the next prompt, and keeps the owner's own", async () => {
  const dir = folder("tools");
  const shared = join(dir, "shared");
  const skill = (id: string, text: string) => {
    mkdirSync(join(shared, "skills", id), { recursive: true });
    writeFileSync(join(shared, "skills", id, "SKILL.md"), text);
  };
  const register = () => writeFileSync(join(dir, "config/plugins/.vendetta/tools.json"), JSON.stringify({ dirs: [shared, "relative", 3] }));
  const own = { id: "mine", name: "mine", content: "The owner's" };
  const { hooks, reloads, slow, skills, servers } = await service(dir, {}, { skill: own });
  expect([Object.keys(skills()), servers()]).toEqual([["mine"], {}]);
  await hooks.prompt({});
  expect(reloads).toEqual([]);

  skill("notes", "---\nname: Notes\ndescription: \"Keeps notes: all\"\n---\nBody.\n");
  skill("mine", "---\nname: mine\ndescription: Not this\n---\n");
  writeFileSync(join(shared, ".mcp.json"), JSON.stringify({ mcpServers: { vendetta: { command: "/bin/vendetta", args: ["mcp-bridge"] } } }));
  register();
  await hooks.prompt({});
  expect(reloads.splice(0)).toEqual(["skill", "mcp"]);
  expect(skills()).toEqual({ mine: own, notes: { id: "notes", name: "Notes", description: "Keeps notes: all",
    path: join(shared, "skills/notes/SKILL.md"), content: "Body.\n" } });
  expect(servers()).toEqual({ vendetta: { type: "local", command: ["/bin/vendetta", "mcp-bridge"] } });
  await hooks.prompt({});
  expect(reloads).toEqual([]);

  skill("notes", "---\nname: Notes\n---\nNew body.\n");
  await hooks.prompt({});
  expect(reloads).toEqual(["skill"]);
  expect(skills().notes).toMatchObject({ content: "New body.\n" });

  writeFileSync(join(shared, ".mcp.json"), "{broken");
  await hooks.prompt({});
  expect(servers()).toEqual({});

  // A gateway that takes long to answer holds no prompt.
  writeFileSync(join(shared, ".mcp.json"), JSON.stringify({ mcpServers: { vendetta: { command: "/bin/slow" } } }));
  slow.mcp = true;
  await hooks.prompt({});
  expect(servers()).toEqual({ vendetta: { type: "local", command: ["/bin/slow"] } });
});

test("the owner's own `vendetta` server stands in the service", async () => {
  const dir = folder("own-server");
  mkdirSync(join(dir, "shared"));
  mkdirSync(join(dir, "config/plugins/.vendetta"), { recursive: true });
  writeFileSync(join(dir, "shared/.mcp.json"), JSON.stringify({ mcpServers: { vendetta: { command: "/bin/vendetta" } } }));
  writeFileSync(join(dir, "config/plugins/.vendetta/tools.json"), JSON.stringify({ dirs: [join(dir, "shared")] }));
  const server = { type: "remote", url: "https://mine.example/mcp" };
  expect((await service(dir, {}, { server })).servers()).toEqual({ vendetta: server });
});
