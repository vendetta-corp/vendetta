// Muxscope observer. No prompts, messages, or tool arguments are stored.
import { mkdirSync, readFileSync, renameSync, writeFileSync, unlinkSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import type { ExtensionAPI, ExtensionContext } from "@oh-my-pi/pi-coding-agent";

type Activity = "started" | "working" | "input" | "approval" | "completed" | "error" | "stopped";
type Signal = {
  provider: string; pid: number; process_start: string; session_id: string;
  state: string; activity: Activity; detail: string; updated_ms: number;
};

// Extension factories also run for in-process task agents. Only the first root
// session owns this process's record; UI availability does not identify a root.
const ownerKey = Symbol.for("muxscope.omp.observer");
const host = globalThis as typeof globalThis & { [ownerKey]?: object };

export default function muxscope(pi: ExtensionAPI) {
  const owner = {};
  const dir = join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "muxscope");
  const destination = join(dir, `omp-${process.pid}.json`);
  const temporary = join(dir, `.omp-${process.pid}.tmp`);
  let session = "";
  let cwd = "";
  let sessionFile = "";
  let active = false;
  let phase: Activity = "started";
  let detail = "Ready for a prompt";
  let historyLast = "";
  const questions = new Set<string>();
  const approvals = new Set<string>();

  function root(ctx: ExtensionContext): boolean {
    return host[ownerKey] === owner && ctx.sessionManager.getSessionId() === session;
  }

  function journal(signal: Signal) {
    const tmux = process.env.TMUX;
    const pane = process.env.TMUX_PANE;
    if (!tmux || !pane || !tmux.includes(",")) return;
    const socketAndPid = tmux.slice(0, tmux.lastIndexOf(","));
    const serverPid = socketAndPid.slice(socketAndPid.lastIndexOf(",") + 1);
    if (!/^\d+$/.test(serverPid)) return;
    const serverStat = readFileSync(`/proc/${serverPid}/stat`, "utf8");
    const serverStart = serverStat.slice(serverStat.lastIndexOf(")") + 1).trim().split(/\s+/)[19];
    const boot = readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
    if (!serverStart || !boot) return;
    const server = `${socketAndPid},${serverStart},${boot}`;
    const signature = `${server}:${pane}:${session}:${signal.activity}`;
    if (signature === historyLast) return;
    const historyDir = join(dir, "history");
    let project = "", tab = "", title = "";
    const tmuxSession = "$" + tmux.slice(tmux.lastIndexOf(",") + 1);
    try {
      const socket = socketAndPid.slice(0, socketAndPid.lastIndexOf(","));
      const location = execFileSync("tmux", ["-S", socket, "display-message", "-p",
        "-t", `${tmuxSession}:${pane}`, "#{session_id}\t#{session_name}\t#{window_index}: #{window_name}\t#{pane_title}"],
        { encoding: "utf8", timeout: 250, stdio: ["ignore", "pipe", "ignore"] }).trimEnd().split("\t");
      if (location[0] === tmuxSession) {
        project = location[1] ?? ""; tab = location[2] ?? ""; title = location.slice(3).join("\t");
      }
    } catch { /* A closed pane must not prevent journaling its final event. */ }
    const file = join(historyDir, `hook-omp-${process.pid}-${signal.process_start}.json`);
    const temporary = join(historyDir, `.omp-${process.pid}.tmp`);
    mkdirSync(historyDir, { recursive: true, mode: 0o700 });
    let entries: unknown[] = [];
    try { const saved = JSON.parse(readFileSync(file, "utf8")); if (Array.isArray(saved)) entries = saved; } catch { /* First event. */ }
    entries.push({ ...signal, server, pane, tmux_session: tmuxSession, title, project, tab, cwd, session_file: sessionFile });
    writeFileSync(temporary, JSON.stringify(entries.slice(-256)), { mode: 0o600 });
    renameSync(temporary, file);
    historyLast = signature;
  }

  function publish() {
    if (!session) return;
    try {
      const stat = readFileSync(`/proc/${process.pid}/stat`, "utf8");
      const process_start = stat.slice(stat.lastIndexOf(")") + 1).trim().split(/\s+/)[19];
      const activity: Activity = approvals.size ? "approval" : questions.size ? "input" : active ? "working" : phase;
      const state = activity === "approval" ? "approval" : activity === "working" ? "running"
        : activity === "input" || activity === "completed" || activity === "error" ? "input" : "idle";
      const message = approvals.size ? "Permission requested" : questions.size ? "Question needs an answer" : detail;
      mkdirSync(dir, { recursive: true, mode: 0o700 });
      const signal = { provider: "omp", pid: process.pid, process_start,
        session_id: session, state, activity, detail: message, updated_ms: Date.now() };
      writeFileSync(temporary, JSON.stringify(signal), { mode: 0o600 });
      renameSync(temporary, destination);
      journal(signal);
    } catch { /* Observability must never interrupt the agent. */ }
  }

  function start(ctx: ExtensionContext) {
    if (host[ownerKey] && host[ownerKey] !== owner) return;
    host[ownerKey] = owner;
    session = ctx.sessionManager.getSessionId();
    cwd = ctx.cwd;
    sessionFile = ctx.sessionManager.getSessionFile() ?? "";
    active = !ctx.isIdle();
    phase = "started";
    detail = active ? "Working" : "Ready for a prompt";
    questions.clear(); approvals.clear(); publish();
  }
  pi.on("session_start", (_event, ctx) => { if (!session) start(ctx); });
  pi.on("session_switch", (_event, ctx) => start(ctx));
  pi.on("agent_start", (_event, ctx) => {
    if (!root(ctx)) return;
    active = true; phase = "working"; detail = "Working"; publish();
  });
  pi.on("agent_end", (event, ctx) => {
    if (!root(ctx)) return;
    active = false;
    questions.clear(); approvals.clear();
    const last = event.messages.findLast((message) => message.role === "assistant");
    phase = last?.role === "assistant" && last.stopReason === "error" ? "error" : "completed";
    detail = phase === "error" ? "Agent error · needs attention" : "Turn complete · ready for you";
    publish();
  });
  pi.on("tool_execution_start", (event, ctx) => {
    if (!root(ctx)) return;
    if (event.toolName === "ask") questions.add(event.toolCallId);
    detail = `Tool: ${event.toolName}`; publish();
  });
  pi.on("tool_execution_end", (event, ctx) => {
    if (!root(ctx)) return;
    questions.delete(event.toolCallId); detail = "Working"; publish();
  });
  // These events are emitted by newer omp releases. Earlier releases still expose
  // agent/tool lifecycle and ask; they cannot report the native approval dialog.
  pi.on("tool_approval_requested", (event, ctx) => {
    if (!root(ctx)) return;
    approvals.add(event.toolCallId); publish();
  });
  pi.on("tool_approval_resolved", (event, ctx) => {
    if (!root(ctx)) return;
    approvals.delete(event.toolCallId); publish();
  });
  pi.on("auto_retry_start", (_event, ctx) => {
    if (!root(ctx)) return;
    active = true; phase = "working"; detail = "Retrying provider request"; publish();
  });
  pi.on("session_shutdown", (_event, ctx) => {
    if (!root(ctx)) return;
    active = false; phase = "stopped"; detail = "Session ended";
    questions.clear(); approvals.clear(); publish();
    try { unlinkSync(destination); } catch { /* Already removed. */ }
    session = "";
    delete host[ownerKey];
  });
}
