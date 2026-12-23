// Vendetta's OpenCode plugin: for OpenCode 1, whose terminal runs it, its observer and private
// native input bridge (`server`); for OpenCode 2, whose background server runs it, `setup`.
// History remains content-free.
// API: opencode.ai/docs/plugins and anomalyco/opencode@830d5eb5354874105cc31599635a80c1662609e8.
import { join } from "node:path";
import type { Hooks, PluginInput } from "@opencode-ai/plugin";
import { createInteractiveBridge, preflightRejection, rejection } from "./.vendetta/interactive.ts";
import type { Identity, Question, Request } from "./.vendetta/interactive.ts";
import {
  COMPLETE, FIRST, INTERRUPTED, READY, answersFor, bounded, createReporter, failure, gatewayOf, identifier, normalize,
  record, toolFolders, turnId, workflowReader,
} from "./.vendetta/opencode.ts";
import type { QuestionRequest, OpencodeClient, OpencodeClientConfig } from "@opencode-ai/sdk/v2/client";
import type { Status } from "./.vendetta/opencode.ts";
import { setup } from "./.vendetta/opencode-server.ts";

type Session = {
  active: boolean; completed: boolean; failed: boolean; detail: string; imageReserved: boolean;
  approvals: Set<string>; questions: Set<string>;
  /** The prompt the latest assistant message answers (its `parentID`): the turn, across a brief idle. */
  turn?: string;
  /** The newest user message seen. A turn that does not answer it is not published. */
  prompt?: string;
  /** The newest turn cleared: a late reply to it or an older prompt names no turn. */
  superseded?: string;
  /** The turn or prompt the last running spell ended on. */
  ended?: string;
  /** The id of the newest reply since the last running spell began, which names how this one ends. */
  reply?: string;
  /** The newest reply before that spell: its later updates name nothing. */
  answered?: string;
  title?: string; refused?: boolean;
  /** The reply that found the conversation too long, until a newer one shows the turn went on. */
  overflow?: string;
};

/** Ends the turn the next prompt may follow, keeping its id as the floor replies must clear. */
function supersede(current: Session, submitted = false) {
  // A prompt this plugin submits is newer than every prompt seen so far; one that
  // arrived before a `busy` may be the new turn's own, so only a spell's end counts.
  for (const id of [current.turn, current.ended, submitted ? current.prompt : undefined])
    if (id !== undefined && (current.superseded === undefined || id > current.superseded)) current.superseded = id;
  current.turn = undefined;
  current.answered = current.reply ?? current.answered;
  current.reply = undefined;
}

/** A running spell ends: what it answered is the newest the next prompt must clear. */
function settle(current: Session) {
  if (!current.active) return;
  for (const id of [current.turn, current.prompt])
    if (id !== undefined && (current.ended === undefined || id > current.ended)) current.ended = id;
}
type Observation = {
  type: string; session: string; parent?: string; request?: string; status?: string; turn?: string; message?: string; title?: string;
  /** Of a failure: its error's name, and its HTTP status. */
  error?: string; code?: number;
};

/** OpenCode 2's type of an error of OpenCode 1. */
function errorType({ error, code }: Observation): string | undefined {
  switch (error) {
    case "ProviderAuthError": return "provider.auth";
    case "MessageOutputLengthError": return "output-limit";
    case "ContentFilterError": return "provider.content-filter";
    case "StructuredOutputError": return "provider.invalid-output";
    case "APIError":
      return code === undefined ? undefined : code === 401 ? "provider.auth" : code === 402 ? "provider.quota"
        : code === 408 || code === 504 ? "provider.timeout" : code === 429 ? "provider.rate-limit"
        : code >= 500 ? "provider.internal" : code >= 400 ? "provider.invalid-request" : undefined;
  }
}

// Each folder Vendetta registered adds its skills to `skills.paths` and its gateway entry
// to `mcp`, unless the owner's config already names one `vendetta`.
function addTools(config: Record<string, any>) {
  for (const dir of toolFolders()) {
    try {
      const paths: string[] = Array.isArray(config.skills?.paths) ? config.skills.paths : [];
      if (!paths.includes(join(dir, "skills"))) config.skills = { ...config.skills, paths: [...paths, join(dir, "skills")] };
    } catch { /* The skills are left out; the gateway entry still goes. */ }
    try {
      const command = gatewayOf(dir);
      if (!command || config.mcp?.vendetta !== undefined) continue;
      config.mcp = { ...config.mcp, vendetta: { type: "local", command, enabled: true } };
    } catch { /* A broken gateway entry never breaks OpenCode's other servers. */ }
  }
}

