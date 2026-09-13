// Muxscope observer. No prompts, messages, tool arguments, or decisions are stored.
// API: opencode.ai/docs/plugins and anomalyco/opencode@830d5eb5354874105cc31599635a80c1662609e8.
import { mkdirSync, readFileSync, renameSync, writeFileSync, unlinkSync } from "node:fs";
import { randomUUID } from "node:crypto";
import { homedir } from "node:os";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import type { Plugin } from "@opencode-ai/plugin";

type Activity = "started" | "working" | "input" | "approval" | "completed" | "error" | "stopped";
type Signal = {
  provider: string; pid: number; process_start: string; session_id: string;
  state: string; activity: Activity; detail: string; updated_ms: number;
};
type Session = {
  active: boolean; completed: boolean; failed: boolean; detail: string;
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

const muxscope: Plugin = async ({ client }) => {
  // Server plugins run inside the local TUI's Bun Worker (same PID), or inside
  // `opencode serve`. Never use ppid: it would identify a shell, not the agent.
  // Remote/attached TUIs cannot be attributed to a pane by a server plugin.
  const dir = join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "muxscope");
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

  function startTime(pid: string | number): string {
    const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
    const start = stat.slice(stat.lastIndexOf(")") + 1).trim().split(/\s+/)[19];
    return /^\d+$/.test(start || "") ? start : "";
  }
  try { processStart = startTime(process.pid); } catch { /* Process-only fallback. */ }
  try {
    const tmux = process.env.TMUX;
    const pane = process.env.TMUX_PANE;
    if (tmux && pane && tmux.includes(",")) {
      const socketAndPid = tmux.slice(0, tmux.lastIndexOf(","));
      const pid = socketAndPid.slice(socketAndPid.lastIndexOf(",") + 1);
      const start = /^\d+$/.test(pid) ? startTime(pid) : "";
      const boot = readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
      if (start && boot) tmuxIdentity = { server: `${socketAndPid},${start},${boot}`, pane,
        tmux_session: "$" + tmux.slice(tmux.lastIndexOf(",") + 1) };
    }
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
    if (!tmuxIdentity) return;
    const signature = `${tmuxIdentity.server}:${tmuxIdentity.pane}:${signal.session_id}:${signal.activity}`;
    if (signature === historyLast) return;
    let project = "", tab = "", title = "";
    try {
      const socket = tmuxIdentity.server.split(",").slice(0, -3).join(",");
      const location = execFileSync("tmux", ["-S", socket, "display-message", "-p",
        "-t", `${tmuxIdentity.tmux_session}:${tmuxIdentity.pane}`,
        "#{session_id}\t#{session_name}\t#{window_index}: #{window_name}\t#{pane_title}"],
        { encoding: "utf8", timeout: 250, stdio: ["ignore", "pipe", "ignore"] }).trimEnd().split("\t");
      if (location[0] === tmuxIdentity.tmux_session) {
        project = location[1] ?? ""; tab = location[2] ?? ""; title = location.slice(3).join("\t");
      }
    } catch { /* Final events remain durable after their pane closes. */ }
    const historyDir = join(dir, "history");
    const file = join(historyDir, `hook-opencode-${process.pid}-${processStart}.json`);
    mkdirSync(historyDir, { recursive: true, mode: 0o700 });
    let entries: unknown[] = [];
    try {
      const saved = JSON.parse(readFileSync(file, "utf8"));
      if (Array.isArray(saved)) entries = saved.slice(-255);
    } catch { /* First event or damaged history. */ }
    entries.push({ ...signal, ...tmuxIdentity, title, project, tab, cwd: process.cwd() });
    atomic(file, entries);
    historyLast = signature;
  }

  function publish(ended = false) {
    const current = sessions.get(session);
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
      session_id: session, state, activity, detail, updated_ms: Date.now() };
    try {
      mkdirSync(dir, { recursive: true, mode: 0o700 });
      atomic(destination, signal);
      last = signature;
    } catch { /* Observability must never interrupt the agent. */ }
    try { journal(signal); } catch { /* Journal failure is independent of state. */ }
  }

  function removeCurrent() {
    try {
      const saved = JSON.parse(readFileSync(destination, "utf8"));
      if (saved.provider === "opencode" && saved.process_start === processStart && saved.session_id === session)
        unlinkSync(destination);
    } catch { /* Already removed or another project owns the PID's state. */ }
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
      roots.delete(event.session);
      if (event.session === session) { publish(true); removeCurrent(); }
      sessions.delete(event.session);
      return;
    }
    if (event.type === "session.created" || event.type === "session.updated")
      roots.set(event.session, !event.parent);
    if (!await isRoot(event.session) || disposed) return;
    let current = sessions.get(event.session);
    if (!current) {
      current = { active: false, completed: false, failed: false, detail: "Ready for a prompt",
        approvals: new Set(), questions: new Set() };
      sessions.set(event.session, current);
    }
    // There is no per-client navigation event in the server plugin API. Follow
    // the latest root activation; passive updates and old completions cannot
    // steal the selected session. Explicit API-driven selection is observable.
    if (!session || event.type === "session.created" || event.type === "tui.session.select"
      || event.type === "session.status" && event.status !== "idle") session = event.session;
    switch (event.type) {
      case "session.status":
      case "session.idle":
        if (event.status === "busy" || event.status === "retry") {
          current.active = true; current.completed = false; current.failed = false;
          current.detail = event.status === "retry" ? "Retrying provider request" : "Working";
        } else {
          current.completed ||= current.active;
          current.active = false;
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
    queue = queue.then(() => observe(event)).catch(() => { /* Never reject a provider hook. */ });
    return queue;
  }

  return {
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
      disposed = true;
      publish(true);
      removeCurrent();
      sessions.clear(); roots.clear(); deleted.clear();
    },
  };
};

export default muxscope;
