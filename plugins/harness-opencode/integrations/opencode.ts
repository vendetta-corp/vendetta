// Vendetta observer and private native input bridge. History remains content-free.
// API: opencode.ai/docs/plugins and anomalyco/opencode@830d5eb5354874105cc31599635a80c1662609e8.
import { mkdirSync, readFileSync, renameSync, writeFileSync, unlinkSync } from "node:fs";
import { randomBytes, randomUUID } from "node:crypto";
import { homedir } from "node:os";
import { join } from "node:path";
import { execFile, execFileSync } from "node:child_process";
import type { Plugin } from "@opencode-ai/plugin";
import { createInteractiveBridge, logicalProject, preflightRejection, processIdentity, rejection } from "./.vendetta/interactive.ts";
import type { Identity, InteractiveBridge, Question, Request } from "./.vendetta/interactive.ts";
import type { QuestionRequest, OpencodeClient, OpencodeClientConfig } from "@opencode-ai/sdk/v2/client";

type Activity = "started" | "working" | "input" | "approval" | "completed" | "error" | "stopped";
type Signal = {
  provider: string; pid: number; process_start: string; session_id: string;
  state: string; activity: Activity; detail: string; updated_ms: number;
};
type Session = {
  active: boolean; completed: boolean; failed: boolean; detail: string; imageReserved: boolean;
  approvals: Set<string>; questions: Set<string>;
};
type Observation = {
  type: string; session: string; parent?: string; request?: string; status?: string;
};

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object";
}

