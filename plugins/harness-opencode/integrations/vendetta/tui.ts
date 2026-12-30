// Vendetta in OpenCode 2's terminal. The terminal is a client of a background service that
// other terminals share, and this runs in the terminal's own process: the session it shows is
// its route, so its state, questions, and prompts are never another terminal's.
// API: `@opencode/plugin/tui` 2.6 (opencode.ai/docs/build/plugins/cli).
import { randomBytes } from "node:crypto";
import { createEffect, createRoot, createSignal } from "solid-js";
import type { Plugin } from "@opencode/plugin/tui";
import type { FormInfo } from "@opencode/client";
import { callKey, createInteractiveBridge, preflightRejection, rejection } from "../.vendetta/interactive.ts";
import type { DialogEnd, Identity, InteractiveBridge, Question, Request } from "../.vendetta/interactive.ts";
import { createReporter } from "../.vendetta/reporter.ts";
import type { Status } from "../.vendetta/reporter.ts";
import { callID, createTranscripts } from "../.vendetta/transcript.ts";
import type { Listed } from "../.vendetta/transcript.ts";

const READY = "Ready for a prompt";
/** An id a record may name a turn by. */
const NAME = /^[\w.:-]{1,64}$/;
/** How long a message's request is answered within: the worker waits 10 s. */
const ANSWERED = Number(process.env.VENDETTA_TEST_OPENCODE_ANSWER_MS) || 8500;

/** Why a turn failed, by OpenCode 2's type of its error. In words of its own, as the error's may quote
 * the conversation. */
const CAUSES: Record<string, string> = {
  "provider.auth": "login refused, sign in again with /connect",
  "provider.go-access": "the model's account does not include it",
  "provider.go-active": "the model's account does not include it",
  "provider.rate-limit": "the provider takes no more requests for now",
  "provider.quota": "the model's account is out of credit",
  "provider.free-limit": "the model's usage limit is reached",
  "provider.go-limit": "the model's usage limit is reached",
  "provider.budget-limit": "the model's usage limit is reached",
  "provider.model-budget-limit": "the model's usage limit is reached",
  "provider.chatgpt-limit": "the model's usage limit is reached",
  "provider.chatgpt-workspace-limit": "the model's usage limit is reached",
  "provider.transport": "the connection to the provider failed",
  "provider.timeout": "the provider did not answer in time",
  "provider.internal": "the provider had an error of its own",
  "provider.invalid-request": "the provider refused the request",
  "provider.unsupported-operation": "the model cannot do what the turn asked of it",
  "provider.no-route": "the model is not available",
  "provider.content-filter": "the provider's content filter stopped it",
  "provider.invalid-output": "the model's reply could not be read",
  "empty-response": "the model's reply was empty",
  "output-limit": "the model's reply was too long",
  "compaction.failed": "the conversation could not be shortened to fit the model",
};

/** A provider call bounded by 1.5 s. */
async function bounded<T>(run: (signal: AbortSignal) => Promise<T>, ms = 1500): Promise<T> {
  const controller = new AbortController();
  let timer: NodeJS.Timeout;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => { controller.abort(); reject(new Error("internal")); }, ms);
    timer.unref?.();
  });
  try { return await Promise.race([run(controller.signal), timeout]); }
  finally { clearTimeout(timer!); }
}

/** A new message's id, as OpenCode makes them: in the order of time. */
const messageID = () => `msg_${(BigInt(Date.now()) << 12n).toString(16).slice(-12)}${randomBytes(7).toString("hex")}`;

/** `asked` as Vendetta takes a question, or null when it cannot be shown whole. */
function normalize(asked: { id: string; question: string; header: string; options: { label: string; description: string }[]; multi: boolean; custom: boolean }[]): Question | null {
  if (asked.length < 1 || asked.length > 16) return null;
  const questions: Question["questions"] = [];
  for (const item of asked) {
    if (item.options.length > 16) return null;
    const options: Question["questions"][number]["options"] = [];
    const labels = new Set<string>();
    for (const option of item.options) {
      if (!option.label || [...option.label].length > 128 || labels.has(option.label)) return null;
      labels.add(option.label);
      options.push({ label: option.label, description: option.description });
    }
    questions.push({ id: item.id, question: item.question, header: item.header, options, multi: item.multi, custom: item.custom });
  }
  const result = { id: randomBytes(16).toString("hex"), questions };
  return Buffer.byteLength(JSON.stringify(result)) <= 64 * 1024 ? result : null;
}

