import { afterEach, expect, test } from "bun:test";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createConnection } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { Subprocess } from "bun";
import plugin from "../plugins/harness-opencode/integrations/opencode";
import terminalPlugin from "../plugins/harness-opencode/integrations/vendetta/tui";
import type { Identity } from "../crates/harness/integrations/interactive";
import type { Message, Session, State } from "./fixtures/opencode2_terminal";

type Reply = { ok: boolean; error?: string; question?: any; subagents?: any[] };
type Signal = Identity & { state: string; activity: string; detail: string; question_pending: boolean; updated_ms: number; turn?: string; events?: string[]; background?: object[] };
type Call = { method: string; input: any };

const root = resolve(import.meta.dir, "..");
const ends: (() => Promise<void> | void)[] = [];
afterEach(async () => { for (const end of ends.splice(0).reverse()) await end(); });

function folder(name: string): string {
  const dir = mkdtempSync(join(tmpdir(), `vendetta-opencode2-${name}-`));
  ends.push(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

/** The records in the state folder `dir`, by file name. */
const records = (dir: string): Record<string, Signal> => Object.fromEntries(
  (existsSync(join(dir, "vendetta")) ? readdirSync(join(dir, "vendetta")) : []).filter(name => name.endsWith(".json"))
    .map(name => [name, JSON.parse(readFileSync(join(dir, "vendetta", name), "utf8"))]));

/** What the terminal of process `pid` told of sessions, in the state folder `dir`. */
const journal = (dir: string, pid: number): Signal[] => readdirSync(join(dir, "vendetta/history")).filter(name => name.startsWith(`hook-opencode-${pid}-`))
  .flatMap(name => JSON.parse(readFileSync(join(dir, "vendetta/history", name), "utf8")));

/** A terminal, a process of its own, whose service has `state`. */
async function terminal(dir: string, state: State, environment: Record<string, string> = {}, flags: string[] = []) {
  const waiting: (() => void)[] = [];
  const calls: Call[] = [], reads: Call[] = [];
  const child: Subprocess = Bun.spawn([process.execPath, "--preload", join(root, "tests/interactive-helper.ts"),
    join(root, "tests/fixtures/opencode2_terminal.ts"), JSON.stringify(state), ...flags], {
    cwd: dir, stdio: ["ignore", "inherit", "inherit"],
    env: { ...process.env, XDG_STATE_HOME: dir, TMUX: "", TMUX_PANE: "", ...environment },
    ipc: (message: any) => { if (message.call) calls.push({ method: message.call, input: message.input });
      else if (message.read) reads.push({ method: message.read, input: message.input }); else waiting.shift()?.(); },
  });
  ends.push(async () => { child.kill(); await child.exited; });
  await new Promise<void>(done => waiting.push(done));
  /** Sends `message`, taken once this resolves. */
  const send = (message: Message) => new Promise<void>(done => { waiting.push(done); child.send(message); });
  const mine = () => Object.entries(records(dir)).filter(([, record]) => record.pid === child.pid);
  const signal = (): Signal => { const found = mine(); expect(found).toHaveLength(1); return found[0][1]; };
  return {
    pid: child.pid, calls, reads, send, signal, files: () => mine().map(([name]) => name),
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

/** The environment of a terminal launched on `model`, `age` ms ago. */
const launched = (model: string, age = 0) => ({ VENDETTA_OPENCODE_MODEL: `${Date.now() - age}${String(++launches).padStart(6, "0")}:${model}` });
let launches = 0;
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

// OpenCode 1.17 takes a file's default export with `id` and `server`, and refuses `tui` beside it;
// OpenCode 2.6 takes `id` and `setup`, and refuses the bare function OpenCode 1 also takes.
test("the plugin file is one both OpenCode 1 and 2 load, and the terminal's part only 2", () => {
  const kinds = (loaded: object) => Object.fromEntries(Object.entries(loaded).map(([key, value]) => [key, typeof value]));
  expect(kinds(plugin)).toEqual({ id: "string", server: "function", setup: "function" });
  expect(kinds(terminalPlugin)).toEqual({ id: "string", setup: "function" });
  expect(terminalPlugin.id).not.toBe(plugin.id);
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
  expect(a.signal()).toMatchObject({ provider: "opencode", pid: a.pid, session_id: "ses_a", state: "running", question_pending: false });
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
  expect(a.calls).toEqual([{ method: "prompt", input: { sessionID: "ses_a", text: "for a", files: [] } }]);
  expect(await b.ask("answer", { question_id: asked.id, answers })).toMatchObject({ ok: true });
  expect(b.calls).toEqual([{ method: "form.reply",
    input: { sessionID: "ses_b", formID: "frm_b", answer: { q0: "Blue", q1: ["S", "L"] } } }]);
  expect(b.signal().question_pending).toBe(false);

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
  expect(existsSync(join(dir, "vendetta/history"))).toBe(false);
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
  expect(JSON.stringify([records(dir), journal(dir, at.pid)])).not.toContain("SECRET");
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

test("an end, a question, and an approval carry their server's id, the same in every terminal and each time they come back", async () => {
  const dir = folder("events");
  const home: State = { route: { type: "home" }, sessions: {} };
  const one = await terminal(dir, home), two = await terminal(dir, home);
  const seen = new Set<string>();
  /** What both terminals say of a session they show, `was` before. */
  const told = async (session: Session, was: Session = { running: true, messages: [user("msg_1")] }) => {
    const states = [];
    for (const at of [one, two]) {
      await at.show(showing("ses_a", { ses_a: was }));
      await at.show(showing("ses_a", { ses_a: session }));
      const first = at.signal();
      await at.show(home);
      // Its messages come after it does.
      if (session.messages) {
        await at.show(showing("ses_a", { ses_a: { ...session, messages: [] } }));
        expect(at.signal()).toMatchObject({ activity: "started", detail: "Ready for a prompt" });
        expect(at.signal()).not.toHaveProperty("events");
      }
      await at.show(showing("ses_a", { ses_a: session }));
      states.push(first, at.signal(), journal(dir, at.pid).at(-1)!);
    }
    const [{ activity, events }] = states;
    for (const state of states) expect({ activity: state.activity, events: state.events }).toEqual({ activity, events });
    return { activity, events };
  };
  const news = async (session: Session, activity: string, count = 1) => {
    const state = await told(session);
    expect(state.activity).toBe(activity);
    expect(state.events).toHaveLength(count);
    const fresh = state.events!.filter(id => !seen.has(id));
    for (const id of state.events!) { expect(id).toMatch(/^[0-9a-f]{32}$/); seen.add(id); }
    return fresh.length;
  };
  const turn = [user("msg_1"), reply()];
  expect(await news({ messages: [...turn, idle("succeeded", 1)] }, "completed")).toBe(1);
  expect(await news({ messages: [...turn, idle("succeeded", 2)] }, "completed")).toBe(1);
  expect(await news({ messages: [...turn, idle("failed", 3)] }, "error")).toBe(1);
  const forms = [question(made("frm", 1), "ses_a"), question(made("frm", 2), "ses_a")];
  expect(await news({ running: true, forms: forms.slice(0, 1) }, "input")).toBe(1);
  expect(await news({ running: true, forms }, "input", 2)).toBe(1);
  // The other was answered: this one is no news.
  expect(await news({ running: true, forms: forms.slice(0, 1) }, "input")).toBe(0);
  expect(await news({ running: true, forms, permissions: [{ id: made("per", 1) }] }, "approval")).toBe(1);
  expect(await told({ messages: [...turn, idle("interrupted", 4)] })).toEqual({ activity: "started", events: undefined });
});

test("an id its creator chose names no event, however often it is used, nor do the ones beside it", async () => {
  const dir = folder("chosen");
  const turn = [user("msg_1"), reply()];
  const at = await terminal(dir, showing("ses_a", { ses_a: { running: true, messages: turn } }));
  const own = [question(made("frm", 1), "ses_a")];
  for (const chosen of ["frm_deploy", "frm_Delete the SECRET?", "frm_", `${made("frm", 2)}x`])
    for (const waits of [{ forms: [question(chosen, "ses_a")] }, { forms: [...own, question(chosen, "ses_a")] },
      { permissions: [{ id: chosen.replace("frm", "per") }] }]) {
      const before = journal(dir, at.pid).length;
      for (const end of [1, 2]) {
        await at.show(showing("ses_a", { ses_a: { running: true, messages: turn, ...waits } }));
        expect(at.signal()).toMatchObject({ activity: "forms" in waits ? "input" : "approval" });
        expect(at.signal()).not.toHaveProperty("events");
        await at.show(showing("ses_a", { ses_a: { messages: [...turn, idle("succeeded", end)] } }));
        expect(at.signal().events).toHaveLength(1);
      }
      // Each is an entry of its own, which the worker tells of as any with no id.
      expect(journal(dir, at.pid).slice(before).map(entry => entry.events?.length ?? 0)).toEqual([0, 1, 0, 1]);
    }
  expect(JSON.stringify([records(dir), journal(dir, at.pid)])).not.toContain("SECRET");
});

test("background work that ended while its session was off screen is told when that comes back", async () => {
  const dir = folder("off-screen");
  const jobs = [{ id: "job_1", sessionID: "ses_a", kind: "shell" }];
  const turn = [user("msg_1"), reply()];
  const at = await terminal(dir, { ...showing("ses_a", { ses_a: { running: true, messages: turn } }), jobs: [] });
  const session = { messages: [...turn, idle("succeeded", Date.now())] };
  await at.show({ ...showing("ses_a", { ses_a: session }), jobs });
  await at.show({ route: { type: "home" }, sessions: { ses_a: session }, jobs });
  await at.show({ ...showing("ses_a", { ses_a: session }), jobs: [] });
  expect(journal(dir, at.pid).map(entry => [entry.activity, entry.background?.length ?? 0])).toEqual([["working", 0], ["completed", 1], ["completed", 0]]);
  expect(new Set(journal(dir, at.pid).slice(1).map(entry => `${entry.events}`)).size).toBe(1);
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
  const dir = folder("woken");
  const at = await terminal(dir, show(true, true, []));
  expect(at.signal()).not.toHaveProperty("background");
  const job = { id: "job_1", sessionID: "ses_a", kind: "subagent", childSessionID: "ses_child" };
  await at.show(show(false, true, [job]));
  expect(at.signal().background).toEqual([{ id: "job_1", kind: "subagent" }]);
  await at.show(show(false, true, []));
  expect(at.signal().background).toEqual([{ id: "ses_child", kind: "subagent" }]);
  await at.show(show(false, false, []));
  expect(at.signal()).not.toHaveProperty("background");
  expect(journal(dir, at.pid).map(entry => [entry.activity, entry.background?.length ?? 0])).toEqual([["working", 0], ["completed", 1]]);
});

test("what a subagent runs keeps its turn working before the terminal has loaded that subagent", async () => {
  const dir = folder("unloaded");
  const turn = [user("msg_1"), reply()];
  const ended = { messages: [...turn, idle("succeeded")] };
  // The terminal lists its job as a session's of its own.
  const job = { id: "job_1", sessionID: "ses_grandchild", kind: "shell" };
  const at = await terminal(dir, { ...showing("ses_a", { ses_a: { running: true, messages: turn } }), jobs: [job] });
  for (const [sessionID, parentID] of [["ses_other", "ses_b"], ["ses_new"], ["ses_child", "ses_a"], ["ses_grandchild", "ses_child"]])
    await at.send({ created: { sessionID, parentID } });
  await at.show({ ...showing("ses_a", { ses_a: ended, ses_other: { running: true } }), jobs: [job, { ...job, id: "job_2", sessionID: "ses_other" }] });
  expect(at.signal().background).toEqual([{ id: "job_1", kind: "shell" }]);
  await at.show({ ...showing("ses_a", { ses_a: ended, ses_grandchild: { running: true } }), jobs: [] });
  expect(at.signal().background).toEqual([{ id: "ses_grandchild", kind: "subagent" }]);
  await at.show(showing("ses_a", { ses_a: ended }));
  expect(at.signal()).not.toHaveProperty("background");
  expect(journal(dir, at.pid).map(entry => [entry.activity, entry.background?.length ?? 0])).toEqual([["working", 0], ["completed", 1]]);
});

test("what a server that is gone ran in the background is dropped once the next one has settled", async () => {
  const turn = [user("msg_1"), reply()], jobs = ["ses_a", "ses_child"].map((sessionID, index) => ({ id: `job_${index}`, sessionID, kind: "shell" }));
  const sessions = (running: boolean) => ({ ses_a: { running, messages: [...turn, ...(running ? [] : [idle("succeeded")])] }, ses_child: { parentID: "ses_a" }, ses_b: {} });
  const at = await terminal(folder("restarted"), { ...showing("ses_a", sessions(true)), jobs });
  const listed = () => at.signal().background?.map((each: any) => each.id);
  const asked = () => at.reads.filter(read => read.method === "job.sync").length;
  await at.show({ ...showing("ses_a", sessions(false)), jobs });
  // A note while nothing is in doubt, as each command's end brings, asks nothing.
  await at.send({ settled: { sessionID: "ses_a", jobs } });
  expect([listed(), asked()]).toEqual([["job_0", "job_1"], 0]);
  await at.send({ connected: true });
  expect([listed(), asked()]).toEqual([["job_0", "job_1"], 1]);
  // Another session's note, or a prompt of the owner's, says nothing of them.
  await at.send({ settled: { sessionID: "ses_b", jobs: [] } });
  await at.send({ settled: { sessionID: "ses_a", jobs: [], type: "user" } });
  expect([listed(), asked()]).toEqual([["job_0", "job_1"], 1]);
  // One that cannot say leaves them.
  await at.send({ fail: "job.sync" });
  await at.send({ settled: { sessionID: "ses_child", jobs: jobs.slice(0, 1) } });
  expect([listed(), asked()]).toEqual([["job_0", "job_1"], 2]);
  await at.send({ fail: "" });
  await at.send({ settled: { sessionID: "ses_child", jobs: jobs.slice(0, 1) } });
  expect([listed(), asked()]).toEqual([["job_0"], 3]);
  await at.send({ settled: { sessionID: "ses_a", jobs: [] } });
  expect(at.signal()).toMatchObject({ state: "input", activity: "completed" });
  expect([listed(), asked()]).toEqual([undefined, 4]);
  await at.send({ connected: true });
  expect(asked()).toBe(4);
});

test("a session left while it works is told of until it is done, and its terminal's record is of the one shown", async () => {
  const dir = folder("followed");
  const job = { id: "job_1", sessionID: "ses_a", kind: "shell", shellID: "sh_1" }, shells = [{ id: "sh_1", status: "running", pid: 71, file: "/tmp/sh_1.out", metadata: {} }];
  const turn = [user("msg_1"), reply()];
  const at = await terminal(dir, { ...showing("ses_a", { ses_a: { running: true, messages: turn } }), jobs: [] });
  const left = async (session: Session, jobs: State["jobs"] = []) => {
    await at.show({ ...showing("ses_b", { ses_a: { title: "The first", ...session }, ses_b: {} }), jobs, shells });
    expect(at.signal()).toMatchObject({ session_id: "ses_b", activity: "started" });
    expect(at.files()).toEqual([`${at.pid}-ses_b.json`]);
  };
  const told = () => journal(dir, at.pid).filter(entry => entry.session_id === "ses_a")
    .map((entry: any) => [entry.activity, entry.events?.length ?? 0, entry.background ?? [], entry.title]);
  await left({ running: true, messages: turn });
  await left({ running: true, messages: turn, forms: [question(made("frm", 1), "ses_a")] });
  await left({ running: true, messages: turn });
  // The worker judges whether what it left in the background serves.
  await left({ messages: [...turn, idle("succeeded")] }, [job]);
  const now = [["working", 0, [], ""], ["input", 1, [], "The first"], ["working", 0, [], "The first"],
    ["completed", 1, [{ id: "job_1", kind: "shell", pid: 71 }], "The first"]];
  expect(told()).toEqual(now);
  // That command's end wakes it a moment later.
  await left({ messages: [...turn, idle("succeeded")] });
  await left({ running: true, messages: [...turn, idle("succeeded")] });
  now.push(["working", 0, [], "The first"]);
  expect(told()).toEqual(now);
  await left({ messages: [...turn, idle("succeeded"), idle("failed", 2)] });
  now.push(["error", 1, [], "The first"]);
  expect(told()).toEqual(now);
  // Done: what another terminal has it do next is that one's to tell.
  await left({ running: true, messages: turn });
  await left({ messages: [...turn, idle("succeeded", 3)] });
  expect(told()).toEqual(now);
});

test("a session left with work in the background is done once nothing has woken it for a moment", async () => {
  const dir = folder("woken-off-screen");
  const turn = [user("msg_1"), reply()], ended = { messages: [...turn, idle("succeeded")] };
  const jobs = [{ id: "job_1", sessionID: "ses_a", kind: "shell" }];
  const at = await terminal(dir, { ...showing("ses_a", { ses_a: { running: true, messages: turn } }), jobs });
  await at.show({ ...showing("ses_b", { ses_a: ended, ses_b: {} }), jobs });
  await at.show({ ...showing("ses_b", { ses_a: ended, ses_b: {} }), jobs: [] });
  const ends = () => journal(dir, at.pid).filter(entry => entry.activity === "completed").map(entry => entry.background?.length ?? 0);
  expect(ends()).toEqual([1]);
  while (ends().length < 2) await Bun.sleep(20);
  expect(ends()).toEqual([1, 0]);
}, 15_000);

test("a session is told of though its terminal leaves, or exits, right around its end", async () => {
  const jobs = [{ id: "job_1", sessionID: "ses_a", kind: "shell" }], turn = [user("msg_1"), reply()];
  const ended = { messages: [...turn, idle("succeeded")] }, again = { messages: [...ended.messages, reply(), idle("succeeded", 2)] };
  const view = (id: string, ses_a: Session, jobs: State["jobs"] = []) => ({ ...showing(id, { ses_a, ses_b: {} }), jobs });
  const start = async (name: string, session: Session) => {
    const dir = folder(name), at = await terminal(dir, view("ses_a", session));
    const told = () => journal(dir, at.pid).filter(entry => entry.session_id === "ses_a")
      .map(entry => [entry.activity, entry.background?.length ?? 0]);
    return { at, told, until: async (...entries: [string, number][]) => {
      while (told().length < entries.length) await Bun.sleep(20);
      expect(told()).toEqual(entries);
    } };
  };
  await Promise.all([
    (async () => {
      const { at, until } = await start("left-before-woken", { running: true, messages: turn });
      await at.show(view("ses_a", ended, jobs));
      await at.show(view("ses_a", ended));
      await at.show(view("ses_b", ended));
      await at.show(view("ses_b", { ...ended, running: true }));
      await at.show(view("ses_b", again));
      await until(["working", 0], ["completed", 1], ["working", 0], ["completed", 0]);
    })(),
    (async () => {
      const { at, until } = await start("left-as-its-command-ended", { running: true, messages: turn });
      await at.show(view("ses_a", ended, jobs));
      await at.show(view("ses_b", ended));
      await until(["working", 0], ["completed", 1], ["completed", 0]);
    })(),
    (async () => {
      const { at, until } = await start("left-before-its-turn", { messages: [] });
      await at.show(view("ses_a", { messages: turn.slice(0, 1) }));
      await at.show(view("ses_b", { messages: turn.slice(0, 1) }));
      await at.send({ started: "ses_a" });
      await at.show(view("ses_b", { running: true, messages: turn }));
      await at.show(view("ses_b", ended));
      await until(["started", 0], ["working", 0], ["completed", 0]);
    })(),
    (async () => {
      const { at, told } = await start("exited-before-woken", { running: true, messages: turn });
      await at.show(view("ses_a", ended, jobs));
      await at.show(view("ses_b", ended, jobs));
      await at.show(view("ses_b", ended));
      await at.stop();
      expect(told()).toEqual([["working", 0], ["completed", 1], ["completed", 0]]);
    })(),
  ]);
}, 15_000);

test("a command on a paired machine is told of without its process, which is none here", async () => {
  const at = await terminal(folder("paired"), { ...showing("ses_a", { ses_a: { messages: [user("msg_1"), reply(), idle("succeeded")] } }),
    jobs: [{ id: "job_1", sessionID: "ses_a", kind: "shell", shellID: "sh_1" }],
    shells: [{ id: "sh_1", status: "running", pid: 71, file: "builder:/tmp/sh_1.out", metadata: {} }] });
  expect(at.signal().background).toEqual([{ id: "job_1", kind: "shell" }]);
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
  const kept = [...Object.keys(records(dir)).map(name => join(dir, "vendetta", name)),
    ...readdirSync(join(dir, "vendetta/history")).map(name => join(dir, "vendetta/history", name))]
    .map(path => readFileSync(path, "utf8")).join("\n");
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

test("a slash command runs as its terminal runs it, and never reaches the model as a prompt", async () => {
  const sessions = { ses_a: {} };
  const at = await terminal(folder("slash"), showing("ses_a", sessions));
  expect(await at.ask("inspect")).toMatchObject({ runs_commands: true });
  const say = (text: string) => at.ask("text", { text });
  // The owner's own, of the service; the terminal's own with its input; and text that names none.
  expect(await say("/review the last\ncommit")).toMatchObject({ ok: true });
  expect(await say("/cd ../other")).toMatchObject({ ok: true });
  expect(await say("/broken")).toMatchObject({ ok: true });
  expect(await say("/usr/bin is a folder")).toMatchObject({ ok: true });
  expect(at.calls).toEqual([
    { method: "command", input: { sessionID: "ses_a", name: "review", text: "the last\ncommit" } },
    { method: "cd", input: "../other" },
    { method: "prompt", input: { sessionID: "ses_a", text: "/usr/bin is a folder", files: [] } },
  ]);
  at.calls.length = 0;
  // A dialog hides the terminal's commands.
  await at.show({ ...showing("ses_a", sessions), mode: "dialog" });
  expect(await say("/new")).toMatchObject({ ok: false, rejected: true, error: "busy" });
  expect(at.calls).toEqual([]);
  // One that leaves the session is still answered as run.
  await at.show(showing("ses_a", sessions));
  expect(await say("/clear")).toMatchObject({ ok: true });
  await at.send({});
  expect(at.calls).toEqual([{ method: "new", input: [] }]);
  expect(at.signal().session_id).toBe("");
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
  for (const [request, sent] of [
    [{ text: "first" }, { method: "prompt", input: { sessionID: "ses_new", text: "first", files: [] } }],
    [{ text: "/review it" }, { method: "command", input: { sessionID: "ses_new", name: "review", text: "it" } }],
  ] as const) {
    const at = await terminal(folder("first"), { route: { type: "home" }, sessions: { ses_a: { running: true } } });
    expect(await at.ask("inspect")).toMatchObject({ ok: true, question: null, runs_commands: true });
    expect(await at.ask("interrupt")).toMatchObject({ ok: false, error: "idle" });
    const as = { session_id: "" };
    const [one, two] = await Promise.all([at.ask("text", request, as), at.ask("text", { text: "second" }, as)]);
    expect(one).toMatchObject({ ok: true });
    expect(two).toMatchObject({ ok: false, rejected: true });
    expect(at.calls).toEqual([
      { method: "create", input: { location: { directory: "/w/app" }, model: { providerID: "p", id: "m", variant: "high" } } },
      { method: "navigate", input: { type: "session", sessionID: "ses_new" } }, sent]);
    expect(at.signal()).toMatchObject({ session_id: "ses_new" });
  }
  // One the service cannot create was never sent, so it may be sent again.
  const at = await terminal(folder("refused"), { route: { type: "home" }, sessions: {} });
  await at.send({ fail: "create" });
  expect(await at.ask("text", { text: "first" })).toMatchObject({ ok: false, rejected: true, error: "unavailable" });
  expect(at.signal()).toMatchObject({ session_id: "", state: "idle" });
  // The terminal's own command there leaves no session behind.
  at.calls.length = 0;
  expect(await at.ask("text", { text: "/cd ../other" })).toMatchObject({ ok: true });
  await at.send({});
  expect(at.calls).toEqual([{ method: "cd", input: "../other" }]);
  // Stopped, it has nothing to end.
  expect(await at.ask("end")).toMatchObject({ ok: true });
  expect(at.calls).toHaveLength(1);
});

test("a terminal launched on a model starts its first session on it, and is told of with that", async () => {
  const model = { providerID: "a", id: "b/c", variant: "high" };
  const home: State = { route: { type: "home" }, sessions: {} };
  const created = { method: "create", input: { location: { directory: "/w/app" }, model } };
  const dir = folder("model"), on = launched("a/b/c#high");
  const at = await terminal(dir, home, on);
  await at.send({});
  expect(at.calls).toEqual([created, { method: "navigate", input: { type: "session", sessionID: "ses_new" } }]);
  expect(at.signal()).toMatchObject({ session_id: "ses_new", state: "idle", detail: "Ready for a prompt" });
  // `/new` starts one on what the terminal shows then.
  at.calls.length = 0;
  await at.show(home);
  expect(await at.ask("text", { text: "next" })).toMatchObject({ ok: true });
  expect(at.calls[0]).toMatchObject({ method: "create", input: { model: { providerID: "p", id: "m" } } });

  // One started for a session gives that the model, once it shows.
  for (const flag of ["--session=ses_a", "--continue"]) {
    const resumed = await terminal(folder("model-resumed"), home, launched("a/b/c#high"), [flag]);
    await resumed.send({});
    expect(resumed.calls).toEqual([]);
    await resumed.show(showing("ses_a", { ses_a: {} }));
    await resumed.send({});
    expect(resumed.calls).toEqual([{ method: "switchModel", input: { sessionID: "ses_a", model } }]);
    expect(resumed.signal()).toMatchObject({ session_id: "ses_a" });
  }

  // Without a model it starts none, nor on one another terminal took, as an agent's tools inherit it,
  // nor on one of a launch long over.
  const old = launched("a/b/c#high", 7_200_000);
  for (const environment of [{}, on, old]) {
    const plain = await terminal(dir, home, environment);
    await plain.send({});
    const resumed = await terminal(dir, showing("ses_a", { ses_a: {} }), environment, ["--session", "ses_a"]);
    await resumed.send({});
    expect([plain.calls, resumed.calls]).toEqual([[], []]);
  }
  // Of what was taken only the late launches are kept.
  const taken = join(dir, "vendetta/opencode-launches"), id = (from: typeof on) => from.VENDETTA_OPENCODE_MODEL.split(":")[0];
  expect(readdirSync(taken)).toEqual([id(on)]);
  writeFileSync(join(taken, id(old)), "");
  const next = launched("a/b/c#high");
  await terminal(dir, home, next);
  expect(readdirSync(taken).sort()).toEqual([id(on), id(next)].sort());
});

test("a model no session could be started on is said on screen, and a first message still runs it", async () => {
  const home: State = { route: { type: "home" }, sessions: {} };
  const at = await terminal(folder("model-refused"), { ...home, draft: true }, launched("a/b"));
  await at.send({});
  // What is typed there stays.
  expect(at.calls).toMatchObject([{ method: "toast", input: { variant: "warning", message: expect.stringContaining("a/b") } }]);
  expect(at.signal()).toMatchObject({ session_id: "", state: "idle" });
  await at.show(home);
  at.calls.length = 0;
  expect(await at.ask("text", { text: "first" })).toMatchObject({ ok: true });
  expect(at.calls[0].input.model).toMatchObject({ providerID: "a", id: "b" });
  // Only the first.
  await at.show(home);
  at.calls.length = 0;
  expect(await at.ask("text", { text: "second" })).toMatchObject({ ok: true });
  expect(at.calls[0].input.model).toMatchObject({ providerID: "p", id: "m" });
  // Nor over one picked since.
  const other = await terminal(folder("model-picked"), { ...home, draft: true }, launched("a/b"));
  await other.send({});
  await other.show({ ...home, model: "picked" });
  other.calls.length = 0;
  expect(await other.ask("text", { text: "first" })).toMatchObject({ ok: true });
  expect(other.calls[0].input.model).toMatchObject({ providerID: "p", id: "picked" });
});

test("a message never takes the start screen away from text its owner has not sent", async () => {
  const home = { route: { type: "home" }, sessions: {} };
  const refused = { ok: false, rejected: true, error: "terminal_draft" };
  const at = await terminal(folder("draft"), { ...home, draft: true });
  for (const [op, request] of [["text", { text: "first" }], ["text", { text: "/review it" }],
    ["image", { text: "look", images: [{ mime_type: "image/png", data }] }]] as const)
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
    input: { sessionID: "ses_a", text: "look", files: [{ uri: `data:image/png;base64,${data}` }] } }]);
  expect(await at.ask("interrupt")).toMatchObject({ ok: false, error: "idle" });
  await at.show(showing("ses_a", { ses_a: { running: true } }));
  expect(await at.ask("interrupt")).toMatchObject({ ok: true });
  expect(at.calls.splice(0)).toEqual([{ method: "interrupt", input: { sessionID: "ses_a", resume: true } }]);
  await at.send({ fail: "prompt" });
  expect(await at.ask("text", { text: "maybe" })).toMatchObject({ ok: false, error: "internal", rejected: false });
});

test("the running subagents of its own session are listed", async () => {
  const child = { parentID: "ses_a", title: "Find it", agent: "explore", model: { id: "m" } };
  const at = await terminal(folder("subagents"), showing("ses_a", { ses_a: { running: true },
    ses_run: { ...child, running: true }, ses_ask: { ...child, running: true, permissions: [{ id: "per" }] },
    ses_done: child, ses_other: { running: true }, ses_theirs: { ...child, parentID: "ses_other", running: true } }));
  const listed = (await at.ask("tools")).subagents!;
  expect(listed.map(each => [each.id, each.status])).toEqual([["ses_run", "running"], ["ses_ask", "waiting"]]);
  expect(listed[0]).toMatchObject({ description: "Find it", kind: "explore", model: "m", started_ms: 1 });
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

test("a tmux that does not answer never holds up the terminal's screen, and its history is kept", async () => {
  const dir = folder("slow-tmux");
  const asked = join(dir, "asked"), never = join(dir, "never");
  expect(Bun.spawnSync(["mkfifo", never]).exitCode).toBe(0);
  writeFileSync(join(dir, "tmux"), `#!/bin/sh\necho >> '${asked}'\nexec /bin/cat '${never}'\n`, { mode: 0o700 });
  const at = await terminal(dir, showing("ses_a", { ses_a: {} }), { TMUX: `/tmp/test-socket,${process.pid},0`, TMUX_PANE: "%98", PATH: dir });
  const turns = 20;
  for (let turn = 0; turn < turns; turn++) for (const running of [true, false])
    await at.show(showing("ses_a", { ses_a: { running, messages: [user("msg_1"), reply(), ...(running ? [] : [idle("succeeded", turn)])] } }));
  await at.stop();
  const [entries] = readdirSync(join(dir, "vendetta/history")).map(name => JSON.parse(readFileSync(join(dir, "vendetta/history", name), "utf8")));
  expect(entries.map((entry: any) => entry.activity)).toEqual(["started", ...Array(turns).fill(["working", "completed"]).flat(), "stopped"]);
  expect(entries.every((entry: any) => entry.pane === "%98")).toBe(true);
  // One that waited would have asked once for each.
  expect(readFileSync(asked, "utf8").length).toBeLessThan(turns);
});

/** The plugin in OpenCode 2's service, over the parts of its context it uses. */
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
  const keeps = (name: string, first: Record<string, any>) => {
    let edit = (_: any) => {};
    let held: Record<string, any> = {};
    const run = () => { held = { ...first }; edit({ get: (id: string) => held[id],
      add: (skill: any) => { held[skill.id] = skill; }, set: (id: string, value: any) => { held[id] = value; } }); };
    return { held: () => held, domain: { transform: async (next: typeof edit) => { edit = next; run(); },
      reload: async () => { reloads.push(name); run(); } } };
  };
  const skill = keeps("skill", owners.skill ? { [owners.skill.id]: owners.skill } : {});
  const mcp = keeps("mcp", owners.server ? { vendetta: owners.server } : {});
  await plugin.setup({ skill: skill.domain, mcp: mcp.domain, session: {
    get: async ({ sessionID }: { sessionID: string }) => sessions[sessionID],
    hook: (name: string, run: (event: any) => Promise<void>) => { hooks[name] = run; } } });
  return { hooks, reloads, skills: skill.held, servers: mcp.held };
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
  const { hooks, reloads, skills, servers } = await service(dir, {}, { skill: own });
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
