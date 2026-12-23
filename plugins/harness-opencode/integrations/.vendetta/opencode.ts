// What Vendetta's OpenCode plugins share, for OpenCode 1 and 2: the terminal's status
// record, its history, and its private input bridge. Records stay content-free.
import { mkdirSync, readFileSync, renameSync, writeFileSync, unlinkSync } from "node:fs";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import { homedir } from "node:os";
import { join } from "node:path";
import { execFile } from "node:child_process";
import { identifyProcesses, logicalProject, printed, procIdentity, rejection } from "../.vendetta/interactive.ts";
import type { Identity, InteractiveBridge, Processes, Question, Request } from "../.vendetta/interactive.ts";

export type Activity = "started" | "working" | "input" | "approval" | "completed" | "error" | "stopped";
export type Signal = {
  provider: string; pid: number; process_start: string; session_id: string;
  state: string; activity: Activity; detail: string; updated_ms: number; turn?: string; events?: string[];
  background?: Status["background"]; auth_failed?: { login_renewed: boolean };
};
/** What a session is doing, as its record says it. */
export type Status = {
  active: boolean; completed: boolean; failed: boolean; detail: string;
  /** Its last turn ended on its provider refusing the login. */
  refused?: boolean;
  /** How many approvals and questions wait. */
  approvals: number; questions: number;
  turn?: string;
  /** Its server's ids of what this is about, whichever terminal shows it: its last turn's end, or each
   * approval or question that waits. */
  events?: string[];
  /** What runs in the background, which keeps an ended turn working until it ends; not what is
   * `serving`, as a server left for the owner. The worker judges that of a shell from its `pid`. */
  background?: { id: string; kind: "shell" | "subagent" | "task"; serving?: true; pid?: number }[];
  /** Which session it is, or what that does, is not known now. */
  unknown?: true;
};

export const READY = "Ready for a prompt";
export const COMPLETE = "Turn complete · ready for you";
export const UNKNOWN = "Which conversation it shows is not known yet";
/** OpenCode 1 tells its plugin of no conversation before its first prompt there. */
export const FIRST = "OpenCode 1 takes messages once its first prompt is typed in its terminal";
export const FAILED = "Agent error · needs attention";
export const INTERRUPTED = "Interrupted";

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

/** How a turn that ended on an error of `type` failed. */
export function failure(type: unknown): Pick<Status, "failed" | "refused" | "detail"> {
  const cause = typeof type === "string" && Object.hasOwn(CAUSES, type) ? CAUSES[type] : undefined;
  return { failed: true, refused: type === "provider.auth", detail: cause ? `Agent error · ${cause}` : FAILED };
}

export function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object";
}

/** A turn id as a status carries it: a short token, never free text. */
export function turnId(value: unknown): value is string {
  return typeof value === "string" && /^[\w.:-]{1,64}$/.test(value);
}

/** The server's ids of what a status is about, as its record carries them, hashed. Only ids the server
 * made itself, by time and chance: a plugin may name its form or permission request as it likes, words and
 * all, and use that name again for another. With one of those among them it names none. */
function named(ids: string[] = []): string[] {
  return ids.every(id => /^[a-z]+_[0-9a-f]{12}[0-9A-Za-z]{14}$/.test(id))
    ? ids.map(id => createHash("sha256").update(id).digest("hex").slice(0, 32)) : [];
}