function identifier(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

// Mirror managed.rs provenance validation. Names and cwd never prove ownership.
function managedProject(owner: string, metadata: string, rootPid: string): string | undefined {
  try {
    if (!/^v1-[\da-fA-F-]{36}$/.test(owner) || !/^[1-9]\d*$/.test(rootPid)) return;
    const saved = JSON.parse(metadata);
    if (!saved || typeof saved !== "object" || Array.isArray(saved)
      || Object.keys(saved).sort().join(",") !== "owner,pid,project,start"
      || saved.owner !== owner || saved.pid !== Number(rootPid)
      || typeof saved.start !== "string" || !saved.start
      || typeof saved.project !== "string" || !saved.project
      || /[\u0000-\u001f\u007f-\u009f]/.test(saved.project)) return;
    const start = processIdentity([rootPid]).starts.get(rootPid);
    if (start && start === saved.start) return saved.project;
  } catch { /* Invalid provenance is never a logical project. */ }
}

// The owner's workflows for this session's role and project, as the worker
// composes them (`vendetta workflow mine`): read at most every `every` ms,
// each read bounded by 3 s; the last text stands while a read fails. Not
// exported: OpenCode calls each export of a plugin file as a plugin.
function workflowReader(argv = ["vendetta", "workflow", "mine", "--json"], every = 30000): () => Promise<string> {
  let text = "";
  let read = -Infinity;
  let pending: Promise<string> | null = null;
  const fetch = () => new Promise<string>((resolve) => {
    execFile(argv[0], argv.slice(1), { timeout: 3000, maxBuffer: 1 << 20 }, (error, stdout) => {
      try {
        const answer = error ? undefined : JSON.parse(String(stdout));
        if (typeof answer?.text === "string") text = answer.text;
      } catch { /* the last text stands */ }
      // None applying is read again next turn, as a new manager's is.
      read = text ? Date.now() : -Infinity;
      resolve(text);
    });
  });
  return () => {
    if (Date.now() - read < every) return Promise.resolve(text);
    pending ??= fetch().finally(() => { pending = null; });
    return pending;
  };
}

const vendetta: Plugin = async ({ client, directory }) => {
  // Server plugins run inside the local TUI's Bun Worker (same PID), or inside
  // `opencode serve`. Never use ppid: it would identify a shell, not the agent.
  // Remote/attached TUIs cannot be attributed to a pane by a server plugin.
  const dir = join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "vendetta");
  const destination = join(dir, `opencode-${process.pid}.json`);
  const token = randomUUID();
  const sessions = new Map<string, Session>();
  const roots = new Map<string, boolean>();
  const deleted = new Set<string>();
  let session = "";
  let disposed = false;
  let last = "";
  let historyLast = "";
  let queue = Promise.resolve();
  let processStart = "";
  let tmuxIdentity: { server: string; pane: string; tmux_session: string } | undefined;
  let bridge: InteractiveBridge | undefined;
  let nativeClient: OpencodeClient | undefined;
  const nativeFactory = await import("@opencode-ai/sdk/v2/client")
    .then(module => module.createOpencodeClient).catch(() => undefined);
  let pending: { native: QuestionRequest; fingerprint: string; question: Question } | undefined;
  let generation = 0;
  let mutating = false;
  const retired = new Set<string>();

  function revoke() { pending = undefined; generation++; }

  function identity(): Identity | null {
    if (disposed || !session || !processStart || roots.get(session) !== true) return null;
    try {
      const saved = JSON.parse(readFileSync(destination, "utf8"));
      if (saved.provider !== "opencode" || saved.pid !== process.pid
        || saved.process_start !== processStart || saved.session_id !== session) return null;
    } catch { return null; }
    return { provider: "opencode", pid: process.pid, process_start: processStart, session_id: session };
  }

  function matches(expected: Identity): boolean {
    const current = identity();
    return current !== null && current.provider === expected.provider && current.pid === expected.pid
      && current.process_start === expected.process_start && current.session_id === expected.session_id;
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

  async function bounded<T>(run: (signal: AbortSignal) => Promise<T>): Promise<T> {
    const controller = new AbortController();
    let timer: NodeJS.Timeout;
    const timeout = new Promise<never>((_, reject) => {
      timer = setTimeout(() => { controller.abort(); reject(new Error("internal")); }, 1500);
      timer.unref?.();
    });
    try { return await Promise.race([run(controller.signal), timeout]); }
    finally { clearTimeout(timer!); }
  }

  function normalize(native: QuestionRequest): Question | null {
    if (!identifier(native.id) || !identifier(native.sessionID) || !Array.isArray(native.questions)
      || native.questions.length < 1 || native.questions.length > 16
      || native.tool !== undefined && (!record(native.tool)
        || !identifier(native.tool.messageID) || !identifier(native.tool.callID))) return null;
    const questions: Question["questions"] = [];
    for (const [index, item] of native.questions.entries()) {
      if (!record(item) || typeof item.question !== "string" || typeof item.header !== "string"
        || item.multiple !== undefined && typeof item.multiple !== "boolean"
        || item.custom !== undefined && typeof item.custom !== "boolean"
        || !Array.isArray(item.options) || item.options.length > 16) return null;
      const options: Question["questions"][number]["options"] = [];
      const labels = new Set<string>();
      for (const option of item.options) {
        if (!record(option) || !identifier(option.label) || [...option.label].length > 128
          || typeof option.description !== "string" || labels.has(option.label)) return null;
        labels.add(option.label);
        options.push({ label: option.label, description: option.description });
      }
      questions.push({ id: String(index), question: item.question, header: item.header,
        options, multi: item.multiple === true, custom: item.custom !== false });
    }
    const result = { id: randomBytes(16).toString("hex"), questions };
    return Buffer.byteLength(JSON.stringify(result)) <= 64 * 1024 ? result : null;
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
      const question = normalize(native);
      pending = question ? { native, fingerprint, question } : undefined;
    }
    return { question: pending?.question ?? null, images_supported: true };
  }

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
      current.active = true; current.completed = false; current.failed = false; current.detail = "Working";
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

  // This boot, this process's start, and its tmux server's, read once: from /proc, or
  // on macOS from the worker's `vendetta process-identity`.
  let bootId = "";
  try {
    const tmux = process.env.TMUX;
    const pane = process.env.TMUX_PANE;
    const socketAndPid = tmux && pane && tmux.includes(",") ? tmux.slice(0, tmux.lastIndexOf(",")) : "";
    const serverPid = socketAndPid.slice(socketAndPid.lastIndexOf(",") + 1);
    const known = processIdentity([process.pid, ...(socketAndPid && /^\d+$/.test(serverPid) ? [serverPid] : [])]);
    bootId = known.boot;
    const own = known.starts.get(String(process.pid)) ?? "";
    if (/^\d+$/.test(own)) processStart = own;
    const start = known.starts.get(serverPid) ?? "";
    if (socketAndPid && /^\d+$/.test(start) && bootId) tmuxIdentity = { server: `${socketAndPid},${start},${bootId}`,
      pane: pane!, tmux_session: "$" + tmux!.slice(tmux!.lastIndexOf(",") + 1) };
  } catch { /* Missing tmux identity must not disable current state. */ }

  function atomic(file: string, value: unknown) {
    const temporary = `${file}.${token}.tmp`;
    try {
      writeFileSync(temporary, JSON.stringify(value), { mode: 0o600, flag: "wx" });
      renameSync(temporary, file);
    } finally {
      try { unlinkSync(temporary); } catch { /* Renamed or never created. */ }
    }
  }

  function journal(signal: Signal) {
    const boot = bootId;
    if (!boot) return;
    const signature = `${tmuxIdentity?.server}:${tmuxIdentity?.pane}:${signal.session_id}:${signal.activity}`;
    if (signature === historyLast) return;
    let project = tmuxIdentity ? "" : logicalProject(process.cwd()), tab = "", title = "";
    let managed = false;
    if (tmuxIdentity) try {
      const socket = tmuxIdentity.server.split(",").slice(0, -3).join(",");
      const location = execFileSync("tmux", ["-u", "-S", socket, "display-message", "-p",
        "-t", `${tmuxIdentity.tmux_session}:.${tmuxIdentity.pane}`,
        "#{session_id}\t#{pane_id}\t#{session_name}\t#{window_index}: #{s/\t/ /:window_name}\t#{pane_title}\t#{pane_pid}\t#{@vendetta_agents}\t#{@vendetta_launch}"],
        { encoding: "utf8", timeout: 250, stdio: ["ignore", "pipe", "ignore"] }).replace(/\n$/, "").split("\t");
      if (location[0] === tmuxIdentity.tmux_session && location[1] === tmuxIdentity.pane) {
        managed = managedProject(location[6], location[7], location[5]) !== undefined;
        project = (location[6] || location[7]) && !managed ? "" : location[2] ?? "";
        tab = location[3] ?? ""; title = location[4] ?? "";
      }
    } catch { /* Closed panes may still journal final events. */ }
    const historyDir = join(dir, "history");
    const file = join(historyDir, `hook-opencode-${process.pid}-${processStart}.json`);
    mkdirSync(historyDir, { recursive: true, mode: 0o700 });
    let entries: unknown[] = [];
    try {
      const saved = JSON.parse(readFileSync(file, "utf8"));
      if (Array.isArray(saved)) entries = saved.slice(-255);
    } catch { /* First event or damaged history. */ }
    const placement = tmuxIdentity ?? { server: "", pane: "", tmux_session: "" };
    entries.push({ ...signal, boot, ...placement, managed, title, project, tab, cwd: process.cwd() });
    atomic(file, entries);
    historyLast = signature;
  }

  function publish(ended = false) {
    const current = sessions.get(session);
    if (ended && !identity()) return;
    if (!current || !processStart) return;
    const state = ended ? "idle" : current.approvals.size ? "approval"
      : current.questions.size ? "input" : current.active ? "running"
      : current.completed ? "input" : "idle";
    const activity: Activity = ended ? "stopped" : current.approvals.size ? "approval"
      : current.questions.size ? "input" : current.active ? "working"
      : current.failed ? "error" : current.completed ? "completed" : "started";
    const detail = ended ? "Session ended" : current.approvals.size ? "Permission requested"
      : current.questions.size ? "Question needs an answer" : current.detail;
    const signature = `${session}:${state}:${activity}:${detail}`;
    if (signature === last) return;
    const signal = { provider: "opencode", pid: process.pid, process_start: processStart,
      session_id: session, state, activity, question_pending: !ended && current.questions.size > 0, detail, updated_ms: Date.now() };
    try {
      mkdirSync(dir, { recursive: true, mode: 0o700 });
      atomic(destination, signal);
      last = signature;
    } catch { /* Observability must never interrupt the agent. */ }
    try { journal(signal); } catch { /* Journal failure is independent of state. */ }
    if (!bridge && identity()) {
      try { bridge = createInteractiveBridge({ identity, inspect, answer, image: submit, text: submit, interrupt }); }
      catch { /* Remote interaction must never disable local operation. */ }
    }
  }

  function removeCurrent() {
    try {
      const saved = JSON.parse(readFileSync(destination, "utf8"));
      if (saved.provider === "opencode" && saved.process_start === processStart && saved.session_id === session)
        unlinkSync(destination);
    } catch { /* Already removed or another project owns the PID's state. */ }
    revoke();
    retired.clear();
    bridge?.close(); bridge = undefined;
    session = "";
    last = "";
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
      if (event.session === session) { publish(true); removeCurrent(); }
      roots.delete(event.session);
      sessions.delete(event.session);
      return;
    }
    if (event.type === "session.created" || event.type === "session.updated")
      roots.set(event.session, !event.parent);
    if (!await isRoot(event.session) || disposed) return;
    let current = sessions.get(event.session);
    if (!current) {
      current = { active: false, completed: false, failed: false, detail: "Ready for a prompt", imageReserved: false,
        approvals: new Set(), questions: new Set() };
      sessions.set(event.session, current);
    }
    // There is no per-client navigation event in the server plugin API. Follow
    // the latest root activation; passive updates and old completions cannot
    // steal the selected session. Explicit API-driven selection is observable.
    if (!session || event.type === "session.created" || event.type === "tui.session.select"
      || event.type === "session.status" && event.status !== "idle") {
      if (session !== event.session) { revoke(); retired.clear(); }
      session = event.session;
    }
    switch (event.type) {
      case "session.status":
      case "session.idle":
        if (event.status === "busy" || event.status === "retry") {
          current.active = true; current.completed = false; current.failed = false;
          current.detail = event.status === "retry" ? "Retrying provider request" : "Working";
        } else {
          current.completed ||= current.active;
          current.active = false;
          current.imageReserved = false;
          current.approvals.clear(); current.questions.clear();
          if (!current.failed) current.detail = current.completed ? "Turn complete · ready for you" : "Ready for a prompt";
        }
        break;
      case "permission.asked": current.approvals.add(event.request!); break;
      case "permission.replied": current.approvals.delete(event.request!); break;
      case "question.asked": current.questions.add(event.request!); break;
      case "question.replied":
      case "question.rejected": current.questions.delete(event.request!); break;
      case "session.error":
        current.active = false; current.completed = true; current.failed = true;
        current.imageReserved = false;
        current.approvals.clear(); current.questions.clear();
        current.detail = "Agent error · needs attention";
        break;
      case "tool":
        // Tool updates are not turn boundaries and cannot clear another tool's
        // outstanding question/permission, or resurrect an already-ended turn.
        if (current.active) current.detail = event.status === "running" ? "Tool running" : "Working";
        break;
    }
    if (event.session === session) publish();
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

  return {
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
          return await enqueue({ type, session: p.info.id, parent: p.info.parentID });
        } else if (type === "session.status") {
          if (identifier(p.sessionID) && record(p.status)
            && (p.status.type === "busy" || p.status.type === "retry" || p.status.type === "idle"))
            return await enqueue({ type, session: p.sessionID, status: p.status.type });
        } else if (type === "session.idle" || type === "session.error" || type === "tui.session.select") {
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
};

export default vendetta;
