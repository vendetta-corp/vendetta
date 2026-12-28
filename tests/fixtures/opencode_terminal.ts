// One OpenCode terminal: Vendetta's terminal plugin in a process of its own, as OpenCode runs
// it, over a context shaped as `@opencode/plugin/tui` 2.6's. The test sends the state its
// service would (`State`) and hears each call the plugin makes to the service.
import terminal from "../../plugins/harness-opencode/integrations/vendetta/tui";
import { readdirSync } from "node:fs";
import { join } from "node:path";
import { kernel } from "../../crates/harness/integrations/interactive";
import { changed } from "./solid";

export type Session = {
  parentID?: string; title?: string; agent?: string; model?: { id: string }; outcome?: string;
  /** `queue`: the ids of the messages that wait. */
  running?: boolean; messages?: object[]; queue?: string[]; permissions?: object[]; forms?: { id: string; sessionID: string }[];
};
/** `jobs` and `shells`: what the service runs in the background. */
export type State = {
  route: { type: string; sessionID?: string }; sessions: Record<string, Session>;
  /** Whether the prompt holds text, and what it holds once a session was created. */
  draft?: boolean; typed?: boolean;
  /** The model the start screen shows, `[provider, id, variant]`, and what it is once the service has loaded its
   * plugins (it no longer holds `command`); the one the service would pick then. */
  model?: string[]; later?: string[]; own?: string[];
  /** Without `jobs`, a version whose client has no such call. */
  jobs?: { id: string; sessionID: string; kind?: string; persistent?: boolean; childSessionID?: string; shellID?: string }[];
  shells?: { id: string; status: string; pid?: number; file?: string; metadata: { sessionID?: string } }[];
};
/** `created`: a subagent's session. */
export type Message = { state?: State; event?: { type: string; data: object }; started?: string; created?: { sessionID: string; parentID?: string }; fail?: string; hold?: string; stop?: true };

let state: State = JSON.parse(process.argv[2]);
// As on a Mac, where this program names processes.
if (process.argv[3]) Object.assign(kernel, { proc: "/nowhere", argv: [process.argv[3]] });
let fail = "", hold = "", release = () => {}, fresh = new Set<string>();
const heard: Record<string, Set<(event: object) => void>> = Object.fromEntries(
  ["session.execution.started", "session.created", "session.deleted", "permission.asked", "permission.replied",
    "session.inbox.delivered", "session.inbox.cancelled", "session.shell.started", "session.skill.activated", "session.synthetic",
    "session.step.streamed", "session.step.ended", "session.step.failed", "session.tool.success", "session.tool.failed",
    "session.execution.succeeded", "session.execution.failed", "session.execution.interrupted"].map(type => [type, new Set()]));
