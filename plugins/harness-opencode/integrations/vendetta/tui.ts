// Vendetta in OpenCode 2's terminal. The terminal is a client of a background service that
// other terminals share, and this runs in the terminal's own process: the session it shows is
// its route, so its state, questions, and prompts are never another terminal's.
// API: `@opencode/plugin/tui` 2.6 (opencode.ai/docs/build/plugins/cli).
import { mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createEffect, createRoot, createSignal } from "solid-js";
import type { Plugin } from "@opencode/plugin/tui";
import type { FormInfo } from "@opencode/client";
import { createInteractiveBridge, preflightRejection, rejection } from "../.vendetta/interactive.ts";
import type { Identity, Question, Request, Subagent } from "../.vendetta/interactive.ts";
import { COMPLETE, INTERRUPTED, READY, UNKNOWN, answersFor, bounded, createReporter, failure, normalize, turnId } from "../.vendetta/opencode.ts";
import type { Status } from "../.vendetta/opencode.ts";

/** How long a session no longer shown may still be woken, by its last background work's end or a prompt
 * just sent: as long as the worker waits for one that is. */
const WOKEN_MS = 3000;

/** How long the terminal's first session may take to start: nothing waits on a reply for it, and all
 * else starts then too. */
const START_MS = 10_000;

type Model = { providerID: string; id: string; variant?: string };

/** How long after a launch its terminal may still take its model. */
const LAUNCH_MS = 3_600_000;

/** The model its launch picked, as `ID:provider/model` or `ID:provider/model#variant`: this terminal has
 * no flag for one. Its sessions' tools and the server it starts have the variable too, and any OpenCode
 * started there: the first terminal to take the ID, the launch's time in nanoseconds, is the launch's. */