/** OpenCode 1 runs this in the terminal's own process, with its server. */
async function server({ client, directory }: PluginInput): Promise<Hooks> {
  // Server plugins run inside the local TUI's Bun Worker (same PID), or inside
  // `opencode serve`. Never use ppid: it would identify a shell, not the agent.
  // Remote/attached TUIs cannot be attributed to a pane by a server plugin.
  const sessions = new Map<string, Session>();
  const roots = new Map<string, boolean>();
  const deleted = new Set<string>();
  /** The sessions left for another while they worked, until they are done: their ends are told all the same. */
  const followed = new Set<string>();
  let session = "";
  let disposed = false;
  let queue = Promise.resolve();
  let nativeClient: OpencodeClient | undefined;
  const nativeFactory = await import("@opencode-ai/sdk/v2/client")
    .then(module => module.createOpencodeClient).catch(() => undefined);
  let pending: { native: QuestionRequest; fingerprint: string; question: Question } | undefined;
  let generation = 0;
  let mutating = false;
  const retired = new Set<string>();

  function revoke() { pending = undefined; generation++; }

  const reporter = createReporter(() => `opencode-${process.pid}.json`,
    () => session ? createInteractiveBridge({ identity, inspect, answer, image: submit, text: submit, interrupt }) : undefined);

  function identity(): Identity | null {
    const current = disposed || !session || roots.get(session) !== true ? null : reporter.identity();
    return current?.session_id === session ? current : null;
  }

  function matches(expected: Identity): boolean {
    return identity() !== null && reporter.matches(expected);
  }

  function sdk(): OpencodeClient {
    // PluginInput still exposes SDK v1. Reuse its exact in-process transport,
    // not serverUrl: a normal TUI need not listen on an HTTP port.
    if (nativeClient) return nativeClient;
    if (!("_client" in client) || !record(client._client) || typeof client._client.getConfig !== "function")
      throw rejection("unsupported");
    const value: unknown = client._client.getConfig();
    if (!record(value) || typeof value.fetch !== "function") throw rejection("unsupported");
    // Both installed SDK generations accept the same transport configuration.
    const config = value as OpencodeClientConfig;
    if (!nativeFactory) throw rejection("unsupported");
    return nativeClient = nativeFactory({ ...config,
      headers: Object.fromEntries(new Headers(config.headers as HeadersInit).entries()), directory });
  }

  function asked(native: QuestionRequest): Question | null {
    if (!identifier(native.id) || !identifier(native.sessionID) || !Array.isArray(native.questions)
      || native.tool !== undefined && (!record(native.tool)
        || !identifier(native.tool.messageID) || !identifier(native.tool.callID))
      || native.questions.some(item => !record(item)
        || item.multiple !== undefined && typeof item.multiple !== "boolean"
        || item.custom !== undefined && typeof item.custom !== "boolean")) return null;
    return normalize(native.questions.map((item, index) => ({ id: String(index), question: item.question,
      header: item.header, options: item.options, multi: item.multiple === true, custom: item.custom !== false })));
  }

  async function listed(api: OpencodeClient): Promise<QuestionRequest[]> {
    const result = await bounded(signal => api.question.list({ directory }, { signal, throwOnError: true }));
    if (!Array.isArray(result.data)) throw new Error("internal");
    return result.data;
  }

  async function inspect() {
    await queue;
    const owner = identity();
    if (!owner) throw rejection("stale_identity");
    const revision = generation;
    const api = await sdk();
    const requests = await listed(api);
    await queue;
    if (!matches(owner) || revision !== generation) throw rejection("stale_identity");
    const current = sessions.get(session)!;
    for (const id of retired) {
      if (!requests.some(item => item.sessionID === session && item.id === id)) retired.delete(id);
    }
    // Permissions are never inspectable or answerable through this channel.
    const candidates = current.approvals.size ? [] : requests.filter(item =>
      item.sessionID === session && !retired.has(item.id));
    const native = candidates.find(item => item.id === pending?.native.id) ?? candidates[0];
    if (!native) { pending = undefined; return { question: null, images_supported: true }; }
    const fingerprint = JSON.stringify(native);
    if (pending?.fingerprint !== fingerprint) {
      const question = asked(native);
      pending = question ? { native, fingerprint, question } : undefined;
    }
    return { question: pending?.question ?? null, images_supported: true };
  }

  async function answer(request: Request) {
    if (mutating) throw rejection("busy");
    mutating = true;
    let dispatched = false;
    try {
      await queue;
      const active = pending;
      const revision = generation;
      if (!matches(request.identity) || !active || active.question.id !== request.question_id)
        throw rejection("stale_question");
      const answers = request.cancel === true ? undefined : answersFor(request, active.question);
      if (request.cancel === true && request.answers !== undefined) throw rejection("invalid_answer");
      const api = await sdk();
      const requests = await listed(api);
      await queue;
      const stillLive = requests.some(item => item.sessionID === session && item.id === active.native.id
        && JSON.stringify(item) === active.fingerprint);
      if (!matches(request.identity) || revision !== generation || pending !== active || !stillLive
        || sessions.get(session)?.approvals.size) {
        revoke();
        throw rejection("stale_question");
      }
      // Claim before dispatch; never retry an uncertain provider mutation.
      retired.add(active.native.id);
      revoke();
      dispatched = true;
      const receipt = await bounded(signal => request.cancel === true
        ? api.question.reject({ requestID: active.native.id, directory }, { signal, throwOnError: true })
        : api.question.reply({ requestID: active.native.id, directory, answers }, { signal, throwOnError: true }));
      if (receipt.data !== true) throw new Error("internal");
    } catch (error) {
      throw dispatched ? new Error("internal") : preflightRejection(error);
    } finally { mutating = false; }
  }

  /** Queue a prompt natively: text alone, or text with its images. */
  async function submit(request: Request) {
    if (mutating) throw rejection("busy");
    mutating = true;
    let dispatched = false;
    try {
      await queue;
      if (!matches(request.identity) || (request.op === "image" ? !request.images : !request.text))
        throw rejection("stale_identity");
      const revision = generation;
      const api = await sdk();
      const status = await bounded(signal => api.session.status({ directory }, { signal, throwOnError: true }));
      const requests = await listed(api);
      await queue;
      const current = sessions.get(session);
      if (!matches(request.identity) || revision !== generation) throw rejection("stale_identity");
      if (!current || current.imageReserved || current.approvals.size || current.questions.size
        || requests.some(item => item.sessionID === session))
        throw rejection("busy");
      // Native status omits idle sessions. Busy/retry sessions accept ordinary
      // prompts too; unknown or malformed status must still fail closed.
      const statuses: unknown = status.data;
      if (!record(statuses) || Array.isArray(statuses)) throw rejection("unavailable");
      const nativeStatus = statuses[session];
      if (nativeStatus !== undefined && (!record(nativeStatus) || Array.isArray(nativeStatus)
        || nativeStatus.type !== "idle" && nativeStatus.type !== "busy" && nativeStatus.type !== "retry"))
        throw rejection("unavailable");
      const parts: NonNullable<Parameters<OpencodeClient["session"]["promptAsync"]>[0]["parts"]> = [];
      if (request.text) parts.push({ type: "text", text: request.text });
      for (const image of request.images ?? []) {
        parts.push({ type: "file", mime: image.mime_type,
          url: `data:${image.mime_type};base64,${image.data}` });
      }
      // Keep uncertain submissions reserved independently of running state.
      // promptAsync adds this message to the native loop without cancelling it.
      current.imageReserved = true;
      // From idle this is a new turn, which no assistant message has named yet.
      if (!current.active) supersede(current, true);
      current.active = true; current.completed = false; current.failed = false; current.refused = false; current.detail = "Working";
      publish();
      dispatched = true;
      await bounded(signal => api.session.promptAsync({ sessionID: session, directory, parts },
        { signal, throwOnError: true }));
      current.imageReserved = false;
    } catch (error) {
      throw dispatched ? new Error("internal") : preflightRejection(error);
    } finally { mutating = false; }
  }

  /** End the running turn natively, as Escape does. */
  async function interrupt(request: Request) {
    if (mutating) throw rejection("busy");
    mutating = true;
    let dispatched = false;
    try {
      await queue;
      if (!matches(request.identity)) throw rejection("stale_identity");
      const revision = generation;
      const api = await sdk();
      const status = await bounded(signal => api.session.status({ directory }, { signal, throwOnError: true }));
      const requests = await listed(api);
      await queue;
      const current = sessions.get(session);
      if (!matches(request.identity) || revision !== generation) throw rejection("stale_identity");
      if (!current || current.approvals.size || current.questions.size
        || requests.some(item => item.sessionID === session))
        throw rejection("busy");
      // Native status omits idle sessions.
      const statuses: unknown = status.data;
      if (!record(statuses) || Array.isArray(statuses)) throw rejection("unavailable");
      const nativeStatus = statuses[session];
      if (nativeStatus === undefined) throw rejection("idle");
      if (!record(nativeStatus) || Array.isArray(nativeStatus)) throw rejection("unavailable");
      if (nativeStatus.type !== "busy" && nativeStatus.type !== "retry")
        throw rejection(nativeStatus.type === "idle" ? "idle" : "unavailable");
      dispatched = true;
      const receipt = await bounded(signal => api.session.abort({ sessionID: session, directory },
        { signal, throwOnError: true }));
      if (receipt.data !== true) throw new Error("internal");
    } catch (error) {
      throw dispatched ? new Error("internal") : preflightRejection(error);
    } finally { mutating = false; }
  }

  function status(current: Session): Status {
    // The turn only while it answers the newest prompt seen: a queued or newer
    // prompt leaves it unnamed until an assistant message answers that one.
    const turn = current.turn && (!current.prompt || current.turn === current.prompt) ? current.turn : undefined;
    const { size: approvals } = current.approvals, { size: questions } = current.questions;
    const events = approvals ? [...current.approvals] : questions ? [...current.questions]
      : current.completed && current.reply ? [current.reply] : [];
    return { ...current, approvals, questions, turn, events };
  }

  const works = (current?: Session) => !!current && (current.active || current.approvals.size + current.questions.size > 0);

  function publish(ended = false) {
    const current = sessions.get(session);
    if (current) reporter.publish(session, status(current), ended);
  }

  function removeCurrent() {
    reporter.remove();
    revoke();
    retired.clear();
    session = "";
  }

  async function isRoot(id: string): Promise<boolean> {
    if (deleted.has(id)) return false;
    if (roots.has(id)) return roots.get(id)!;
    // Do not retry unavailable metadata on every tool event. A later session
    // created/updated event supplies authoritative identity and replaces this.
    roots.set(id, false);
    // Unknown IDs include resumed child sessions. Fail closed on lookup failure.
    // The supplied SDK uses in-process fetch in a normal TUI, local HTTP in serve.
    // A bounded lookup cannot stall the observer queue indefinitely.
    const controller = new AbortController();
    const timeout = Promise.withResolvers<undefined>();
    const timer = setTimeout(() => { controller.abort(); timeout.resolve(undefined); }, 750);
    timer.unref?.();
    try {
      const response = await Promise.race([
        client.session.get({ path: { id }, signal: controller.signal }),
        timeout.promise,
      ]);
      if (disposed || !response?.data || response.data.id !== id) return false;
      const root = !response.data.parentID;
      roots.set(id, root);
      return root;
    } catch { return false; }
    finally { clearTimeout(timer); }
  }

  async function observe(event: Observation) {
    if (disposed || deleted.has(event.session)) return;
    if (event.type === "session.deleted") {
      deleted.add(event.session);
      followed.delete(event.session);
      if (event.session === session) { publish(true); removeCurrent(); reporter.none(FIRST); }
      roots.delete(event.session);
      sessions.delete(event.session);
      return;
    }
    if (event.type === "session.created" || event.type === "session.updated")
      roots.set(event.session, !event.parent);
    if (!await isRoot(event.session) || disposed) return;
    let current = sessions.get(event.session);
    if (!current) {
      current = { active: false, completed: false, failed: false, detail: READY, imageReserved: false,
        approvals: new Set(), questions: new Set() };
      sessions.set(event.session, current);
    }
    // There is no per-client navigation event in the server plugin API. Follow
    // the latest root activation; passive updates and old completions cannot
    // steal the selected session. Explicit API-driven selection is observable.
    if (!session || event.type === "session.created" || event.type === "tui.session.select"
      || event.type === "session.status" && event.status !== "idle") {
      if (session !== event.session) {
        revoke(); retired.clear();
        if (works(sessions.get(session))) followed.add(session);
      }
      session = event.session;
      followed.delete(session);
    }
    current.title = event.title ?? current.title;
    switch (event.type) {
      case "session.status":
      case "session.idle":
        if (event.status === "busy" || event.status === "retry") {
          // From idle a busy may be a new turn no assistant message has named yet:
          // it carries no id, never the last turn's. A retry is always the same turn.
          if (!current.active && event.status === "busy") { supersede(current); current.overflow = undefined; }
          current.active = true; current.completed = false; current.failed = false; current.refused = false;
          current.detail = event.status === "retry" ? "Retrying provider request" : "Working";
        } else {
          settle(current);
          if (current.active && current.overflow !== undefined) {
            current.failed = true;
            current.detail = "Agent error · the conversation is too long for the model";
          }
          current.overflow = undefined;
          current.completed ||= current.active;
          current.active = false;
          current.imageReserved = false;
          current.approvals.clear(); current.questions.clear();
          if (!current.failed && current.detail !== INTERRUPTED) current.detail = current.completed ? COMPLETE : READY;
        }
        break;
      case "prompt":
        // Only a newer prompt counts: an older message updating again (its summary) is no turn.
        if (current.prompt !== undefined && event.turn! <= current.prompt) return;
        current.prompt = event.turn;
        break;
      case "answer":
        if (event.message !== undefined && event.message > (current.reply ?? current.answered ?? "")) {
          current.reply = event.message;
          current.overflow = undefined;
        }
        // A reply names the prompt it answers; a late one for an older prompt does not rename the turn.
        if (current.turn !== undefined && event.turn! < current.turn) return;
        if (current.superseded !== undefined && event.turn! <= current.superseded) return;
        current.turn = event.turn;
        break;
      case "permission.asked": current.approvals.add(event.request!); break;
      case "permission.replied": current.approvals.delete(event.request!); break;
      case "question.asked": current.questions.add(event.request!); break;
      case "question.replied":
      case "question.rejected": current.questions.delete(event.request!); break;
      case "session.error": {
        // OpenCode compacts a conversation too long for the model and goes on: it is a
        // failure only when the turn ends with no newer reply.
        if (event.error === "ContextOverflowError" && current.active) { current.overflow = current.reply ?? ""; break; }
        settle(current);
        // An interrupted turn arrives as an error too: it is no failure.
        const aborted = event.error === "MessageAbortedError";
        current.active = false; current.completed = !aborted; current.failed = false;
        current.imageReserved = false;
        current.approvals.clear(); current.questions.clear();
        Object.assign(current, aborted ? { detail: INTERRUPTED } : failure(errorType(event)));
        break;
      }
      case "tool":
        // Tool updates are not turn boundaries and cannot clear another tool's
        // outstanding question/permission, or resurrect an already-ended turn.
        if (current.active) current.detail = event.status === "running" ? "Tool running" : "Working";
        break;
    }
    if (event.session === session) return publish();
    if (!followed.has(event.session)) return;
    if (!works(current)) followed.delete(event.session);
    reporter.tell(event.session, status(current), current.title ?? "");
  }

  function enqueue(event: Observation) {
    if (event.session === session && event.type === "question.asked") {
      retired.delete(event.request!);
      if (pending?.native.id === event.request) revoke();
    }
    if (event.session === session && (event.type === "question.replied" || event.type === "question.rejected")) {
      retired.add(event.request!);
      if (pending?.native.id === event.request) revoke();
    }
    if (event.session === session && (event.type === "session.error" || event.type === "session.deleted"
      || event.type === "session.idle" || event.type === "session.status" && event.status === "idle")) {
      for (const id of sessions.get(session)?.questions ?? []) retired.add(id);
      if (pending) retired.add(pending.native.id);
      revoke();
    }
    queue = queue.then(() => observe(event)).catch(() => { /* Never reject a provider hook. */ });
    return queue;
  }

  const workflows = workflowReader();
  reporter.none(FIRST);

  return {
    config: async (config: Record<string, any>) => {
      try { addTools(config); } catch { /* Nothing registered, or unreadable: OpenCode's own config stands. */ }
    },
    // The owner's workflows in a root session's system prompt; a subagent's
    // answers its parent, not the owner.
    "experimental.chat.system.transform": async (input: unknown, output: unknown) => {
      try {
        if (!record(input) || !identifier(input.sessionID) || !record(output) || !Array.isArray(output.system)) return;
        if (!(await isRoot(input.sessionID))) return;
        const text = await workflows();
        if (text && !output.system.includes(text)) output.system.push(text);
      } catch { /* Never break the provider's prompt. */ }
    },
    event: async ({ event }) => {
      try {
        // Plugin's SDK v1 Event union lags the actual permission/question bus.
        // Read only the identifier/status subset of the upstream event schemas.
        const value: unknown = event;
        if (!record(value) || !record(value.properties) || typeof value.type !== "string") return;
        const p = value.properties;
        const type = value.type;
        if (type === "session.created" || type === "session.updated" || type === "session.deleted") {
          if (!record(p.info) || !identifier(p.info.id)) return;
          if (p.info.parentID !== undefined && !identifier(p.info.parentID)) return;
          return await enqueue({ type, session: p.info.id, parent: p.info.parentID,
            ...(typeof p.info.title === "string" ? { title: p.info.title } : {}) });
        } else if (type === "session.status") {
          if (identifier(p.sessionID) && record(p.status)
            && (p.status.type === "busy" || p.status.type === "retry" || p.status.type === "idle"))
            return await enqueue({ type, session: p.sessionID, status: p.status.type });
        } else if (type === "message.updated") {
          // The assistant message's `parentID` names the turn it answers; a user
          // message only marks the newest prompt, so a queued one never renames a running turn.
          if (record(p.info) && identifier(p.info.sessionID)) {
            if (p.info.role === "user" && turnId(p.info.id))
              return await enqueue({ type: "prompt", session: p.info.sessionID, turn: p.info.id });
            if (p.info.role === "assistant" && turnId(p.info.parentID))
              return await enqueue({ type: "answer", session: p.info.sessionID, turn: p.info.parentID,
                ...(turnId(p.info.id) ? { message: p.info.id } : {}) });
          }
        } else if (type === "session.error") {
          const { name, data } = record(p.error) ? p.error : {};
          if (identifier(p.sessionID)) return await enqueue({ type, session: p.sessionID,
            ...(typeof name === "string" ? { error: name } : {}),
            ...(record(data) && typeof data.statusCode === "number" ? { code: data.statusCode } : {}) });
        } else if (type === "session.idle" || type === "tui.session.select") {
          if (identifier(p.sessionID)) return await enqueue({ type, session: p.sessionID });
        } else if (type === "permission.asked" || type === "question.asked") {
          if (identifier(p.sessionID) && identifier(p.id)) return await enqueue({ type, session: p.sessionID, request: p.id });
        } else if (type === "permission.replied" || type === "question.replied" || type === "question.rejected") {
          if (identifier(p.sessionID) && identifier(p.requestID)) return await enqueue({ type, session: p.sessionID, request: p.requestID });
        } else if (type === "message.part.updated" && record(p.part) && p.part.type === "tool"
          && identifier(p.part.sessionID) && record(p.part.state)) {
          const status = p.part.state.status;
          if (status === "running" || status === "completed" || status === "error")
            return await enqueue({ type: "tool", session: p.part.sessionID, status });
        }
      } catch { /* Malformed events and I/O errors are observer-only failures. */ }
    },
    dispose: async () => {
      publish(true);
      disposed = true;
      removeCurrent();
      sessions.clear(); roots.clear(); deleted.clear();
    },
  };
}

// OpenCode 1 runs `server`, OpenCode 2 `setup`, in its background service; what it
// shows in a terminal is `vendetta/tui.ts`'s. Each calls the default export alone.
export default { id: "vendetta", server, setup };
