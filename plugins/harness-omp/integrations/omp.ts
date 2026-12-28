// Vendetta observer and private native input bridge. Journals contain metadata only.
import { type FSWatcher, mkdirSync, readFileSync, renameSync, watch, writeFileSync, unlinkSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { execFileSync, spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { fileURLToPath } from "node:url";
import { approvalArguments, callKey, boundedApproval, boundedQuestion, boundedTodos, createInteractiveBridge, logicalProject, preflightRejection, processIdentity, rejection, type Approval, type CommandInspection, type DialogEnd, type Identity, type InteractiveBridge, type Question, type Request, type StoredRow, type Subagent, type TodoInspection, type TodoSnapshot } from "./.vendetta/interactive";
import type { AskToolDetails, AskToolInput, ExtensionAPI, ExtensionApprovalAnswer, ExtensionApprovalPrompt, ExtensionContext, ExtensionUIContext, ExtensionUIDialogOptions, ProviderConfig, QuestionResult, ToolDefinition } from "@oh-my-pi/pi-coding-agent";

type AskResult = { content: Array<{ type: "text"; text: string }>; details: AskToolDetails };

type Activity = "started" | "working" | "input" | "approval" | "completed" | "limited" | "error" | "stopped";

// A provider error that says the account's usage limit is spent, not a transient
// capacity or rate error omp retries: the session waits for the limit to reset.
const USAGE_LIMIT = /usage[ _-]?limit|hit your (?:[\w-]+ )?limit|insufficient_quota|quota (?:is )?exceeded/i;
export function usageLimited(message: { stopReason?: string; errorMessage?: string } | undefined): boolean {
  return message?.stopReason === "error" && typeof message.errorMessage === "string"
    && USAGE_LIMIT.test(message.errorMessage);
}
// A provider error that says the login itself was refused (expired, revoked, or
// signed out): the session waits for the owner to sign in again with /login.
const AUTH_FAILED = /\b401\b|authentication[_ ]error|authentication failed|invalid[ _-]?(?:x-)?api[ _-]?key|(?:oauth|access) token (?:has )?(?:expired|been revoked)|\/login\b|not logged in|unauthori[sz]ed/i;
export function authFailed(message: { stopReason?: string; errorMessage?: string } | undefined): boolean {
  return message?.stopReason === "error" && typeof message.errorMessage === "string"
    && !usageLimited(message) && AUTH_FAILED.test(message.errorMessage);
}
// A provider error that says the account has no credit left to pay with: only
// topping up or another model helps.
const NO_CREDIT = /(?<![\w.,])402(?![.,]?\d)(?!\w)(?! tokens)|payment required|credits? (?:are |is |balance is )?(?:depleted|exhausted|too low)|insufficient (?:credits?|balance|funds)/i;
export function outOfCredit(message: { stopReason?: string; errorMessage?: string } | undefined): boolean {
  return message?.stopReason === "error" && typeof message.errorMessage === "string"
    && !usageLimited(message) && NO_CREDIT.test(message.errorMessage);
}
// A resumed session omp moved to another provider's model by itself, as it does
// when it cannot restore the session's own. Models are `provider/id`.
export type ModelMoved = { from: string; to: string };
/** The move `branch` shows against the model now `current`: no last reply, the
 * same provider, or the model the session was left on is none. That one is omp's
 * first choice on resume: the last changed role's (`/switch` records `temporary`),
 * or the default's when the last change was omp's own retry `fallback`. */
export function modelMoved(branch: readonly unknown[], current: { provider?: string; id?: string } | undefined): ModelMoved | undefined {
  if (!current?.provider || !current.id) return;
  let last: { provider: string; model: string } | undefined;
  let role: string | undefined;
  let wanted: string | undefined;
  for (let index = branch.length - 1; index >= 0 && !(last && wanted); index--) {
    const entry = branch[index] as { type?: string; model?: unknown; role?: unknown;
      message?: { role?: string; provider?: unknown; model?: unknown } } | undefined;
    if (!last && entry?.type === "message" && entry.message?.role === "assistant"
      && typeof entry.message.provider === "string" && typeof entry.message.model === "string")
      last = { provider: entry.message.provider, model: entry.message.model };
    if (!wanted && entry?.type === "model_change" && typeof entry.model === "string") {
      const changed = typeof entry.role === "string" ? entry.role : "default";
      role ??= changed === "fallback" ? "default" : changed;
      if (changed === role) wanted = entry.model;
    }
  }
  if (!last || last.provider === current.provider || wanted?.startsWith(`${current.provider}/`)) return;
  return { from: `${last.provider}/${last.model}`, to: `${current.provider}/${current.id}` };
}
/** Whether a login's stored sign-out cause is omp's own, for a refused or expired
 * token, and not the owner's. The cause itself is provider text: never kept. */
export function loginExpired(cause: unknown): boolean {
  return typeof cause === "string" && /^oauth refresh failed|expired|revoked|invalidated|invalid_grant/i.test(cause);
}
/** Whether omp was started with a model on its command line: the owner's pick. */
export function modelFlag(argv: readonly string[]): boolean {
  return argv.some((arg) => /^--(?:model|models|provider)(?:=|$)/.test(arg));
}
// omp's own list of async jobs, which alone names a job's processes: its snapshot for extensions does
// not. A release without it names none, and every job counts as work.
type Jobs = { instance?(): { getJob?(id: string): { process?: { pids?(): readonly number[] } } | undefined } | undefined };
const ompJobs = async () => (await import("@oh-my-pi/pi-coding-agent/async") as { AsyncJobManager?: Jobs }).AsyncJobManager;

type Signal = {
  provider: string; pid: number; process_start: string; session_id: string;
  state: string; activity: Activity; detail: string; updated_ms: number;
};

// The vendetta skill says what reaches the owner and how; this points every
// session at it. Keep in step with plugins/harness-claude/integrations/hooks/register.js.
const ownerNote = "The owner may follow and answer this session away from this terminal, from their phone or another host, through Vendetta (its app, web client, Telegram, or Discord). Read the `vendetta` skill before sending them an image, asking them a question, building a page, setting an alert or timer, or scheduling a follow-up.";

// Extension factories also run for in-process task agents. Only the first root
// session owns this process's record; UI availability does not identify a root.
const ownerKey = Symbol.for("vendetta.omp.observer");
const host = globalThis as typeof globalThis & { [ownerKey]?: object };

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

// The owner answers omp's permission dialog from the apps (the Claude Mod's
// `answer_agent_approval`). omp asks through its UI's `approve`, one prompt for
// any session sharing that UI, so the extension wraps it: a prompt the root
// session's one open approval raised, as its `Allow tool:` line and reason say,
// is offered with the call's input, and the owner's answer closes omp's dialog
// as that answer. Any other prompt, or one beside another open approval, stays
// the terminal's alone.
type ApprovalRequest = { tool: string; reason?: string; input?: Record<string, unknown> };
export type OpenApproval = { approval: Approval; call: string; answer(allow: boolean): void };
type Approve = NonNullable<ExtensionUIContext["approve"]>;
const approveKey = Symbol.for("vendetta.omp.approve");
type Claim = (prompt: ExtensionApprovalPrompt, answer: (allow: boolean) => void) => OpenApproval | undefined;
const approveHost = globalThis as typeof globalThis & { [approveKey]?: { claim?: Claim; release?: (open: OpenApproval) => void } };

const firstLine = (value: unknown) => typeof value === "string" ? value.split("\n").map(part => part.trim()).find(Boolean) ?? "" : "";
const flat = (text: string, chars: number) => {
  const all = [...text.toWellFormed().replace(/\p{Cc}/gu, " ").trim()];
  return all.length <= chars ? all.join("") : all.slice(0, chars - 1).join("").trimEnd() + "\u2026";
};
// What changes nothing of what a command does, and omp's own dialog leaves out as well: how long it
// may take, and a flag that is off.
const unsaid = (tool: string, name: string, value: unknown) => tool === "bash" && (name === "timeout" || value === false);
// omp's names of an edit's text, by the worker's.
const NAMES: Record<string, string> = { old_text: "old_string", new_text: "new_string" };

/** The approval the owner is shown for a call: its tool, each string field's
 * first line, every argument whole, and why omp asks. */
export function describeApproval(id: string, request: ApprovalRequest): Approval {
  const { input: call = {}, tool } = request;
  const said = Object.entries(call).filter(([name, value]) => !unsaid(tool, name, value))
    .map(([name, value]): [string, unknown] => [NAMES[name] && !(NAMES[name] in call) ? NAMES[name] : name, value]);
  const input: Array<[string, string]> = [];
  for (const [name, value] of said) {
    const line = firstLine(value);
    if (line && input.length < 16 && name && name.length <= 64 && name.isWellFormed() && !/\p{Cc}/u.test(name)) input.push([name, flat(line, 200)]);
  }
  const { full, whole } = approvalArguments(said);
  const reason = request.reason ? flat(firstLine(request.reason), 300) : "";
  return { id, tool: flat(tool, 128) || "tool", input: Object.fromEntries(input), full,
    whole: whole && request.input !== undefined, reason: reason || null };
}

/** Whether `prompt` is the one omp raised for `request`. */
export function promptFor(prompt: ExtensionApprovalPrompt, request: ApprovalRequest): boolean {
  const lines = (prompt?.full ?? "").split("\n");
  return lines[0] === `Allow tool: ${request.tool}` && (!request.reason || lines.includes(`Reason: ${request.reason}`));
}

/** `ui.approve`, wrapped once per UI so that a dialog the owner answers from
 * the apps closes as that answer; omp's own dialog answers it otherwise. */
export function wrapApprove(ui: Pick<ExtensionUIContext, "approve"> | undefined, host: { claim?: Claim; release?: (open: OpenApproval) => void } = (approveHost[approveKey] ??= {})) {
  const original = ui?.approve as (Approve & { [approveKey]?: true }) | undefined;
  if (!ui || typeof original !== "function" || original[approveKey]) return;
  const wrapped = (async (prompt: ExtensionApprovalPrompt, options?: ExtensionUIDialogOptions): Promise<ExtensionApprovalAnswer> => {
    const local = new AbortController();
    let remote: ExtensionApprovalAnswer | undefined;
    let open: OpenApproval | undefined;
    try {
      open = host.claim?.(prompt, allow => {
        remote ??= allow ? "once" : "deny";
        local.abort();
      });
    } catch { open = undefined; }
    const signal = options?.signal ? AbortSignal.any([options.signal, local.signal]) : local.signal;
    try {
      const answer = await original.call(ui, prompt, { ...options, signal });
      return remote ?? answer;
    } catch (error) {
      if (remote) return remote;
      throw error;
    } finally {
      if (open) try { host.release?.(open); } catch { /* Display only. */ }
    }
  }) as Approve & { [approveKey]?: true };
  wrapped[approveKey] = true;
  ui.approve = wrapped;
}

// omp's plan review (plan mode's next step) as a native question the owner
// answers from the apps, as Claude's plan approval is: its title and plan, one
// option per choice it offers, and the owner's own words as Refine's feedback.
export type PlanReview = {
  reviewId: string; title?: string; planContent?: string;
  options: Array<{ id: string; label: string; disabled?: boolean }>;
};
const PLAN_BYTES = 48 * 1024;
export function planQuestion(id: string, review: PlanReview): Question | undefined {
  const options = review.options.filter(option => !option.disabled && option.id !== "refine" && option.label);
  const refine = review.options.some(option => option.id === "refine" && !option.disabled);
  if (!options.length || options.length > 16) return;
  let plan = review.planContent ?? "";
  if (Buffer.byteLength(plan) > PLAN_BYTES) plan = Buffer.from(plan).subarray(0, PLAN_BYTES).toString("utf8").replace(/\uFFFD$/, "") + "\n\u2026";
  const question = [review.title?.trim(), plan.trim()].filter(Boolean).join("\n\n") || "Plan review";
  return { id, questions: [{ id: "plan", header: "Plan review", question,
    options: options.map(option => ({ label: option.label })), custom: refine }] };
}
/** Whether a call submits the plan for review: omp 19's own tool, before that a write to a device. */
export function proposes(tool: string, input: Record<string, unknown>): boolean {
  return tool === "propose" || tool === "write" && [input.path, input.file_path].includes("xd://propose");
}
/** The choice an answer to `planQuestion` makes, and Refine's feedback. */
export function planChoice(review: PlanReview, request: Request): { choice: string; feedback?: string } {
  const answer = request.answers?.length === 1 ? request.answers[0] : undefined;
  if (!answer || answer.id !== "plan") throw rejection("invalid_answer");
  const custom = answer.custom_input?.trim();
  if (custom && !answer.selected_options.length) {
    if (!review.options.some(option => option.id === "refine" && !option.disabled)) throw rejection("invalid_answer");
    return { choice: "refine", feedback: custom };
  }
  const option = answer.selected_options.length === 1 && custom === undefined
    ? review.options.find(option => option.label === answer.selected_options[0] && !option.disabled && option.id !== "refine") : undefined;
  if (!option) throw rejection("invalid_answer");
  return { choice: option.id };
}

// omp's thinking levels, as plugins/harness-omp/src/lib.rs EFFORTS.
const EFFORTS = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

// What the agent is told of a final reply's links that open nothing; begins
// as LINKS_NOTICE does in crates/harness/src/native.rs, and as the Claude Mod's.
const linksNotice = (unresolved: Array<{ link: string; reason: string }>) =>
  "Vendetta: these links in your reply open nothing:\n" +
  unresolved.map((item) => `- ${item.link}: ${item.reason}`).join("\n") +
  "\nCopy the right ones from what `vendetta agent list`, `messages`, `team`, or `vendetta diff list` print, " +
  "or drop them, then end your turn with your whole reply again: only your last message reaches the owner.";

// The text of an assistant message.
export function assistantText(message: unknown): string {
  const content = (message as { content?: unknown } | undefined)?.content;
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content.filter((block) => block?.type === "text" && typeof block.text === "string").map((block) => block.text).join("\n");
}

// What a `vendetta` command prints as JSON, given `input` on stdin; null
// past 3 s, past `max` characters, or on any failure.
function vendettaJson(argv: string[], input = "", max = 65536): Promise<any> {
  return new Promise((resolve) => {
    let out = "";
    let done = false;
    let child: ReturnType<typeof spawn> | undefined;
    const finish = (value: any) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      try { child?.kill(); } catch { /* gone */ }
      resolve(value);
    };
    const timer = setTimeout(() => finish(null), 3000);
    try {
      child = spawn(argv[0], argv.slice(1), { stdio: ["pipe", "pipe", "ignore"] });
    } catch { finish(null); return; }
    child.on("error", () => finish(null));
    child.stdout?.on("data", (chunk) => { out += chunk; if (out.length > max) finish(null); });
    child.on("close", () => { try { finish(JSON.parse(out)); } catch { finish(null); } });
    child.stdin?.on("error", () => {});
    child.stdin?.end(input);
  });
}

// A final reply's `vendetta://` links that open nothing, as the worker finds
// them through `vendetta agent check-links`; past 3 s, or on any failure, none.
export async function brokenLinks(text: string, argv = ["vendetta", "agent", "check-links"]): Promise<Array<{ link: string; reason: string }>> {
  if (!/vendetta:\/\//i.test(text)) return [];
  const unresolved = (await vendettaJson(argv, text.slice(0, 262144)))?.unresolved;
  return Array.isArray(unresolved)
    ? unresolved.filter((item) => typeof item?.link === "string" && typeof item?.reason === "string").slice(0, 32)
    : [];
}

// The owner's workflows for this session's role and project, as the worker
// composes them (`vendetta workflow mine`): read at most every 30 s; the last
// text stands while a read fails.
export function workflowReader(argv = ["vendetta", "workflow", "mine", "--json"], every = 30000): () => Promise<string> {
  let text = "";
  let read = -Infinity;
  let pending: Promise<string> | null = null;
  const fetch = async () => {
    const answer = await vendettaJson(argv, "", 1 << 20);
    if (typeof answer?.text === "string") text = answer.text;
    // None applying is read again next turn: a session that becomes a
    // manager gets its text then.
    read = text ? Date.now() : -Infinity;
    return text;
  };
  return () => {
    if (Date.now() - read < every) return Promise.resolve(text);
    pending ??= fetch().finally(() => { pending = null; });
    return pending;
  };
}

// The vendetta.toml a write or edit just wrote, by its absolute path.
export function writtenProjectFile(toolName: string, input: Record<string, unknown>, cwd: string): string | null {
  if (toolName !== "write" && toolName !== "edit") return null;
  const named = [input.path, input.file_path].find((value): value is string => typeof value === "string");
  if (!named) return null;
  const path = named.startsWith("/") ? named : join(cwd, named);
  return path.split("/").at(-1) === "vendetta.toml" ? path : null;
}

// Why a vendetta.toml as written does not check, as the worker checks one it
// reads from the default branch (`vendetta project check`); null when it checks.
export async function projectFileError(path: string, argv = ["vendetta", "project", "check"]): Promise<string | null> {
  const error = (await vendettaJson([...argv, path]))?.error;
  return typeof error === "string" && error ? error.slice(0, 4000) : null;
}

// Keep in step with plugins/harness-claude/integrations/hooks/bridge.js.
const projectFileNotice = (path: string, error: string) =>
  `Vendetta: ${path} does not check: ${error}\n` +
  "Fix it before you commit and push it: Vendetta reads it from the default branch, and an invalid one changes nothing.";

// The shared Claude login (src/worker/proxies.rs `launch_environment`): the
// worker names the Claude proxy's socket and points ANTHROPIC_BASE_URL at
// `claudeOrigin`, which resolves nowhere, so a request reaches the login only
// through the socket. omp's https transport bypasses `fetch`; plain http goes
// through it. Its own login stays stored and unused: the placeholder, an OAuth
// one so omp sends what Claude's OAuth does, wins over it; the proxy drops it.
export const claudeSocketVariable = "VENDETTA_ANTHROPIC_UNIX_SOCKET";
export const claudeOrigin = "http://claude.vendetta.invalid";
export const claudePlaceholder = "sk-ant-oat01-vendetta-placeholder";
const routesKey = Symbol.for("vendetta.omp.routes");

// Requests to each origin in `routes` go to its socket, as plain http on
// localhost; any other goes as before.
export function socketFetch(original: typeof fetch, routes: Map<string, string>): typeof fetch {
  const routed = ((input: string | URL | Request, init?: RequestInit) => {
    const href = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    for (const [prefix, socket] of routes) {
      if (!href.startsWith(`${prefix}/`)) continue;
      const { pathname, search } = new URL(href);
      const url = `http://localhost${pathname}${search}`;
      const request = input instanceof Request ? new Request(url, input) : url;
      return original(request, { ...init, unix: socket } as RequestInit);
    }
    return original(input, init);
  }) as typeof fetch;
  return Object.assign(routed, original);
}

export function claudeFetch(original: typeof fetch, socket: string): typeof fetch {
  return socketFetch(original, new Map([[claudeOrigin, socket]]));
}

// The requests under each of `prefixes` through `socket`, by one wrapper of
// `target`'s fetch however often the extension loads.
function route(target: { fetch: typeof fetch }, socket: string, ...prefixes: string[]): typeof fetch {
  const holder = target as typeof target & { [routesKey]?: Map<string, string> };
  if (!holder[routesKey]) {
    holder[routesKey] = new Map();
    target.fetch = socketFetch(target.fetch, holder[routesKey]);
  }
  for (const prefix of prefixes) holder[routesKey].set(prefix, socket);
  return ((input: string | URL | Request, init?: RequestInit) => target.fetch(input, init)) as typeof fetch;
}

// omp's usage meter on the shared login. omp polls with its own stored login and
// a fetch taken before extensions load, so it would read that account at
// api.anthropic.com. This runs omp's own Claude usage reader with the placeholder
// and a fetch that lets out `GET /api/oauth/usage` alone, on the socket, where
// the proxy adds the login; anything else it asks (profile, saved resets, the
// canonical host) is refused here, so the meter shows the shared login's usage.
// omp asks `supports` of each stored login's request as it builds the poll, then
// refreshes an expiring one before fetching; `supports` puts the placeholder in
// the request's place, so the poll holds no refresh token and refreshes nothing,
// and every stored account shares one cached read, reported as one account.
export const claudeUsagePath = "/api/oauth/usage";
export const claudeUsageAccount = "vendetta-shared-login";
type Usage = NonNullable<ProviderConfig["usage"]>;
const builtinClaudeUsage = async (): Promise<Usage | undefined> =>
  (await import("@oh-my-pi/pi-ai") as { claudeUsageProvider?: Usage }).claudeUsageProvider;

export function claudeUsageFetch(routed: typeof fetch): typeof fetch {
  return ((input: string | URL | Request, init?: RequestInit) => {
    const href = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    const method = (init?.method ?? (input instanceof Request ? input.method : "GET")).toUpperCase();
    if (method !== "GET" || href !== `${claudeOrigin}${claudeUsagePath}`) {
      return Promise.resolve(new Response('{"type":"error","error":{"type":"permission_error"}}',
        { status: 403, headers: { "content-type": "application/json" } }));
    }
    return routed(input, init);
  }) as typeof fetch;
}

export function claudeUsage(routed: typeof fetch, builtin = builtinClaudeUsage): Usage {
  const loaded = builtin().catch(() => undefined);
  let reader: Usage | undefined;
  void loaded.then(value => { reader = value; });
  return {
    id: "anthropic",
    supports: params => {
      if (params.provider !== "anthropic") return false;
      Object.assign(params, { baseUrl: claudeOrigin, credential: { type: "oauth", accessToken: claudePlaceholder } });
      return true;
    },
    async fetchUsage(params, ctx) {
      const own = await loaded;
      if (!own || params.provider !== "anthropic") return null;
      const report = await own.fetchUsage(
        { ...params, baseUrl: claudeOrigin, credential: { type: "oauth", accessToken: claudePlaceholder } },
        { ...ctx, fetch: claudeUsageFetch(routed) },
      );
      return report && { ...report, metadata: { ...report.metadata, accountId: claudeUsageAccount } };
    },
    parseRateLimitHeaders: (headers, now, context) => reader?.parseRateLimitHeaders?.(headers, now, context) ?? null,
  };
}

// omp's Anthropic model list on the shared login (#319). omp's own discovery asks
// api.anthropic.com with a fetch taken before extensions load, so it would never
// reach the socket. This runs that same discovery with the placeholder, the
// proxy's origin, and a fetch that lets `GET /v1/models` alone out on the socket
// (models.dev, the public catalog it reads names and prices from, goes as
// before). omp takes a provider's own discovery as the whole list, so its
// bundled models the account does not list stay beside the listed ones, as they
// do with omp's discovery; a failed read throws, and omp keeps what it has.
export const claudeModelsPath = "/v1/models";
type Catalog = {
  anthropicModelManagerOptions(config: { apiKey?: string; baseUrl?: string; fetch?: typeof fetch }): { fetchDynamicModels?: () => Promise<readonly any[] | null> };
  getBundledModels(provider: string): readonly any[];
};
const builtinCatalog = async (): Promise<Catalog> => await import("@oh-my-pi/pi-catalog") as unknown as Catalog;

export function claudeModelsFetch(routed: typeof fetch): typeof fetch {
  return ((input: string | URL | Request, init?: RequestInit) => {
    const href = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    if (!href.startsWith(`${claudeOrigin}/`)) return routed(input, init);
    const method = (init?.method ?? (input instanceof Request ? input.method : "GET")).toUpperCase();
    const path = href.slice(claudeOrigin.length).split("?")[0];
    if (method !== "GET" || path !== claudeModelsPath) {
      return Promise.resolve(new Response('{"type":"error","error":{"type":"permission_error"}}',
        { status: 403, headers: { "content-type": "application/json" } }));
    }
    return routed(input, init);
  }) as typeof fetch;
}

export function claudeModels(routed: typeof fetch, catalog = builtinCatalog) {
  return async () => {
    const own = await catalog();
    const listed = await own.anthropicModelManagerOptions({
      apiKey: claudePlaceholder, baseUrl: claudeOrigin, fetch: claudeModelsFetch(routed),
    }).fetchDynamicModels?.();
    if (!listed) throw new Error("the shared Claude login's model list is unavailable");
    const ids = new Set(listed.map(model => model.id));
    const bundled = own.getBundledModels("anthropic").filter(model => !ids.has(model.id));
    return [...listed, ...bundled.map(model => ({ ...model, baseUrl: claudeOrigin }))];
  };
}

export function sharedClaudeLogin(pi: Pick<ExtensionAPI, "registerProvider">, env = process.env, target: { fetch: typeof fetch } = globalThis, builtin = builtinClaudeUsage, catalog = builtinCatalog) {
  const socket = env[claudeSocketVariable];
  if (!socket) return;
  const routed = route(target, socket, claudeOrigin);
  pi.registerProvider("anthropic", {
    apiKey: claudePlaceholder, usage: claudeUsage(routed, builtin), fetchDynamicModels: claudeModels(routed, catalog),
  });
}

// The shared Codex login for omp's Codex models (#370), as Claude's: the worker
// names the coordinator's Codex socket and turns omp's WebSocket transport off
// (`PI_CODEX_WEBSOCKET=0`, people::proxies `omp_codex_environment`), the
// proxy speaking plain HTTP. omp's `openai-codex` provider goes to `codexBase`,
// which resolves nowhere, with a placeholder the proxy drops for the login and
// its account. Its bundled models name the canonical base, which they keep
// until its discovery answers: their Codex calls there take the socket too.
// omp's own Codex login stays stored and unused.
export const codexSocketVariable = "VENDETTA_CODEX_UNIX_SOCKET";
export const codexOrigin = "http://codex.vendetta.invalid";
export const codexBase = `${codexOrigin}/backend-api`;
export const codexPlaceholder = "vendetta-codex-placeholder";
export const codexUsagePath = "/backend-api/wham/usage";
export const codexModelsPath = "/backend-api/codex/models";
export const codexUsageAccount = "vendetta-shared-codex-login";
// Where omp's Codex usage reader asks: the canonical origin, whatever the base.
const codexCanonical = "https://chatgpt.com";
// Where its bundled Codex models' calls go.
export const codexCanonicalCalls = `${codexCanonical}/backend-api/codex`;
const builtinCodexUsage = async (): Promise<Usage | undefined> =>
  (await import("@oh-my-pi/pi-ai") as { openaiCodexUsageProvider?: Usage }).openaiCodexUsageProvider;
type CodexCatalog = {
  getBundledModels(provider: "openai-codex"): readonly any[];
  openaiCodexModelManagerOptions(config: { resolveAccounts?: () => Promise<readonly { accessToken: string; accountId?: string }[] | null>; baseUrl?: string; fetch?: typeof fetch }): { fetchDynamicModels?: () => Promise<readonly any[] | null> };
};
const builtinCodexCatalog = async (): Promise<CodexCatalog> => await import("@oh-my-pi/pi-catalog") as unknown as CodexCatalog;
const codexRefusal = () => Promise.resolve(new Response('{"error":{"type":"vendetta_proxy","message":"not forwarded"}}',
  { status: 403, headers: { "content-type": "application/json" } }));

// Lets out `GET path` alone, on the socket: at the proxy's origin, or the
// canonical one omp's usage reader always asks.
export function codexOnly(routed: typeof fetch, path: string): typeof fetch {
  return ((input: string | URL | Request, init?: RequestInit) => {
    const href = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    const method = (init?.method ?? (input instanceof Request ? input.method : "GET")).toUpperCase();
    const origin = [codexOrigin, codexCanonical].find(origin => href.startsWith(`${origin}/`));
    const rest = origin ? href.slice(origin.length) : "";
    if (method !== "GET" || rest.split("?")[0] !== path) return codexRefusal();
    return routed(`${codexOrigin}${rest}`, init);
  }) as typeof fetch;
}

export function codexUsage(routed: typeof fetch, builtin = builtinCodexUsage): Usage {
  const loaded = builtin().catch(() => undefined);
  let reader: Usage | undefined;
  void loaded.then(value => { reader = value; });
  const credential = () => ({ type: "oauth", accessToken: codexPlaceholder });
  return {
    id: "openai-codex",
    supports: params => {
      if (params.provider !== "openai-codex") return false;
      Object.assign(params, { baseUrl: codexBase, credential: credential() });
      return true;
    },
    async fetchUsage(params, ctx) {
      const own = await loaded;
      if (!own || params.provider !== "openai-codex") return null;
      const report = await own.fetchUsage(
        { ...params, baseUrl: codexBase, credential: credential() } as never,
        { ...ctx, fetch: codexOnly(routed, codexUsagePath) },
      );
      return report && { ...report, metadata: { ...report.metadata, accountId: codexUsageAccount } };
    },
    parseRateLimitHeaders: (headers, now, context) => reader?.parseRateLimitHeaders?.(headers, now, context) ?? null,
  };
}

// The models the shared login's account lists, by omp's own Codex discovery,
// and omp's bundled ones it does not, on the socket's base.
export function codexModels(routed: typeof fetch, catalog = builtinCodexCatalog) {
  return async () => {
    const own = await catalog();
    const listed = await own.openaiCodexModelManagerOptions({
      resolveAccounts: async () => [{ accessToken: codexPlaceholder }],
      baseUrl: codexBase,
      fetch: codexOnly(routed, codexModelsPath),
    }).fetchDynamicModels?.();
    if (!listed) throw new Error("the shared Codex login's model list is unavailable");
    const ids = new Set(listed.map(model => model.id));
    const bundled = own.getBundledModels("openai-codex").filter(model => !ids.has(model.id));
    return [...listed, ...bundled].map(model => ({ ...model, baseUrl: codexBase }));
  };
}

export function sharedCodexLogin(pi: Pick<ExtensionAPI, "registerProvider">, env = process.env, target: { fetch: typeof fetch } = globalThis, builtin = builtinCodexUsage, catalog = builtinCodexCatalog) {
  const socket = env[codexSocketVariable];
  if (!socket) return;
  const routed = route(target, socket, codexOrigin, codexCanonicalCalls);
  pi.registerProvider("openai-codex", {
    baseUrl: codexBase, apiKey: codexPlaceholder, usage: codexUsage(routed, builtin), fetchDynamicModels: codexModels(routed, catalog),
  });
}

// The shared Google login for omp's Antigravity models, as Codex's: the
// worker names the socket agy's bridge reaches (`VENDETTA_GOOGLE_UNIX_SOCKET`,
// people::proxies `omp_google_environment`), whose proxy forwards Cloud
// Code's `v1internal` methods with the coordinator's Google token. omp's
// `google-antigravity` provider goes to `googleOrigin`, which resolves
// nowhere, with a placeholder token and the account's Cloud Code project,
// which `loadCodeAssist` names, in the key omp parses. omp sends a model
// with its own base and never the canonical endpoints, so every listed model
// takes that base; the canonical ones (where omp's usage reader asks, and
// its fallbacks) are routed too. omp's own Antigravity login stays stored and unused.
export const googleSocketVariable = "VENDETTA_GOOGLE_UNIX_SOCKET";
export const googleOrigin = "http://google.vendetta.invalid";
export const googlePlaceholder = "vendetta-google-placeholder";
export const googleLoadPath = "/v1internal:loadCodeAssist";
export const googleUsageAccount = "vendetta-shared-google-login";
const googleCanonical = ["https://daily-cloudcode-pa.googleapis.com", "https://daily-cloudcode-pa.sandbox.googleapis.com"];
const googleMetadata = { ideType: "ANTIGRAVITY" };
type GoogleCatalog = {
  getBundledModels(provider: "google-antigravity"): readonly any[];
  googleAntigravityModelManagerOptions(config: { oauthToken?: string; endpoint?: string; fetch?: typeof fetch }): { fetchDynamicModels?: () => Promise<readonly any[] | null> };
};
const builtinGoogleCatalog = async (): Promise<GoogleCatalog> => await import("@oh-my-pi/pi-catalog") as unknown as GoogleCatalog;
const builtinGoogleUsage = async (): Promise<Usage | undefined> =>
  (await import("@oh-my-pi/pi-ai") as { antigravityUsageProvider?: Usage }).antigravityUsageProvider;

/** The account's Cloud Code project, by `loadCodeAssist` on the socket, in
 * `ms` at most; "" when it cannot be read (model calls then get the
 * proxy's refusal saying why). */
export async function googleProject(routed: typeof fetch, ms = 3000): Promise<string> {
  try {
    const response = await routed(`${googleOrigin}${googleLoadPath}`, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${googlePlaceholder}` },
      body: JSON.stringify({ metadata: googleMetadata }),
      signal: AbortSignal.timeout(ms),
    });
    if (!response.ok) return "";
    const project = (await response.json() as { cloudaicompanionProject?: unknown }).cloudaicompanionProject;
    return typeof project === "string" ? project : "";
  } catch { return ""; }
}

/** The key omp's Antigravity provider parses: the placeholder and the project. */
export function googleKey(project: string): string {
  return JSON.stringify({ token: googlePlaceholder, projectId: project });
}

export function googleModels(routed: typeof fetch, catalog = builtinGoogleCatalog) {
  return async () => {
    const own = await catalog();
    const listed = await own.googleAntigravityModelManagerOptions({
      oauthToken: googlePlaceholder, endpoint: googleOrigin, fetch: routed,
    }).fetchDynamicModels?.();
    if (!listed) throw new Error("the shared Google login's model list is unavailable");
    const ids = new Set(listed.map(model => model.id));
    const bundled = own.getBundledModels("google-antigravity").filter(model => !ids.has(model.id));
    return [...listed, ...bundled].map(model => ({ ...model, baseUrl: googleOrigin }));
  };
}

export function googleUsage(routed: typeof fetch, builtin = builtinGoogleUsage): Usage {
  const loaded = builtin().catch(() => undefined);
  let reader: Usage | undefined;
  void loaded.then(value => { reader = value; });
  const credential = (project: unknown) => ({ type: "oauth", accessToken: googlePlaceholder, ...(typeof project === "string" ? { projectId: project } : {}) });
  return {
    id: "google-antigravity",
    supports: params => {
      if (params.provider !== "google-antigravity") return false;
      Object.assign(params, { baseUrl: googleOrigin, credential: credential((params as { credential?: { projectId?: unknown } }).credential?.projectId) });
      return true;
    },
    async fetchUsage(params, ctx) {
      const own = await loaded;
      if (!own || params.provider !== "google-antigravity") return null;
      const report = await own.fetchUsage(
        { ...params, baseUrl: googleOrigin, credential: credential((params as { credential?: { projectId?: unknown } }).credential?.projectId) } as never,
        { ...ctx, fetch: routed },
      );
      return report && { ...report, metadata: { ...report.metadata, accountId: googleUsageAccount } };
    },
    parseRateLimitHeaders: (headers, now, context) => reader?.parseRateLimitHeaders?.(headers, now, context) ?? null,
  };
}

export async function sharedGoogleLogin(pi: Pick<ExtensionAPI, "registerProvider">, env = process.env, target: { fetch: typeof fetch } = globalThis,
  builtin = builtinGoogleUsage, catalog = builtinGoogleCatalog) {
  const socket = env[googleSocketVariable];
  if (!socket) return;
  const routed = route(target, socket, googleOrigin, ...googleCanonical);
  pi.registerProvider("google-antigravity", {
    baseUrl: googleOrigin, apiKey: googleKey(await googleProject(routed)),
    usage: googleUsage(routed, builtin), fetchDynamicModels: googleModels(routed, catalog),
  });
}

/** The SHA-256 of a file, or "" when it cannot be read. */
export function sourceDigest(path: string): string {
  try { return createHash("sha256").update(readFileSync(path)).digest("hex"); } catch { return ""; }
}

/** Whether the file at `path` is no longer the one loaded (`loaded`, its digest
 * then) and the editor holds nothing (`typed` is ""), so a restart loses nothing. */
export function integrationReplaced(path: string, loaded: string, typed: unknown): boolean {
  if (!path || !loaded || typed !== "") return false;
  const current = sourceDigest(path);
  return !!current && current !== loaded;
}

/** `window`: how many tokens it holds, where omp knows. */
export type OfferedModel = { id: string; name: string; window?: number };

/** The models a session can run, as Vendetta's model picker offers them: at most
 * 512, each `provider/id` (what `--model` takes) and its name, one line each. */
export function offeredModels(models: Array<{ provider?: unknown; id?: unknown; name?: unknown; contextWindow?: unknown }>): OfferedModel[] {
  const offered: OfferedModel[] = [];
  const seen = new Set<string>();
  for (const model of models) {
    if (typeof model?.provider !== "string" || typeof model.id !== "string") continue;
    const id = `${model.provider}/${model.id}`;
    if (seen.has(id) || id.length > 256 || /\s|\p{Cc}/u.test(id) || id.startsWith("-")) continue;
    const name = typeof model.name === "string" && model.name.trim() && model.name.length <= 256 && !/\p{Cc}/u.test(model.name)
      ? model.name.trim() : id;
    seen.add(id);
    const window = model.contextWindow;
    offered.push({ id, name, ...(Number.isSafeInteger(window) && (window as number) > 0 ? { window: window as number } : {}) });
    if (offered.length >= 512) break;
  }
  return offered;
}

// The logins omp runs on, as Vendetta's login picker names them, and the omp
// provider each routes through the worker's socket while it is the
// coordinator's (`sharedClaudeLogin`, `sharedCodexLogin`, `sharedGoogleLogin`).
export type LoginName = "claude" | "codex" | "google" | "native";
export type LoginSourceName = "own" | "coordinator";
const routedProviders: Record<Exclude<LoginName, "native">, { provider: string; socket: string }> = {
  claude: { provider: "anthropic", socket: "VENDETTA_ANTHROPIC_UNIX_SOCKET" },
  codex: { provider: "openai-codex", socket: "VENDETTA_CODEX_UNIX_SOCKET" },
  google: { provider: "google-antigravity", socket: "VENDETTA_GOOGLE_UNIX_SOCKET" },
};

/** The login an omp provider runs on: `anthropic` Claude, `openai-codex`
 * ChatGPT, `google-*` Google, any other omp's own (`native`). */
export function loginOf(provider: string): LoginName {
  if (provider === "anthropic") return "claude";
  if (provider === "openai-codex") return "codex";
  if (provider.startsWith("google-")) return "google";
  return "native";
}

/** Where this session takes an omp provider's login: the coordinator's for
 * the provider its socket routes, else its own. */
export function sourceOf(provider: string, env: Record<string, string | undefined> = process.env): LoginSourceName {
  const login = loginOf(provider);
  if (login === "native") return "own";
  const routed = routedProviders[login];
  return routed.provider === provider && env[routed.socket] ? "coordinator" : "own";
}

/** `as_of_ms`: when omp last asked every provider for its models for this list. */
export type LoginModels = { default?: string; as_of_ms?: number; models: OfferedModel[] };
export type ModelsByLogin = Partial<Record<LoginName, Partial<Record<LoginSourceName, LoginModels>>>>;

/** This session's models by login and source (`omp-models.json`), each with
 * its default there (`defaults`, omp's per provider) when listed: a routed
 * provider's are the coordinator account's. Every login and source this
 * session has is written, an empty one too, so a stale list goes. */
export function modelsByLogin(listed: Array<{ provider?: unknown; id?: unknown; name?: unknown; contextWindow?: unknown }>, defaults: Record<string, string> = {},
  env: Record<string, string | undefined> = process.env): ModelsByLogin {
  const grouped: ModelsByLogin = {};
  const entry = (login: LoginName, source: LoginSourceName) =>
    ((grouped[login] ??= {})[source] ??= { models: [] });
  // Every login this session can take, so one it lists nothing for now is
  // emptied.
  for (const login of ["claude", "codex", "google"] as const) {
    entry(login, env[routedProviders[login].socket] ? "coordinator" : "own");
  }
  entry("native", "own");
  for (const model of listed) {
    if (typeof model?.provider !== "string") continue;
    const [offered] = offeredModels([model]);
    if (!offered) continue;
    const into = entry(loginOf(model.provider), sourceOf(model.provider, env));
    if (into.models.length >= 512 || into.models.some(known => known.id === offered.id)) continue;
    into.models.push(offered);
    const preferred = defaults[model.provider];
    if (!into.default && preferred && preferred === model.id) into.default = offered.id;
  }
  return grouped;
}

/** `known` with this session's lists in their places. One that says no time of
 * its own keeps the time of the list it replaces. */
export function mergeModels(known: unknown, session: ModelsByLogin): ModelsByLogin {
  const merged: ModelsByLogin = {};
  const logins: LoginName[] = ["claude", "codex", "google", "native"];
  if (known && typeof known === "object" && !Array.isArray(known)) {
    for (const login of logins) {
      const sources = (known as Record<string, unknown>)[login];
      if (!sources || typeof sources !== "object") continue;
      for (const source of ["own", "coordinator"] as const) {
        const list = (sources as Record<string, unknown>)[source] as LoginModels | undefined;
        if (list && Array.isArray(list.models)) (merged[login] ??= {})[source] = list;
      }
    }
  }
  for (const login of logins) {
    for (const [source, list] of Object.entries(session[login] ?? {})) {
      const sources = merged[login] ??= {};
      const asOf = list.as_of_ms ?? sources[source as LoginSourceName]?.as_of_ms;
      sources[source as LoginSourceName] = { ...list, ...(typeof asOf === "number" ? { as_of_ms: asOf } : {}) };
    }
  }
  return merged;
}

// omp's default model of each provider, by its own catalog.
type Defaults = () => Promise<Record<string, string>>;
const builtinDefaults: Defaults = async () =>
  ((await import("@oh-my-pi/pi-catalog/provider-models")) as { DEFAULT_MODEL_PER_PROVIDER?: Record<string, string> })
    .DEFAULT_MODEL_PER_PROVIDER ?? {};

/** Whether any provider of `listed` surely answered omp's last refresh, or none
 * was there to ask: omp keeps the models of one that did not, and calls them
 * stale. It says the same of one that did while its shared catalog did not. */
export function providersReached(listed: Array<{ provider?: unknown }>, registry: unknown): boolean {
  type State = { stale?: boolean; models?: unknown[] };
  const states = registry as { getProviderDiscoveryState?: (provider: string) => State | undefined } | undefined;
  const found = [...new Set(listed.map(model => String(model.provider)))]
    .map(provider => states?.getProviderDiscoveryState?.(provider));
  return found.some(state => state?.stale === false && !!state.models?.length) || !found.some(state => state?.stale);
}

/** Writes this session's models into `omp-models.json` in `dir`, by login
 * and source, beside what other sessions wrote there. `asOf` is given when omp
 * just asked every provider for them. */
export async function writeModels(dir: string, listed: Array<{ provider?: unknown; id?: unknown; name?: unknown; contextWindow?: unknown }>,
  env: Record<string, string | undefined> = process.env, defaults: Defaults = builtinDefaults, asOf?: number) {
  let known: Record<string, string> = {};
  try { known = await defaults(); } catch { /* No default first. */ }
  const session = modelsByLogin(listed, known, env);
  if (asOf !== undefined) for (const sources of Object.values(session)) {
    for (const list of Object.values(sources)) list.as_of_ms = asOf;
  }
  const path = join(dir, "omp-models.json");
  let kept: unknown;
  try { kept = JSON.parse(readFileSync(path, "utf8")); } catch { /* None yet. */ }
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const staged = join(dir, `.omp-models-${process.pid}.tmp`);
  writeFileSync(staged, JSON.stringify(mergeModels(kept, session)), { mode: 0o600 });
  renameSync(staged, path);
}

// The plan's limits as omp's usage reports read them (#326), for every provider
// omp reads usage of: the session's account's report, its windows as Vendetta's
// limits, and, on a usage limit, when the window it spent resets.
type Report = { provider: string; fetchedAt?: number; limits?: any[]; metadata?: Record<string, unknown> };
type Account = { active?: boolean; accountId?: string; email?: string; orgId?: string };
export type PlanLimit = { name: string; scope?: string; used_percent: number; window_minutes?: number; resets_at_ms?: number };
export type PlanLimits = { as_of_ms: number; plan?: string; limits: PlanLimit[] };

/** The report of `provider` the session's account has: the one report, else the
 * one naming the account the session uses; none when that cannot be told. */
export function accountReport(reports: readonly Report[] | null | undefined, provider: string, accounts: readonly Account[] = []): Report | undefined {
  const own = (reports ?? []).filter(report => report?.provider === provider && Array.isArray(report.limits));
  if (own.length <= 1) return own[0];
  const active = accounts.find(account => account.active);
  if (!active) return;
  const named = (report: Report) => {
    const meta = report.metadata ?? {};
    const scoped = report.limits?.find(limit => typeof limit?.scope?.accountId === "string")?.scope?.accountId;
    return (!!active.accountId && (meta.accountId === active.accountId || scoped === active.accountId))
      || (!!active.email && typeof meta.email === "string" && meta.email.toLowerCase() === active.email.toLowerCase());
  };
  const matched = own.filter(named);
  return matched.length === 1 ? matched[0] : undefined;
}

const label = (text: unknown, max = 64) => typeof text === "string" && text.trim() && !/\p{Cc}/u.test(text)
  ? [...text.trim()].slice(0, max).join("") : undefined;

/** A report's windows as Vendetta's limits: 16 at most, each with a used
 * fraction, those already reset left out. */
export function planLimits(report: Report, now = Date.now()): PlanLimits {
  const limits: PlanLimit[] = [];
  for (const limit of report.limits ?? []) {
    if (limits.length >= 16) break;
    const used = limit?.amount?.usedFraction ?? (typeof limit?.amount?.remainingFraction === "number" ? 1 - limit.amount.remainingFraction : undefined);
    if (typeof used !== "number" || !Number.isFinite(used) || used < 0 || used > 10) continue;
    const resets = limit.window?.resetsAt;
    if (typeof resets === "number" && resets <= now) continue;
    const duration = limit.window?.durationMs;
    const name = label(limit.label) ?? label(limit.window?.label);
    if (!name) continue;
    const scope = label(limit.scope?.modelId) ?? label(limit.scope?.tier);
    limits.push({
      name, ...(scope ? { scope } : {}),
      used_percent: Math.round(used * 1000) / 10,
      ...(typeof duration === "number" && duration >= 60000 && Number.isFinite(duration) ? { window_minutes: Math.round(duration / 60000) } : {}),
      ...(typeof resets === "number" && Number.isFinite(resets) ? { resets_at_ms: Math.round(resets) } : {}),
    });
  }
  const plan = label(report.metadata?.planType ?? report.metadata?.plan, 32);
  return { as_of_ms: typeof report.fetchedAt === "number" ? report.fetchedAt : now, ...(plan ? { plan } : {}), limits };
}

/** When the window a usage limit spent resets: the latest of the exhausted
 * windows still to reset, since each holds the account back until then. */
export function limitResets(report: Report | undefined, now = Date.now()): number | undefined {
  let latest: number | undefined;
  for (const limit of report?.limits ?? []) {
    const resets = limit?.window?.resetsAt;
    const used = limit?.amount?.usedFraction;
    const spent = limit?.status === "exhausted" || (typeof used === "number" && used >= 1);
    if (spent && typeof resets === "number" && Number.isFinite(resets) && resets > now) latest = Math.max(latest ?? 0, resets);
  }
  return latest === undefined ? undefined : Math.round(latest);
}

/** A name Vendetta passes at launch: one line, 1 to 80 characters, trimmed. */
export function launchName(name: string): boolean {
  return name.length > 0 && name.trim() === name && [...name].length <= 80 && !/\p{Cc}/u.test(name);
}

export default function vendetta(pi: ExtensionAPI): Promise<void> | undefined {
  try { sharedClaudeLogin(pi); } catch { /* omp's own login stays; the base URL reaches nothing. */ }
  try { sharedCodexLogin(pi); } catch { /* omp's own Codex login stays; the base URL reaches nothing. */ }
  // omp waits for the Google login's project before its session starts; the
  // rest registers at once.
  const google = process.env[googleSocketVariable]
    ? sharedGoogleLogin(pi).catch(() => { /* omp's own Google login stays. */ })
    : undefined;
  const owner = {};
  let selfPath = "";
  try { selfPath = fileURLToPath(import.meta.url); } catch { /* Not a file: never replaced. */ }
  const loadedDigest = selfPath ? sourceDigest(selfPath) : "";
  const dir = join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "vendetta");
  const destination = join(dir, `omp-${process.pid}.json`);
  const temporary = join(dir, `.omp-${process.pid}.tmp`);
  let session = "";
  let cwd = "";
  let sessionFile = "";
  let active = false;
  // The turn a prompt starts, which a brief idle or a retry does not end: the
  // same id running again is that turn resuming. omp names none itself.
  let turn = "";
  let turns = 0;
  const loadId = randomBytes(4).toString("hex");
  const nextTurn = () => { turn = `t${loadId}-${++turns}`; };
  let phase: Activity = "started";
  let detail = "Ready for a prompt";
  // The last turn ended on its login refused, until another starts.
  let refused = false;
  // While its last turn ended on a usage limit: when that limit resets.
  let resets: number | undefined;
  // The move to another provider's model this session resumed with, and whether it was looked for.
  let moved: (ModelMoved & { login_expired: boolean; at_ms: number }) | undefined;
  let moveChecked = false;
  let historyLast = "";
  // The model and effort the session last ran with, and when either last changed:
  // omp tells extensions of neither, but writes both to its session file.
  let choice = "";
  let choiceMs: number | undefined;
  let choiceWatch: { path: string; watcher: FSWatcher } | undefined;
  function readChoice(): string {
    try { return `${context?.model?.provider}/${context?.model?.id} ${pi.getThinkingLevel?.() ?? ""}`; } catch { return choice; }
  }
  // A compaction the session file's next write may be of.
  let compacted = false;
  /** What `agent_info` reads of the session has changed. */
  function choiceMoved(at?: number) {
    choiceMs = Math.max(Date.now(), (choiceMs ?? 0) + 1);
    publish(at);
  }
  /** Looks at each write of the session file, in memory alone; again after omp replaced it. */
  function watchChoice() {
    if (choiceWatch?.path === sessionFile) return;
    choiceWatch?.watcher.close();
    choiceWatch = undefined;
    if (!sessionFile) return;
    try {
      const watcher = watch(sessionFile, (event) => {
        if (event === "rename") { watcher.close(); if (choiceWatch?.watcher === watcher) { choiceWatch = undefined; watchChoice(); } }
        const now = readChoice();
        if (!session) return;
        if (now !== choice) { choice = now; choiceMoved(); }
        else if (compacted) choiceMoved(published || Date.now());
        compacted = false;
      });
      watcher.on("error", () => { watcher.close(); if (choiceWatch?.watcher === watcher) choiceWatch = undefined; });
      watcher.unref?.();
      choiceWatch = { path: sessionFile, watcher };
    } catch { /* Not written yet: looked for again at the next turn. */ }
  }
  const questions = new Set<string>();
  const approvals = new Set<string>();
  // The root session's calls' inputs, by call, while they may ask; its approvals
  // asked by call; the one the owner can answer from the apps.
  const callInputs = new Map<string, Record<string, unknown>>();
  const requested = new Map<string, ApprovalRequest>();
  let answerable: OpenApproval | undefined;
  // The plan review open in the root session, as the owner's question.
  let review: { review: PlanReview; question: Question; ctx: ExtensionContext; call: string } | undefined;
  let context: ExtensionContext | undefined;
  let processStart = "";
  let bridge: InteractiveBridge | undefined;
  let registered = false;
  let generation = new AbortController();
  let serial = Promise.resolve();
  let asks = 0;
  let imageReserved = false;
  let pending: { question: Question; toolCallId: string; ctx: ExtensionContext; accept: (request: Request) => void } | undefined;

  // The messages sent under an id of the message log, newest last: omp stamps each with the time it
  // is given one, between these two, before anything else, and keeps that stamp in its record.
  let sent: Array<{ id: string; from: number; to: number; row?: string }> = [];
  /** Which records of the session those became. One that could be two is none. */
  function storedRows(): StoredRow[] {
    const open = sent.filter(message => message.row === undefined);
    if (open.length) try {
      const entries = context?.sessionManager.getEntries?.() ?? [];
      const oldest = Math.min(...open.map(message => message.from));
      const found = new Map<object, string[]>();
      for (let index = entries.length - 1; index >= 0; index--) {
        const entry = entries[index];
        if (entry.type !== "message" || entry.message.role !== "user") continue;
        // Records stand in the order they were written, and a queued message is written long after its
        // stamp: only what was written before the oldest was sent ends the look.
        if (Date.parse(entry.timestamp) < oldest) break;
        const at = entry.message.timestamp;
        for (const message of open) if (at >= message.from && at <= message.to) found.set(message, [...found.get(message) ?? [], entry.id]);
      }
      for (const message of open) if (found.get(message)?.length === 1) message.row = found.get(message)![0];
    } catch { /* Not named: the log says what it knows. */ }
    return sent.flatMap(({ id, row }) => row === undefined ? [] : [{ id, row, part: 0 }]);
  }
  // How the root session's permission dialogs and plan reviews ended, newest last.
  let dialogEnds: DialogEnd[] = [];
  function dialogEnded(call: string, tool: string, allowed: boolean) {
    if (!call || Buffer.byteLength(call) > 4096) return;
    dialogEnds = [...dialogEnds.filter(end => end.call !== call), { call, tool: flat(tool, 128) || "tool", allowed, at_ms: Date.now(), owner: true }].slice(-64);
  }
  // The call that proposed the plan last.
  let proposal = "";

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
            // omp 19 asks with a form of its own, which its terminal answers.
            if (!Array.isArray(params.questions) || params.questions.length > 16 || params.questions.some(item => item.options.length > 16)) {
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

  // A prompt is the root's open approval's when it is the only one open, its
  // dialog not yet claimed, and the prompt names its tool and reason.
  function claimApproval(prompt: ExtensionApprovalPrompt, answer: (allow: boolean) => void): OpenApproval | undefined {
    if (answerable || requested.size !== 1 || approvals.size !== 1) return;
    const [call, request] = [...requested][0];
    if (!approvals.has(call) || !promptFor(prompt, request)) return;
    const approval = describeApproval(randomBytes(16).toString("hex"), { ...request, input: callInputs.get(call) });
    // What the model's provider warns of stands in omp's dialog alone.
    if (/^Provider safety checks:$/m.test(prompt.full)) approval.whole = false;
    approval.call = callKey(call);
    if (!boundedApproval(approval)) return;
    answerable = { approval, call, answer };
    return answerable;
  }
  function releaseApproval(open: OpenApproval) {
    if (answerable === open) answerable = undefined;
  }

  /** Moves the session to a model, an effort, or both, as `/switch` and
   * `/effort` do, from its next request: mid-turn too. */
  async function choose(request: Request) {
    const current = identity();
    if (!context || !current || current.session_id !== request.identity.session_id) throw rejection("stale_identity");
    if (typeof pi.setModel !== "function" || typeof pi.setThinkingLevel !== "function") throw rejection("unsupported");
    if (request.effort !== undefined && !EFFORTS.includes(request.effort)) throw rejection("invalid_request");
    let model;
    if (request.model !== undefined) {
      try { model = context.models?.resolve(request.model); } catch { model = undefined; }
      if (!model) throw rejection("invalid_request");
    }
    if (model) {
      let changed = false;
      try { changed = await pi.setModel(model); } catch { throw new Error("internal"); }
      if (!changed) throw rejection("unavailable");
    }
    if (request.effort !== undefined) {
      try { pi.setThinkingLevel(request.effort as never); } catch { throw new Error("internal"); }
    }
  }

  /** The owner's answer to the open approval, once: omp's dialog closes as it. */
  async function approve(request: Request) {
    const current = identity();
    if (!context || !current || current.session_id !== request.identity.session_id) throw rejection("stale_identity");
    const open = answerable;
    if (!open || open.approval.id !== request.approval_id || !approvals.has(open.call)) throw rejection("stale_question");
    answerable = undefined;
    try { open.answer(request.allow === true); } catch { throw new Error("internal"); }
  }

  function readTodos(): TodoInspection {
    if (!context || !root(context)) throw rejection("stale_identity");
    const manager = context.sessionManager;
    if (typeof manager.getBranch !== "function") return { supported: false, todos: null };
    // OMP tools/todo.ts canonicalTodoPhases: only committed snapshots on the
    // active branch, including native UI edits. Never reconstruct tool inputs.
    const entries = manager.getBranch();
    for (let index = entries.length - 1; index >= 0; index--) {
      const entry = entries[index];
      let source: unknown;
      if (entry.type === "custom" && entry.customType === "user_todo_edit") {
        const data: unknown = entry.data;
        source = data && typeof data === "object" && "phases" in data ? data.phases : undefined;
      } else if (entry.type === "message" && entry.message.role === "toolResult") {
        const message = entry.message;
        if (message.toolName !== "todo" || message.isError) continue;
        const details: unknown = message.details;
        if (details && typeof details === "object" && "op" in details && details.op === "view") continue;
        source = details && typeof details === "object" && "phases" in details ? details.phases : undefined;
      } else continue;
      // A newer malformed canonical record must not resurrect an older plan.
      if (!Array.isArray(source) || source.length > 256) throw rejection("unavailable");
      const phases: TodoSnapshot["phases"] = [];
      let count = 0;
      for (const phase of source) {
        if (!phase || typeof phase.name !== "string" || !Array.isArray(phase.tasks)
          || (count += phase.tasks.length) > 256) throw rejection("unavailable");
        const items: TodoSnapshot["phases"][number]["items"] = [];
        for (const task of phase.tasks) {
          if (!task || typeof task.content !== "string"
            || !["pending", "in_progress", "completed", "blocked", "abandoned"].includes(task.status)) throw rejection("unavailable");
          items.push({ text: task.content, status: task.status === "completed" ? "done" : task.status });
        }
        phases.push({ name: phase.name, items });
      }
      const todos = { phases };
      if (!boundedTodos(todos)) throw rejection("unavailable");
      return { supported: true, todos: phases.length ? todos : null };
    }
    return { supported: true, todos: null };
  }

  /** Extension, prompt, and skill commands; built-ins are Vendetta's table. */
  function readCommands(): CommandInspection {
    if (!context || !root(context)) throw rejection("stale_identity");
    if (typeof pi.getCommands !== "function") return { supported: false, commands: null };
    let listed: unknown;
    try { listed = pi.getCommands(); } catch { throw rejection("unavailable"); }
    if (!Array.isArray(listed)) throw rejection("unavailable");
    const commands = listed.flatMap(entry => {
      const source = entry?.source;
      if (source !== "extension" && source !== "prompt" && source !== "skill") return [];
      return [{ name: entry.name, description: entry.description ?? "", source }];
    });
    return { supported: true, commands };
  }

  // The task tool's sub-agents as its progress last told them, by their id, and
  // the call that runs them: display only, kept in memory while they work.
  const taskAgents = new Map<string, { call: string; background: boolean; row: Subagent }>();
  function taskProgress(call: string, result: unknown, background = false) {
    const details = (result as { details?: { progress?: unknown; async?: unknown } } | undefined)?.details;
    if (!Array.isArray(details?.progress)) return;
    const async = background || (details.async !== undefined && details.async !== null);
    for (const item of details.progress.slice(0, 64)) {
      const progress = item as Record<string, unknown>;
      if (typeof progress?.id !== "string" || !progress.id) continue;
      if (progress.status !== "pending" && progress.status !== "running") { taskAgents.delete(progress.id); continue; }
      const known = taskAgents.get(progress.id);
      const duration = typeof progress.durationMs === "number" && progress.durationMs >= 0 ? progress.durationMs : 0;
      const recent = Array.isArray(progress.recentTools) ? progress.recentTools.slice(-3) as Array<{ tool?: unknown; args?: unknown }> : [];
      const tools = recent.flatMap(tool => typeof tool?.tool === "string" ? [{ name: tool.tool, detail: firstLine(tool.args), done: true }] : []);
      if (typeof progress.currentTool === "string" && progress.currentTool)
        tools.push({ name: progress.currentTool, detail: firstLine(progress.currentToolArgs), done: false });
      const open = tools.filter(tool => !tool.done);
      taskAgents.set(progress.id, { call, background: async || !!known?.background, row: {
        id: progress.id,
        description: firstLine(progress.description) || firstLine(progress.assignment) || firstLine(progress.task) || "Task",
        status: progress.status,
        ...(typeof progress.agent === "string" && progress.agent ? { kind: progress.agent } : {}),
        ...(typeof progress.resolvedModel === "string" && progress.resolvedModel ? { model: progress.resolvedModel } : {}),
        started_ms: known?.row.started_ms ?? Date.now() - duration,
        ...(firstLine(progress.lastIntent) ? { activity: firstLine(progress.lastIntent) } : {}),
        tools: (open.length ? open : tools.slice(-1)).map(({ name, detail, done }) => ({ name, ...(detail ? { detail } : {}), ...(done ? { done } : {}) })),
      } });
    }
    while (taskAgents.size > 64) taskAgents.delete(taskAgents.keys().next().value!);
  }
  // A call that ended took its sub-agents with it, but those it left running as
  // async jobs, which go when omp no longer lists their job.
  function taskEnded(call: string, result: unknown) {
    taskProgress(call, result);
    for (const [id, agent] of taskAgents) {
      if (agent.call !== call) continue;
      if (!agent.background) { taskAgents.delete(id); continue; }
      // What it does next reaches only its job: show none rather than a stale call.
      const { activity: _, tools: __, ...row } = agent.row;
      agent.row = row;
    }
  }
  /** The sub-agents working now: the task tool's, and its async jobs omp lists. */
  function readSubagents(): Subagent[] {
    let running: Array<{ id?: unknown; type?: unknown; status?: unknown; label?: unknown; startTime?: unknown; agentId?: unknown }> = [];
    try { running = context?.getAsyncJobSnapshot?.()?.running ?? []; } catch { /* None listed. */ }
    const jobs = running.filter(job => job.type === "task" && job.status === "running" && typeof job.id === "string");
    const ids = new Set(jobs.flatMap(job => [job.agentId, job.id].filter(id => typeof id === "string")));
    for (const [id, agent] of taskAgents) if (agent.background && !ids.has(id)) taskAgents.delete(id);
    const rows = [...taskAgents.values()].map(agent => agent.row);
    const shown = new Set(rows.map(row => row.id));
    for (const job of jobs) {
      const id = typeof job.agentId === "string" ? job.agentId : job.id as string;
      if (shown.has(id) || shown.has(job.id as string)) continue;
      rows.push({ id, description: firstLine(job.label) || "Task", status: "running",
        ...(typeof job.startTime === "number" && job.startTime > 0 ? { started_ms: job.startTime } : {}) });
    }
    return rows.sort((a, b) => (a.started_ms ?? 0) - (b.started_ms ?? 0)).slice(-16);
  }

  function startBridge() {
    if (bridge || !identity()) return;
    bridge = createInteractiveBridge({
      identity,
      todos: readTodos,
      subagents: readSubagents,
      commands: readCommands,
      inspect: () => ({ question: approvals.size ? null : pending?.question ?? review?.question ?? null,
        ...(!approvals.size && (pending || review?.call) ? { question_call: callKey(pending?.toolCallId ?? review!.call) } : {}), images_supported: typeof pi.sendUserMessage === "function",
        approvals: approvals.size === 1 && answerable && approvals.has(answerable.call) ? [answerable.approval] : [],
        rows: storedRows(), dialog_ends: dialogEnds,
        replaced: replaced() }),
      approve,
      choice: choose,
      answer: async request => {
        const open = review;
        if (!pending && open && request.question_id === open.question.id) {
          if (request.cancel) throw rejection("invalid_answer");
          const { choice, feedback } = planChoice(open.review, request);
          let resolved = false;
          try {
            resolved = open.ctx.resolvePlanReview(open.review.reviewId, choice as never, feedback ? { feedback } : undefined);
          } catch { throw new Error("internal"); }
          if (!resolved) throw rejection("stale_question");
          if (review === open) review = undefined;
          publish();
          return;
        }
        const current = pending;
        if (!current || request.question_id !== current.question.id) throw rejection("stale_question");
        current.accept(request);
      },
      ...(typeof pi.sendUserMessage !== "function" ? {} : { image: submit, text: submit }),
      interrupt,
    });
  }

  /** End the running turn natively, as Escape does. */
  async function interrupt(request: Request) {
    const current = identity();
    if (!context || !current || current.session_id !== request.identity.session_id) throw rejection("stale_identity");
    if (asks || pending || questions.size || approvals.size || review) throw rejection("busy");
    if (!active || context.isIdle()) throw rejection("idle");
    // Send now (`held`) stops the turn only while a message still waits in
    // omp's queue: one the turn already took would go unanswered. Checked and
    // aborted with no await between, so omp cannot take it in the gap.
    if (request.held === true && typeof context.hasPendingMessages === "function"
      && !context.hasPendingMessages()) throw rejection("taken");
    try { context.abort(); } catch { throw new Error("internal"); }
  }

  /** Queue a prompt natively: text alone, or text with its images. */
  async function submit(request: Request) {
    const current = identity();
    if (!current || current.session_id !== request.identity.session_id) throw rejection("stale_identity");
    if (!context || asks || pending || questions.size || approvals.size || review || imageReserved) throw rejection("busy");
    if (request.op === "image" ? !request.images : !request.text) throw rejection("invalid_request");
    const target = context;
    const model = target.model;
    const lifecycle = generation.signal;
    try {
      if (!model || typeof target.modelRegistry?.getApiKey !== "function"
        || !await target.modelRegistry.getApiKey(model, session)) throw rejection("unavailable");
    } catch (error) { throw preflightRejection(error); }
    // Credentials may resolve asynchronously (OAuth). Revalidate immediately
    // before the void SDK call, including races with questions and switches.
    if (context !== target || lifecycle.aborted || target.model !== model
      || identity()?.session_id !== request.identity.session_id) throw rejection("stale_identity");
    if (asks || pending || questions.size || approvals.size || review || imageReserved) throw rejection("busy");
    // Reserve during dispatch and retain the reservation if enqueueing throws.
    // Successful calls use the native queue, not a whole-turn bridge lock.
    // Omitted delivery mode matches Enter: start idle, steer while running.
    imageReserved = true;
    const message = request.request ? { id: request.request, from: 0, to: 0 } : undefined;
    if (message) {
      // From a millisecond of its own on, nothing but this call's own message can have its stamp.
      const last = Math.max(Date.now(), sent.at(-1)?.to ?? 0);
      for (const until = performance.now() + 5; Date.now() <= last && performance.now() < until;) { /* Within the millisecond. */ }
      message.from = last + 1;
      sent = [...sent, message].slice(-64);
    }
    try {
      pi.sendUserMessage([{ type: "text", text: request.text ?? "" },
        ...(request.images ?? []).map(image => ({ type: "image" as const, data: image.data, mimeType: image.mime_type }))]);
      if (message) message.to = Date.now();
      imageReserved = false;
    } catch {
      // A void native call may throw after enqueueing. Keep its reservation.
      throw new Error("internal");
    }
  }

  function ownStart(): string {
    return processIdentity([process.pid]).starts.get(String(process.pid)) ?? "";
  }

  function root(ctx: ExtensionContext): boolean {
    return host[ownerKey] === owner && ctx.sessionManager.getSessionId() === session;
  }

  // This boot and each tmux server's start, read once: on macOS each read runs vendetta.
  let bootId = "";
  const serverStarts = new Map<string, string>();
  function journal(signal: Signal) {
    // Inside tmux, the journal also records where the agent is shown.
    let server = "", pane = "", tmuxSession = "", socket = "";
    const tmux = process.env.TMUX;
    let socketAndPid = "", serverPid = "";
    if (tmux && process.env.TMUX_PANE && tmux.includes(",")) {
      socketAndPid = tmux.slice(0, tmux.lastIndexOf(","));
      serverPid = socketAndPid.slice(socketAndPid.lastIndexOf(",") + 1);
      if (!/^\d+$/.test(serverPid)) serverPid = "";
    }
    if (!bootId || (serverPid && !serverStarts.has(serverPid))) {
      const known = processIdentity(serverPid ? [serverPid] : []);
      bootId ||= known.boot;
      const start = known.starts.get(serverPid);
      if (start) serverStarts.set(serverPid, start);
    }
    const boot = bootId;
    if (!boot) return;
    if (serverPid) {
      // A server gone before its start was read: no journal entry, as before.
      const serverStart = serverStarts.get(serverPid);
      if (!serverStart) return;
      server = `${socketAndPid},${serverStart},${boot}`;
      pane = process.env.TMUX_PANE!;
      tmuxSession = "$" + tmux!.slice(tmux!.lastIndexOf(",") + 1);
      socket = socketAndPid.slice(0, socketAndPid.lastIndexOf(","));
    }
    const signature = `${server}:${pane}:${session}:${signal.activity}`;
    if (signature === historyLast) return;
    const historyDir = join(dir, "history");
    let project = server ? "" : logicalProject(cwd), tab = "";
    let managed = false;
    if (server) try {
      const location = execFileSync("tmux", ["-u", "-S", socket, "display-message", "-p",
        "-t", `${tmuxSession}:.${pane}`, "#{session_id}\t#{pane_id}\t#{session_name}\t#{window_index}: #{s/\t/ /:window_name}\t#{pane_pid}\t#{@vendetta_agents}\t#{@vendetta_launch}"],
        { encoding: "utf8", timeout: 250, stdio: ["ignore", "pipe", "ignore"] }).replace(/\n$/, "").split("\t");
      if (location[0] === tmuxSession && location[1] === pane) {
        managed = managedProject(location[5], location[6], location[4]) !== undefined;
        project = (location[5] || location[6]) && !managed ? "" : location[2] ?? "";
        tab = location[3] ?? "";
      }
    } catch { /* Closed panes may still journal final events. */ }
    const file = join(historyDir, `hook-omp-${process.pid}-${signal.process_start}.json`);
    const temporary = join(historyDir, `.omp-${process.pid}.tmp`);
    mkdirSync(historyDir, { recursive: true, mode: 0o700 });
    let entries: unknown[] = [];
    try { const saved = JSON.parse(readFileSync(file, "utf8")); if (Array.isArray(saved)) entries = saved; } catch { /* First event. */ }
    entries.push({ ...signal, boot, server, pane, tmux_session: tmuxSession, managed, title: "", project, tab, cwd, session_file: sessionFile });
    writeFileSync(temporary, JSON.stringify(entries.slice(-256)), { mode: 0o600 });
    renameSync(temporary, file);
    historyLast = signature;
  }

  // The async jobs omp runs for this session, each of which keeps a finished
  // turn working until it ends (vendetta_harness::status::Background): a task
  // is a subagent, a bash or eval job a shell, any other job a task. A shell names the commands it
  // runs, by which the worker judges whether it is a server, left out (vendetta_harness::serving).
  // omp makes a job's id of its command, arguments and all: only its hash is written.
  type Work = { id: string; kind: "subagent" | "shell" | "task"; commands?: number[] };
  function background(): Work[] {
    let snapshot;
    try { snapshot = context?.getAsyncJobSnapshot?.(); } catch { return []; }
    return (snapshot?.running ?? []).filter(job => job.status === "running" && typeof job.id === "string" && job.id)
      .slice(0, 64).map(job => {
        const id = createHash("sha256").update(`${session}\0${job.id}`).digest("hex").slice(0, 32);
        if (job.type !== "bash" && job.type !== "eval") return { id, kind: job.type === "task" ? "subagent" as const : "task" as const };
        const running = commands(job.id);
        return { id, kind: "shell" as const, ...(running.length ? { commands: running } : {}) };
      });
  }
  let jobs: Jobs | undefined, jobsAsked = false;
  function commands(id: string): number[] {
    // Asked for with the first shell; the watch below publishes what it then names.
    if (!jobsAsked) { jobsAsked = true; void ompJobs().then(found => { jobs = found; }, () => { /* None named. */ }); }
    try {
      return [...jobs?.instance?.()?.getJob?.(id)?.process?.pids?.() ?? []]
        .filter(pid => Number.isSafeInteger(pid) && pid > 0).slice(0, 64);
    } catch { return []; }
  }

  // While jobs run, their ends are published: one may end without waking the session. So are the
  // commands of one that go and come. Neither is news of the agent: the record keeps its time, by
  // which the worker tells one turn's end from another's.
  let backgroundKey = "[]";
  let published = 0;
  let backgroundTimer: ReturnType<typeof setInterval> | undefined;
  function watchBackground() {
    if (backgroundTimer || backgroundKey === "[]") return;
    backgroundTimer = setInterval(() => {
      if (JSON.stringify(background()) !== backgroundKey) publish(published);
      if (backgroundKey === "[]") { clearInterval(backgroundTimer); backgroundTimer = undefined; }
    }, 2000);
    backgroundTimer.unref?.();
  }
  // Since when omp compacts by itself. It tells an extension how that ends however it does; of a
  // `/compact` only that it began and that it succeeded, so one of those is not said to go on.
  let compactingMs: number | undefined;
  function compacts(since?: number) {
    if (since === compactingMs) return;
    compactingMs = since;
    // No news of the agent: the record keeps its time, by which one turn's end is told from another's.
    publish(published || Date.now());
  }
  function publish(at = Date.now()) {
    if (!session) return;
    try {
      const process_start = processStart || ownStart();
      if (!process_start) return;
      const asking = questions.size > 0 || !!review;
      const activity: Activity = approvals.size ? "approval" : asking ? "input" : active ? "working" : phase;
      const state = activity === "approval" ? "approval" : activity === "working" ? "running"
        : activity === "limited" ? "limited"
        : activity === "input" || activity === "completed" || activity === "error" ? "input" : "idle";
      const message = approvals.size ? "Permission requested" : review && !questions.size ? "Plan review needs an answer"
        : asking ? "Question needs an answer" : detail;
      mkdirSync(dir, { recursive: true, mode: 0o700 });
      const work = background();
      backgroundKey = JSON.stringify(work);
      const signal = { provider: "omp", pid: process.pid, process_start,
      session_id: session, state, activity, question_pending: asking, detail: message, updated_ms: at,
      ...(turn ? { turn } : {}),
      ...(work.length ? { background: work } : {}),
      ...(moved ? { model_moved: moved } : {}),
      ...(choiceMs ? { choice_ms: choiceMs } : {}),
      ...(compactingMs ? { compacting_ms: compactingMs } : {}),
      ...(state === "limited" && resets ? { limit_resets_ms: resets } : {}),
      // omp reads its stored login again for each request: signing in again
      // needs no new process, so the login never reads renewed.
      ...(refused && !active && (state === "input" || state === "idle") ? { auth_failed: { login_renewed: false } } : {}) };
      writeFileSync(temporary, JSON.stringify(signal), { mode: 0o600 });
      renameSync(temporary, destination);
      published = at;
      // The history keeps no pids of what will have ended.
      journal(work.length ? { ...signal, background: work.map(({ commands: _, ...job }) => job) } as Signal : signal);
      watchBackground();
    } catch { /* Observability must never interrupt the agent. */ }
  }

  // Once per session shown. A session's model is settled when omp starts, but
  // only after its `session_switch`: that one is checked at its first prompt.
  function checkMove(ctx: ExtensionContext) {
    if (moveChecked) return;
    moveChecked = true;
    let found: ModelMoved | undefined;
    try { found = modelMoved(ctx.sessionManager.getBranch?.() ?? [], ctx.model); } catch { return; }
    if (!found) return;
    const of = session;
    const move = { ...found, at_ms: Date.now() };
    void signedOut(ctx, found.from.slice(0, found.from.indexOf("/"))).then((login_expired) => {
      if (session !== of) return;
      moved = { ...move, login_expired };
      publish();
    });
  }
  /** Whether omp has no login left for `provider` and signed the last one out itself. */
  async function signedOut(ctx: ExtensionContext, provider: string): Promise<boolean> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      const credentials = ctx.modelRegistry?.authStorage?.credentials;
      if (!credentials?.listDisabled || credentials.get?.(provider)) return false;
      const late = new Promise<undefined>((resolve) => { timer = setTimeout(resolve, 1000); timer.unref?.(); });
      const rows = await Promise.race([credentials.listDisabled(provider), late]) ?? [];
      const latest = rows.toSorted((a, b) => (b.disabledAtMs ?? 0) - (a.disabledAtMs ?? 0))[0];
      return loginExpired(latest?.cause);
    } catch { return false; }
    finally { clearTimeout(timer); }
  }

  function start(ctx: ExtensionContext) {
    if (host[ownerKey] && host[ownerKey] !== owner) return;
    invalidate();
    host[ownerKey] = owner;
    const approving = approveHost[approveKey] ??= {};
    approving.claim = claimApproval;
    approving.release = releaseApproval;
    callInputs.clear(); requested.clear(); answerable = undefined; review = undefined;
    if (session !== ctx.sessionManager.getSessionId()) { sent = []; dialogEnds = []; proposal = ""; }
    session = ctx.sessionManager.getSessionId();
    context = ctx;
    imageReserved = false;
    processStart = ownStart();
    cwd = ctx.cwd;
    sessionFile = ctx.sessionManager.getSessionFile() ?? "";
    active = !ctx.isIdle();
    // Another session's turn is no turn of this one, nor its model's move.
    turn = "";
    moved = undefined;
    phase = "started";
    compactingMs = undefined;
    refused = false;
    resets = undefined;
    detail = active ? "Working" : "Ready for a prompt";
    choice = readChoice();
    watchChoice();
    questions.clear(); approvals.clear(); publish();
    registerAsk();
    startBridge();
    try { const open = ctx.getPendingPlanReview?.(); if (open) openReview(open, ctx); } catch { /* The terminal answers it. */ }
    void readLimits(ctx);
    limitsTimer ??= setInterval(() => {
      if (!context || Math.abs(Date.now() - limitsAsked) < limitsEvery || !limitsOld(context)) return;
      limitsAsked = Date.now();
      void readLimits(context);
    }, limitsEvery / 5);
    limitsTimer.unref?.();
  }
  // A deploy rewrote this file since omp loaded it, and nothing is typed: the
  // worker restarts the session once idle, so the new one loads.
  function replaced(): boolean {
    let typed: unknown;
    try { typed = context?.hasUI === true ? context.ui?.getEditorText?.() : undefined; } catch { typed = undefined; }
    return integrationReplaced(selfPath, loadedDigest, typed);
  }
  // The account's limits move while this session idles, by what else runs on
  // it: they are read again once they are this old. Whichever session is first
  // to find the provider's reading that old reads it for all of them. It looks
  // more often than that, as a reading is made a little after the look that
  // asked for it, but asks no more often, also when nothing answers.
  const limitsEvery = Number(process.env.VENDETTA_TEST_OMP_LIMITS_MS) || 5 * 60_000;
  let limitsAsked = 0;
  let limitsTimer: ReturnType<typeof setInterval> | undefined;
  function limitsOld(ctx: ExtensionContext): boolean {
    const provider = ctx.model?.provider;
    if (!provider) return false;
    try {
      const read = JSON.parse(readFileSync(join(dir, "omp-limits.json"), "utf8"))?.[provider]?.as_of_ms;
      return !(typeof read === "number" && Math.abs(Date.now() - read) < limitsEvery);
    } catch { return true; }
  }
  // The plan's limits of the session's account, from omp's usage reports
  // (cached by omp; `fresh` asks again), written for the apps to
  // `omp-limits.json` by provider; returns that report.
  async function readLimits(ctx: ExtensionContext, provider = ctx.model?.provider, fresh = false): Promise<Report | undefined> {
    try {
      if (!provider) return;
      const storage = ctx.modelRegistry?.authStorage;
      if (!storage?.usage?.reports) return;
      if (fresh) await storage.usage.invalidate?.(provider);
      const reports = await storage.usage.reports();
      let accounts: Account[] = [];
      try { accounts = storage.oauth?.accounts?.(provider, ctx.sessionManager.getSessionId()) ?? []; } catch { /* One report or none. */ }
      const report = accountReport(reports as Report[] | null, provider, accounts);
      if (!report) return;
      const path = join(dir, "omp-limits.json");
      let known: Record<string, PlanLimits> = {};
      try { const read = JSON.parse(readFileSync(path, "utf8")); if (read && typeof read === "object" && !Array.isArray(read)) known = read; } catch { /* None yet. */ }
      known[provider] = planLimits(report);
      const kept = Object.fromEntries(Object.entries(known).slice(-16));
      mkdirSync(dir, { recursive: true, mode: 0o700 });
      const staged = join(dir, `.omp-limits-${process.pid}.tmp`);
      writeFileSync(staged, JSON.stringify(kept), { mode: 0o600 });
      renameSync(staged, path);
      return report;
    } catch { /* The apps keep the last reading. */ }
  }
  // What Vendetta's model picker offers for omp: this process's models, by the
  // login and source each runs on, once omp has renewed its own list, which it
  // does behind a start. Never later: a process that runs for days still has
  // the list it started with.
  async function offerModels(ctx: ExtensionContext) {
    try {
      const registry = ctx.modelRegistry as { awaitInitialBackgroundRefresh?: () => Promise<void> } | undefined;
      await registry?.awaitInitialBackgroundRefresh?.();
      const listed = ctx.models?.list?.();
      if (Array.isArray(listed) && listed.length) await writeModels(dir, listed);
    } catch { /* The picker keeps the last list. */ }
  }
  function openReview(event: PlanReview & { sessionId?: string }, ctx: ExtensionContext) {
    if (!root(ctx) || typeof ctx.resolvePlanReview !== "function") return;
    const question = planQuestion(randomBytes(16).toString("hex"), event);
    if (!question || !boundedQuestion(question)) return;
    review = { review: { reviewId: event.reviewId, title: event.title, planContent: event.planContent,
      options: event.options.map(option => ({ id: option.id, label: option.label, disabled: option.disabled })) }, question, ctx, call: proposal };
    publish();
  }
  pi.on("plan_review_requested", (event, ctx) => { try { openReview(event, ctx); } catch { /* The terminal answers it. */ } });
  pi.on("plan_review_resolved", (event, ctx) => {
    if (!root(ctx)) return;
    // None chosen: it was put away, or another came in its place. A saved plan is no answer to it.
    if (event.choice && event.choice !== "save" && proposal) dialogEnded(proposal, "Plan", event.choice !== "refine");
    proposal = "";
    if (review?.review.reviewId !== event.reviewId) return;
    review = undefined; publish();
  });
  // The display name Vendetta launched it with, given to its new session once.
  try { pi.registerFlag("vendetta-name", { type: "string", description: "The name Vendetta gave this conversation" }); } catch { /* Unnamed. */ }
  let named = false;
  pi.on("session_start", async (_event, ctx) => {
    const first = !session;
    if (first) {
      start(ctx);
      if (root(ctx)) void offerModels(ctx);
      moveChecked = modelFlag(process.argv);
      if (root(ctx)) checkMove(ctx);
    }
    if (!first || named) return;
    named = true;
    try {
      const name = pi.getFlag("vendetta-name");
      if (root(ctx) && typeof name === "string" && launchName(name) && !pi.getSessionName()) await pi.setSessionName(name);
    } catch { /* Unnamed: its own title follows. */ }
  });
  pi.on("session_switch", (_event, ctx) => { start(ctx); if (root(ctx)) moveChecked = false; });
  pi.on("session_branch", (_event, ctx) => { if (host[ownerKey] === owner) start(ctx); });
  pi.on("session_tree", (_event, ctx) => { if (root(ctx)) invalidate(); });
  // Task agents answer the root session, not the owner. The owner's
  // workflows follow the note, for this session's role and project.
  const workflows = workflowReader();
  pi.on("before_agent_start", async (event, ctx) => {
    if (!root(ctx)) return;
    nextTurn();
    checkMove(ctx);
    if (!Array.isArray(event.systemPrompt)) return;
    const text = await workflows();
    const wanted = [ownerNote, ...(text ? [text] : [])].filter((part) => !event.systemPrompt.includes(part));
    if (!wanted.length) return;
    return { systemPrompt: [...event.systemPrompt, ...wanted] };
  });
  pi.on("agent_start", (_event, ctx) => {
    if (!root(ctx)) return;
    refused = false; resets = undefined; proposal = "";
    if (!turn) nextTurn();
    // Should omp not have told a compaction's end.
    compactingMs = undefined;
    active = true; phase = "working"; detail = "Working"; publish();
  });
  pi.on("agent_end", (event, ctx) => {
    if (!root(ctx)) return;
    // Retries and async wakeups end a loop without settling the root session.
    // isIdle() can still be false during terminal event cleanup; use the
    // lifecycle's explicit continuation decision rather than that live getter.
    // Awaiting only background work the turn is over, and that work, published
    // with it, says whether the agent still works.
    const waits = (event as { awaitingAsyncWork?: boolean }).awaitingAsyncWork === true && background().length > 0;
    if (event.willContinue && !waits) {
      active = true; phase = "working"; detail = "Working"; publish();
      return;
    }
    invalidate();
    watchChoice();
    imageReserved = false;
    active = false;
    questions.clear(); approvals.clear(); requested.clear(); callInputs.clear(); answerable = undefined;
    const last = event.messages.findLast((message) => message.role === "assistant");
    phase = last?.role === "assistant" && usageLimited(last) ? "limited"
      : last?.role === "assistant" && last.stopReason === "error" ? "error" : "completed";
    refused = last?.role === "assistant" && authFailed(last);
    detail = phase === "limited" ? "Usage limit reached"
      : refused ? "Agent error · login refused, sign in again with /login"
      : last?.role === "assistant" && outOfCredit(last) ? "Agent error · the model's account is out of credit"
      : phase === "error" ? "Agent error · needs attention" : "Turn complete · ready for you";
    publish();
    // The turn ends with its record: a later loop that no prompt began is a turn of its own.
    turn = "";
    // A usage limit asks for the account's usage again, for when it resets.
    const limited = phase === "limited";
    const provider = (last as { provider?: string } | undefined)?.provider ?? ctx.model?.provider;
    void readLimits(ctx, provider, limited).then(report => {
      if (!limited || phase !== "limited" || active) return;
      resets = limitResets(report);
      if (resets) publish();
    });
  });
  // A vendetta.toml the agent just wrote is checked as the worker will check
  // it: an error goes back with the tool's result; a file that checks adds nothing.
  pi.on("tool_result", async (event, ctx) => {
    const path = writtenProjectFile(event.toolName, event.input ?? {}, ctx.cwd);
    if (!path || event.isError) return;
    const error = await projectFileError(path);
    if (!error) return;
    return { content: [...event.content, { type: "text", text: projectFileNotice(path, error) }] };
  });

  // A final reply whose `vendetta://` links open nothing goes back to the
  // agent once, within the same turn, so the owner never gets it; omp then
  // ends the loop with willContinue, and the turn's one end comes after.
  pi.on("session_stop", async (event, ctx) => {
    if (!root(ctx) || event.stop_hook_active) return;
    const unresolved = await brokenLinks(assistantText(event.last_assistant_message));
    if (!unresolved.length) return;
    return { decision: "block", reason: linksNotice(unresolved) };
  });
  pi.on("tool_execution_start", (event, ctx) => {
    if (!root(ctx)) return;
    if (event.toolName === "ask") questions.add(event.toolCallId);
    detail = `Tool: ${event.toolName}`; publish();
  });
  pi.on("tool_execution_update", (event, ctx) => {
    if (!root(ctx) || event.toolName !== "task") return;
    try { taskProgress(event.toolCallId, event.partialResult); } catch { /* Display only. */ }
  });
  pi.on("tool_call", (event, ctx) => {
    if (!root(ctx) || !event.input || typeof event.input !== "object") return;
    const input = event.input as Record<string, unknown>;
    if (proposes(event.toolName, input)) proposal = event.toolCallId;
    callInputs.set(event.toolCallId, input);
    while (callInputs.size > 64) callInputs.delete(callInputs.keys().next().value!);
  });
  pi.on("tool_execution_end", (event, ctx) => {
    if (!root(ctx)) return;
    callInputs.delete(event.toolCallId);
    if (event.toolName === "task") try { taskEnded(event.toolCallId, event.result); } catch { /* Display only. */ }
    if (pending?.toolCallId === event.toolCallId) invalidate();
    questions.delete(event.toolCallId); detail = "Working"; publish();
  });
  // These events are emitted by newer omp releases. Earlier releases still expose
  // agent/tool lifecycle and ask; they cannot report the native approval dialog.
  pi.on("tool_approval_requested", (event, ctx) => {
    if (!root(ctx)) return;
    try { wrapApprove(ctx.ui); } catch { /* The terminal alone answers it. */ }
    requested.set(event.toolCallId, { tool: event.toolName, ...(event.reason ? { reason: event.reason } : {}) });
    approvals.add(event.toolCallId); publish();
  });
  pi.on("tool_approval_resolved", (event, ctx) => {
    if (!root(ctx)) return;
    requested.delete(event.toolCallId);
    if (answerable?.call === event.toolCallId) answerable = undefined;
    // Stopped, or with nobody to ask, it was no answer.
    if (event.approved || event.reason === "denied by user") dialogEnded(event.toolCallId, event.toolName, event.approved);
    approvals.delete(event.toolCallId); publish();
  });
  pi.on("auto_retry_start", (_event, ctx) => {
    if (!root(ctx)) return;
    active = true; phase = "working"; detail = "Retrying provider request"; publish();
  });
  pi.on("auto_compaction_start", (_event, ctx) => { if (root(ctx)) compacts(Date.now()); });
  pi.on("auto_compaction_end", (_event, ctx) => { if (root(ctx)) compacts(); });
  // Compacted, by `/compact` too: what the session file says of the context is read again now,
  // and once more should omp write it only later.
  pi.on("session_compact", (_event, ctx) => {
    if (!root(ctx)) return;
    choiceMoved(published || Date.now());
    compacted = true;
  });
  pi.on("session_shutdown", async (_event, ctx) => {
    // Vendetta's `omp models refresh` ends without a session, its models just
    // asked for: none at all is its answer too. Unless a provider surely
    // answered the list keeps its time, and Vendetta soon asks again.
    if (process.env.VENDETTA_OMP_RENEWS_MODELS && !session) {
      const listed = ctx.models?.list?.();
      if (!Array.isArray(listed)) return;
      const asOf = providersReached(listed, ctx.modelRegistry) ? Date.now() : undefined;
      await writeModels(dir, listed, process.env, builtinDefaults, asOf);
      return;
    }
    if (!root(ctx)) return;
    invalidate();
    bridge?.close(); bridge = undefined;
    choiceWatch?.watcher.close(); choiceWatch = undefined;
    context = undefined;
    active = false; phase = "stopped"; detail = "Session ended"; compactingMs = undefined;
    questions.clear(); approvals.clear(); requested.clear(); callInputs.clear(); answerable = undefined; review = undefined;
    taskAgents.clear(); publish();
    const approving = approveHost[approveKey];
    if (approving?.claim === claimApproval) { approving.claim = undefined; approving.release = undefined; }
    if (backgroundTimer) { clearInterval(backgroundTimer); backgroundTimer = undefined; }
    if (limitsTimer) { clearInterval(limitsTimer); limitsTimer = undefined; }
    try { unlinkSync(destination); } catch { /* Already removed. */ }
    session = "";
    delete host[ownerKey];
  });
  return google;
}