function picked(): Model | undefined {
  const [, launch, providerID, id, variant] =
    /^(\d{19}):([^/#]+)\/([^#]+)(?:#(.+))?$/.exec(process.env.VENDETTA_OPENCODE_MODEL ?? "") ?? [];
  const old = (name: string) => Date.now() - Number(name) / 1e6 > LAUNCH_MS;
  if (!launch || old(launch)) return;
  try {
    const taken = join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "vendetta", "opencode-launches");
    mkdirSync(taken, { recursive: true, mode: 0o700 });
    writeFileSync(join(taken, launch), "", { flag: "wx", mode: 0o600 });
    for (const name of readdirSync(taken)) if (old(name)) rmSync(join(taken, name), { force: true });
  } catch (error) {
    // Where nothing can be written it is taken for the launch's.
    if ((error as NodeJS.ErrnoException).code === "EEXIST") return;
  }
  return { providerID, id, variant };
}

/** Whether the terminal was started for a session it does not show at once. */
const resumes = () => process.argv.some(argument => /^(--continue|-c|--session|-s)(=|$)/.test(argument));

function setup(context: Plugin.Context) {
  const { client, data, ui } = context;
  /** The sessions that ran since this terminal started, each with the newest prompt it ran with: a turn
   * that ended meanwhile is news, an old one is not. */
  const ran = new Map<string, string | undefined>();
  /** The subagents' sessions the terminal was told of, each with the one it works for: until it has loaded
   * one, it lists that in no family. */
  const children = new Map<string, string>();
  const [born, bear] = createSignal(0);
  /** The sessions the terminal left, until they are done: their ends are told all the same. Each with
   * whether something may still wake it, as the end of its background work does, or a prompt just sent. */
  const followed = new Map<string, { wakes: boolean; timer?: NodeJS.Timeout }>();
  const retired = new Set<string>();
  let disposed = false;
  let mutating = false;
  let left: string | undefined;
  let observed = false;
  /** The launch's model, until the terminal's first session has it. */
  let wanted = picked();
  let starting = false;
  /** It, when no session could be given it, and what the start screen showed then: a first message still
   * runs it, unless another was picked since. */
  let missed: { model: Model; over: string } | undefined;
  /** Told of each session that comes on screen. */
  let arrived: ((session: string | undefined) => void) | undefined;
  let pending: { form: FormInfo; fingerprint: string; question: Question } | undefined;

  const reporter = createReporter(session => `${process.pid}-${session}.json`,
    () => createInteractiveBridge({ identity, inspect, answer, image: submit, text: submit, runsCommands: true, interrupt, end, subagents }));

  /** The root session on screen: `""` for none, as on the start screen, and undefined for one not
   * known for certain yet. A plugin's page (its stats) covers the session it was opened from. */
  function shown(): string | undefined {
    const route = ui.router.current();
    if (route.type === "plugin") return left;
    if (route.type !== "session") return "";
    const root = data.session.root(route.sessionID);
    const info = data.session.get(root);
    return info && !info.parentID ? root : undefined;
  }

  /** The session's subagents and it, those not loaded yet last. */
  function family(session: string): string[] {
    if (!session) return [];
    const members = new Set([session, ...data.session.family(session)]);
    for (const [id, parent] of children) if (members.has(parent)) members.add(id);
    return [...members];
  }

  /** What its session's family waits on: the terminal asks a subagent's too. */
  const approvals = (session: string) => family(session).flatMap(id => data.session.permission.list(id) ?? []);
  const forms = (session: string) => family(session).flatMap(id => data.session.form.list(id) ?? []);

  /** The jobs its session left running, subagents' too. None in a version without them: they are
   * experimental. A shell is `persistent` when it is for the owner to use once the task is done. A
   * subagent no job runs, as one its own command's end woke, works all the same once the turn is over. */
  function background(session: string, active: boolean): Status["background"] {
    const members = family(session);
    // What a subagent not loaded yet left running is listed as its alone.
    const jobs = [...new Map([session, ...children.keys()].filter(id => members.includes(id))
      .flatMap(id => data.job?.list(id) ?? []).map(job => [job.id, job])).values()];
    const woken = active ? [] : members.filter(id => id !== session && data.session.status(id) === "running"
      && !jobs.some(job => job.kind === "subagent" && job.childSessionID === id));
    return [...jobs.map(job => {
      if (job.kind !== "shell") return { id: job.id, kind: job.kind === "subagent" ? job.kind : "task" as const };
      const shell = data.shell.get(job.shellID);
      // One on a paired machine, whose file is `machine:path`, has its process there.
      const pid = shell?.file.startsWith("/") ? shell.pid : undefined;
      return { id: job.id, kind: job.kind, ...(job.persistent ? { serving: true as const } : {}), ...(pid ? { pid } : {}) };
    }), ...woken.map(id => ({ id, kind: "subagent" as const }))].slice(0, 64);
  }

  /** The jobs listed when the terminal last connected: a server started anew runs none of them. */
  const before = new Set<string>();

  /** Asks the server again what each session told of runs in the background: the terminal goes on listing
   * what a server that is gone ran. */
  function refresh() { for (const session of [left, ...followed.keys()]) if (session) ask(session); }

  function ask(session: string) {
    try {
      data.job?.invalidate(session);
      void data.job?.sync(session).catch(() => { /* A version without them, or the next connection asks. */ });
    } catch { /* As above. */ }
  }

  function status(session: string | undefined): Status {
    if (!session) return { active: false, completed: false, failed: false, approvals: 0, questions: 0,
      ...(session === undefined ? { unknown: true, detail: UNKNOWN } : { detail: READY }) };
    const active = data.session.status(session) === "running";
    if (active) ran.set(session, ran.get(session));
    const ended = !active && ran.has(session);
    let turn: string | undefined;
    let tool = false, retry = false, answered = false, last = true;
    // How the turn ended is a message of its own, there with its end; the session's `outcome` comes later.
    // A server that shut down leaves none, and one still loading has none yet.
    let outcome: string | undefined, end: string | undefined, error: string | undefined;
    const messages = data.session.message.list(session);
    for (let index = messages.length - 1; index >= 0; index--) {
      const message = messages[index];
      if (message.type === "idle" && last) {
        outcome = message.outcome;
        end = message.id;
        error = message.error?.type;
        last = false;
      } else if (message.type === "assistant") {
        if (last) {
          outcome = "interrupted";
          retry = message.retry !== undefined;
          tool = message.content.some(part => part.type === "tool" && part.state.status === "running");
        }
        last = false;
        answered = true;
      } else if (message.type === "user") {
        // Listed a moment before its turn runs: until then the turn before it is the last.
        if (ended && last && message.id !== ran.get(session)) continue;
        if (active) ran.set(session, message.id);
        if (last) outcome = "interrupted";
        // The prompt the last reply answers names the turn; one with no reply yet names none.
        if (answered && turnId(message.id)) turn = message.id;
        break;
      }
    }
    const failed = ended && outcome === "failed" ? failure(error) : undefined, interrupted = ended && outcome === "interrupted";
    const completed = !!failed || ended && outcome === "succeeded";
    const allowing = approvals(session), asking = forms(session);
    const waiting = allowing.length ? allowing : asking;
    const events = waiting.length ? waiting.map(({ id }) => id) : completed ? [end!] : [];
    return { active, completed, failed: false, turn, events, background: background(session, active), approvals: allowing.length, questions: asking.length,
      detail: active ? retry ? "Retrying provider request" : tool ? "Tool running" : "Working"
        : interrupted ? INTERRUPTED : completed ? COMPLETE : READY, ...failed };
  }

  function observe() {
    const session = shown();
    // Its first session is told of once it has the launch's model.
    if (starting) return arrived?.(session);
    if (wanted && session !== undefined && (session || !resumes())) return void start(session, wanted);
    // Started to show a session that is still loading: nothing is known yet.
    if (session === undefined && !observed) return;
    observed = true;
    const now = status(session);
    if (session !== left) {
      pending = undefined; retired.clear();
      if (left) followed.set(left, { wakes: true });
      if (session) followed.delete(session);
    }
    left = session;
    if (session) missed = undefined;
    reporter.publish(session ?? "", now);
    for (const id of followed.keys()) follow(id);
    arrived?.(session);
  }

  /** Gives the terminal's first session the launch's model: the one it was started for, else a new one,
   * for whatever is typed there runs what the session has. */
  async function start(session: string, model: Model) {
    starting = true;
    wanted = undefined;
    try {
      if (session) await bounded(signal => client.session.switchModel({ sessionID: session, model }, { signal }), START_MS);
      else await begin(model, START_MS);
    } catch {
      missed = { model, over: JSON.stringify(selected()) };
      try {
        ui.toast.show({ variant: "warning", title: "Vendetta",
          message: `This conversation is not on ${model.providerID}/${model.id}, which it was started with: pick it with /models` });
      } catch { /* It shows none. */ }
    } finally {
      starting = false;
      // As a change `update` runs for: it follows only what it read last.
      bear(count => count + 1);
    }
  }

  const works = (status: Status) => status.active || status.approvals + status.questions > 0 || !!status.background?.some(work => !work.serving);

  /** Tells of a session the terminal left: no other may show it. */
  function follow(session: string, exits = false) {
    const now = status(session), of = followed.get(session)!;
    if (works(now)) {
      clearTimeout(of.timer);
      of.timer = undefined;
      of.wakes = !now.active && now.approvals + now.questions === 0;
    } else if (of.wakes && !exits) {
      of.timer ??= setTimeout(() => { of.wakes = false; update(); }, WOKEN_MS).unref();
      return;
    } else followed.delete(session);
    reporter.tell(session, now, data.session.get(session)?.title ?? "");
  }

  function update() {
    try { if (!disposed) { born(); observe(); } } catch { /* Never break the terminal. */ }
  }

  /** The agent, only while the screen still shows the session its record names. */
  function identity(): Identity | null {
    if (disposed) return null;
    const current = reporter.identity();
    return current && current.session_id === shown() ? current : null;
  }

  function current(expected: Identity): string {
    if (!identity() || !reporter.matches(expected)) throw rejection("stale_identity");
    return expected.session_id;
  }

  /** A form as a question, or null for one only its terminal can answer. */
  function asked(form: FormInfo): Question | null {
    if (form.metadata?.kind !== "question") return null;
    const fields = form.fields.flatMap(field =>
      (field.type === "string" || field.type === "multiselect") && !field.when?.length && !field.hidden ? [field] : []);
    if (fields.length !== form.fields.length) return null;
    return normalize(fields.map(field => ({ id: field.key, question: field.description ?? "", header: field.title ?? "",
      options: (field.options ?? []).map(option => ({ label: option.label, description: option.description ?? "" })),
      multi: field.type === "multiselect", custom: field.custom === true })));
  }

  /** The waiting forms, as the service has them now. */
  async function listed(session: string): Promise<FormInfo[]> {
    const members = family(session);
    // One request for each folder its family works in, almost always one: it may have had many subagents.
    const folders = new Set(members.flatMap(id => data.session.get(id)?.location.directory ?? []));
    const lists = await Promise.all([...folders].map(directory =>
      bounded(signal => client.form.list({ location: { directory } }, { signal }))));
    return lists.flatMap(list => list.data).filter(form => members.includes(form.sessionID)) as FormInfo[];
  }

  async function inspect() {
    const owner = identity();
    if (!owner) throw rejection("stale_identity");
    const session = owner.session_id;
    const waiting = await listed(session);
    if (identity()?.session_id !== session) throw rejection("stale_identity");
    for (const id of retired) if (!waiting.some(form => form.id === id)) retired.delete(id);
    // Permissions are never inspectable or answerable through this channel.
    const candidates = approvals(session).length ? [] : waiting.filter(form => !retired.has(form.id));
    const form = candidates.find(form => form.id === pending?.form.id) ?? candidates[0];
    if (!form) { pending = undefined; return { question: null, images_supported: true }; }
    const fingerprint = JSON.stringify(form);
    if (pending?.fingerprint !== fingerprint) {
      const question = asked(form);
      pending = question ? { form, fingerprint, question } : undefined;
    }
    return { question: pending?.question ?? null, images_supported: true };
  }

  /** Runs one change of the session at a time; a failure after `dispatched` is never retried. */
  async function mutate<T>(run: (dispatched: () => void) => Promise<T>): Promise<T> {
    if (mutating) throw rejection("busy");
    mutating = true;
    let sent = false;
    try { return await run(() => { sent = true; }); }
    catch (error) { throw sent ? new Error("internal") : preflightRejection(error); }
    finally { mutating = false; }
  }

  const answer = (request: Request) => mutate(async dispatched => {
    const active = pending;
    const session = current(request.identity);
    if (!active || active.question.id !== request.question_id) throw rejection("stale_question");
    if (request.cancel === true && request.answers !== undefined) throw rejection("invalid_answer");
    const answers = request.cancel === true ? undefined : answersFor(request, active.question);
    const waiting = await listed(session);
    current(request.identity);
    if (pending !== active || approvals(session).length
      || !waiting.some(form => form.id === active.form.id && JSON.stringify(form) === active.fingerprint)) {
      pending = undefined;
      throw rejection("stale_question");
    }
    const target = { sessionID: active.form.sessionID, formID: active.form.id };
    retired.add(active.form.id);
    pending = undefined;
    dispatched();
    await bounded<unknown>(signal => answers === undefined ? client.session.form.cancel(target, { signal })
      : client.session.form.reply({ ...target, answer: Object.fromEntries(active.form.fields.map((field, index) =>
        [field.key, field.type === "multiselect" ? answers[index] : answers[index][0]])) }, { signal }));
  });

  /** Whether the session takes a prompt or an interrupt: never past an approval or a question. */
  async function free(request: Request): Promise<string> {
    const session = current(request.identity);
    const waiting = await listed(session);
    current(request.identity);
    if (approvals(session).length || waiting.length) throw rejection("busy");
    return session;
  }

  /** What a message starting with `/` runs, as this terminal's own prompt finds it: one of the
   * terminal's commands, or one of the service's (the owner's own, MCP servers'). Null for a prompt. */
  async function slash(session: string, text: string): Promise<{ here?: () => unknown; service?: { name: string; text: string } } | null> {
    const [, name, input = ""] = /^\/(\S+)(?:\s([^]*))?$/.exec(text.trimStart()) ?? [];
    if (!name) return null;
    // A dialog hides the commands: `/new` would go to the model as a prompt.
    if (context.keymap.mode.current() !== "base") throw rejection("busy");
    const command = context.keymap.commands().find(({ slash }) => slash?.name === name || slash?.aliases?.includes(name));
    if (command?.slash?.arguments) return { here: () => command.run(input) };
    if (command && !input.trim()) return { here: () => command.run() };
    const { command: known } = data.location;
    const location = data.session.get(session)?.location ?? here();
    if (!known.list(location)) await bounded(() => known.sync(location));
    return known.list(location)?.some(each => each.name === name) ? { service: { name, text: input } } : null;
  }

  /** Where the start screen's next session is created. */
  const here = () => context.location ?? data.location.default();

  /** Refuses to leave a start screen whose prompt holds text: that stays behind there, and what is
   * still being typed would go on in the session shown instead. Its prompt can be stashed only while
   * it holds some. */
  function unsent() {
    if (context.keymap.commands().some(({ id }) => id === "prompt.stash")) throw rejection("terminal_draft");
  }

  /** The model the start screen shows. */
  function selected(): Model | undefined {
    const model = ui.model.current();
    return model && { providerID: model.providerID, id: model.modelID, variant: model.variant };
  }

  /** Creates the session a first message starts and shows it, as the terminal's own prompt does. */
  async function begin(picked?: Model, ms?: number): Promise<string> {
    unsent();
    const now = selected();
    const model = picked ?? (missed?.over === JSON.stringify(now) ? missed?.model : now);
    const { id } = await bounded(signal => client.session.create({ location: here(), ...(model ? { model } : {}) }, { signal }), ms);
    try {
      // Another session may have come on screen meanwhile: the message was for this one.
      if (disposed || shown() !== "") throw rejection("stale_identity");
      unsent();
    } catch (error) {
      // Nothing shows it, and nothing will.
      void client.session.remove({ sessionID: id }).catch(() => { /* It stays, empty. */ });
      throw error;
    }
    // Once it is on screen the terminal gives it its environment, which its tools need.
    const visible = new Promise<void>(resolve => { arrived = session => { if (session === id) setImmediate(resolve); }; });
    try {
      ui.router.navigate({ type: "session", sessionID: id });
      await bounded(() => visible, ms);
    } finally { arrived = undefined; }
    if (shown() !== id) throw rejection("stale_identity");
    return id;
  }

  /** Queue a prompt natively: text alone, or text with its images; or run its slash command. */
  const submit = (request: Request) => mutate(async dispatched => {
    if (request.op === "image" ? !request.images : !request.text) throw rejection("stale_identity");
    const showing = await free(request);
    const command = request.op === "text" ? await slash(showing, request.text!) : null;
    current(request.identity);
    if (command?.here) {
      dispatched();
      // It may move the screen off this session (`/new`): the reply, which names it, goes first.
      setImmediate(async () => { try { await command.here!(); } catch { /* The terminal shows its own errors. */ } });
      return;
    }
    const sessionID = showing || await begin();
    dispatched();
    if (command?.service) {
      const { service } = command;
      await bounded(signal => client.session.command({ sessionID, ...service }, { signal }));
      return showing ? undefined : "moved";
    }
    await bounded(signal => client.session.prompt({ sessionID, text: request.text ?? "",
      files: (request.images ?? []).map(image => ({ uri: `data:${image.mime_type};base64,${image.data}` })) }, { signal }));
    return showing ? undefined : "moved";
  });

  /** End the running turn natively, as Escape does. */
  const interrupt = (request: Request) => mutate(async dispatched => {
    const sessionID = await free(request);
    if (!sessionID || data.session.status(sessionID) !== "running") throw rejection("idle");
    dispatched();
    await bounded(signal => client.session.interrupt({ sessionID, resume: true }, { signal }));
  });

  /** Stop all its session runs, whatever that waits on: its turn, its subagents, and the commands
   * and other jobs it left in the background, whose end would wake it again. */
  const end = async (request: Request) => {
    const session = current(request.identity);
    if (!session) return;
    const location = data.session.get(session)?.location;
    await bounded(async signal => {
      const stop = (sessionID: string) => client.session.interrupt({ sessionID }, { signal });
      // First, so nothing starts another job meanwhile.
      await stop(session);
      const members = family(session);
      const ending = async () => {
        // An experimental call may be gone in a later version: the rest ends all the same.
        const [jobs, shells] = await Promise.allSettled([
          (async () => client.experimental.job.list({ sessionID: session, descendants: true, status: "running" }, { signal }))(),
          client.shell.list({ location }, { signal }),
        ]);
        await Promise.allSettled([
          ...members.filter(id => id !== session && data.session.status(id) === "running").map(stop),
          // `quiet`: none tells the session it ended.
          ...(jobs.status === "fulfilled" ? jobs.value : []).map(({ id }) => client.experimental.job.cancel({ id, quiet: true }, { signal })),
          // A command the owner ran with `!` is no job.
          ...(shells.status === "fulfilled" ? shells.value.data : [])
            .filter(shell => shell.status === "running" && members.some(id => id === shell.metadata.sessionID))
            .map(({ id }) => client.shell.remove({ id, location }, { signal })),
        ]);
      };
      // A command slow to end never keeps the last stop from being sent.
      let timer: NodeJS.Timeout;
      await Promise.race([ending(), new Promise<void>(resolve => { timer = setTimeout(resolve, 1000); })]);
      clearTimeout(timer!);
      await stop(session);
    });
  };

  /** The subagents its session runs now. */
  function subagents(): Subagent[] {
    const session = shown();
    return session ? family(session).filter(id => id !== session && data.session.status(id) === "running")
      .flatMap(id => {
        const info = data.session.get(id);
        const waits = approvals(id).length + forms(id).length > 0;
        return info ? [{ id, description: info.title ?? info.agent ?? "Subagent", kind: info.agent,
          model: info.model?.id, started_ms: info.time.created, status: waits ? "waiting" as const : "running" as const }] : [];
      }) : [];
  }

  // A quick first turn may end before its session is on screen.
  const unlisten = [
    data.on("session.execution.started", event => { ran.set(event.data.sessionID, ran.get(event.data.sessionID)); }),
    data.on("session.created", ({ data: { sessionID, parentID } }) => {
      if (!parentID) return;
      children.set(sessionID, parentID);
      bear(count => count + 1);
    }),
    data.on("session.deleted", ({ data: { sessionID } }) => { children.delete(sessionID); }),
    data.on("server.connected", () => {
      before.clear();
      for (const session of [left, ...followed.keys()]) if (session)
        for (const { id } of background(session, true) ?? []) before.add(id);
      if (before.size) refresh();
    }),
    // It lists them until it has told the session of each that is gone, a moment after it connects.
    data.on("session.inbox.enqueued", ({ data: { sessionID, item } }) => {
      if (item.type !== "synthetic") return;
      if ([left, ...followed.keys()].some(session => session && family(session).includes(sessionID)
        && background(session, true)?.some(({ id }) => before.has(id)))) refresh();
    }),
  ];
  // Everything `observe` reads is the terminal's own live state: it runs again when any of it changes.
  const stop = createRoot(dispose => {
    createEffect(update);
    return dispose;
  });
  return () => {
    stop();
    for (const end of unlisten) end();
    try { for (const session of [...followed.keys()]) follow(session, true); } catch { /* As in `update`. */ }
    if (left) reporter.publish(left, status(left), true);
    disposed = true;
    reporter.remove();
  };
}

export default { id: "vendetta.terminal", setup };