export function identifier(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

// Mirror managed.rs provenance validation. Names and cwd never prove ownership.
async function managedProject(owner: string, metadata: string, rootPid: string): Promise<string | undefined> {
  try {
    if (!/^v1-[\da-fA-F-]{36}$/.test(owner) || !/^[1-9]\d*$/.test(rootPid)) return;
    const saved = JSON.parse(metadata);
    if (!saved || typeof saved !== "object" || Array.isArray(saved)
      || Object.keys(saved).sort().join(",") !== "owner,pid,project,start"
      || saved.owner !== owner || saved.pid !== Number(rootPid)
      || typeof saved.start !== "string" || !saved.start
      || typeof saved.project !== "string" || !saved.project
      || /[\u0000-\u001f\u007f-\u009f]/.test(saved.project)) return;
    const start = (await identifyProcesses([rootPid])).starts.get(rootPid);
    if (start && start === saved.start) return saved.project;
  } catch { /* Invalid provenance is never a logical project. */ }
}

/** The owner's workflows for an agent's role and project, as the worker composes
 * them (`vendetta workflow mine`), which takes the agent from the processes above
 * the call and from `env`: read at most every `every` ms, each read bounded by 3 s;
 * the last text stands while a read fails. */
export function workflowReader(env: Record<string, string> = {}, every = 30000): () => Promise<string> {
  let text = "";
  let read = -Infinity;
  let pending: Promise<string> | null = null;
  const fetch = () => new Promise<string>((resolve) => {
    execFile("vendetta", ["workflow", "mine", "--json"],
      { timeout: 3000, maxBuffer: 1 << 20, env: { ...process.env, ...env } }, (error, stdout) => {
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

/** The file that lists the folders Vendetta registered (`tools_register`). */
export function toolsFile(): string {
  // A test's own home (`VENDETTA_TEST_HARNESS_HOME`) holds what the harness plugin registered.
  const root = process.env.VENDETTA_TEST_HARNESS_HOME
    ? join(process.env.VENDETTA_TEST_HARNESS_HOME, ".config/opencode")
    : process.env.OPENCODE_CONFIG_DIR
      || join(process.env.XDG_CONFIG_HOME || join(homedir(), ".config"), "opencode");
  return join(root, "plugins/.vendetta/tools.json");
}

/** The folders Vendetta registered; throws when none ever was. */
export function toolFolders(): string[] {
  const dirs: unknown = JSON.parse(readFileSync(toolsFile(), "utf8")).dirs;
  return Array.isArray(dirs) ? dirs.filter(dir => typeof dir === "string" && dir.startsWith("/")) : [];
}

/** A registered folder's gateway entry; throws or answers none when it has none. */
export function gatewayOf(dir: string): string[] | undefined {
  const entry = JSON.parse(readFileSync(join(dir, ".mcp.json"), "utf8")).mcpServers?.vendetta;
  if (typeof entry?.command !== "string") return undefined;
  return [entry.command, ...(Array.isArray(entry.args) ? entry.args.filter((arg: unknown) => typeof arg === "string") : [])];
}

/** A provider call bounded by 1.5 s. */
export async function bounded<T>(run: (signal: AbortSignal) => Promise<T>, ms = 1500): Promise<T> {
  const controller = new AbortController();
  let timer: NodeJS.Timeout;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => { controller.abort(); reject(new Error("internal")); }, ms);
    timer.unref?.();
  });
  try { return await Promise.race([run(controller.signal), timeout]); }
  finally { clearTimeout(timer!); }
}

/** One question as either version asks it, before it is checked. */
export type Asked = { id: string; question: unknown; header: unknown; options: unknown; multi: boolean; custom: boolean };

/** `asked` as Vendetta takes a question, or null when it cannot be shown whole. */
export function normalize(asked: Asked[]): Question | null {
  if (asked.length < 1 || asked.length > 16) return null;
  const questions: Question["questions"] = [];
  for (const item of asked) {
    if (typeof item.question !== "string" || typeof item.header !== "string"
      || !Array.isArray(item.options) || item.options.length > 16) return null;
    const options: Question["questions"][number]["options"] = [];
    const labels = new Set<string>();
    for (const option of item.options) {
      if (!record(option) || !identifier(option.label) || [...option.label].length > 128
        || typeof option.description !== "string" || labels.has(option.label)) return null;
      labels.add(option.label);
      options.push({ label: option.label, description: option.description });
    }
    questions.push({ id: item.id, question: item.question, header: item.header, options, multi: item.multi, custom: item.custom });
  }
  const result = { id: randomBytes(16).toString("hex"), questions };
  return Buffer.byteLength(JSON.stringify(result)) <= 64 * 1024 ? result : null;
}

/** Each question's chosen labels and typed answer, in its order; an answer that does not fit it is refused. */
export function answersFor(request: Request, question: Question): string[][] {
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

export type Reporter = ReturnType<typeof createReporter>;

/** Where a terminal's pane is, as its history says it. */
type Place = { managed: boolean; project: string; tab: string; title: string };
const NOWHERE: Place = { managed: false, project: "", tab: "", title: "" };

/** This process's status record at `file(session)`, its history, and the bridge, which `serve`
 * opens with a record: OpenCode 1's once it has a session, OpenCode 2's also with none, as that
 * is how it takes a first message. This runs in the thread that draws the screen, so it never
 * waits on another program: what one has to say is added once it answers. */
export function createReporter(file: (session: string) => string, serve: () => InteractiveBridge | undefined) {
  const dir = join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "vendetta");
  const token = randomUUID();
  let session: string | undefined;
  /** Sessions shown before, whose records are still to be removed. */
  const left = new Set<string>();
  /** The last status written, and since when it stands: background work that ends meanwhile, or
   * begins, leaves its turn's end where it was. */
  let last = "", lastState = "", since = 0;
  /** What the last entry of each session in the history says, and whether it left work in the background. */
  const journaled = new Map<string, { said: string; work: boolean }>();
  let processStart = "";
  let tmuxIdentity: { server: string; pane: string; tmux_session: string } | undefined;
  let bridge: InteractiveBridge | undefined;
  let bootId = "";
  /** The newest status, while this process's own identity is not known yet. */
  let held: (() => void) | undefined;
  /** History not written yet, oldest first, and where the pane last was. */
  let unwritten: { title?: string }[] = [];
  let place = NOWHERE;
  let locating = false;

  // This boot, this process's start, and its tmux server's, read once: from /proc, or
  // on macOS from the worker's `vendetta process-identity`.
  const tmux = process.env.TMUX;
  const pane = process.env.TMUX_PANE;
  const socketAndPid = tmux && pane && tmux.includes(",") ? tmux.slice(0, tmux.lastIndexOf(",")) : "";
  const serverPid = socketAndPid.slice(socketAndPid.lastIndexOf(",") + 1);
  function identified(known: Processes) {
    bootId = known.boot;
    const own = known.starts.get(String(process.pid)) ?? "";
    if (/^\d+$/.test(own)) processStart = own;
    const start = known.starts.get(serverPid) ?? "";
    if (socketAndPid && /^\d+$/.test(start) && bootId) tmuxIdentity = { server: `${socketAndPid},${start},${bootId}`,
      pane: pane!, tmux_session: "$" + tmux!.slice(tmux!.lastIndexOf(",") + 1) };
  }
  const pids = [process.pid, ...(/^\d+$/.test(serverPid) ? [serverPid] : [])];
  const known = procIdentity(pids);
  if (known) identified(known);
  else void identifyProcesses(pids).then(known => { identified(known); held?.(); held = undefined; })
    .catch(() => { /* A status that cannot be kept never breaks the terminal. */ });

  const path = (id: string) => join(dir, file(id));

  /** Whether the record on disk is this process's, of session `id`. */
  function recorded(id: string): boolean {
    try {
      const saved = JSON.parse(readFileSync(path(id), "utf8"));
      return saved.provider === "opencode" && saved.pid === process.pid
        && saved.process_start === processStart && saved.session_id === id;
    } catch { return false; }
  }

  /** The agent as its record names it. */
  function identity(): Identity | null {
    if (session === undefined || !processStart || !recorded(session)) return null;
    return { provider: "opencode", pid: process.pid, process_start: processStart, session_id: session };
  }

  function atomic(file: string, value: unknown) {
    const temporary = `${file}.${token}.tmp`;
    try {
      writeFileSync(temporary, JSON.stringify(value), { mode: 0o600, flag: "wx" });
      renameSync(temporary, file);
    } finally {
      try { unlinkSync(temporary); } catch { /* Renamed or never created. */ }
    }
  }

  /** Removes the records of sessions shown before; one that stays is tried again. */
  function leave() {
    for (const id of left) {
      try {
        if (recorded(id)) unlinkSync(path(id));
        left.delete(id);
      } catch { /* The next status tries again. */ }
    }
  }

  /** Writes the history that waits, at `place`. */
  function write() {
    if (!unwritten.length) return;
    const historyDir = join(dir, "history");
    const file = join(historyDir, `hook-opencode-${process.pid}-${processStart}.json`);
    mkdirSync(historyDir, { recursive: true, mode: 0o700 });
    let entries: unknown[] = [];
    try {
      const saved = JSON.parse(readFileSync(file, "utf8"));
      if (Array.isArray(saved)) entries = saved;
    } catch { /* First event or damaged history. */ }
    const at = tmuxIdentity ? place : { ...NOWHERE, project: logicalProject(process.cwd()) };
    // The pane's title is the session's it shows.
    entries.push(...unwritten.map(entry => ({ ...entry, ...at, title: entry.title ?? at.title })));
    atomic(file, entries.slice(-256));
    unwritten = [];
  }

  /** Where the pane is now; a closed one may still journal its last events. */
  async function locate({ server, pane, tmux_session }: NonNullable<typeof tmuxIdentity>): Promise<Place> {
    try {
      const location = (await printed("tmux", ["-u", "-S", server.split(",").slice(0, -3).join(","), "display-message", "-p",
        "-t", `${tmux_session}:.${pane}`,
        "#{session_id}\t#{pane_id}\t#{session_name}\t#{window_index}: #{s/\t/ /:window_name}\t#{pane_title}\t#{pane_pid}\t#{@vendetta_agents}\t#{@vendetta_launch}"],
        250)).replace(/\n$/, "").split("\t");
      if (location[0] !== tmux_session || location[1] !== pane) return NOWHERE;
      const managed = await managedProject(location[6], location[7], location[5]) !== undefined;
      return { managed, project: (location[6] || location[7]) && !managed ? "" : location[2] ?? "",
        tab: location[3] ?? "", title: (location[4] ?? "").replace(/^OC \| /, "") };
    } catch { return NOWHERE; }
  }

  /** `title`: the session's own, of one the terminal does not show. */
  function journal(signal: Signal, ended: boolean, title?: string) {
    if (!bootId) return;
    // What an ended turn left in the background ends in its record alone: the worker sees that there, and
    // whether something goes on a moment later. Of a session not shown it reads only the history.
    const said = `${signal.activity}:${signal.events ?? ""}`, work = !!signal.background;
    const last = journaled.get(signal.session_id);
    if (last?.said === said && (title === undefined || last.work === work)) return;
    journaled.set(signal.session_id, { said, work });
    unwritten.push({ ...signal, ...(title === undefined ? {} : { title }), boot: bootId, ...(tmuxIdentity ?? { server: "", pane: "", tmux_session: "" }), cwd: process.cwd() });
    // As many as the file keeps, while it cannot be written.
    if (unwritten.length > 256) unwritten.shift();
    // An agent that ends has no time to ask where it is.
    if (!tmuxIdentity || ended) return write();
    if (locating) return;
    locating = true;
    void locate(tmuxIdentity).then(at => { place = at; locating = false; write(); })
      .catch(() => { /* Kept for the next write. */ });
  }

  /** `status` of session `id` as its record says it. */
  function signalOf(id: string, status: Status, ended: boolean): Signal & { question_pending: boolean } {
    const { approvals, questions } = status;
    const state = ended ? "idle" : status.unknown ? "unknown" : approvals ? "approval" : questions ? "input"
      : status.active ? "running" : status.completed ? "input" : "idle";
    const activity: Activity = ended ? "stopped" : approvals ? "approval" : questions ? "input"
      : status.active ? "working" : status.failed ? "error" : status.completed ? "completed" : "started";
    const detail = ended ? "Session ended" : approvals ? "Permission requested"
      : questions ? "Question needs an answer" : status.detail;
    const background = ended ? [] : status.background ?? [];
    // The worker tells of each once, however often it is recorded.
    const events = ended ? [] : named(status.events);
    return { provider: "opencode", pid: process.pid, process_start: processStart,
      session_id: id, state, activity, question_pending: !ended && questions > 0, detail, updated_ms: Date.now(),
      ...(status.turn ? { turn: status.turn } : {}), ...(events.length ? { events } : {}), ...(background.length ? { background } : {}),
      // Its login is read again for each request: signing in again needs no new process.
      ...(activity === "error" && status.refused ? { auth_failed: { login_renewed: false } } : {}) };
  }

  const reporter = {
    identity,

    matches(expected: Identity): boolean {
      const current = identity();
      return current !== null && current.provider === expected.provider && current.pid === expected.pid
        && current.process_start === expected.process_start && current.session_id === expected.session_id;
    },

    /** Records session `id` doing `status`; `""` is a terminal that shows none, or none known. */
    publish(id: string, status: Status, ended = false) {
      if (!processStart) {
        held = ended ? undefined : () => reporter.publish(id, status);
        return;
      }
      if (ended && !(id === session && identity())) return;
      if (session !== undefined && path(session) !== path(id)) left.add(session);
      left.delete(id);
      const back = id !== session;
      session = id;
      const signal = signalOf(id, status, ended);
      // What it left in the background may have ended off screen.
      if (back && signal.events) journaled.delete(id);
      const { updated_ms: at, background, ...rest } = signal;
      const now = JSON.stringify(rest), signature = now + JSON.stringify(background ?? []);
      if (signature === last) return leave();
      const updated_ms = signal.updated_ms = now === lastState ? since : at;
      try {
        mkdirSync(dir, { recursive: true, mode: 0o700 });
        atomic(path(id), signal);
        last = signature; lastState = now; since = updated_ms;
      } catch { /* Observability must never interrupt the agent. */ }
      leave();
      if (id) try { journal(signal, ended); } catch { /* Journal failure is independent of state. */ }
      if (!bridge && identity()) {
        try { bridge = serve(); }
        catch { /* Remote interaction must never disable local operation. */ }
      }
    },

    /** Adds what session `id`, titled `title`, does to the history, while the terminal shows another. */
    tell(id: string, status: Status, title: string) {
      if (processStart) try { journal(signalOf(id, status, false), false, title); } catch { /* As in `publish`. */ }
    },

    /** Records why no session is known here yet, unless another project of this process shows one. */
    none(detail: string) {
      if (!processStart) { held = () => reporter.none(detail); return; }
      try {
        const saved = JSON.parse(readFileSync(path(""), "utf8"));
        if (saved.pid === process.pid && saved.process_start === processStart) return;
      } catch { /* None yet. */ }
      reporter.publish("", { active: false, completed: false, failed: false, approvals: 0, questions: 0, unknown: true, detail });
    },

    /** Removes the record and closes the bridge. */
    remove() {
      held = undefined;
      try { write(); } catch { /* As in `publish`. */ }
      // Another project of this process may own the record by now.
      if (session !== undefined) left.add(session);
      leave();
      bridge?.close(); bridge = undefined;
      session = undefined;
      last = lastState = "";
    },
  };
  return reporter;
}