const tell = (type: string, data: object) => { for (const run of heard[type]) run({ data }); };
const of = (id: string) => state.sessions[id];
const call = (method: string) => async (input: any) => {
  process.send!({ call: method, input });
  if (hold === method) await new Promise<void>(done => { release = done; });
  if (fail === method) throw new Error("The service refused");
  if (method.startsWith("form.")) {
    const session = of(input.sessionID);
    session.forms = session.forms?.filter(form => form.id !== input.formID);
    changed();
  }
};
/** Answers with what the service holds, and says it was asked. */
const read = <T>(method: string, answer: (input: any) => T) => async (input: any): Promise<T> => {
  process.send!({ read: method, input });
  return structuredClone(answer(input));
};
const location = { directory: "/w/app" };
const catalog = (name: string) => ({ list: () => [{ id: "build", mode: "primary" }, { id: "title", mode: "primary", hidden: true, model: { id: "m" } }], invalidate: () => { fresh.delete(name); }, sync: async () => { fresh.add(name); } });
const shown = () => (fresh.size === 3 && state.later || state.model) ?? ["p", "m", "high"];
const context = {
  keymap: { commands: () => state.draft ? [{ id: "app.exit" }, { id: "prompt.stash" }] : [{ id: "app.exit" }] },
  location,
  ui: {
    router: { current: () => state.route,
      navigate: (route: State["route"]) => { process.send!({ call: "navigate", input: route }); state = { ...state, route }; changed(); } },
    model: { current: () => ({ providerID: shown()[0], modelID: shown()[1], variant: shown()[2] }) },
  },
  data: {
    job: state.jobs && {
      list: (id: string) => (state.jobs ?? []).filter(job => job.sessionID === id || of(job.sessionID)?.parentID === id),
    },
    shell: { get: (id: string) => state.shells?.find(shell => shell.id === id) },
    on: (type: string, run: (event: object) => void) => {
      if (!heard[type]) throw new Error(`Unexpected event ${type}`);
      heard[type].add(run);
      return () => heard[type].delete(run);
    },
    location: { default: () => location, config: catalog("config"), agent: catalog("agent"), model: catalog("model") },
    session: {
      root: (id: string) => { let at = id; while (of(at)?.parentID) at = of(at).parentID!; return at; },
      get: (id: string) => of(id) && { id, title: id, time: { created: 1 }, location, ...of(id) },
      status: (id: string) => of(id)?.running ? "running" : "idle",
      family: (id: string) => Object.keys(state.sessions).filter(at => at === id || of(at).parentID === id),
      message: { list: (id: string) => of(id)?.messages ?? [] },
      permission: { list: (id: string) => of(id)?.permissions },
      form: { list: (id: string) => of(id)?.forms },
    },
  },
  client: { form: { list: read("form.list", input => ({ location: input.location,
    data: Object.values(state.sessions).flatMap(session => session.forms ?? []) })) },
  model: { default: async () => ({ location, data: state.own && { providerID: state.own[0], id: state.own[1] } }) },
  shell: { list: read("shell.list", () => ({ location, data: state.shells ?? [] })), remove: call("shell.remove") },
  experimental: state.jobs && { job: { list: read("job.list", () => state.jobs), cancel: call("job.cancel") } },
  session: {
    create: async (input: object) => {
      await call("create")(input);
      if (state.typed) state.draft = true;
      // The service tells its terminals of it once it is asked for.
      setImmediate(() => { state.sessions.ses_new = {}; changed(); });
      return { id: "ses_new" };
    },
    // Answered once its plugins are loaded.
    command: async (input: object) => { await call("command")(input); throw Object.assign(new Error("None"), { _tag: "CommandNotFoundError" }); },
    inbox: { list: async ({ sessionID }: any) => (of(sessionID)?.queue ?? []).map(id => ({ id })) },
    switchModel: call("switchModel"), remove: call("remove"), prompt: call("prompt"), interrupt: call("interrupt"),
    form: { reply: call("form.reply"), cancel: call("form.cancel") },
  }, message: { list: async ({ sessionID, limit, order, cursor }: any) => {
    if (fail === "message.list") throw new Error("The service refused");
    if (!cursor && order !== "desc") throw new Error("Unexpected order");
    const from = Number(cursor ?? 0), all = [...of(sessionID)?.messages ?? []].reverse();
    return { data: structuredClone(all.slice(from, from + limit)), cursor: from + limit < all.length ? { next: String(from + limit) } : {} };
  } } },
};

const records = () => {
  try { return readdirSync(join(process.env.XDG_STATE_HOME!, "vendetta")).filter(name => name.endsWith(".json")); } catch { return []; }
};
/** Once its bridge is open, and what waited for that is done. */
const settled = async () => {
  const listeners = (globalThis as any)[Symbol.for("vendetta.interactive.listeners")] as Map<string, { ready: Promise<void> }>;
  await Promise.all([...listeners.values()].map(({ ready }) => ready));
  await new Promise(setImmediate);
};
const dispose = await (terminal.setup as unknown as (context: object) => () => Promise<void>)(context);
process.on("message", async (message: Message) => {
  if (message.state) { state = message.state; changed(); }
  if (message.started) tell("session.execution.started", { sessionID: message.started });
  if (message.created) tell("session.created", message.created);
  if (message.event) tell(message.event.type, message.event.data);
  if (message.fail !== undefined) fail = message.fail;
  if (message.hold !== undefined) { hold = message.hold; release(); }
  if (message.stop) { await dispose(); process.disconnect!(); }
  else { await settled(); process.send!({ took: true }); }
});
// Its record, if it wrote one before its bridge was open.
const early = records();
await settled();
process.send!({ took: true, early });
