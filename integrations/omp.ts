// Muxscope observer and private native input bridge. Journals contain metadata only.
import { mkdirSync, readFileSync, renameSync, writeFileSync, unlinkSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { boundedQuestion, createInteractiveBridge, preflightRejection, rejection, type Identity, type InteractiveBridge, type Question, type Request } from "./.muxscope/interactive";
import type { AskToolDetails, AskToolInput, ExtensionAPI, ExtensionContext, QuestionResult, ToolDefinition } from "@oh-my-pi/pi-coding-agent";

type AskResult = { content: Array<{ type: "text"; text: string }>; details: AskToolDetails };

type Activity = "started" | "working" | "input" | "approval" | "completed" | "error" | "stopped";
type Signal = {
  provider: string; pid: number; process_start: string; session_id: string;
  state: string; activity: Activity; detail: string; updated_ms: number;
};

// Extension factories also run for in-process task agents. Only the first root
// session owns this process's record; UI availability does not identify a root.
const ownerKey = Symbol.for("muxscope.omp.observer");
const host = globalThis as typeof globalThis & { [ownerKey]?: object };

function remoteResult(question: Question, request: Request): AskResult {
  if (!request.answers || request.answers.length !== question.questions.length) throw rejection("invalid_answer");
  const results: QuestionResult[] = question.questions.map((item, index) => {
    const answer = request.answers![index];
    const options = item.options.map(option => option.label);
    const selected = new Set(answer.selected_options);
    const custom = answer.custom_input;
    if (answer.id !== item.id || selected.size !== answer.selected_options.length
      || answer.selected_options.some(label => !options.includes(label))
      || (custom !== undefined && (!custom.trim() || Buffer.byteLength(custom) > 16 * 1024))
      || (!item.multi && selected.size + (custom !== undefined ? 1 : 0) !== 1)
      || (answer.note !== undefined && (Buffer.byteLength(answer.note) > 16 * 1024 || (!selected.size && custom === undefined)))) {
      throw rejection("invalid_answer");
    }
    return { id: item.id, question: item.question, options, multi: item.multi ?? false,
      selectedOptions: options.filter(label => selected.has(label)), customInput: custom,
      note: answer.note, timedOut: undefined };
  });
  if (results.length > 1) {
    const lines = results.map(result => {
      const note = result.note ? ` (note: ${result.note})` : "";
      if (result.customInput !== undefined) return `${result.id}: "${result.customInput}"${note}`;
      if (result.selectedOptions.length) return result.multi
        ? `${result.id}: [${result.selectedOptions.join(", ")}]${note}`
        : `${result.id}: ${result.selectedOptions[0]}${note}`;
      return result.multi ? `${result.id}: []${note}` : `${result.id}: (cancelled)${note}`;
    });
    return { content: [{ type: "text" as const, text: `User answers:\n${lines.join("\n")}` }], details: { results } };
  }
  const { id: _id, ...details } = results[0];
  const parts: string[] = [];
  if (details.selectedOptions.length) parts.push(`User selected: ${details.multi ? details.selectedOptions.join(", ") : details.selectedOptions[0]}`);
  if (details.customInput !== undefined) parts.push(details.customInput.includes("\n")
    ? `User provided custom input:\n${details.customInput.split("\n").map(line => `  ${line}`).join("\n")}`
    : `User provided custom input: ${details.customInput}`);
  if (details.note) parts.push(details.note.includes("\n")
    ? `User added note:\n${details.note.split("\n").map(line => `  ${line}`).join("\n")}`
    : `User added note: ${details.note}`);
  return { content: [{ type: "text" as const, text: parts.length ? parts.join("\n") : "User did not select any options" }], details };
}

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
  let context: ExtensionContext | undefined;
  let processStart = "";
  let bridge: InteractiveBridge | undefined;
  let registered = false;
  let generation = new AbortController();
  let serial = Promise.resolve();
  let asks = 0;
  let imageSubmitted = false;
  let pending: { question: Question; toolCallId: string; ctx: ExtensionContext; accept: (request: Request) => void } | undefined;

  function identity(): Identity | null {
    if (!context || !root(context) || !processStart) return null;
    return { provider: "omp", pid: process.pid, process_start: processStart, session_id: session };
  }

  function invalidate() {
    pending = undefined;
    generation.abort();
    generation = new AbortController();
  }

  function registerAsk() {
    if (registered || typeof pi.getAllTools !== "function" || typeof pi.registerTool !== "function") return;
    // Same-name native delegation and late registration are verified on 18.1.14.
    // On older SDKs keep the original ask rather than replacing it with a tool
    // that cannot delegate its local UI.
    const version = /^(\d+)\.(\d+)\.(\d+)(?:$|-)/.exec(pi.pi?.VERSION ?? "");
    if (!version || Number(version[1]) < 18
      || (Number(version[1]) === 18 && (Number(version[2]) < 1
        || (Number(version[2]) === 1 && Number(version[3]) < 14)))) return;
    try {
      const native = pi.getAllTools().find(tool => tool.name === "ask" && tool.sourceInfo?.source === "builtin");
      if (!native) return;
      // Late registration is supported by OMP. Reuse its actual schema and
      // description instead of keeping a subtly divergent copy of the grammar.
      const definition: ToolDefinition<typeof native.parameters, AskToolDetails> & { concurrency: "exclusive"; summary: string } = {
        name: "ask", label: "Ask", summary: "Ask the user a clarifying question",
        description: native.description, parameters: native.parameters,
        approval: "read", strict: true, loadMode: "discoverable", concurrency: "exclusive",
        async execute(toolCallId, value, signal, onUpdate, ctx) {
          if (!ctx.invokeTool) throw new Error("Native ask delegation is unavailable");
          if (!root(ctx)) return ctx.invokeTool<AskToolDetails>(value, { signal, onUpdate });
          const lifecycle = generation.signal;
          const local = new AbortController();
          const abort = () => {
            if (pending?.toolCallId === toolCallId && pending.ctx === ctx) pending = undefined;
            local.abort();
          };
          lifecycle.addEventListener("abort", abort, { once: true });
          signal?.addEventListener("abort", abort, { once: true });
          if (lifecycle.aborted || signal?.aborted) abort();
          const previous = serial;
          let release!: () => void;
          serial = new Promise<void>(resolve => { release = resolve; });
          asks++;
          try {
            await previous;
            if (lifecycle.aborted || signal?.aborted || !root(ctx)) {
              local.abort();
              return await ctx.invokeTool<AskToolDetails>(value, { signal: local.signal, onUpdate });
            }
            const params = value as AskToolInput;
            if (params.questions.length > 16 || params.questions.some(item => item.options.length > 16)) {
              return await ctx.invokeTool<AskToolDetails>(value, { signal: local.signal, onUpdate });
            }
            const question: Question = { id: randomBytes(16).toString("hex"), questions: params.questions.map(item => ({ ...item,
              options: item.options.map(option => ({ ...option })), custom: true })) };
            let chosen: AskResult | undefined;
            let settled = false;
            const eligible = boundedQuestion(question);
            const current = {
              question, toolCallId, ctx,
              accept(request: Request) {
                if (settled || pending !== current || local.signal.aborted || !root(ctx)
                  || request.identity.session_id !== session || request.question_id !== question.id) throw rejection("stale_question");
                if (approvals.size) throw rejection("busy");
                const result = request.cancel ? undefined : remoteResult(question, request);
                // Claim before aborting the delegated UI: neither a duplicate
                // callback nor a re-entrant native cancellation can win afterward.
                settled = true;
                pending = undefined;
                chosen = result;
                try {
                  local.abort();
                  if (request.cancel) ctx.abort();
                } catch { throw new Error("internal"); }
              },
            };
            if (eligible) pending = current;
            try {
              const nativeResult = await ctx.invokeTool<AskToolDetails>(value, { signal: local.signal, onUpdate });
              settled = true;
              if (chosen) return chosen;
              return nativeResult;
            } catch (error) {
              settled = true;
              if (chosen) return chosen;
              throw error;
            } finally {
              if (pending === current) pending = undefined;
            }
          } finally {
            asks--;
            signal?.removeEventListener("abort", abort);
            lifecycle.removeEventListener("abort", abort);
            release();
          }
        },
      };
      pi.registerTool(definition);
      registered = true;
    } catch { /* Older SDKs and unavailable native tools remain entirely local. */ }
  }

  function startBridge() {
    if (bridge || !identity()) return;
    bridge = createInteractiveBridge({
      identity,
      inspect: () => ({ question: approvals.size ? null : pending?.question ?? null, images_supported: typeof pi.sendUserMessage === "function" }),
      answer: async request => {
        const current = pending;
        if (!current || request.question_id !== current.question.id) throw rejection("stale_question");
        current.accept(request);
      },
      ...(typeof pi.sendUserMessage !== "function" ? {} : { image: async (request: Request) => {
        const current = identity();
        if (!current || current.session_id !== request.identity.session_id) throw rejection("stale_identity");
        if (!context || !context.isIdle() || active || asks || pending || questions.size || approvals.size
          || imageSubmitted || context.hasPendingMessages?.()) throw rejection("busy");
        if (!request.image) throw rejection("invalid_request");
        const target = context;
        const model = target.model;
        const lifecycle = generation.signal;
        try {
          if (!model || typeof target.modelRegistry?.getApiKey !== "function"
            || !await target.modelRegistry.getApiKey(model, session)) throw rejection("unavailable");
        } catch (error) { throw preflightRejection(error); }
        // Credentials may resolve asynchronously (OAuth). Revalidate immediately
        // before the void SDK call, including races with local turns and switches.
        if (context !== target || lifecycle.aborted || target.model !== model
          || identity()?.session_id !== request.identity.session_id) throw rejection("stale_identity");
        if (!target.isIdle() || active || asks || pending || questions.size || approvals.size
          || imageSubmitted || target.hasPendingMessages?.()) throw rejection("busy");
        // Reserve only after model/auth readiness. The void API can begin image
        // preprocessing while still idle, so only lifecycle settlement releases it.
        imageSubmitted = true;
        try {
          pi.sendUserMessage([{ type: "text", text: request.text ?? "" },
            { type: "image", data: request.image.data, mimeType: request.image.mime_type }]);
        } catch {
          // A void native call may throw after enqueueing. Keep its reservation.
          throw new Error("internal");
        }
      } }),
    });
  }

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
      session_id: session, state, activity, question_pending: questions.size > 0, detail: message, updated_ms: Date.now() };
      writeFileSync(temporary, JSON.stringify(signal), { mode: 0o600 });
      renameSync(temporary, destination);
      journal(signal);
    } catch { /* Observability must never interrupt the agent. */ }
  }

  function start(ctx: ExtensionContext) {
    if (host[ownerKey] && host[ownerKey] !== owner) return;
    invalidate();
    host[ownerKey] = owner;
    session = ctx.sessionManager.getSessionId();
    context = ctx;
    imageSubmitted = false;
    try {
      const stat = readFileSync(`/proc/${process.pid}/stat`, "utf8");
      processStart = stat.slice(stat.lastIndexOf(")") + 1).trim().split(/\s+/)[19] ?? "";
    } catch { processStart = ""; }
    cwd = ctx.cwd;
    sessionFile = ctx.sessionManager.getSessionFile() ?? "";
    active = !ctx.isIdle();
    phase = "started";
    detail = active ? "Working" : "Ready for a prompt";
    questions.clear(); approvals.clear(); publish();
    registerAsk();
    startBridge();
  }
  pi.on("session_start", (_event, ctx) => { if (!session) start(ctx); });
  pi.on("session_switch", (_event, ctx) => start(ctx));
  pi.on("session_branch", (_event, ctx) => { if (host[ownerKey] === owner) start(ctx); });
  pi.on("session_tree", (_event, ctx) => { if (root(ctx)) invalidate(); });
  pi.on("agent_start", (_event, ctx) => {
    if (!root(ctx)) return;
    active = true; phase = "working"; detail = "Working"; publish();
  });
  pi.on("agent_end", (event, ctx) => {
    if (!root(ctx)) return;
    invalidate();
    imageSubmitted = false;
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
    if (pending?.toolCallId === event.toolCallId) invalidate();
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
    invalidate();
    bridge?.close(); bridge = undefined;
    context = undefined;
    active = false; phase = "stopped"; detail = "Session ended";
    questions.clear(); approvals.clear(); publish();
    try { unlinkSync(destination); } catch { /* Already removed. */ }
    session = "";
    delete host[ownerKey];
  });
}
