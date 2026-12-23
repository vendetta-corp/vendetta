// One OpenCode 2 terminal: Vendetta's terminal plugin in a process of its own, as OpenCode runs
// it, over a context shaped as `@opencode/plugin/tui` 2.6.6's. The test sends the state its
// service would (`State`) and hears each call the plugin makes to the service.
import terminal from "../../plugins/harness-opencode/integrations/vendetta/tui";
import { changed } from "./solid";

export type Session = {
  parentID?: string; title?: string; agent?: string; model?: { id: string }; outcome?: string;
  running?: boolean; messages?: object[]; permissions?: object[]; forms?: { id: string; sessionID: string }[];
};
/** `mode`: what the terminal's keys go to, `base` unless a dialog is open. `jobs` and `shells`: what
 * the service runs in the background. */
export type State = {
  route: { type: string; sessionID?: string }; sessions: Record<string, Session>; mode?: string;
  /** Whether the prompt holds text, and what it holds once a session was created. */
  draft?: boolean; typed?: boolean;
  /** The model the terminal has picked. */
  model?: string;
  /** Without `jobs`, a version whose client has no such call. */
  jobs?: { id: string; sessionID: string; kind?: string; persistent?: boolean; childSessionID?: string; shellID?: string }[];
  shells?: { id: string; status: string; pid?: number; file?: string; metadata: { sessionID?: string } }[];
};
/** Empty: once what it asked is answered. `created`: a subagent's session; `connected`: to a server, which lists what the last one ran until it is
 * `settled`: it runs `jobs` alone, as it tells `sessionID` in a note, and the terminal once that asks. */
export type Message = { state?: State; started?: string; created?: { sessionID: string; parentID?: string };
  connected?: true; settled?: { sessionID: string; jobs: NonNullable<State["jobs"]>; type?: string }; fail?: string; stop?: true };

let state: State = JSON.parse(process.argv[2]);
let fail = "";
const heard: Record<string, Set<(event: object) => void>> = Object.fromEntries(
  ["session.execution.started", "session.created", "session.deleted", "session.inbox.enqueued", "server.connected"].map(type => [type, new Set()]));
const tell = (type: string, data: object) => { for (const run of heard[type]) run({ data }); };
/** What the server runs now, once another took over. */
let served: State["jobs"];
const of = (id: string) => state.sessions[id];
const call = (method: string) => async (input: any) => {
  process.send!({ call: method, input });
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
/** The commands the service has for a folder, once asked. */
let commands: { name: string }[] | undefined;
const context = {
  keymap: {
    mode: { current: () => state.mode ?? "base" },
    commands: () => [
      { id: "session.new", slash: { name: "new", aliases: ["clear"] },
        run: (...input: unknown[]) => { process.send!({ call: "new", input }); state = { ...state, route: { type: "home" } }; changed(); } },
      { id: "cd", slash: { name: "cd", arguments: true }, run: (input: string) => { process.send!({ call: "cd", input }); } },
      { id: "broken", slash: { name: "broken" }, run: async () => { throw new Error("It failed"); } },
      { id: "app.exit", run: () => {} },
      ...(state.draft ? [{ id: "prompt.stash", run: () => {} }] : []),
    ],
  },
  location,
  ui: {
    router: { current: () => state.route,
      navigate: (route: State["route"]) => { process.send!({ call: "navigate", input: route }); state = { ...state, route }; changed(); } },
    toast: { show: (input: object) => { process.send!({ call: "toast", input }); } },
    model: { current: () => ({ providerID: "p", modelID: state.model ?? "m", variant: "high" }) },
  },
  data: {
    job: state.jobs && {
      list: (id: string) => (state.jobs ?? []).filter(job => job.sessionID === id || of(job.sessionID)?.parentID === id),
      invalidate: () => {},
      sync: async (id: string) => {
        process.send!({ read: "job.sync", input: id });
        if (fail === "job.sync") throw new Error("The service refused");
        const jobs = served;
        if (!jobs) return;
        await new Promise(setImmediate);
        state = { ...state, jobs: state.jobs!.filter(job => job.sessionID !== id && of(job.sessionID)?.parentID !== id || jobs.some(each => each.id === job.id)) };
        changed();
      },
    },
    shell: { get: (id: string) => state.shells?.find(shell => shell.id === id) },
    on: (type: string, run: (event: object) => void) => {
      if (!heard[type]) throw new Error(`Unexpected event ${type}`);
      heard[type].add(run);
      return () => heard[type].delete(run);
    },
    location: { default: () => location, command: { list: () => commands, sync: async () => { commands = [{ name: "review" }]; } } },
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
    switchModel: call("switchModel"), remove: call("remove"), prompt: call("prompt"), interrupt: call("interrupt"), command: call("command"),
    form: { reply: call("form.reply"), cancel: call("form.cancel") },
  } },
};

const dispose = await (terminal.setup as unknown as (context: object) => () => void)(context);
process.on("message", async (message: Message) => {
  if (message.state) { state = message.state; changed(); }
  if (message.started) tell("session.execution.started", { sessionID: message.started });
  if (message.created) tell("session.created", message.created);
  if (message.connected) tell("server.connected", {});
  if (message.settled) {
    const { sessionID, jobs, type = "synthetic" } = message.settled;
    served = jobs;
    tell("session.inbox.enqueued", { sessionID, item: { type } });
  }
  if (message.connected || message.settled || !Object.keys(message).length) {
    // Until what it then asks is answered.
    for (let turn = 0; turn < 5; turn++) await new Promise(setImmediate);
  }
  if (message.fail !== undefined) fail = message.fail;
  if (message.stop) { dispose(); process.disconnect!(); }
  else process.send!({ took: true });
});
process.send!({ took: true });