/** Each question's chosen labels and typed answer, in its order; an answer that does not fit it is refused. */
function answersFor(request: Request, question: Question): string[][] {
  if (!Array.isArray(request.answers) || request.answers.length !== question.questions.length)
    throw rejection("invalid_answer");
  return question.questions.map((item, index) => {
    const answer = request.answers![index];
    if (!answer || answer.id !== item.id || !Array.isArray(answer.selected_options)
      || answer.selected_options.some(label => typeof label !== "string")
      || new Set(answer.selected_options).size !== answer.selected_options.length
      || answer.selected_options.some(label => !item.options.some(option => option.label === label))
      || answer.note !== undefined
      || answer.custom_input !== undefined && (typeof answer.custom_input !== "string"
        || !item.custom || !answer.custom_input.trim() || Buffer.byteLength(answer.custom_input) > 16 * 1024))
      throw rejection("invalid_answer");
    const selected = item.options.filter(option => answer.selected_options.includes(option.label)).map(option => option.label);
    if (answer.custom_input !== undefined) {
      if (selected.includes(answer.custom_input)) throw rejection("invalid_answer");
      selected.push(answer.custom_input);
    }
    if (!item.multi && selected.length !== 1) throw rejection("invalid_answer");
    return selected;
  });
}

function setup(context: Plugin.Context) {
  const { client, data, ui } = context;
  /** The sessions that ran since this terminal started, each with the newest prompt it ran with: a turn
   * that ended meanwhile is news, an old one is not. */
  const ran = new Map<string, string | undefined>();
  /** The subagents' sessions the terminal was told of, each with the one it works for: until it has loaded
   * one, it lists that in no family. */
  const children = new Map<string, string>();
  const [born, bear] = createSignal(0);
  const retired = new Set<string>();
  let disposed = false;
  let mutating = false;
  /** The session whose message OpenCode has not taken yet, though its request was answered. */
  let waiting: string | undefined;
  let left: string | undefined;
  let bridge: InteractiveBridge | undefined;
  /** Its bridge takes requests, or never will. */
  let listening = false;
  /** Told of each session that comes on screen. */
  let arrived: ((session: string | undefined) => void) | undefined;
  let pending: { form: FormInfo; fingerprint: string; question: Question } | undefined;
  const reporter = createReporter();
  const transcripts = createTranscripts({
    messages: input => bounded(signal => client.message.list(input, { signal }), 10000) as Promise<{ data: Listed[]; cursor?: { next?: string } }>,
    inbox: sessionID => bounded(signal => client.session.inbox.list({ sessionID }, { signal }), 10000),
    directory: id => data.session.get(id)?.location.directory,
    shows: id => shown() === id,
  });
  /** The permissions asked for, and those allowed, the newest last: a conversation says of refused ones alone. */
  const asking = new Map<string, { session: string; call: string; tool: string }>();
  let allowed: (DialogEnd & { session: string })[] = [];
  /** Set until the process is asked for again, as it could not be named. */
  let unnamed: NodeJS.Timeout | undefined;
  let wait = Number(process.env.VENDETTA_TEST_OPENCODE_NAME_MS) || 1000;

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

  /** The jobs its session left running, subagents' too: none in a version without them, as they are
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
      return { id: job.id, kind: job.kind, ...(job.persistent ? { serving: true as const } : {}), ...(pid ? { commands: [pid] } : {}) };
    }), ...woken.map(id => ({ id, kind: "subagent" as const }))].slice(0, 64);
  }

  function status(session: string | undefined): Status {
    if (session === undefined) return { state: "unknown", activity: "started", detail: "Which conversation it shows is not known yet" };
    if (!session) return { state: "idle", activity: "started", detail: READY };
    const active = data.session.status(session) === "running";
    if (active) ran.set(session, ran.get(session));
    const ended = !active && ran.has(session);
    let turn: string | undefined;
    let tool = false, retry = false, answered = false, last = true;
    // How the turn ended is a message of its own, there with its end; the session's `outcome` comes later.
    // A server that shut down leaves none, and one still loading has none yet.
    let outcome: string | undefined, error: string | undefined, end: string | undefined;
    const messages = data.session.message.list(session);
    for (let index = messages.length - 1; index >= 0; index--) {
      const message = messages[index];
      if (message.type === "idle" && last) {
        outcome = message.outcome;
        error = message.error?.type;
        end = message.id;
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
        if (answered && NAME.test(message.id)) turn = message.id;
        break;
      }
    }
    const work = background(session, active);
    const more = { ...(turn ? { turn } : {}), ...(work?.length ? { background: work } : {}) };
    if (approvals(session).length) return { state: "approval", activity: "approval", detail: "Permission requested", ...more };
    if (forms(session).length) return { state: "input", activity: "input", detail: "Question needs an answer", question_pending: true, ...more };
    if (active) return { state: "running", activity: "working", detail: retry ? "Retrying provider request" : tool ? "Tool running" : "Working", ...more };
    if (waiting === session) return { state: "running", activity: "working", detail: "OpenCode is still loading", ...more };
    if (ended && outcome === "failed") {
      const cause = error !== undefined && Object.hasOwn(CAUSES, error) ? CAUSES[error] : undefined;
      return { state: "input", activity: "error", detail: `Agent error · ${cause ?? "needs attention"}`,
        // Its login is read again for each request: signing in again needs no new process.
        ...(error === "provider.auth" ? { auth_failed: { login_renewed: false } } : {}), ...more,
        // Its end names it, the same in each terminal: the prompt may have had no reply, or an earlier turn fail on it.
        ...(end !== undefined && NAME.test(end) ? { turn: end } : {}) };
    }
    if (ended && outcome === "succeeded") return { state: "input", activity: "completed", detail: "Turn complete · ready for you", ...more };
    return { state: "idle", activity: "started", detail: ended && outcome === "interrupted" ? "Interrupted" : READY, ...more };
  }

  function observe() {
    const session = shown();
    // Started to show a session that is still loading: nothing is known yet.
    if (session === undefined && left === undefined) return;
    if (unnamed) return;
    if (!reporter.known()) {
      unnamed = setTimeout(() => { unnamed = undefined; bear(count => count + 1); }, wait);
      unnamed.unref?.();
      wait = Math.min(wait * 2, 60000);
      return;
    }
    if (session !== left) { pending = undefined; retired.clear(); }
    left = session;
    if (session) transcripts.follow(session);
    if (!bridge) {
      bridge = createInteractiveBridge({ identity, inspect, answer, image: submit, text: submit, interrupt, end });
      void bridge.ready.then(() => { listening = true; bear(count => count + 1); });
    }
    // Read as ready, it is sent messages at once.
    if (!listening) return;
    reporter.publish(session ?? "", status(session));
    arrived?.(session);
  }

  function update() {
    try { if (!disposed) { born(); observe(); } } catch { /* Never break the terminal. */ }
  }

  /** The agent, only while the screen still shows the session its record names. */
  function identity(): Identity | null {
    return disposed ? null : reporter.identity(shown());
  }

  function current(expected: Identity): string {
    if (identity()?.session_id !== expected.session_id) throw rejection("stale_identity");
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
    const told = {
      images_supported: true,
      // The records name the messages they became themselves.
      rows: [], deliveries: transcripts.dropped().map(id => ({ id, state: "cancelled" as const })),
      dialog_ends: allowed.filter(end => end.session === session).map(({ session: _, ...end }) => end),
    };
    if (!form) { pending = undefined; return { question: null, ...told }; }
    const fingerprint = JSON.stringify(form);
    if (pending?.fingerprint !== fingerprint) {
      const question = asked(form);
      pending = question ? { form, fingerprint, question } : undefined;
    }
    const tool = form.metadata?.tool as { messageID?: string; id?: string } | undefined;
    return { question: pending?.question ?? null, ...told,
      ...(tool?.messageID && tool.id ? { question_call: callKey(callID(tool.messageID, tool.id)) } : {}) };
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

  /** Where the start screen's next session is created. */
  const here = () => context.location ?? data.location.default();

  /** Refuses to leave a start screen whose prompt holds text: that stays behind there, and what is
   * still being typed would go on in the session shown instead. Its prompt can be stashed only while
   * it holds some. */
  function unsent() {
    if (context.keymap.commands().some(({ id }) => id === "prompt.stash")) throw rejection("terminal_draft");
  }

  /** Creates the session a first message starts and shows it, as the terminal's own prompt does. It has no
   * model yet: `choose` gives it one. */
  async function begin(): Promise<string> {
    unsent();
    const { id } = await bounded(signal => client.session.create({ location: here() }, { signal }), 4000);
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
      await bounded(() => visible);
    } finally { arrived = undefined; }
    if (shown() !== id) throw rejection("stale_identity");
    return id;
  }

  /** Gives a session begun here the start screen's model, which may be the owner's pick, once that is certain:
   * while the server loads its plugins the terminal lists fewer models, and shows another in place of one not
   * listed yet. Where this cannot tell, the server picks, by the config and only once they are loaded. */
  async function choose(sessionID: string) {
    // It answers about a command it does not have once its plugins are loaded.
    const loaded = await client.session.command({ sessionID, name: "vendetta.none", text: "" })
      .then(() => false, error => error?._tag === "CommandNotFoundError");
    // The config's own list is there, and in no type.
    const { agent, model, config } = data.location as typeof data.location & { config?: typeof data.location.model };
    if (!loaded || !config) return;
    await Promise.all([config, agent, model].map(list => { list.invalidate(here()); return list.sync(here()); }));
    const chosen = ui.model.current();
    const { data: own } = await client.model.default({ location: here() });
    // Given one, the session says that it switched to it: not where the server picks the same.
    if (!chosen || own?.providerID === chosen.providerID && own.id === chosen.modelID && !chosen.variant
      && !agent.list(here())?.some(each => each.model && !each.hidden && each.mode !== "subagent")) return;
    await client.session.switchModel({ sessionID,
      model: { providerID: chosen.providerID, id: chosen.modelID, variant: chosen.variant } });
  }

  /** Has the session take a prompt. Never aborted, as OpenCode drops one it still prepares: that takes long while
   * plugins load, or with large pictures. Its id makes asking again safe, as OpenCode takes each once. */
  async function deliver(sessionID: string, begun: boolean, request: Request) {
    const name = request.request;
    // Kept with the message, which the model does not see: its record names it.
    const prompt = { id: messageID(), sessionID, text: request.text ?? "", ...(name ? { metadata: { vendetta: name } } : {}),
      files: (request.images ?? []).map(image => ({ uri: `data:${image.mime_type};base64,${image.data}` })) };
    for (let tries = 1; ; tries++) {
      try {
        if (begun) await choose(sessionID);
        await client.session.prompt(prompt);
        if (name) transcripts.given(name, sessionID, prompt.id);
        return;
      } catch (error) {
        if (disposed || tries === 3) {
          // It may have it all the same.
          if (name) transcripts.given(name, sessionID, prompt.id);
          throw error;
        }
        await new Promise(resolve => setTimeout(resolve, 500));
      }
    }
  }

  /** Queue a prompt natively: text alone, or text with its images. */
  const submit = (request: Request) => mutate(async dispatched => {
    const by = Date.now() + ANSWERED;
    if (request.op === "image" ? !request.images : !request.text) throw rejection("stale_identity");
    if (waiting) throw rejection("busy");
    const showing = await free(request);
    const sessionID = showing || await begin();
    dispatched();
    const delivery = deliver(sessionID, !showing, request);
    try { await bounded(() => delivery, by - Date.now()); }
    catch (error) {
      waiting = sessionID;
      const tell = () => bear(count => count + 1);
      void delivery.catch(() => { /* Its answer said that this is not known. */ }).finally(() => { waiting = undefined; tell(); });
      setImmediate(tell);
      throw error;
    }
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

  // A quick first turn may end before its session is on screen.
  const unlisten = [
    data.on("session.execution.started", event => { ran.set(event.data.sessionID, ran.get(event.data.sessionID)); }),
    data.on("session.created", ({ data: { sessionID, parentID } }) => {
      if (!parentID) return;
      children.set(sessionID, parentID);
      bear(count => count + 1);
    }),
    data.on("session.deleted", ({ data: { sessionID } }) => { children.delete(sessionID); transcripts.forget(sessionID); }),
    ...([
      "session.inbox.delivered", "session.inbox.cancelled", "session.shell.started", "session.skill.activated", "session.synthetic",
      "session.step.streamed", "session.step.ended", "session.step.failed", "session.tool.success", "session.tool.failed",
      "session.execution.succeeded", "session.execution.failed", "session.execution.interrupted",
    ] as const).map(type => data.on(type, event => transcripts.sync(event.data.sessionID))),
    data.on("permission.asked", ({ data: { id, sessionID, action, source } }) => {
      if (source?.type === "tool") asking.set(id, { session: sessionID, call: callID(source.messageID, source.id), tool: action });
    }),
    data.on("permission.replied", ({ data: { requestID, reply } }) => {
      const asked = asking.get(requestID);
      asking.delete(requestID);
      // `--auto` allows each by itself.
      if (!asked || reply === "reject" || process.argv.includes("--auto")) return;
      allowed = [...allowed.filter(end => end.call !== asked.call), { ...asked, allowed: true, at_ms: Date.now(), owner: false }].slice(-64);
    }),
  ];
  // Everything `observe` reads is the terminal's own live state: it runs again when any of it changes.
  const stop = createRoot(dispose => {
    createEffect(update);
    return dispose;
  });
  return async () => {
    const last = transcripts.close();
    stop();
    clearTimeout(unnamed);
    for (const end of unlisten) end();
    disposed = true;
    bridge?.close();
    reporter.remove();
    // OpenCode waits for this.
    await last;
  };
}

export default { id: "vendetta.terminal", setup };
