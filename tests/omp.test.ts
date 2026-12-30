import { mock, test, expect } from "bun:test";
import { appendFileSync, mkdtempSync, readFileSync, rmSync, existsSync, readdirSync, lstatSync, chmodSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createConnection } from "node:net";
import { setTimeout as delay } from "node:timers/promises";
import type { AskToolInput, ExtensionAPI, ExtensionContext, ToolDefinition } from "@oh-my-pi/pi-coding-agent";
import { boundedApproval, createInteractiveBridge, kernel, rejection, type Identity, type Question, type Request } from "../crates/harness/integrations/interactive";
import extension, { accountReport, describeApproval, loginExpired, modelFlag, modelMoved, limitResets, planLimits, integrationReplaced, launchName, offeredModels, sourceDigest, claudeModelsPath, claudeOrigin, claudePlaceholder, claudeUsageAccount, claudeUsagePath, codexBase, codexModelsPath, codexOrigin, codexPlaceholder, codexUsageAccount, codexUsagePath, sharedClaudeLogin, sharedCodexLogin, workflowReader, googleKey, googleLoadPath, googleOrigin, googlePlaceholder, googleUsageAccount, loginOf, mergeModels, modelsByLogin, providersReached, sharedGoogleLogin, sourceOf, writeModels } from "../plugins/harness-omp/integrations/omp";
import { createServer } from "node:net";

test.each([true, false])("omp tracks root lifecycle without child interference (hasUI=%s)", async (hasUI) => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-test-"));
  const previous = process.env.XDG_STATE_HOME;
  const oldTmux = process.env.TMUX;
  const oldPane = process.env.TMUX_PANE;
  process.env.TMUX = `/tmp/test-socket,${process.pid},0`;
  process.env.TMUX_PANE = "%99";
  process.env.XDG_STATE_HOME = dir;
  const handlers = new Map<string, Function>();
  const api = { on: (event: string, handler: Function) => handlers.set(event, handler) };
  const ctx = { hasUI, cwd: dir, isIdle: () => true, sessionManager: {
    getSessionId: () => "root", getSessionFile: () => join(dir, "root.jsonl"),
  } };
  const file = join(dir, "vendetta", `omp-${process.pid}.json`);
  const state = () => JSON.parse(readFileSync(file, "utf8"));
  const history = () => {
    const historyDir = join(dir, "vendetta", "history");
    return JSON.parse(readFileSync(join(historyDir, readdirSync(historyDir).find(name => name.endsWith(".json"))!), "utf8"));
  };
  const emit = async (name: string, event = {}, context = ctx) => handlers.get(name)!(event, context);
  try {
    // Older runtimes without native delegation keep the metadata observer.
    extension(api as unknown as Parameters<typeof extension>[0]);
    await emit("session_start"); expect(state().state).toBe("idle");
    expect(state().provider).toBe("omp"); expect(state().process_start).toMatch(/^\d+$/);
    await emit("agent_start"); expect(state().state).toBe("running");
    expect(history().length).toBe(2);
    await emit("tool_execution_start", { toolName: "bash", toolCallId: "tool", arguments: "PRIVATE ARGUMENT" });
    await emit("tool_execution_end", { toolName: "bash", toolCallId: "tool" });
    expect(history().length).toBe(2);
    await emit("tool_execution_start", { toolName: "ask", toolCallId: "question" });
    expect(state().state).toBe("input");
    expect(state().activity).toBe("input");
    await emit("tool_execution_end", { toolName: "bash", toolCallId: "other" });
    expect(state().state).toBe("input");
    await emit("tool_approval_requested", { toolCallId: "permission1" });
    await emit("tool_approval_requested", { toolCallId: "permission2" });
    await emit("tool_approval_resolved", { toolCallId: "permission1" });
    expect(state().state).toBe("approval");
    expect(state().activity).toBe("approval");
    await emit("tool_approval_resolved", { toolCallId: "permission2" });
    expect(state().state).toBe("input");
    await emit("tool_execution_end", { toolName: "ask", toolCallId: "question" });
    expect(state().state).toBe("running");
    expect(state().activity).toBe("working");
    await emit("tool_execution_start", { toolName: "ask", toolCallId: "question-again" });
    expect(state().activity).toBe("input");
    await emit("tool_execution_end", { toolName: "ask", toolCallId: "question-again", isError: true, result: "PRIVATE ERROR" });
    expect(state().activity).toBe("working");
    const child = { ...ctx, hasUI: false, sessionManager: { getSessionId: () => "child" } };
    await emit("session_start", {}, child);
    await emit("agent_end", { messages: [] }, child);
    expect(state().session_id).toBe("root"); expect(state().state).toBe("running");
    const childHandlers = new Map<string, Function>();
    const childApi = { on: (event: string, handler: Function) => childHandlers.set(event, handler) };
    extension(childApi as unknown as Parameters<typeof extension>[0]);
    await childHandlers.get("session_start")!({}, child);
    await childHandlers.get("agent_start")!({}, child);
    await childHandlers.get("session_shutdown")!({}, child);
    expect(state().session_id).toBe("root"); expect(state().state).toBe("running");
    await emit("agent_end", { messages: [] }); expect(state().state).toBe("input");
    expect(state().activity).toBe("completed");
    await emit("auto_retry_start"); expect(state().state).toBe("running");
    expect(state().activity).toBe("working");
    await emit("agent_end", { messages: [{ role: "assistant", stopReason: "error", content: "PRIVATE ERROR" }] });
    expect(state().activity).toBe("error");
    await emit("auto_retry_start"); expect(state().activity).toBe("working");
    await emit("agent_end", { messages: [{ role: "assistant", stopReason: "error" }] });
    expect(state().activity).toBe("error");
    // A spent usage limit, not a transient capacity error, reads limited.
    await emit("agent_start");
    await emit("agent_end", { messages: [{ role: "assistant", stopReason: "error",
      errorMessage: "Codex error event: Codex is at capacity, please try again later (code=turn_rate_limit_exceeded)" }] });
    expect(state().activity).toBe("error");
    await emit("agent_start");
    await emit("agent_end", { messages: [{ role: "assistant", stopReason: "error",
      errorMessage: "Codex error event: The usage limit has been reached (code=usage_limit_reached)" }] });
    expect(state().state).toBe("limited"); expect(state().activity).toBe("limited");
    expect(state().detail).toBe("Usage limit reached");
    const switched = { ...ctx, sessionManager: { ...ctx.sessionManager, getSessionId: () => "switched" } };
    await emit("session_switch", {}, switched);
    await emit("agent_end", { messages: [] });
    expect(state().session_id).toBe("switched"); expect(state().state).toBe("idle");
    await emit("agent_start", {}, switched); expect(state().state).toBe("running");
    await emit("session_switch");
    await emit("session_shutdown"); expect(existsSync(file)).toBe(false);
    expect(history().map((entry: { activity: string }) => entry.activity)).toEqual([
      "started", "working", "input", "approval", "input", "working", "input", "working",
      "completed", "working", "error", "working", "error", "working", "error", "working", "limited",
      "started", "working", "started", "stopped",
    ]);
    const boot = readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
    expect(history().every((entry: { boot: string; server: string; process_start: string; pane: string; tmux_session: string }) => entry.boot === boot && entry.server === `/tmp/test-socket,${process.pid},${entry.process_start},${boot}` && entry.pane === "%99" && entry.tmux_session === "$0")).toBe(true);
    expect(JSON.stringify(history())).not.toContain("PRIVATE ARGUMENT");
    expect(JSON.stringify(history())).not.toContain("PRIVATE ERROR");
    // A replacement root factory can claim the PID after the old one shuts down.
    extension(api as unknown as Parameters<typeof extension>[0]);
    await emit("session_start");
    await emit("agent_start");
    expect(state().session_id).toBe("root"); expect(state().state).toBe("running");
  } finally {
    await emit("session_shutdown");
    if (oldTmux === undefined) delete process.env.TMUX; else process.env.TMUX = oldTmux;
    if (oldPane === undefined) delete process.env.TMUX_PANE; else process.env.TMUX_PANE = oldPane;
    if (previous === undefined) delete process.env.XDG_STATE_HOME;
    else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});

// The plan's limits come from omp's usage reports (#326): the session's
// account's, written for the apps, and a usage limit's reset on the record.
test("omp writes its account's plan limits and a usage limit's reset", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-limits-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = dir;
  const now = Date.now();
  const window = (id: string, durationMs: number, resetsAt: number) => ({ id, label: id, durationMs, resetsAt });
  const report = (account: string, used: number, status = "ok") => ({ provider: "openai-codex", fetchedAt: now,
    metadata: { accountId: account, planType: "pro", email: "PRIVATE@EXAMPLE.COM" },
    limits: [
      { id: "five", label: "5 hours", scope: { provider: "openai-codex", accountId: account },
        window: window("5h", 5 * 3600000, now + 3600000), amount: { usedFraction: used, unit: "percent" }, status },
      { id: "week", label: "Weekly", scope: { provider: "openai-codex", accountId: account, modelId: "gpt-6" },
        window: window("7d", 7 * 86400000, now + 86400000), amount: { usedFraction: 0.25, unit: "percent" } },
      { id: "gone", label: "Old", scope: { provider: "openai-codex" },
        window: window("1h", 3600000, now - 1000), amount: { usedFraction: 1, unit: "percent" }, status: "exhausted" },
    ] });
  let reports = [report("a", 0.4), report("b", 0.9)];
  let invalidated: string[] = [];
  const handlers = new Map<string, Function>();
  const api = { on: (event: string, handler: Function) => handlers.set(event, handler) };
  const ctx = { hasUI: false, cwd: dir, isIdle: () => true, model: { provider: "openai-codex" },
    sessionManager: { getSessionId: () => "root", getSessionFile: () => join(dir, "root.jsonl") },
    modelRegistry: { authStorage: {
      usage: { reports: async () => reports, invalidate: async (provider: string) => { invalidated.push(provider); } },
      oauth: { accounts: () => [{ accountId: "a", active: false }, { accountId: "b", active: true }] },
    } } };
  const emit = async (name: string, event = {}) => handlers.get(name)!(event, ctx);
  const limitsFile = join(dir, "vendetta", "omp-limits.json");
  const state = () => JSON.parse(readFileSync(join(dir, "vendetta", `omp-${process.pid}.json`), "utf8"));
  // sleep-ok: polls the check each step, up to a second
  const settle = async (check: () => boolean) => { for (let i = 0; i < 100 && !check(); i++) await delay(10); };
  try {
    extension(api as unknown as Parameters<typeof extension>[0]);
    await emit("session_start");
    await settle(() => existsSync(limitsFile));
    const written = JSON.parse(readFileSync(limitsFile, "utf8"));
    expect(written["openai-codex"]).toEqual({ as_of_ms: now, plan: "pro", limits: [
      { name: "5 hours", used_percent: 90, window_minutes: 300, resets_at_ms: now + 3600000 },
      { name: "Weekly", scope: "gpt-6", used_percent: 25, window_minutes: 10080, resets_at_ms: now + 86400000 },
    ] });
    expect(readFileSync(limitsFile, "utf8")).not.toContain("PRIVATE");
    expect(invalidated).toEqual([]);
    // A spent limit asks again and puts the spent window's reset on the record.
    reports = [report("a", 0.4), report("b", 1, "exhausted")];
    await emit("agent_start");
    await emit("agent_end", { messages: [{ role: "assistant", provider: "openai-codex", stopReason: "error",
      errorMessage: "The usage limit has been reached (code=usage_limit_reached)" }] });
    await settle(() => state().limit_resets_ms !== undefined);
    expect(state()).toMatchObject({ state: "limited", limit_resets_ms: now + 3600000 });
    expect(invalidated).toEqual(["openai-codex"]);
    await emit("agent_start");
    expect(state().limit_resets_ms).toBeUndefined();
  } finally {
    await emit("session_shutdown");
    if (previous === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});

// A reading is stamped once its request ends, so later than the look that asked for it.
test("a slow answer does not make an idle omp skip a reading; none makes it ask no more often", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-slow-limits-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = dir;
  const clock = Date.now, every = globalThis.setInterval;
  let now = clock();
  Date.now = () => now;
  const timers: Array<{ look: Function; ms: number }> = [];
  globalThis.setInterval = ((look: Function, ms: number) => {
    timers.push({ look, ms });
    return { unref() {} };
  }) as unknown as typeof setInterval;
  let answers = true, asked: number[] = [];
  const reports = async () => {
    asked.push(now);
    now += 2000;
    return answers ? [{ provider: "anthropic", fetchedAt: now, limits: [{ label: "Weekly", amount: { usedFraction: 0.27 } }] }] : null;
  };
  const handlers = new Map<string, Function>();
  const api = { on: (event: string, handler: Function) => handlers.set(event, handler) };
  const ctx = { hasUI: false, cwd: dir, isIdle: () => true, model: { provider: "anthropic" },
    sessionManager: { getSessionId: () => "root", getSessionFile: () => join(dir, "root.jsonl") },
    modelRegistry: { authStorage: { usage: { reports } } } };
  const minutes = async (count: number) => {
    const end = now + count * 60_000;
    const [timer] = timers.filter(({ ms }) => ms === 60_000);
    for (let at = now + timer.ms; at <= end; at += timer.ms) {
      now = at;
      timer.look();
      await delay(1); // sleep-ok: lets the reading, all promises, end
    }
  };
  try {
    extension(api as unknown as Parameters<typeof extension>[0]);
    await handlers.get("session_start")!({}, ctx);
    await delay(1); // sleep-ok: lets the reading, all promises, end
    for (answers of [true, false]) {
      await minutes(30);
      const gaps = asked.slice(1).map((at, i) => (at - asked[i]) / 60_000);
      expect(gaps.length).toBeGreaterThanOrEqual(4);
      expect(Math.min(...gaps)).toBeGreaterThanOrEqual(5);
      expect(Math.max(...gaps)).toBeLessThan(6.1);
      asked = [];
    }
  } finally {
    Date.now = clock;
    globalThis.setInterval = every;
    await handlers.get("session_shutdown")!({}, ctx);
    if (previous === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});

// #439: an idle session's reading was as old as its last turn.
test("an idle omp reads its account's limits again once the kept reading is old, and no sooner", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-idle-limits-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = dir;
  process.env.VENDETTA_TEST_OMP_LIMITS_MS = "20";
  const clock = Date.now;
  let now = clock();
  Date.now = () => now;
  let reads = 0;
  const reports = async () => {
    reads++;
    return [{ provider: "anthropic", fetchedAt: now, limits: [{ label: "Weekly", amount: { usedFraction: 0.27 } }] }];
  };
  const handlers = new Map<string, Function>();
  const api = { on: (event: string, handler: Function) => handlers.set(event, handler) };
  const ctx = { hasUI: false, cwd: dir, isIdle: () => true, model: { provider: "anthropic" },
    sessionManager: { getSessionId: () => "root", getSessionFile: () => join(dir, "root.jsonl") },
    modelRegistry: { authStorage: { usage: { reports } } } };
  const file = join(dir, "vendetta", "omp-limits.json");
  const reading = () => { try { return JSON.parse(readFileSync(file, "utf8")).anthropic; } catch { return undefined; } };
  // sleep-ok: polls the check each step, up to two seconds
  const settle = async (check: () => boolean) => { for (let i = 0; i < 200 && !check(); i++) await delay(10); };
  try {
    extension(api as unknown as Parameters<typeof extension>[0]);
    await handlers.get("session_start")!({}, ctx);
    await settle(() => reading() !== undefined);
    // Another session of the account reads it as it gets old: this one doesn't.
    now += 20;
    writeFileSync(file, JSON.stringify({ anthropic: { as_of_ms: now, limits: [{ name: "Weekly", used_percent: 3 }] } }));
    const before = reads;
    await delay(120); // sleep-ok: over several of the timer's turns
    expect(reads).toBe(before);
    now += 20;
    await settle(() => reading().as_of_ms === now);
    expect(reading()).toMatchObject({ as_of_ms: now, limits: [{ used_percent: 27 }] });
    await handlers.get("session_shutdown")!({}, ctx);
    const ended = reads;
    now += 20;
    await delay(120); // sleep-ok: over several of the timer's turns
    expect(reads).toBe(ended);
  } finally {
    Date.now = clock;
    await handlers.get("session_shutdown")!({}, ctx);
    delete process.env.VENDETTA_TEST_OMP_LIMITS_MS;
    if (previous === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});

test("omp reads only the session's account's report, and no reset without a spent window", () => {
  const now = 1_000_000;
  const one = { provider: "anthropic", limits: [{ label: "x", window: { label: "5h", resetsAt: now + 5 }, amount: { usedFraction: 1 }, status: "exhausted" }] };
  expect(accountReport([one], "anthropic")).toBe(one);
  expect(accountReport([one], "openai-codex")).toBeUndefined();
  const two = [{ ...one, metadata: { email: "A@x" } }, { ...one, metadata: { email: "b@x" } }];
  expect(accountReport(two, "anthropic")).toBeUndefined();
  expect(accountReport(two, "anthropic", [{ email: "a@X", active: true }])).toBe(two[0]);
  expect(limitResets(one, now)).toBe(now + 5);
  expect(limitResets({ provider: "anthropic", limits: [{ window: { resetsAt: now + 5 }, amount: { usedFraction: 0.5 } }] }, now)).toBeUndefined();
  expect(limitResets(undefined, now)).toBeUndefined();
  const many = { provider: "p", limits: Array.from({ length: 40 }, (_, i) => ({ label: `l${i}`, amount: { usedFraction: 0.1 } })) };
  expect(planLimits(many, now).limits.length).toBe(16);
  expect(planLimits({ provider: "p", limits: [{ label: "bad\u0007", amount: { usedFraction: 0.1 } }, { label: "nan", amount: { usedFraction: NaN } }] }, now).limits).toEqual([]);
});

// Where there is no /proc, as on macOS, the worker's `vendetta process-identity` says.
test.each(["/proc", "vendetta"])("omp journals only validated managed provenance and preserves physical identity (%s)", async (source) => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-provenance-"));
  const asked = join(dir, "asked");
  const oldKernel = { ...kernel };
  if (source === "vendetta") {
    writeFileSync(join(dir, "process-identity"), `#!${process.execPath}
const fs = require("node:fs");
fs.appendFileSync(${JSON.stringify(asked)}, process.argv.slice(2).join(" ") + "\\n");
const starts = {};
for (const pid of process.argv.slice(2)) {
  try { const stat = fs.readFileSync("/proc/" + pid + "/stat", "utf8"); starts[pid] = stat.slice(stat.lastIndexOf(")") + 1).trim().split(/\\s+/)[19]; }
  catch { starts[pid] = ""; }
}
console.log(JSON.stringify({ boot: fs.readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim(), starts }));
`, { mode: 0o700 });
    kernel.proc = join(dir, "no-proc");
    kernel.argv = [join(dir, "process-identity")];
  }
  const old = { PATH: process.env.PATH, XDG_STATE_HOME: process.env.XDG_STATE_HOME,
    TMUX: process.env.TMUX, TMUX_PANE: process.env.TMUX_PANE };
  const response = join(dir, "location");
  writeFileSync(join(dir, "tmux"), `#!/bin/sh
[ "$#" = 8 ] && [ "$1" = -u ] && [ "$2" = -S ] && [ "$3" = /tmp/test-socket ] &&
[ "$4" = display-message ] && [ "$5" = -p ] && [ "$6" = -t ] &&
[ "$7" = '$0:.%99' ] || exit 1
case "$8" in *'#{@vendetta_agents}'*) ;; *) exit 1;; esac
exec /bin/cat '${response}'
`, { mode: 0o700 });
  process.env.PATH = dir;
  process.env.XDG_STATE_HOME = dir;
  process.env.TMUX = `/tmp/test-socket,${process.pid},0`;
  process.env.TMUX_PANE = "%99";
  const handlers = new Map<string, Function>();
  const ctx = { hasUI: false, cwd: "/not-the-logical-project", isIdle: () => true,
    sessionManager: { getSessionId: () => "conversation", getSessionFile: () => "" } };
  const emit = (name: string) => handlers.get(name)!({ messages: [] }, ctx);
  const owner = "v1-12345678-1234-1234-1234-123456789abc";
  const stat = readFileSync(`/proc/${process.pid}/stat`, "utf8");
  const start = stat.slice(stat.lastIndexOf(")") + 1).trim().split(/\s+/)[19];
  const saved = { owner, project: "logical-project", pid: process.pid, start };
  const cases = [
    { physical: "renamed-project", owner, metadata: JSON.stringify(saved), expected: "renamed-project", managed: true },
    { physical: "ordinary-project", owner: "", metadata: "", expected: "ordinary-project" },
    { owner, metadata: JSON.stringify({ ...saved, pid: process.pid + 1 }), expected: "" },
    { owner, metadata: JSON.stringify({ ...saved, start: "0" }), expected: "" },
    { owner, metadata: JSON.stringify({ ...saved, owner: `${owner.slice(0, -1)}d` }), expected: "" },
    { owner: "not-an-owner", metadata: JSON.stringify({ ...saved, owner: "not-an-owner" }), expected: "" },
    { owner, metadata: "{broken", expected: "" },
    { owner, metadata: JSON.stringify({ ...saved, extra: true }), expected: "" },
    { owner, metadata: JSON.stringify({ ...saved, project: "bad\nproject" }), expected: "" },
    { owner, metadata: JSON.stringify(saved), pane: "%100", expected: "" },
    { owner, metadata: JSON.stringify(saved), session: "$1", expected: "" },
  ];
  try {
    extension({ on: (event: string, handler: Function) => handlers.set(event, handler) } as unknown as ExtensionAPI);
    for (const item of cases) {
      await emit("agent_end");
      writeFileSync(response, [item.session ?? "$0", item.pane ?? "%99", item.physical ?? "physical",
        "2: agent", String(process.pid), item.owner, item.metadata].join("\t") + "\n");
      await emit("session_start");
      await emit("agent_start");
      const historyDir = join(dir, "vendetta", "history");
      const entries = JSON.parse(readFileSync(join(historyDir, readdirSync(historyDir).find(name => name.endsWith(".json"))!), "utf8"));
      expect(entries.at(-1)).toMatchObject({ project: item.expected, tmux_session: "$0", pane: "%99",
        session_id: "conversation", activity: "working", managed: item.managed ?? false });
      expect(entries.at(-1)).not.toHaveProperty("scope");
    }
    // A failed read never breaks provider lifecycle or suppresses its history.
    rmSync(response);
    await emit("agent_end");
    const signal = JSON.parse(readFileSync(join(dir, "vendetta", `omp-${process.pid}.json`), "utf8"));
    expect(signal.activity).toBe("completed");
    const historyDir = join(dir, "vendetta", "history");
    const entries = JSON.parse(readFileSync(join(historyDir, readdirSync(historyDir).find(name => name.endsWith(".json"))!), "utf8"));
    expect(entries.at(-1)).toMatchObject({ project: "", tmux_session: "$0", pane: "%99", activity: "completed" });
    const boot = readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
    expect(entries.every((entry: { boot: string; server: string; process_start: string }) => entry.boot === boot
      && entry.process_start === start && entry.server === `/tmp/test-socket,${process.pid},${start},${boot}`)).toBe(true);
    if (source === "vendetta") {
      const lines = readFileSync(asked, "utf8").trim().split("\n");
      // The boot and the tmux server's start are asked once.
      expect(lines.filter(line => line === String(process.pid)).length).toBeGreaterThan(0);
      expect(lines.length).toBeLessThan(cases.length * 3);
    }
  } finally {
    await emit("session_shutdown");
    Object.assign(kernel, oldKernel);
    for (const [key, value] of Object.entries(old)) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
    rmSync(dir, { recursive: true, force: true });
  }
});


type NativeResult = { content: Array<{ type: "text"; text: string }>; details: Record<string, unknown> };
type NativeCall = { params: unknown; signal?: AbortSignal; resolve: (result: NativeResult) => void; reject: (error: Error) => void };
type Reply = { ok: boolean; error?: string; rejected?: boolean; question: Question | null; submitted?: boolean; images_supported: boolean; supported?: boolean; todos?: { phases: Array<{ name: string; items: Array<{ text: string; status: string }> }> } | null; commands?: Array<{ name: string; description: string; source: string }> | null };

function rpc(path: string, request: Request): Promise<Reply> {
  return new Promise((resolve, reject) => {
    const socket = createConnection(path);
    let response = "";
    socket.setTimeout(2_000, () => socket.destroy(new Error("RPC timed out")));
    socket.on("error", reject);
    socket.on("connect", () => socket.write(JSON.stringify(request) + "\n"));
    socket.on("data", chunk => { response += chunk.toString(); });
    socket.on("end", () => {
      try { resolve(JSON.parse(response)); } catch (error) { reject(error); }
    });
  });
}

async function interactiveFixture(extra: Record<string, unknown> = {},
  resumed: { branch?: unknown[]; model?: { id: string; provider: string }; authStorage?: unknown } = {}) {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-interactive-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = dir;
  const handlers = new Map<string, Function>();
  const calls: NativeCall[] = [];
  const messages: unknown[] = [];
  const deliveries: Array<Parameters<ExtensionAPI["sendUserMessage"]>[1]> = [];
  let definition: ToolDefinition | undefined;
  let sessionId = "root";
  let idle = true;
  let aborted = 0;
  let branch: unknown[] = resumed.branch ?? [];
  const ctx = {
    hasUI: true, cwd: dir, isIdle: () => idle, hasPendingMessages: () => false,
    model: (resumed.model ?? { id: "fixture-model", provider: "fixture" }) as { id: string; provider: string } | undefined,
    modelRegistry: { getApiKey: async (_model: unknown, _session: string): Promise<string | undefined> => "fixture-key",
      ...(resumed.authStorage ? { authStorage: resumed.authStorage } : {}) },
    abort: () => { aborted++; },
    sessionManager: { getSessionId: () => sessionId, getSessionFile: () => join(dir, "root.jsonl"), getBranch: () => branch },
    invokeTool: (params: unknown, options?: { signal?: AbortSignal }) => new Promise<NativeResult>((resolve, reject) => {
      const call = { params, signal: options?.signal, resolve, reject };
      calls.push(call);
      const abort = () => reject(Object.assign(new Error("Ask input was cancelled"), { name: "ToolAbortError" }));
      options?.signal?.addEventListener("abort", abort, { once: true });
      if (options?.signal?.aborted) abort();
    }),
  };
  const schema = { type: "object", properties: { questions: { type: "array" } } };
  const api = {
    pi: { VERSION: "18.1.14" },
    on: (event: string, handler: Function) => handlers.set(event, handler),
    getAllTools: () => [{ name: "ask", description: "Native ask description", parameters: schema, sourceInfo: { source: "builtin" } }],
    registerTool: (tool: ToolDefinition) => { definition = tool; },
    sendUserMessage: (content: unknown, options?: Parameters<ExtensionAPI["sendUserMessage"]>[1]) => {
      messages.push(content);
      deliveries.push(options);
    },
    ...extra,
  };
  const emit = async (name: string, event = {}, context = ctx) => handlers.get(name)!(event, context);
  extension(api as unknown as ExtensionAPI);
  await emit("session_start");
  const stateFile = join(dir, "vendetta", `omp-${process.pid}.json`);
  const identity: Identity = JSON.parse(readFileSync(stateFile, "utf8"));
  const address: Identity = { provider: identity.provider, pid: identity.pid,
    process_start: identity.process_start, session_id: identity.session_id };
  const path = join(dir, "vendetta", "interactive", `omp-${process.pid}-${identity.process_start}.sock`);
  for (let retry = 0; retry < 100 && (!existsSync(path) || (lstatSync(path).mode & 0o777) !== 0o600); retry++) await delay(2);
  const request = (value: Omit<Request, "v" | "identity">, id = address) => rpc(path, { v: 1, identity: id, ...value });
  const ask = async (params: AskToolInput, id = "call", signal?: AbortSignal, context = ctx) => {
    await emit("tool_execution_start", { toolName: "ask", toolCallId: id }, context);
    try { return await definition!.execute(id, params, signal, undefined, context as unknown as ExtensionContext); }
    finally { await emit("tool_execution_end", { toolName: "ask", toolCallId: id }, context); }
  };
  return {
    dir, path, stateFile, address, request, ask, emit, calls, messages, deliveries, ctx, api,
    aborts: () => aborted,
    setBranch: (entries: unknown[]) => { branch = entries; },
    setIdle: (value: boolean) => { idle = value; },
    switchSession: async (id: string) => {
      sessionId = id;
      await emit("session_switch");
      address.session_id = id;
    },
    async close() {
      await emit("session_shutdown");
      if (previous === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = previous;
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

test.each([
  { name: "scheduled continuation", idle: true, willContinue: true },
  { name: "already streaming continuation", idle: false, willContinue: true },
])("omp nonterminal agent_end keeps %s running until real completion", async ({ idle, willContinue }) => {
  const f = await interactiveFixture();
  const state = () => JSON.parse(readFileSync(f.stateFile, "utf8"));
  try {
    f.setIdle(false);
    await f.emit("agent_start");
    f.setIdle(idle);
    await f.emit("agent_end", { messages: [{ role: "assistant", stopReason: "error" }], willContinue });
    expect(state()).toMatchObject({ state: "running", activity: "working", question_pending: false });
    f.setIdle(false);
    await f.emit("tool_execution_start", { toolName: "read", toolCallId: "continued-tool" });
    await f.emit("tool_execution_end", { toolName: "read", toolCallId: "continued-tool" });
    expect(state()).toMatchObject({ state: "running", activity: "working" });
    f.setIdle(true);
    await f.emit("agent_end", { messages: [] });
    expect(state()).toMatchObject({ state: "input", activity: "completed" });
  } finally { await f.close(); }
});

test("omp names the turn a prompt starts, and no ended or other session's turn is reused", async () => {
  const f = await interactiveFixture();
  const state = () => JSON.parse(readFileSync(f.stateFile, "utf8"));
  try {
    await f.emit("before_agent_start", {});
    await f.emit("agent_start");
    const turn = state().turn;
    expect(turn).toMatch(/^[\w.:-]{1,64}$/);
    // A continuation is the same turn, ended record and all.
    await f.emit("agent_end", { messages: [], willContinue: true });
    expect(state()).toMatchObject({ state: "running", turn });
    await f.emit("agent_end", { messages: [] });
    expect(state()).toMatchObject({ state: "input", turn });
    // A loop no prompt began (no before_agent_start) never runs under the ended turn's id.
    await f.emit("agent_start");
    const unprompted = state().turn;
    expect(unprompted).not.toBe(turn);
    await f.emit("agent_end", { messages: [] });
    await f.emit("agent_start");
    expect(state().turn).not.toBe(unprompted);
    await f.emit("agent_end", { messages: [] });
    // The next prompt is another turn.
    await f.emit("before_agent_start", {});
    await f.emit("agent_start");
    expect(state().turn).not.toBe(turn);
    // Another session carries none of it.
    await f.emit("session_switch");
    expect(state().turn).toBeUndefined();
    await f.emit("session_branch");
    expect(state().turn).toBeUndefined();
  } finally { await f.close(); }
});

test("omp nonterminal agent_end preserves active approval and native question", async () => {
  const f = await interactiveFixture();
  const state = () => JSON.parse(readFileSync(f.stateFile, "utf8"));
  try {
    f.setIdle(false);
    await f.emit("agent_start");
    await f.emit("tool_approval_requested", { toolCallId: "permission" });
    await f.emit("agent_end", { messages: [], willContinue: true });
    expect(state().state).toBe("approval");
    await f.emit("tool_approval_resolved", { toolCallId: "permission" });
    const result = f.ask(choice);
    const before = await f.request({ op: "inspect" });
    await f.emit("agent_end", { messages: [], willContinue: true });
    const after = await f.request({ op: "inspect" });
    expect(after.question?.id).toBe(before.question!.id);
    expect(state()).toMatchObject({ state: "input", question_pending: true });
    expect((await f.request({ op: "answer", question_id: after.question!.id,
      answers: [{ id: "choice", selected_options: ["First"] }] })).submitted).toBe(true);
    await result;
    expect(state()).toMatchObject({ state: "running", question_pending: false });
  } finally { await f.close(); }
});

test("omp terminal agent_end publishes ready even before native cleanup becomes idle", async () => {
  const f = await interactiveFixture();
  try {
    f.setIdle(false);
    await f.emit("agent_start");
    await f.emit("agent_end", { messages: [], willContinue: false });
    expect(JSON.parse(readFileSync(f.stateFile, "utf8"))).toMatchObject({
      state: "input", activity: "completed", question_pending: false,
    });
  } finally { await f.close(); }
});

const choice: AskToolInput = { questions: [{ id: "choice", question: "PRIVATE QUESTION", options: [
  { label: "First", description: "PRIVATE DESCRIPTION", preview: "PRIVATE PREVIEW" }, { label: "Second" },
] }] };

test("omp remote answers preserve canonical option order, custom text, notes and empty multi selections", async () => {
  const f = await interactiveFixture();
  try {
    const result = f.ask({ questions: [
      { ...choice.questions[0], multi: true },
      { id: "empty", question: "Select none?", options: [{ label: "Unused" }], multi: true },
      { id: "custom", question: "Custom?", options: [] },
    ] });
    const inspection = await f.request({ op: "inspect" });
    expect(inspection.question?.questions[0].options[0].preview).toBe("PRIVATE PREVIEW");
    expect(lstatSync(f.path).mode & 0o777).toBe(0o600);
    expect(lstatSync(join(f.dir, "vendetta", "interactive")).mode & 0o777).toBe(0o700);
    const answer = { op: "answer" as const, question_id: inspection.question!.id, answers: [
      { id: "choice", selected_options: ["Second", "First"], note: "PRIVATE NOTE" },
      { id: "empty", selected_options: [] },
      { id: "custom", selected_options: [], custom_input: " PRIVATE CUSTOM\nunchanged " },
    ] };
    expect((await f.request(answer)).submitted).toBe(true);
    const completed = await result;
    expect(completed).toEqual({
      content: [{ type: "text", text: 'User answers:\nchoice: [First, Second] (note: PRIVATE NOTE)\nempty: []\ncustom: " PRIVATE CUSTOM\nunchanged "' }],
      details: { results: [
        { id: "choice", question: "PRIVATE QUESTION", options: ["First", "Second"], multi: true,
          selectedOptions: ["First", "Second"], customInput: undefined, note: "PRIVATE NOTE", timedOut: undefined },
        { id: "empty", question: "Select none?", options: ["Unused"], multi: true,
          selectedOptions: [], customInput: undefined, note: undefined, timedOut: undefined },
        { id: "custom", question: "Custom?", options: [], multi: false,
          selectedOptions: [], customInput: " PRIVATE CUSTOM\nunchanged ", note: undefined, timedOut: undefined },
      ] },
    });
    expect(f.calls[0].signal?.aborted).toBe(true);
    expect(f.aborts()).toBe(0);
    expect((await f.request(answer)).error).toBe("stale_question");
    expect(readFileSync(f.stateFile, "utf8")).not.toContain("PRIVATE");
    expect(readdirSync(join(f.dir, "vendetta", "interactive"))).toEqual([f.path.split("/").at(-1)!]);
  } finally { await f.close(); }
});

test("omp native completion wins unchanged and late answers cannot consume a new ask", async () => {
  const f = await interactiveFixture();
  try {
    const first = f.ask(choice, "first");
    const old = (await f.request({ op: "inspect" })).question!;
    const native = { content: [{ type: "text" as const, text: "native custom answer" }],
      details: { selectedOptions: [], customInput: " User typed this\nexactly ", note: "native note", timedOut: true } };
    f.calls[0].resolve(native);
    expect(await first).toBe(native);
    const second = f.ask(choice, "second");
    const current = (await f.request({ op: "inspect" })).question!;
    expect(current.id).not.toBe(old.id);
    expect((await f.request({ op: "answer", question_id: old.id,
      answers: [{ id: "choice", selected_options: ["First"] }] })).error).toBe("stale_question");
    expect((await f.request({ op: "inspect" })).question?.id).toBe(current.id);
    f.calls[1].resolve(native);
    expect(await second).toBe(native);
    expect(f.messages).toEqual([]);
  } finally { await f.close(); }
});

test("omp asks serialize, reject invalid answers and keep approvals exclusively local", async () => {
  const f = await interactiveFixture();
  try {
    const first = f.ask(choice, "first");
    const controller = new AbortController();
    const second = f.ask(choice, "second", controller.signal).catch(error => error);
    const pending = (await f.request({ op: "inspect" })).question!;
    expect(f.calls.length).toBe(1);
    for (const answer of [
      { id: "wrong", selected_options: ["First"] },
      { id: "choice", selected_options: ["Not offered"] },
      { id: "choice", selected_options: ["First", "First"] },
      { id: "choice", selected_options: ["First", "Second"] },
      { id: "choice", selected_options: ["First"], custom_input: "Mixed single answer" },
      { id: "choice", selected_options: [], note: "Orphan note" },
    ]) {
      expect((await f.request({ op: "answer", question_id: pending.id, answers: [answer] })).error).toBe("invalid_answer");
    }
    await f.emit("tool_approval_requested", { toolCallId: "approval" });
    expect((await f.request({ op: "inspect" })).question).toBeNull();
    expect(await f.request({ op: "answer", question_id: pending.id, cancel: true })).toMatchObject({ ok: false, error: "busy", rejected: true });
    expect(JSON.parse(readFileSync(f.stateFile, "utf8")).state).toBe("approval");
    await f.emit("tool_approval_resolved", { toolCallId: "approval" });
    expect((await f.request({ op: "answer", question_id: pending.id,
      answers: [{ id: "choice", selected_options: ["Second"] }] })).ok).toBe(true);
    expect((await first).content).toEqual([{ type: "text", text: "User selected: Second" }]);
    const next = (await f.request({ op: "inspect" })).question!;
    expect(next.id).not.toBe(pending.id);
    expect(f.calls.length).toBe(2);
    controller.abort();
    expect((await second).name).toBe("ToolAbortError");
    expect(await f.request({ op: "answer", question_id: next.id, cancel: true })).toMatchObject({ ok: false, error: "stale_question", rejected: true });
  } finally { await f.close(); }
});

test("omp remote cancel aborts the operation while root switches and children cannot inherit a nonce", async () => {
  const f = await interactiveFixture();
  try {
    const cancelled = f.ask(choice, "cancel").catch(error => error);
    const first = (await f.request({ op: "inspect" })).question!;
    expect((await f.request({ op: "answer", question_id: first.id, cancel: true })).ok).toBe(true);
    expect((await cancelled).name).toBe("ToolAbortError");
    expect(f.aborts()).toBe(1);
    const interrupted = f.ask(choice, "switch").catch(error => error);
    const pending = (await f.request({ op: "inspect" })).question!;
    const oldIdentity = { ...f.address };
    await f.switchSession("new-root");
    expect((await interrupted).name).toBe("ToolAbortError");
    expect((await f.request({ op: "answer", question_id: pending.id, cancel: true }, oldIdentity)).error).toBe("stale_identity");
    const child = { ...f.ctx, hasUI: false, sessionManager: { ...f.ctx.sessionManager, getSessionId: () => "child" } };
    const childHandlers = new Map<string, Function>();
    const childTools: unknown[] = [];
    extension({ ...f.api, on: (event: string, handler: Function) => childHandlers.set(event, handler),
      registerTool: (tool: unknown) => childTools.push(tool) } as unknown as ExtensionAPI);
    await childHandlers.get("session_start")!({}, child);
    expect(childTools).toEqual([]);
    const localChild = f.ask(choice, "child-call", undefined, child);
    expect((await f.request({ op: "inspect" })).question).toBeNull();
    const native = { content: [{ type: "text" as const, text: "child answer" }], details: {} };
    f.calls.at(-1)!.resolve(native);
    expect(await localChild).toBe(native);
    expect(JSON.parse(readFileSync(f.stateFile, "utf8")).session_id).toBe("new-root");
  } finally { await f.close(); }
});

test("omp keeps dialogs local and delivers successive idle and running photos through the native queue", async () => {
  const f = await interactiveFixture();
  const image = { mime_type: "image/png", data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jbe0AAAAASUVORK5CYII=" };
  try {
    const local = f.ask({ questions: [{ ...choice.questions[0], options: [{ label: "x".repeat(129) }] }] });
    expect((await f.request({ op: "inspect" })).question).toBeNull();
    expect((await f.request({ op: "image", images: [image], text: "must not answer ask" })).error).toBe("busy");
    f.calls[0].resolve({ content: [{ type: "text", text: "local-only answer" }], details: {} });
    await local;
    await f.emit("tool_approval_requested", { toolCallId: "permission" });
    expect((await f.request({ op: "image", images: [image] })).error).toBe("busy");
    await f.emit("tool_approval_resolved", { toolCallId: "permission" });
    expect((await f.request({ op: "image", images: [{ ...image, mime_type: "image/jpeg" }] })).error).toBe("invalid_request");
    expect((await f.request({ op: "image", images: [image], text: " Original caption\nunchanged " })).submitted).toBe(true);
    expect(f.messages).toEqual([[
      { type: "text", text: " Original caption\nunchanged " },
      { type: "image", data: image.data, mimeType: image.mime_type },
    ]]);
    f.setIdle(false);
    await f.emit("agent_start");
    f.ctx.hasPendingMessages = () => true;
    const second = { mime_type: "image/jpeg", data: "/9j/2Q==" };
    const runningCaptions = ["/literal caption\nnot a command", " Another running photo "];
    for (const text of runningCaptions) {
      expect((await f.request({ op: "image", images: [image, second], text })).submitted).toBe(true);
    }
    expect(f.messages.slice(1)).toEqual(runningCaptions.map(text => [
      { type: "text", text },
      { type: "image", data: image.data, mimeType: image.mime_type },
      { type: "image", data: second.data, mimeType: second.mime_type },
    ]));
    expect(f.deliveries).toEqual([
      undefined, undefined, undefined,
    ]);
    expect(f.aborts()).toBe(0);
    expect(readFileSync(f.stateFile, "utf8")).not.toContain("Original caption");
  } finally { await f.close(); }
});

test.each([true, false])("omp retains uncertain image reservations without replay (idle=%s)", async idle => {
  const f = await interactiveFixture();
  const image = { mime_type: "image/png", data: "iVBORw0KGgo=" };
  try {
    f.setIdle(idle);
    f.api.sendUserMessage = content => {
      f.messages.push(content);
      throw new Error("busy");
    };
    const images = [image, { mime_type: "image/jpeg", data: "/9j/2Q==" }];
    expect(await f.request({ op: "image", images })).toMatchObject({ ok: false, error: "internal", rejected: false });
    expect(await f.request({ op: "image", images })).toMatchObject({ ok: false, error: "busy", rejected: true });
    expect(f.messages).toEqual([[
      { type: "text", text: "" },
      ...images.map(image => ({ type: "image", data: image.data, mimeType: image.mime_type })),
    ]]);
  } finally { await f.close(); }
});

test("omp rejects invalid or legacy batches atomically and accepts the full aggregate byte limit", async () => {
  const f = await interactiveFixture();
  const image = { mime_type: "image/png", data: "iVBORw0KGgo=" };
  const bytes = Buffer.alloc(8 * 1024 * 1024);
  Buffer.from(image.data, "base64").copy(bytes);
  const maximum = { ...image, data: bytes.toString("base64") };
  const oversized = { ...image, data: Buffer.concat([bytes, Buffer.from([0])]).toString("base64") };
  try {
    const invalid = [
      { image }, { images: [image], image }, {}, { images: null }, { images: [] },
      { images: Array(11).fill(image) }, { images: [image, null] },
      { images: [image, { ...image, mime_type: "image/jpeg" }] },
      { images: [image, { ...image, data: "" }] },
      { images: [image, { ...image, data: "iVBORw0KGgo" }] },
      { images: [image, { ...image, data: "iVBORw0KGgp=" }] },
      { images: [image, { ...image, data: "iVBORw0KGgo=", extra: true }] },
      { images: [image, oversized] }, { images: [maximum, oversized] },
      { images: [maximum, maximum, image] },
      { images: [...Array(9).fill(image), { ...image, data: "not base64" }] },
      { images: [image], text: "é".repeat(32 * 1024 + 1) },
    ];
    for (const payload of invalid) {
      expect(await f.request({ op: "image", ...payload } as Omit<Request, "v" | "identity">))
        .toMatchObject({ ok: false, error: "invalid_request", rejected: true });
    }
    expect(f.messages).toEqual([]);
    expect(await f.request({ op: "image", images: [maximum, maximum], text: "x".repeat(64 * 1024) }))
      .toMatchObject({ ok: true, submitted: true });
    expect(f.messages).toEqual([[
      { type: "text", text: "x".repeat(64 * 1024) },
      { type: "image", data: maximum.data, mimeType: maximum.mime_type },
      { type: "image", data: maximum.data, mimeType: maximum.mime_type },
    ]]);
  } finally { await f.close(); }
});

test("omp submits ten distinct ordered images and literal text in one native prompt", async () => {
  const f = await interactiveFixture();
  const images = Array.from({ length: 10 }, (_, index) => ({
    mime_type: "image/png",
    data: Buffer.concat([Buffer.from("iVBORw0KGgo=", "base64"), Buffer.from([index])]).toString("base64"),
  }));
  const text = "/literal caption\nTen photos in their original order.";
  try {
    expect(await f.request({ op: "image", images, text })).toMatchObject({ ok: true, submitted: true });
    expect(f.messages).toEqual([[
      { type: "text", text },
      ...images.map(image => ({ type: "image", data: image.data, mimeType: image.mime_type })),
    ]]);
  } finally { await f.close(); }
});

test("omp missing model or credentials rejects before reserving image input and recovers after login", async () => {
  const f = await interactiveFixture();
  const image = { mime_type: "image/png", data: "iVBORw0KGgo=" };
  try {
    const model = f.ctx.model;
    f.ctx.model = undefined;
    expect(await f.request({ op: "image", images: [image] })).toMatchObject({ ok: false, rejected: true, error: "unavailable" });
    f.ctx.model = model;
    f.ctx.modelRegistry.getApiKey = async () => undefined;
    expect(await f.request({ op: "image", images: [image] })).toMatchObject({ ok: false, rejected: true, error: "unavailable" });
    expect(f.messages).toEqual([]);
    f.ctx.modelRegistry.getApiKey = async (_model, session) => {
      expect(session).toBe("root");
      return "fixture-key";
    };
    expect(await f.request({ op: "image", images: [image] })).toMatchObject({ ok: true, submitted: true });
    expect(f.messages).toHaveLength(1);
  } finally { await f.close(); }
});

test("omp accepts activity beginning while asynchronous image credentials resolve through normal native delivery", async () => {
  const f = await interactiveFixture();
  const entered = Promise.withResolvers<void>();
  const credentials = Promise.withResolvers<string>();
  try {
    f.ctx.modelRegistry.getApiKey = () => { entered.resolve(); return credentials.promise; };
    const result = f.request({ op: "image", images: [{ mime_type: "image/png", data: "iVBORw0KGgo=" }] });
    await entered.promise;
    f.setIdle(false);
    await f.emit("agent_start");
    credentials.resolve("fixture-key");
    expect(await result).toMatchObject({ ok: true, submitted: true });
    expect(f.messages).toEqual([[
      { type: "text", text: "" },
      { type: "image", data: "iVBORw0KGgo=", mimeType: "image/png" },
    ]]);
    expect(f.deliveries).toEqual([undefined]);
    expect(f.aborts()).toBe(0);
  } finally { credentials.resolve("fixture-key"); await f.close(); }
});

test.each(["question", "approval", "session", "model"])("omp rejects %s races during image credential readiness", async race => {
  const f = await interactiveFixture();
  const entered = Promise.withResolvers<void>();
  const credentials = Promise.withResolvers<string>();
  let question: Promise<unknown> | undefined;
  try {
    f.setIdle(false);
    await f.emit("agent_start");
    f.ctx.modelRegistry.getApiKey = () => { entered.resolve(); return credentials.promise; };
    const result = f.request({ op: "image", images: [{ mime_type: "image/png", data: "iVBORw0KGgo=" }] });
    await entered.promise;
    if (race === "question") question = f.ask(choice);
    else if (race === "approval") await f.emit("tool_approval_requested", { toolCallId: "permission" });
    else if (race === "session") await f.switchSession("other-root");
    else f.ctx.model = { id: "other-model", provider: "fixture" };
    credentials.resolve("fixture-key");
    expect(await result).toMatchObject({
      ok: false, rejected: true, error: race === "question" || race === "approval" ? "busy" : "stale_identity",
    });
    expect(f.messages).toEqual([]);
    expect(f.aborts()).toBe(0);
  } finally {
    credentials.resolve("fixture-key");
    if (question) {
      f.calls[0].resolve({ content: [{ type: "text", text: "Local answer" }], details: {} });
      await question;
    }
    await f.close();
  }
});

test("private bridge refuses unsafe directories and preserves existing socket-path files", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-bridge-test-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = dir;
  const identity: Identity = { provider: "omp", pid: process.pid, process_start: "1", session_id: "root" };
  const options = { identity: () => identity, inspect: () => ({ question: null, images_supported: true }), answer: async () => {} };
  const first = createInteractiveBridge(options);
  const path = join(dir, "vendetta", "interactive", `omp-${process.pid}-1.sock`);
  try {
    for (let retry = 0; retry < 100 && !existsSync(path); retry++) await delay(2);
    expect((await rpc(path, { v: 1, identity, op: "inspect" })).images_supported).toBe(false);
    first.close();
    writeFileSync(path, "do not unlink", { mode: 0o600 });
    createInteractiveBridge(options).close();
    expect(readFileSync(path, "utf8")).toBe("do not unlink");
    rmSync(path);
    chmodSync(join(dir, "vendetta", "interactive"), 0o755);
    createInteractiveBridge(options).close();
    expect(existsSync(path)).toBe(false);
  } finally {
    first.close();
    if (previous === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a bridge with no conversation takes the message that starts one, refuses it over a draft, and ends what it is told to", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-bridge-test-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = dir;
  const shows = (session_id: string): Identity => ({ provider: "opencode", pid: process.pid, process_start: "1", session_id });
  let session = "", draft = true;
  const ended: string[] = [];
  const bridge = createInteractiveBridge({
    identity: () => shows(session), inspect: () => ({ question: null, images_supported: true }), answer: async () => {},
    text: async request => {
      if (draft) throw rejection("terminal_draft");
      if (request.text === "lost") { session = "ses_other"; return; }
      session = "ses_new";
      return "moved";
    },
    end: async request => { ended.push(request.identity.session_id); },
  });
  const path = join(dir, "vendetta", "interactive", `opencode-${process.pid}-1.sock`);
  try {
    for (let retry = 0; retry < 100 && !existsSync(path); retry++) await delay(2);
    const send = (text: string) => rpc(path, { v: 1, identity: shows(""), op: "text", text });
    expect(await send("first")).toMatchObject({ ok: false, rejected: true, error: "terminal_draft" });
    draft = false;
    expect(await send("first")).toMatchObject({ ok: true, submitted: true, identity: shows("") });
    expect(await send("late")).toMatchObject({ ok: false, rejected: true, error: "stale_identity" });
    expect(await rpc(path, { v: 1, identity: shows("ses_new"), op: "end" })).toMatchObject({ ok: true });
    expect(ended).toEqual(["ses_new"]);
    session = "";
    // Another conversation came up that the message did not start: whether it went there is not known.
    expect(await send("lost")).toMatchObject({ ok: false });
  } finally {
    bridge.close();
    if (previous === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});

const nativeTodo = (phases: unknown, extra: Record<string, unknown> = {}) => ({
  type: "message", message: { role: "toolResult", toolName: "todo", details: { op: "init", phases }, ...extra },
});

test("omp reads committed branch todos, never attempted or failed operations, and preserves every native status", async () => {
  const f = await interactiveFixture();
  try {
    expect(await f.request({ op: "todos" })).toMatchObject({ ok: true, supported: true, todos: null });
    const phases = [{ name: "PRIVATE PHASE", tasks: ["pending", "in_progress", "completed", "blocked", "abandoned"]
      .map(status => ({ content: `PRIVATE ${status}`, status })) }];
    f.setBranch([nativeTodo(phases)]);
    const expected = { phases: [{ name: "PRIVATE PHASE", items: phases[0].tasks.map(task => ({
      text: task.content, status: task.status === "completed" ? "done" : task.status,
    })) }] };
    expect((await f.request({ op: "todos" })).todos).toEqual(expected);
    f.setBranch([nativeTodo(phases),
      { type: "message", message: { role: "assistant", content: [{ type: "toolCall", name: "todo", arguments: { op: "init", items: ["NEVER COMMITTED"] } }] } },
      nativeTodo([{ name: "FAILED", tasks: [] }], { isError: true }),
      nativeTodo([], { details: { op: "view", phases: [] } }),
    ]);
    expect((await f.request({ op: "todos" })).todos).toEqual(expected);
    await f.emit("tool_execution_end", { toolName: "todo", toolCallId: "failed" });
    expect((await f.request({ op: "todos" })).todos).toEqual(expected);
    expect(readFileSync(f.stateFile, "utf8")).not.toContain("PRIVATE");
    f.setBranch([nativeTodo(phases), { type: "custom", customType: "user_todo_edit", data: { phases: [] } }]);
    expect((await f.request({ op: "todos" })).todos).toBeNull();
    // Rewind/restore reads the newly active native branch, not an extension cache.
    f.setBranch([nativeTodo(phases)]);
    await f.emit("session_tree");
    expect((await f.request({ op: "todos" })).todos).toEqual(expected);
    const previous = { ...f.address };
    f.setBranch([]);
    await f.switchSession("replacement");
    expect(await f.request({ op: "todos" }, previous)).toMatchObject({ ok: false, error: "stale_identity" });
    expect((await f.request({ op: "todos" })).todos).toBeNull();
  } finally { await f.close(); }
});

test("omp lists its task sub-agents and async task jobs for the apps, live and display only", async () => {
  const f = await interactiveFixture();
  let running: Array<Record<string, unknown>> = [];
  (f.ctx as Record<string, unknown>).getAsyncJobSnapshot = () => ({ running, recent: [], delivery: {} });
  const progress = (items: Array<Record<string, unknown>>, extra: Record<string, unknown> = {}) => ({ details: { progress: items, ...extra } });
  const explore = { id: "Explore-1", agent: "explore", status: "running", task: "Complete assignment thoroughly:\n\nPRIVATE full assignment", description: "Find the rounding",
    resolvedModel: "anthropic/claude-sonnet-5-5", lastIntent: "Reading totals", durationMs: 60_000,
    currentTool: "read", currentToolArgs: "src/totals.ts", recentTools: [{ tool: "grep", args: "roundTotal", endMs: 1 }] };
  try {
    expect(await f.request({ op: "tools" })).toMatchObject({ ok: true, tools: [], subagents: [] });
    const before = Date.now();
    await f.emit("tool_execution_start", { toolName: "task", toolCallId: "call-1", args: {} });
    await f.emit("tool_execution_update", { toolName: "task", toolCallId: "call-1", args: {}, partialResult: progress([explore,
      { id: "Plan-2", agent: "plan", status: "pending", task: "Complete assignment thoroughly:\n\nPlan it", assignment: "Plan it\nin full", durationMs: 0, recentTools: [] },
      { id: "Done-3", agent: "explore", status: "completed", task: "Old", durationMs: 0, recentTools: [] }]) });
    const listed = (await f.request({ op: "tools" })).subagents;
    expect(listed).toHaveLength(2);
    expect(listed[0]).toMatchObject({ id: "Explore-1", description: "Find the rounding", status: "running", kind: "explore",
      model: "anthropic/claude-sonnet-5-5", activity: "Reading totals", tools: [{ name: "read", detail: "src/totals.ts" }] });
    expect(listed[0].started_ms).toBeGreaterThanOrEqual(before - 60_000 - 1000);
    expect(listed[1]).toMatchObject({ id: "Plan-2", description: "Plan it", status: "pending", kind: "plan" });
    expect(readFileSync(f.stateFile, "utf8")).not.toContain("PRIVATE");
    // A blocking call that ends takes its sub-agents with it.
    await f.emit("tool_execution_end", { toolName: "task", toolCallId: "call-1", result: progress([{ ...explore, status: "completed" }]), isError: false });
    expect((await f.request({ op: "tools" })).subagents).toEqual([]);
    // An async call leaves its sub-agent working as a job: shown, without a stale call, until omp lists it no more.
    await f.emit("tool_execution_update", { toolName: "task", toolCallId: "call-2", args: {}, partialResult: progress([explore], { async: { state: "running", jobId: "job-1", type: "task" } }) });
    await f.emit("tool_execution_end", { toolName: "task", toolCallId: "call-2", result: progress([explore], { async: { state: "running", jobId: "job-1", type: "task" } }), isError: false });
    running = [{ id: "job-1", type: "task", status: "running", label: "Find the rounding", startTime: 5, agentId: "Explore-1" },
      { id: "job-2", type: "task", status: "running", label: "Review the diff\nmore", startTime: 7 },
      { id: "bash-1", type: "bash", status: "running", label: "dev server", startTime: 1 }];
    const jobs = (await f.request({ op: "tools" })).subagents;
    expect(jobs.map((row: { id: string }) => row.id)).toEqual(["job-2", "Explore-1"]);
    expect(jobs[1].tools).toBeUndefined();
    expect(jobs[1].activity).toBeUndefined();
    expect(jobs[0]).toEqual({ id: "job-2", description: "Review the diff", status: "running", started_ms: 7 });
    running = [];
    expect((await f.request({ op: "tools" })).subagents).toEqual([]);
  } finally { await f.close(); }
});

test("omp rejects malformed and oversized latest native plans without falling back or truncating", async () => {
  const f = await interactiveFixture();
  try {
    const old = nativeTodo([{ name: "Old", tasks: [{ content: "old", status: "pending" }] }]);
    for (const phases of [
      null,
      [{ name: "bad", tasks: [{ content: "bad", status: "invented" }] }],
      [{ name: "bad", tasks: [{ content: 1, status: "pending" }] }],
      [{ name: "large", tasks: Array.from({ length: 257 }, () => ({ content: "task", status: "pending" })) }],
      [{ name: "large", tasks: [{ content: "x".repeat(64 * 1024), status: "pending" }] }],
      Array.from({ length: 257 }, () => ({ name: "phase", tasks: [] })),
    ]) {
      f.setBranch([old, nativeTodo(phases)]);
      expect(await f.request({ op: "todos" })).toMatchObject({ ok: false, error: "unavailable", rejected: true });
    }
    const items = Array.from({ length: 256 }, () => ({ content: "task", status: "pending" }));
    f.setBranch([nativeTodo([{ name: "boundary", tasks: items }])]);
    expect((await f.request({ op: "todos" })).todos?.phases[0].items).toEqual(items.map(task => ({ text: task.content, status: task.status })));
    const overhead = Buffer.byteLength(JSON.stringify({ phases: [{ name: "", items: [{ text: "", status: "pending" }] }] }));
    f.setBranch([nativeTodo([{ name: "", tasks: [{ content: "x".repeat(64 * 1024 - overhead), status: "pending" }] }])]);
    expect((await f.request({ op: "todos" })).ok).toBe(true);
    f.setBranch([nativeTodo([{ name: "", tasks: [{ content: "x".repeat(64 * 1024 - overhead + 1), status: "pending" }] }])]);
    expect((await f.request({ op: "todos" })).ok).toBe(false);
  } finally { await f.close(); }
});

test("omp unavailable native branch API is unsupported and branch identity is revalidated after retrieval", async () => {
  const f = await interactiveFixture();
  try {
    const manager = f.ctx.sessionManager;
    const getBranch = manager.getBranch;
    Object.defineProperty(manager, "getBranch", { value: undefined, writable: true, configurable: true });
    expect(await f.request({ op: "todos" })).toMatchObject({ ok: true, supported: false, todos: null });
    manager.getBranch = () => {
      manager.getSessionId = () => "different-root";
      return [];
    };
    expect(await f.request({ op: "todos" })).toMatchObject({ ok: false, error: "stale_identity" });
    manager.getSessionId = () => f.address.session_id;
    manager.getBranch = getBranch;
  } finally { await f.close(); }
});

test("omp lists its extension, prompt, and skill commands read-only and bounded", async () => {
  const f = await interactiveFixture();
  try {
    expect(await f.request({ op: "commands" })).toMatchObject({ ok: true, supported: false, commands: null });
    let reads = 0;
    const api = f.api as typeof f.api & { getCommands?: () => unknown };
    api.getCommands = () => {
      reads++;
      return [
        { name: "deploy", description: "Ship\n  it", source: "extension" },
        { name: "review", description: "Review a change", source: "prompt", location: "project", path: "/private/review.md" },
        { name: "skill:writer", description: "d".repeat(500), source: "skill", path: "/private/SKILL.md" },
        { name: "deploy", description: "duplicate", source: "extension" },
        { name: "two words", description: "", source: "extension" },
        { name: "/slash", description: "", source: "prompt" },
        { name: "builtin", description: "", source: "builtin" },
        { name: "plain", source: "prompt" },
      ];
    };
    const reply = await f.request({ op: "commands" });
    expect(reply).toMatchObject({ ok: true, supported: true });
    expect(reply.commands!.map(command => command.name)).toEqual(["deploy", "review", "skill:writer", "plain"]);
    expect(reply.commands![0]).toEqual({ name: "deploy", description: "Ship it", source: "extension" });
    expect([...reply.commands![2].description].length).toBe(240);
    expect(reply.commands![3].description).toBe("");
    expect(JSON.stringify(reply)).not.toContain("/private");
    expect(reads).toBe(1);
    expect(f.messages).toEqual([]);
    api.getCommands = () => Array.from({ length: 600 }, (_, index) => ({ name: `c${index}`, description: "d".repeat(240), source: "prompt" }));
    const many = await f.request({ op: "commands" });
    expect(many.commands!.length).toBe(512);
    api.getCommands = () => { throw new Error("PRIVATE failure"); };
    const failed = await f.request({ op: "commands" });
    expect(failed).toMatchObject({ ok: false, error: "unavailable", rejected: true });
    expect(JSON.stringify(failed)).not.toContain("PRIVATE");
    api.getCommands = () => [];
    const previous = { ...f.address };
    await f.switchSession("replacement");
    expect(await f.request({ op: "commands" }, previous)).toMatchObject({ ok: false, error: "stale_identity" });
    expect(await f.request({ op: "commands" })).toMatchObject({ ok: true, supported: true, commands: [] });
    expect(await f.request({ op: "commands", text: "extra" } as Omit<Request, "v" | "identity">)).toMatchObject({ ok: false, error: "invalid_request" });
  } finally { await f.close(); }
});

test("omp points the root session's system prompt at the vendetta skill and its workflows once, never a task agent's", async () => {
  // A stand-in `vendetta workflow mine --json`, counting its reads.
  const bin = mkdtempSync(join(tmpdir(), "vendetta-omp-workflows-"));
  writeFileSync(join(bin, "vendetta"), `#!/bin/sh\necho "$*" >> ${join(bin, "reads")}\nprintf '%s\\n' '{"text":"# The owner\\u0027s workflows\\n## careful\\nReview first."}'\n`);
  chmodSync(join(bin, "vendetta"), 0o755);
  const path = process.env.PATH;
  process.env.PATH = `${bin}:${path}`;
  const f = await interactiveFixture();
  try {
    const base = ["Owned system prompt."];
    const result = await f.emit("before_agent_start", { prompt: "hi", systemPrompt: base });
    expect(result.systemPrompt.slice(0, 1)).toEqual(base);
    expect(result.systemPrompt).toHaveLength(3);
    expect(result.systemPrompt[1]).toContain("`vendetta` skill");
    expect(result.systemPrompt[2]).toBe("# The owner's workflows\n## careful\nReview first.");
    expect(await f.emit("before_agent_start", { prompt: "again", systemPrompt: result.systemPrompt })).toBeUndefined();
    const child = { ...f.ctx, sessionManager: { ...f.ctx.sessionManager, getSessionId: () => "child" } };
    expect(await f.emit("before_agent_start", { prompt: "task", systemPrompt: base }, child)).toBeUndefined();
    // Read once, then from memory.
    expect(readFileSync(join(bin, "reads"), "utf8")).toBe("workflow mine --json\n");
  } finally {
    process.env.PATH = path;
    await f.close();
  }
});

test("omp's workflow reader keeps the last text while a read fails", async () => {
  const bin = mkdtempSync(join(tmpdir(), "vendetta-omp-reader-"));
  const script = join(bin, "mine");
  writeFileSync(script, `#!/bin/sh\necho '{"text":"Rules."}'\n`);
  chmodSync(script, 0o755);
  const read = workflowReader([script], 0);
  expect(await read()).toBe("Rules.");
  writeFileSync(script, `#!/bin/sh\nexit 1\n`);
  expect(await read()).toBe("Rules.");
  writeFileSync(script, `#!/bin/sh\necho '{"text":""}'\n`);
  expect(await read()).toBe("");
});

test("omp interrupts only a running root turn with no question or approval, through the native abort", async () => {
  const f = await interactiveFixture();
  try {
    expect(await f.request({ op: "interrupt" })).toMatchObject({ ok: false, rejected: true, error: "idle" });
    f.setIdle(false);
    await f.emit("agent_start");
    await f.emit("tool_approval_requested", { toolCallId: "permission" });
    expect(await f.request({ op: "interrupt" })).toMatchObject({ ok: false, rejected: true, error: "busy" });
    await f.emit("tool_approval_resolved", { toolCallId: "permission" });
    const result = f.ask(choice);
    const inspected = await f.request({ op: "inspect" });
    expect(await f.request({ op: "interrupt" })).toMatchObject({ ok: false, rejected: true, error: "busy" });
    await f.request({ op: "answer", question_id: inspected.question!.id,
      answers: [{ id: "choice", selected_options: ["First"] }] });
    await result;
    expect(await f.request({ op: "interrupt" }, { ...f.address, session_id: "other" }))
      .toMatchObject({ ok: false, rejected: true, error: "stale_identity" });
    expect(f.aborts()).toBe(0);
    expect(await f.request({ op: "interrupt" })).toMatchObject({ ok: true, submitted: true });
    expect(f.aborts()).toBe(1);
    expect(f.messages).toEqual([]);
  } finally { await f.close(); }
});

test("omp's Send now interrupts only while a message waits in its queue, never the turn that took it", async () => {
  const f = await interactiveFixture();
  try {
    f.setIdle(false);
    await f.emit("agent_start");
    // The owner's message is queued while the turn runs: Send now stops it, so the message goes next.
    let queued = true;
    f.ctx.hasPendingMessages = () => queued;
    expect(await f.request({ op: "interrupt", held: true })).toMatchObject({ ok: true, submitted: true });
    expect(f.aborts()).toBe(1);
    // The turn took the message at its next step before the press arrived: it goes on with it.
    queued = false;
    expect(await f.request({ op: "interrupt", held: true })).toMatchObject({ ok: false, rejected: true, error: "taken" });
    expect(f.aborts()).toBe(1);
    // The owner's own interrupt still stops the turn whatever waits.
    expect(await f.request({ op: "interrupt" })).toMatchObject({ ok: true, submitted: true });
    expect(f.aborts()).toBe(2);
    expect(await f.request({ op: "interrupt", held: "yes" } as never)).toMatchObject({ ok: false, error: "invalid_request" });
  } finally { await f.close(); }
});

test("a final reply with broken vendetta links goes back once, and its turn ends once", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-links-"));
  const previous = { state: process.env.XDG_STATE_HOME, path: process.env.PATH, tmux: process.env.TMUX, pane: process.env.TMUX_PANE };
  process.env.XDG_STATE_HOME = dir;
  process.env.TMUX = `/tmp/test-socket,${process.pid},0`;
  process.env.TMUX_PANE = "%98";
  // A stand-in `vendetta agent check-links`: reads the reply, names one link broken.
  const bin = join(dir, "bin");
  require("node:fs").mkdirSync(bin);
  writeFileSync(join(bin, "vendetta"), `#!/bin/sh\ncat > ${join(dir, "checked")}\necho '{"unresolved":[{"link":"vendetta://conversation/00","reason":"no conversation Vendetta knows has it"}]}'\n`);
  chmodSync(join(bin, "vendetta"), 0o755);
  process.env.PATH = `${bin}:${previous.path}`;
  const handlers = new Map<string, Function>();
  const ctx = { hasUI: true, cwd: dir, isIdle: () => true, sessionManager: { getSessionId: () => "root", getSessionFile: () => join(dir, "root.jsonl") } };
  const emit = async (name: string, event = {}) => handlers.get(name)!(event, ctx);
  const state = () => JSON.parse(readFileSync(join(dir, "vendetta", `omp-${process.pid}.json`), "utf8"));
  try {
    extension({ on: (event: string, handler: Function) => handlers.set(event, handler) } as unknown as ExtensionAPI);
    await emit("session_start");
    await emit("agent_start");
    const reply = { role: "assistant", stopReason: "stop", content: [{ type: "text", text: "Done: [fix](vendetta://conversation/00)." }] };
    const blocked = await emit("session_stop", { stop_hook_active: false, last_assistant_message: reply, messages: [] });
    expect(blocked.decision).toBe("block");
    expect(blocked.reason).toStartWith("Vendetta: these links in your reply open nothing:\n- vendetta://conversation/00: no conversation");
    expect(readFileSync(join(dir, "checked"), "utf8")).toBe("Done: [fix](vendetta://conversation/00).");
    // omp ends the loop to continue it: still running, not completed.
    await emit("agent_end", { messages: [reply], willContinue: true });
    expect(state().state).toBe("running");
    expect(await emit("session_stop", { stop_hook_active: true, last_assistant_message: reply, messages: [] })).toBeUndefined();
    await emit("agent_end", { messages: [reply] });
    expect(state().activity).toBe("completed");
    // No link, nothing run.
    expect(await emit("session_stop", { stop_hook_active: false, last_assistant_message: { role: "assistant", content: "plain" }, messages: [] })).toBeUndefined();
  } finally {
    for (const [key, value] of [["XDG_STATE_HOME", previous.state], ["PATH", previous.path], ["TMUX", previous.tmux], ["TMUX_PANE", previous.pane]] as const) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
    await emit("session_shutdown").catch(() => {});
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a vendetta.toml the agent writes is checked, and only an error goes back with the result", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-toml-"));
  const previous = { state: process.env.XDG_STATE_HOME, path: process.env.PATH, tmux: process.env.TMUX, pane: process.env.TMUX_PANE };
  process.env.XDG_STATE_HOME = dir;
  process.env.TMUX = `/tmp/test-socket,${process.pid},0`;
  process.env.TMUX_PANE = "%97";
  // A stand-in `vendetta project check PATH`: logs the path, says the answer file holds.
  const bin = join(dir, "bin");
  require("node:fs").mkdirSync(bin);
  writeFileSync(join(bin, "vendetta"), `#!/bin/sh\necho "$3" >> ${join(dir, "checked")}\ncat ${join(dir, "answer")}\n`);
  chmodSync(join(bin, "vendetta"), 0o755);
  process.env.PATH = `${bin}:${previous.path}`;
  const handlers = new Map<string, Function>();
  const ctx = { hasUI: true, cwd: join(dir, "project"), isIdle: () => true, sessionManager: { getSessionId: () => "root", getSessionFile: () => join(dir, "root.jsonl") } };
  const emit = async (name: string, event = {}) => handlers.get(name)!(event, ctx);
  try {
    extension({ on: (event: string, handler: Function) => handlers.set(event, handler) } as unknown as ExtensionAPI);
    await emit("session_start");
    writeFileSync(join(dir, "answer"), JSON.stringify({ error: "agents.lead: unknown field `brif`" }));
    const content = [{ type: "text", text: "Wrote it." }];
    const told = await emit("tool_result", { toolName: "write", input: { path: "vendetta.toml" }, content, isError: false });
    expect(told.content[0]).toEqual(content[0]);
    expect(told.content[1].text).toStartWith(`Vendetta: ${join(dir, "project", "vendetta.toml")} does not check: agents.lead: unknown field \`brif\`\n`);
    // Another file, a failed write, or one that checks: nothing added.
    expect(await emit("tool_result", { toolName: "edit", input: { path: "README.md" }, content, isError: false })).toBeUndefined();
    expect(await emit("tool_result", { toolName: "write", input: { path: "vendetta.toml" }, content, isError: true })).toBeUndefined();
    writeFileSync(join(dir, "answer"), JSON.stringify({ error: null }));
    expect(await emit("tool_result", { toolName: "edit", input: { file_path: "/abs/vendetta.toml" }, content, isError: false })).toBeUndefined();
    expect(readFileSync(join(dir, "checked"), "utf8")).toBe(`${join(dir, "project", "vendetta.toml")}\n/abs/vendetta.toml\n`);
  } finally {
    for (const [key, value] of [["XDG_STATE_HOME", previous.state], ["PATH", previous.path], ["TMUX", previous.tmux], ["TMUX_PANE", previous.pane]] as const) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
    rmSync(dir, { recursive: true, force: true });
  }
});

test("this repository's omp extension refuses builds outside tests/slot and sends its own uncommitted edits back once", async () => {
  const { default: dev } = await import("../.omp/extensions/vendetta-dev");
  const { execFileSync } = await import("node:child_process");
  const { copyFileSync, mkdirSync } = await import("node:fs");
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-dev-"));
  const slice = process.env.VENDETTA_IN_SLICE;
  delete process.env.VENDETTA_IN_SLICE;
  const git = (...args: string[]) => execFileSync("git", ["-C", dir, "-c", "user.name=T", "-c", "user.email=t@example.invalid",
    "-c", "commit.gpgsign=false", ...args], { env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null" } });
  try {
    git("init", "-q", "-b", "main");
    mkdirSync(join(dir, "scripts/dev-hooks"), { recursive: true });
    copyFileSync(join(import.meta.dir, "../scripts/dev-hooks/check.py"), join(dir, "scripts/dev-hooks/check.py"));
    writeFileSync(join(dir, "mine.txt"), "mine\n");
    writeFileSync(join(dir, "theirs.txt"), "theirs\n");
    git("add", "-A"); git("commit", "-q", "-m", "start");
    const handlers = new Map<string, Function>();
    dev({ on: (event: string, handler: Function) => handlers.set(event, handler) } as unknown as ExtensionAPI);
    const ctx = { cwd: dir };
    const call = (event: object) => handlers.get("tool_call")!(event, ctx);
    const refused = await call({ toolName: "bash", input: { command: "cd web && cargo build" } });
    expect(refused.block).toBe(true);
    expect(refused.reason).toContain("tests/slot");
    expect(await call({ toolName: "bash", input: { command: "tests/slot cargo build" } })).toBeUndefined();
    // Quiet while nothing it edited is dirty, someone else's change aside.
    await call({ toolName: "write", input: { path: "mine.txt" } });
    writeFileSync(join(dir, "theirs.txt"), "theirs, changed\n");
    const stop = (active = false) => handlers.get("session_stop")!({ stop_hook_active: active }, ctx);
    expect(await stop()).toBeUndefined();
    writeFileSync(join(dir, "mine.txt"), "mine, changed\n");
    const sent = await stop();
    expect(sent.decision).toBe("block");
    expect(sent.reason).toStartWith("Vendetta: uncommitted changes you made: mine.txt.");
    expect(sent.reason).not.toContain("theirs.txt");
    expect(await stop(true)).toBeUndefined();
  } finally {
    if (slice !== undefined) process.env.VENDETTA_IN_SLICE = slice;
    rmSync(dir, { recursive: true, force: true });
  }
});

test("omp names its running async jobs as background work while they run", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-test-"));
  const previous = process.env.XDG_STATE_HOME;
  // This process's observer belongs to the earlier tests' extension: this one takes it over.
  const global = globalThis as Record<symbol, unknown>;
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const owner = global[ownerKey];
  delete global[ownerKey];
  process.env.XDG_STATE_HOME = dir;
  const handlers = new Map<string, Function>();
  const api = { on: (event: string, handler: Function) => handlers.set(event, handler) };
  let running: Array<{ id: string; type: string; status: string; label: string; startTime: number }> = [];
  mock.module("@oh-my-pi/pi-coding-agent/async", () => ({ AsyncJobManager: { instance: () => ({
    getJob: (id: string) => id === "bash-1" ? { process: { pids: () => [4242, 0, -1] } } : undefined }) } }));
  const ctx = { hasUI: false, cwd: dir, isIdle: () => true, getAsyncJobSnapshot: () => ({ running, recent: [], delivery: {} }),
    sessionManager: { getSessionId: () => "root", getSessionFile: () => join(dir, "root.jsonl") } };
  const file = join(dir, "vendetta", `omp-${process.pid}.json`);
  const state = () => JSON.parse(readFileSync(file, "utf8"));
  const emit = async (name: string, event = {}) => handlers.get(name)!(event, ctx);
  try {
    extension(api as unknown as Parameters<typeof extension>[0]);
    await emit("session_start");
    await emit("agent_start");
    running = [{ id: "task-1", type: "task", status: "running", label: "review", startTime: 1 },
      { id: "bash-1", type: "bash", status: "running", label: "dev server", startTime: 1 }];
    await emit("agent_end", { messages: [] });
    // The turn ended; the worker reads both jobs as keeping it working.
    expect(state().state).toBe("input");
    // omp makes a job's id of its command: neither the record nor the history holds it.
    const [task, bash] = state().background.map((job: { id: string }) => job.id);
    expect([task, bash].every(id => /^[0-9a-f]{32}$/.test(id)) && task !== bash).toBe(true);
    expect(state().background).toEqual([{ id: task, kind: "subagent" }, { id: bash, kind: "shell" }]);
    // A shell names the commands it runs, once omp's own list of jobs is found. That is no news of
    // the agent, so the record keeps its time, and the history names none.
    const ended = state().updated_ms;
    const until = async (met: () => boolean) => {
      const deadline = Date.now() + 5000;
      while (!met() && Date.now() < deadline) await delay(50);
    };
    await until(() => state().background[1].commands);
    expect(state().background).toEqual([{ id: task, kind: "subagent" }, { id: bash, kind: "shell", commands: [4242] }]);
    expect(state().updated_ms).toBe(ended);
    const history = join(dir, "vendetta", "history");
    const kept = readdirSync(history).map(name => readFileSync(join(history, name), "utf8")).join();
    expect(kept).toContain(bash);
    expect(kept).not.toMatch(/commands|bash-1|task-1/);
    // Waiting for its jobs is an ended turn too, and with none left it goes on.
    await emit("agent_start");
    await emit("agent_end", { messages: [], willContinue: true, awaitingAsyncWork: true });
    expect(state()).toMatchObject({ state: "input", activity: "completed" });
    await emit("agent_start");
    await emit("agent_end", { messages: [], willContinue: true });
    expect(state()).toMatchObject({ state: "running", activity: "working" });
    await emit("agent_end", { messages: [] });
    // A job that ends without waking the session is published all the same, at its turn's end.
    const turnEnded = state().updated_ms;
    running = [];
    await until(() => !state().background);
    expect(state().background).toBeUndefined();
    expect(state().updated_ms).toBe(turnEnded);
    await emit("agent_start");
    await emit("agent_end", { messages: [], willContinue: true, awaitingAsyncWork: true });
    expect(state()).toMatchObject({ state: "running", activity: "working" });
  } finally {
    await emit("session_shutdown").catch(() => {});
    global[ownerKey] = owner;
    if (previous === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});

test("omp's Anthropic model list on the shared login is the account's, through the socket", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-models-"));
  const socket = join(dir, "claude.sock");
  const heads: string[] = [];
  const server = createServer(connection => {
    let data = "";
    connection.on("data", chunk => {
      data += chunk;
      if (!data.includes("\r\n\r\n")) return;
      heads.push(data.split("\r\n\r\n")[0]);
      const body = JSON.stringify({ data: [{ id: "claude-new" }, { id: "claude-haiku-4-5" }] });
      connection.end(`HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: ${body.length}\r\nconnection: close\r\n\r\n${body}`);
    });
  });
  await new Promise<void>(resolve => server.listen(socket, resolve));
  try {
    const routed: string[] = [];
    const target = { fetch: ((input: string | URL | Request, init?: RequestInit & { unix?: string }) => {
      if (init?.unix) return globalThis.fetch(input, init);
      routed.push(String(input));
      return Promise.resolve(new Response("{}"));
    }) as typeof fetch };
    // omp's own Anthropic discovery and bundled catalog, as the extension finds them in omp.
    const asked: any[] = [];
    let listing = true;
    const catalog = async () => ({
      anthropicModelManagerOptions: (config: { apiKey: string; baseUrl: string; fetch: typeof fetch }) => ({
        async fetchDynamicModels() {
          asked.push(config);
          const models = await config.fetch(`${config.baseUrl}${claudeModelsPath}`, { headers: { authorization: `Bearer ${config.apiKey}` } });
          const refused = [
            (await config.fetch(`${config.baseUrl}/v1/messages`, { method: "POST", body: "{}" })).status,
            (await config.fetch(`${config.baseUrl}${claudeModelsPath}`, { method: "POST" })).status,
          ];
          await config.fetch("https://models.dev/api.json");
          if (!listing) return null;
          const { data } = await models.json() as { data: Array<{ id: string }> };
          return data.map(({ id }) => ({ id, name: id, baseUrl: config.baseUrl, refused }));
        },
      }),
      getBundledModels: (provider: string) => provider === "anthropic"
        ? [{ id: "claude-haiku-4-5", name: "bundled", baseUrl: "https://api.anthropic.com" }, { id: "claude-old", name: "old", baseUrl: "https://api.anthropic.com" }]
        : [],
    });
    const registered: Array<[string, any]> = [];
    sharedClaudeLogin({ registerProvider: (name: string, config: unknown) => registered.push([name, config]) } as never,
      { VENDETTA_ANTHROPIC_UNIX_SOCKET: socket }, target, (async () => undefined) as never, catalog as never);
    const [[name, config]] = registered;
    expect(name).toBe("anthropic");
    const models = await config.fetchDynamicModels(undefined);
    // omp's discovery runs with the placeholder at the proxy's origin; only
    // `GET /v1/models` reaches the socket, the public catalog goes as before.
    expect(asked[0].apiKey).toBe(claudePlaceholder);
    expect(asked[0].baseUrl).toBe(claudeOrigin);
    expect(heads).toHaveLength(1);
    expect(heads[0]).toStartWith(`GET ${claudeModelsPath} HTTP/1.1`);
    expect(routed).toEqual(["https://models.dev/api.json"]);
    // The listed models, then omp's bundled ones the account does not list, at the proxy's origin.
    expect(models.map((model: any) => [model.id, model.name, model.baseUrl])).toEqual([
      ["claude-new", "claude-new", claudeOrigin],
      ["claude-haiku-4-5", "claude-haiku-4-5", claudeOrigin],
      ["claude-old", "old", claudeOrigin],
    ]);
    expect(models[0].refused).toEqual([403, 403]);
    // A failed read throws, so omp keeps the models it has.
    listing = false;
    await expect(config.fetchDynamicModels(undefined)).rejects.toThrow();
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("omp takes the shared Claude login only through the socket the worker names", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-claude-"));
  const socket = join(dir, "claude.sock");
  const heads: string[] = [];
  const server = createServer(connection => {
    let data = "";
    connection.on("data", chunk => {
      data += chunk;
      if (!data.includes("\r\n\r\n")) return;
      heads.push(data.split("\r\n\r\n")[0]);
      connection.end("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
    });
  });
  await new Promise<void>(resolve => server.listen(socket, resolve));
  try {
    const registered: Array<[string, unknown]> = [];
    const pi = { registerProvider: (name: string, config: unknown) => registered.push([name, config]) };
    const passed: string[] = [];
    const target = { fetch: (async (input: string | URL | Request) => { passed.push(String(input)); return new Response("direct"); }) as typeof fetch };

    // Without the worker's word, omp keeps its own login and transport.
    sharedClaudeLogin(pi as never, {}, target);
    expect(registered).toEqual([]);
    await target.fetch(`${claudeOrigin}/v1/messages`);
    expect(passed).toEqual([`${claudeOrigin}/v1/messages`]);

    const routed: string[] = [];
    const wrapped = { fetch: ((input: string | URL | Request, init?: RequestInit & { unix?: string }) => {
      if (init?.unix) return globalThis.fetch(input, init);
      routed.push(String(input));
      return Promise.resolve(new Response("direct"));
    }) as typeof fetch };
    // omp's own Claude usage reader, as the extension finds it in omp.
    const asked: Array<{ params: any; fetched: Response[] }> = [];
    const builtin = async () => ({
      id: "anthropic",
      async fetchUsage(params: any, ctx: { fetch: typeof fetch }) {
        const fetched = [
          await ctx.fetch(`${params.baseUrl}${claudeUsagePath}`, { headers: { authorization: `Bearer ${params.credential.accessToken}` } }),
          await ctx.fetch(`${params.baseUrl}/api/oauth/profile`),
          await ctx.fetch(`https://api.anthropic.com${claudeUsagePath}`),
          await ctx.fetch(`${params.baseUrl}${claudeUsagePath}`, { method: "POST" }),
        ];
        asked.push({ params, fetched });
        return { provider: "anthropic", fetchedAt: 1, limits: [], metadata: { source: "own" } };
      },
      parseRateLimitHeaders: () => ({ provider: "anthropic", fetchedAt: 2, limits: [] }),
    });
    sharedClaudeLogin(pi as never, { VENDETTA_ANTHROPIC_UNIX_SOCKET: socket }, wrapped, builtin as never);
    sharedClaudeLogin(pi as never, { VENDETTA_ANTHROPIC_UNIX_SOCKET: socket }, wrapped, builtin as never);
    expect(registered.map(([name, config]) => [name, (config as { apiKey: string }).apiKey])).toEqual([["anthropic", claudePlaceholder], ["anthropic", claudePlaceholder]]);
    const response = await wrapped.fetch(`${claudeOrigin}/v1/messages?beta=true`, {
      method: "POST", headers: { authorization: `Bearer ${claudePlaceholder}` }, body: "{}",
    });
    expect(response.status).toBe(200);
    expect(heads).toHaveLength(1);
    expect(heads[0]).toStartWith("POST /v1/messages?beta=true HTTP/1.1");
    // Every other request goes as before, through one wrapper however often the factory runs.
    await wrapped.fetch("http://localhost:3000/");
    await wrapped.fetch("https://api.anthropic.com/v1/messages");
    expect(routed).toEqual(["http://localhost:3000/", "https://api.anthropic.com/v1/messages"]);

    // The usage meter reads the shared login: omp's own reader, given the
    // placeholder for whatever login omp holds, reaches the socket with
    // `GET /api/oauth/usage` alone; nothing else it asks leaves.
    const usage = (registered[0][1] as { usage: any }).usage;
    // omp asks `supports` of each stored login's request, then refreshes an
    // expiring one before fetching: the request it keeps holds the placeholder,
    // with nothing to refresh, the same for every stored account.
    const stored = { provider: "anthropic", credential: { type: "oauth", accessToken: "own", refreshToken: "own-refresh", expiresAt: 1, email: "own@example.com" } };
    expect(usage.supports(stored)).toBe(true);
    expect(stored).toEqual({ provider: "anthropic", baseUrl: claudeOrigin, credential: { type: "oauth", accessToken: claudePlaceholder } } as never);
    expect(usage.supports({ provider: "openai", credential: { type: "oauth", accessToken: "other" } })).toBe(false);
    const report = await usage.fetchUsage(
      { provider: "anthropic", credential: { type: "oauth", accessToken: "own", email: "own@example.com" } },
      { fetch: () => { throw new Error("omp's own fetch is never used"); } },
    );
    // One account, however many logins omp holds, so omp merges their reports.
    expect(report).toEqual({ provider: "anthropic", fetchedAt: 1, limits: [], metadata: { source: "own", accountId: claudeUsageAccount } });
    expect(asked[0].params.baseUrl).toBe(claudeOrigin);
    expect(asked[0].params.credential).toEqual({ type: "oauth", accessToken: claudePlaceholder });
    expect(asked[0].fetched.map(r => r.status)).toEqual([200, 403, 403, 403]);
    expect(heads).toHaveLength(2);
    expect(heads[1]).toStartWith(`GET ${claudeUsagePath} HTTP/1.1`);
    expect(heads[1]).not.toContain("own");
    expect(routed).toHaveLength(2);
    expect(usage.parseRateLimitHeaders({})).toEqual({ provider: "anthropic", fetchedAt: 2, limits: [] });
    // Without omp's reader the meter reports nothing rather than another login.
    const bare: Array<[string, any]> = [];
    sharedClaudeLogin({ registerProvider: (name: string, config: unknown) => bare.push([name, config]) } as never,
      { VENDETTA_ANTHROPIC_UNIX_SOCKET: socket }, wrapped, (async () => { throw new Error("absent"); }) as never);
    expect(await bare[0][1].usage.fetchUsage({ provider: "anthropic", credential: { type: "oauth", accessToken: "own" } }, { fetch })).toBeNull();
    expect(heads).toHaveLength(2);
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("omp's Codex models take the shared Codex login only through the socket the worker names", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-codex-"));
  const socket = join(dir, "codex.sock");
  const heads: string[] = [];
  const server = createServer(connection => {
    let data = "";
    connection.on("data", chunk => {
      data += chunk;
      if (!data.includes("\r\n\r\n")) return;
      heads.push(data.split("\r\n\r\n")[0]);
      const body = data.startsWith(`GET ${codexModelsPath}`) ? JSON.stringify({ models: [{ slug: "gpt-new" }] }) : "{}";
      connection.end(`HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: ${body.length}\r\nconnection: close\r\n\r\n${body}`);
    });
  });
  await new Promise<void>(resolve => server.listen(socket, resolve));
  try {
    const registered: Array<[string, any]> = [];
    const pi = { registerProvider: (name: string, config: unknown) => registered.push([name, config]) };
    // Without the worker's word, omp keeps its own Codex login.
    sharedCodexLogin(pi as never, {}, { fetch });
    expect(registered).toEqual([]);

    const routed: string[] = [];
    const target = { fetch: ((input: string | URL | Request, init?: RequestInit & { unix?: string }) => {
      if (init?.unix) return globalThis.fetch(input, init);
      routed.push(String(input));
      return Promise.resolve(new Response("direct"));
    }) as typeof fetch };
    // omp's own Codex usage reader and discovery, as the extension finds them in omp.
    const asked: any[] = [];
    const builtin = async () => ({
      id: "openai-codex",
      async fetchUsage(params: any, ctx: { fetch: typeof fetch }) {
        const statuses = [
          (await ctx.fetch(`https://chatgpt.com${codexUsagePath}`, { headers: { authorization: `Bearer ${params.credential.accessToken}` } })).status,
          (await ctx.fetch("https://chatgpt.com/backend-api/accounts/verified_access")).status,
          (await ctx.fetch(`https://chatgpt.com${codexUsagePath}`, { method: "POST" })).status,
        ];
        asked.push({ params, statuses });
        return { provider: "openai-codex", fetchedAt: 1, limits: [], metadata: {} };
      },
    });
    const catalog = async () => ({
      getBundledModels: (provider: string) => provider === "openai-codex"
        ? [{ id: "gpt-new", baseUrl: "https://chatgpt.com/backend-api" }, { id: "gpt-bundled", baseUrl: "https://chatgpt.com/backend-api" }]
        : [],
      openaiCodexModelManagerOptions: (config: any) => ({
        async fetchDynamicModels() {
          const [account] = await config.resolveAccounts();
          asked.push({ account, baseUrl: config.baseUrl });
          const response = await config.fetch(`${config.baseUrl}/codex/models?client_version=1`);
          const refused = (await config.fetch(`${config.baseUrl}/codex/responses`, { method: "POST", body: "{}" })).status;
          const { models } = await response.json() as { models: Array<{ slug: string }> };
          return models.map(({ slug }) => ({ id: slug, baseUrl: "https://chatgpt.com/backend-api", refused }));
        },
      }),
    });
    sharedCodexLogin(pi as never, { VENDETTA_CODEX_UNIX_SOCKET: socket }, target, builtin as never, catalog as never);
    const [[name, config]] = registered;
    expect(name).toBe("openai-codex");
    expect(config.baseUrl).toBe(codexBase);
    expect(config.apiKey).toBe(codexPlaceholder);
    // A model call at the proxy's origin reaches the socket, as does a bundled
    // model's at the canonical base; anything else goes as before.
    const reply = await target.fetch(`${codexBase}/codex/responses`, { method: "POST", body: "{}" });
    expect(reply.status).toBe(200);
    expect(heads[0]).toStartWith("POST /backend-api/codex/responses HTTP/1.1");
    const bundledCall = await target.fetch("https://chatgpt.com/backend-api/codex/responses?x=1", { method: "POST", body: "{}" });
    expect(bundledCall.status).toBe(200);
    expect(heads[1]).toStartWith("POST /backend-api/codex/responses?x=1 HTTP/1.1");
    heads.splice(1, 1);
    await target.fetch("https://chatgpt.com/backend-api/codexes");
    await target.fetch("https://chatgpt.com/backend-api/accounts");
    expect(routed).toEqual(["https://chatgpt.com/backend-api/codexes", "https://chatgpt.com/backend-api/accounts"]);

    // The models the shared login's account lists, and omp's bundled ones it
    // does not, at the proxy's origin.
    const models = await config.fetchDynamicModels();
    expect(asked[0]).toEqual({ account: { accessToken: codexPlaceholder }, baseUrl: codexBase });
    expect(models).toEqual([{ id: "gpt-new", baseUrl: codexBase, refused: 403 }, { id: "gpt-bundled", baseUrl: codexBase }]);
    expect(heads[1]).toStartWith(`GET ${codexModelsPath}?client_version=1 HTTP/1.1`);

    // The usage meter: omp's reader asks the canonical origin; only
    // `GET /backend-api/wham/usage` leaves, on the socket, with the placeholder.
    const stored = { provider: "openai-codex", credential: { type: "oauth", accessToken: "own", refreshToken: "own-refresh" } };
    expect(config.usage.supports(stored)).toBe(true);
    expect(stored).toEqual({ provider: "openai-codex", baseUrl: codexBase, credential: { type: "oauth", accessToken: codexPlaceholder } } as never);
    const report = await config.usage.fetchUsage({ provider: "openai-codex", credential: { type: "oauth", accessToken: "own" } }, { fetch });
    expect(report.metadata.accountId).toBe(codexUsageAccount);
    expect(asked[1].statuses).toEqual([200, 403, 403]);
    expect(heads).toHaveLength(3);
    expect(heads[2]).toStartWith(`GET ${codexUsagePath} HTTP/1.1`);
    expect(heads[2]).not.toContain("own");
    expect(routed).toHaveLength(2);
    expect(codexOrigin).toBe("http://codex.vendetta.invalid");
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("omp's Antigravity models take the shared Google login only through the socket the worker names", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-google-"));
  const socket = join(dir, "agy.sock");
  const heads: string[] = [];
  const bodies: string[] = [];
  const server = createServer(connection => {
    let data = "";
    connection.on("data", chunk => {
      data += chunk;
      const end = data.indexOf("\r\n\r\n");
      if (end < 0) return;
      const length = Number(/content-length: (\d+)/i.exec(data.slice(0, end))?.[1] ?? 0);
      if (data.length < end + 4 + length) return;
      heads.push(data.slice(0, end));
      bodies.push(data.slice(end + 4));
      const body = data.startsWith(`POST ${googleLoadPath}`) ? JSON.stringify({ cloudaicompanionProject: "proj-1" }) : "{}";
      connection.end(`HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: ${body.length}\r\nconnection: close\r\n\r\n${body}`);
    });
  });
  await new Promise<void>(resolve => server.listen(socket, resolve));
  try {
    const registered: Array<[string, any]> = [];
    const pi = { registerProvider: (name: string, config: unknown) => registered.push([name, config]) };
    // Without the worker's word, omp keeps its own Google login.
    await sharedGoogleLogin(pi as never, {}, { fetch });
    expect(registered).toEqual([]);

    const routed: string[] = [];
    const target = { fetch: ((input: string | URL | Request, init?: RequestInit & { unix?: string }) => {
      if (init?.unix) return globalThis.fetch(input, init);
      routed.push(String(input));
      return Promise.resolve(new Response("direct"));
    }) as typeof fetch };
    const asked: any[] = [];
    const builtin = async () => ({
      id: "google-antigravity",
      async fetchUsage(params: any, ctx: { fetch: typeof fetch }) {
        asked.push({ params, status: (await ctx.fetch(`${params.baseUrl}/v1internal:retrieveUserQuotaSummary`, { method: "POST", body: "{}" })).status });
        return { provider: "google-antigravity", fetchedAt: 1, limits: [], metadata: {} };
      },
    });
    const catalog = async () => ({
      getBundledModels: (provider: string) => provider === "google-antigravity"
        ? [{ id: "gemini-new", baseUrl: "https://daily-cloudcode-pa.googleapis.com" }, { id: "gemini-bundled", baseUrl: "https://daily-cloudcode-pa.googleapis.com" }]
        : [],
      googleAntigravityModelManagerOptions: (config: any) => ({
        async fetchDynamicModels() {
          asked.push({ token: config.oauthToken, endpoint: config.endpoint });
          await config.fetch(`${config.endpoint}/v1internal:fetchAvailableModels`, { method: "POST", body: "{}" });
          return [{ id: "gemini-new" }];
        },
      }),
    });
    await sharedGoogleLogin(pi as never, { VENDETTA_GOOGLE_UNIX_SOCKET: socket }, target, builtin as never, catalog as never);
    const [[name, config]] = registered;
    expect(name).toBe("google-antigravity");
    expect(config.baseUrl).toBe(googleOrigin);
    // The key omp parses: the placeholder and the project loadCodeAssist named.
    expect(config.apiKey).toBe(googleKey("proj-1"));
    expect(JSON.parse(config.apiKey)).toEqual({ token: googlePlaceholder, projectId: "proj-1" });
    expect(heads[0]).toStartWith(`POST ${googleLoadPath} HTTP/1.1`);
    expect(JSON.parse(bodies[0])).toEqual({ metadata: { ideType: "ANTIGRAVITY" } });
    // A model call at the proxy's origin reaches the socket, as does one at
    // the canonical endpoint; anything else goes as before.
    expect((await target.fetch(`${googleOrigin}/v1internal:streamGenerateContent?alt=sse`, { method: "POST", body: "{}" })).status).toBe(200);
    expect(heads[1]).toStartWith("POST /v1internal:streamGenerateContent?alt=sse HTTP/1.1");
    expect((await target.fetch("https://daily-cloudcode-pa.googleapis.com/v1internal:generateContent", { method: "POST", body: "{}" })).status).toBe(200);
    expect(heads[2]).toStartWith("POST /v1internal:generateContent HTTP/1.1");
    await target.fetch("https://cloudcode-pa.googleapis.com/v1internal:generateContent");
    expect(routed).toEqual(["https://cloudcode-pa.googleapis.com/v1internal:generateContent"]);

    // The account's models, and omp's bundled ones it does not list, at the proxy's origin.
    const models = await config.fetchDynamicModels();
    expect(asked[0]).toEqual({ token: googlePlaceholder, endpoint: googleOrigin });
    expect(models).toEqual([{ id: "gemini-new", baseUrl: googleOrigin }, { id: "gemini-bundled", baseUrl: googleOrigin }]);
    expect(heads[3]).toStartWith("POST /v1internal:fetchAvailableModels HTTP/1.1");

    // The usage meter reads the shared login with the placeholder, on the socket.
    const stored = { provider: "google-antigravity", credential: { type: "oauth", accessToken: "own", refreshToken: "r", projectId: "own-proj" } };
    expect(config.usage.supports(stored)).toBe(true);
    expect(stored.credential).toEqual({ type: "oauth", accessToken: googlePlaceholder, projectId: "own-proj" } as never);
    const report = await config.usage.fetchUsage({ provider: "google-antigravity", credential: { type: "oauth", accessToken: "own" } }, { fetch });
    expect(report.metadata.accountId).toBe(googleUsageAccount);
    expect(asked[1].params.credential.accessToken).toBe(googlePlaceholder);
    expect(asked[1].status).toBe(200);
    expect(heads[4]).toStartWith("POST /v1internal:retrieveUserQuotaSummary HTTP/1.1");
    expect(heads.join("\n")).not.toContain("own");
    expect(routed).toHaveLength(1);

    // A socket that answers nothing leaves the project empty, so model calls
    // get the proxy's refusal, and omp still starts.
    const none: Array<[string, any]> = [];
    await sharedGoogleLogin({ registerProvider: (n: string, c: unknown) => none.push([n, c]) } as never,
      { VENDETTA_GOOGLE_UNIX_SOCKET: join(dir, "missing.sock") }, { fetch }, builtin as never, catalog as never);
    expect(JSON.parse(none[0][1].apiKey)).toEqual({ token: googlePlaceholder, projectId: "" });
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

// A fake omp approval dialog: open until the owner answers in the terminal
// (`answer`) or its signal closes it, which omp reads as a denial.
function approvalDialog() {
  const open: Array<{ prompt: { full: string }; answer: (value: string) => void }> = [];
  const approve = (prompt: { full: string; compact: string }, options?: { signal?: AbortSignal }) =>
    new Promise<string>(resolve => {
      const entry = { prompt, answer: resolve };
      open.push(entry);
      options?.signal?.addEventListener("abort", () => resolve("deny"), { once: true });
    });
  return { ui: { approve }, open };
}

test("omp approvals: the owner answers the root's one open dialog from the apps", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const f = await interactiveFixture();
  const dialog = approvalDialog();
  const ctx = f.ctx as typeof f.ctx & { ui?: unknown };
  ctx.ui = dialog.ui;
  const ask = async (call: string, command: string, reason?: string) => {
    await f.emit("tool_call", { type: "tool_call", toolCallId: call, toolName: "bash", input: { command, timeout: 30 } });
    await f.emit("tool_approval_requested", { toolCallId: call, toolName: "bash", ...(reason ? { reason } : {}) });
    return (ctx.ui as typeof dialog.ui).approve({ full: `Allow tool: bash${reason ? `\nReason: ${reason}` : ""}\n${command}`, compact: "" });
  };
  const resolved = (call: string) => f.emit("tool_approval_resolved", { toolCallId: call, toolName: "bash" });
  try {
    // Allowed from the apps: omp's dialog closes as approved once.
    const first = ask("c1", "rm -rf build\nls", "outside the workspace");
    const open = (await f.request({ op: "inspect" })).approvals![0]!;
    const wrapped = (ctx.ui as { approve: Function }).approve;
    expect(open).toMatchObject({ tool: "bash", input: { command: "rm -rf build" },
      full: { command: "rm -rf build\nls" }, whole: true, reason: "outside the workspace" });
    expect(JSON.parse(readFileSync(f.stateFile, "utf8")).state).toBe("approval");
    expect(await f.request({ op: "approve", approval_id: "f".repeat(32), allow: true }))
      .toMatchObject({ ok: false, error: "stale_question", rejected: true });
    expect(await f.request({ op: "approve", approval_id: open.id, allow: true })).toMatchObject({ ok: true, submitted: true });
    expect(await first).toBe("once");
    expect(await f.request({ op: "approve", approval_id: open.id, allow: true }))
      .toMatchObject({ ok: false, error: "stale_question" });
    await resolved("c1");

    // Denied from the apps.
    const second = ask("c2", "git push --force");
    const denied = (await f.request({ op: "inspect" })).approvals![0]!;
    expect(denied.id).not.toBe(open.id);
    expect((await f.request({ op: "approve", approval_id: denied.id, allow: false })).ok).toBe(true);
    expect(await second).toBe("deny");
    await resolved("c2");

    // Answered in the terminal: the apps' approval goes with it.
    const third = ask("c3", "make deploy");
    expect((await f.request({ op: "inspect" })).approvals).toHaveLength(1);
    dialog.open.at(-1)!.answer("session");
    expect(await third).toBe("session");
    await resolved("c3");
    expect((await f.request({ op: "inspect" })).approvals).toBeUndefined();

    // Two open at once, or a prompt another session raised: the terminal's alone.
    await f.emit("tool_call", { type: "tool_call", toolCallId: "c4", toolName: "bash", input: { command: "one" } });
    await f.emit("tool_call", { type: "tool_call", toolCallId: "c5", toolName: "bash", input: { command: "two" } });
    await f.emit("tool_approval_requested", { toolCallId: "c4", toolName: "bash" });
    await f.emit("tool_approval_requested", { toolCallId: "c5", toolName: "bash" });
    const both = dialog.ui.approve({ full: "Allow tool: bash\none", compact: "" });
    expect((await f.request({ op: "inspect" })).approvals).toBeUndefined();
    dialog.open.at(-1)!.answer("deny");
    expect(await both).toBe("deny");
    await resolved("c4"); await resolved("c5");
    await f.emit("tool_approval_requested", { toolCallId: "c6", toolName: "bash" });
    const other = (ctx.ui as typeof dialog.ui).approve({ full: "Allow tool: write\n/tmp/x", compact: "" });
    expect((await f.request({ op: "inspect" })).approvals).toBeUndefined();
    dialog.open.at(-1)!.answer("once");
    expect(await other).toBe("once");
    await resolved("c6");
    // What the provider warns of is in omp's dialog alone: the request is not all here.
    await f.emit("tool_call", { type: "tool_call", toolCallId: "c7", toolName: "computer", input: { action: "click" } });
    await f.emit("tool_approval_requested", { toolCallId: "c7", toolName: "computer" });
    const warned = (ctx.ui as typeof dialog.ui).approve({ full: "Allow tool: computer\nProvider safety checks:\nmalicious", compact: "" });
    expect((await f.request({ op: "inspect" })).approvals![0]).toMatchObject({ full: { action: "click" }, whole: false });
    dialog.open.at(-1)!.answer("deny");
    expect(await warned).toBe("deny");
    await resolved("c7");
    // The UI is wrapped once however many approvals it shows.
    expect((ctx.ui as { approve: Function }).approve).toBe(wrapped);
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("omp approvals say every argument of a call, or that some of it is missing", () => {
  const said = (tool: string, input?: Record<string, unknown>) => {
    const approval = describeApproval("a".repeat(32), { tool, input });
    expect(boundedApproval(approval)).toBe(true);
    return { input: approval.input, full: approval.full, whole: approval.whole };
  };
  // Where and with what a command runs is said; how long it may take is not missed.
  expect(said("bash", { command: "ls\r\n-la\u001b", cwd: "/etc", env: { PATH: "/tmp" }, timeout: 5, async: true, pty: false }))
    .toEqual({ input: { command: "ls", cwd: "/etc" }, full: { command: "ls\n-la\\x1b", cwd: "/etc", env: '{"PATH":"/tmp"}', async: "true" }, whole: true });
  expect(said("edit", { path: "a.ts", old_text: "a\n", new_text: "" }))
    .toEqual({ input: { path: "a.ts", old_string: "a" }, full: { path: "a.ts", old_string: "a\n", new_string: "" }, whole: true });
  // Nothing known of the call, a name nobody can read, and a text too long.
  expect(said("bash")).toEqual({ input: {}, full: {}, whole: false });
  expect(said("call", { "a\nb": 1, to: "ana" })).toEqual({ input: { to: "ana" }, full: { to: "ana" }, whole: false });
  const long = said("write", { content: "é".repeat(16 * 1024), path: "/a" });
  expect(long.whole).toBe(false);
  expect(long.full.path).toBe("/a");
  expect(long.full.content).toMatch(/^é+…$/);
});

test("omp says which record each message became, by omp's own stamp and never by its words", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const f = await interactiveFixture();
  const entries: unknown[] = [];
  (f.ctx.sessionManager as unknown as { getEntries: () => unknown[] }).getEntries = () => entries;
  // As omp does: stamped as it is given, written once the turn takes it.
  const waiting: Array<{ role: string; timestamp: number; content: unknown }> = [];
  const store = () => {
    for (const message of waiting.splice(0)) {
      entries.push({ type: "message", id: `e${entries.length}`, timestamp: new Date().toISOString(), message });
    }
  };
  let late = false;
  f.api.sendUserMessage = content => {
    const message = { role: "user", timestamp: Date.now(), content };
    if (late) message.timestamp += 50;
    waiting.push(message);
  };
  const id = (digit: string) => digit.repeat(32);
  const rows = async () => (await f.request({ op: "inspect" }) as unknown as { rows: unknown }).rows;
  try {
    entries.push({ type: "message", id: "before", timestamp: new Date().toISOString(),
      message: { role: "user", timestamp: Date.now(), content: "same" } });
    expect(await f.request({ op: "inspect" })).toMatchObject({ takes_ids: true, rows: [] });
    // The same words three times at once, one of them typed in the terminal.
    for (const one of ["a", "b"]) expect((await f.request({ op: "text", text: "same", request: id(one) })).ok).toBe(true);
    // Typed once the clock is past the last one's millisecond.
    const last = Date.now();
    while (Date.now() <= last) await new Promise(setImmediate);
    waiting.push({ role: "user", timestamp: Date.now(), content: "same" });
    const image = { mime_type: "image/png", data: "iVBORw0KGgo=" };
    expect((await f.request({ op: "image", images: [image], text: "same", request: id("c") })).ok).toBe(true);
    // Not stored yet: nothing is said of them.
    expect(await rows()).toEqual([]);
    store();
    const named = [["a", "e1"], ["b", "e2"], ["c", "e4"]].map(([one, row]) => ({ id: id(one!), row, part: 0 }));
    expect(await rows()).toEqual(named);
    // Shortened or gone since, it is still what it was.
    entries.splice(0);
    expect(await rows()).toEqual(named);
    // One sent with no id is not told of, and one omp stamped only later is not guessed.
    expect((await f.request({ op: "text", text: "same" })).ok).toBe(true);
    late = true;
    expect((await f.request({ op: "text", text: "same", request: id("d") })).ok).toBe(true);
    store();
    expect(await rows()).toEqual(named);
    for (const request of ["short", "G".repeat(32), 7]) {
      expect(await f.request({ op: "text", text: "same", request } as unknown as Omit<Request, "v" | "identity">))
        .toMatchObject({ ok: false, error: "invalid_request" });
    }
    // Another conversation's messages are its own.
    await f.switchSession("next");
    expect(await rows()).toEqual([]);
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("omp says how its dialogs and plan reviews ended, where somebody answered", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const f = await interactiveFixture();
  const ctx = f.ctx as typeof f.ctx & { resolvePlanReview?: Function };
  ctx.resolvePlanReview = () => true;
  const inspect = async () => await f.request({ op: "inspect" }) as unknown as
    { question_call?: string; dialog_ends?: Array<{ call: string; tool: string; allowed: boolean; owner: boolean; at_ms: number }> };
  const ends = async () => ((await inspect()).dialog_ends ?? []).map(({ call, tool, allowed, owner }) => ({ call, tool, allowed, owner }));
  const options = [{ id: "execute", label: "Approve", disabled: false }, { id: "refine", label: "Refine", disabled: false }];
  const review = async (call: string, choice: string | undefined, toolName: string, input: unknown) => {
    await f.emit("tool_call", { toolCallId: call, toolName, input });
    await f.emit("tool_execution_end", { toolCallId: call, toolName });
    await f.emit("plan_review_requested", { reviewId: call, sessionId: "root", title: "", planFilePath: "/p.md", planContent: "Plan", options });
    const asking = (await inspect()).question_call;
    await f.emit("plan_review_resolved", { reviewId: call, sessionId: "root", choice, by: "local" });
    return asking;
  };
  try {
    expect((await inspect()).dialog_ends).toBeUndefined();
    for (const [call, approved, reason] of [["yes", true, undefined], ["no", false, "denied by user"], ["stopped", false, "Aborted"]] as const) {
      await f.emit("tool_approval_requested", { toolCallId: call, toolName: "bash" });
      await f.emit("tool_approval_resolved", { toolCallId: call, toolName: "bash", approved, reason });
    }
    const answered = [{ call: "yes", tool: "bash", allowed: true, owner: true }, { call: "no", tool: "bash", allowed: false, owner: true }];
    expect(await ends()).toEqual(answered);

    // A plan's card is of the call that proposed it.
    const device = { path: "xd://propose", content: "plan" };
    expect(await review("plan1", "execute", "write", device)).toMatch(/^k[0-9a-f]{12}$/);
    await review("plan2", "refine", "propose", { title: "plan" });
    for (const none of [undefined, "save"]) await review("plan3", none, "write", device);
    // Another call proposes nothing, and is not taken for it.
    expect(await review("other", "execute", "write", { path: "/p.md", content: "x" })).toBeUndefined();
    expect(await ends()).toEqual([...answered,
      { call: "plan1", tool: "Plan", allowed: true, owner: true }, { call: "plan2", tool: "Plan", allowed: false, owner: true }]);
    await f.switchSession("next");
    expect(await ends()).toEqual([]);
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("omp plan review: the owner picks its next step, or refines it, from the apps", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const f = await interactiveFixture();
  const picks: Array<[string, string, unknown]> = [];
  const ctx = f.ctx as typeof f.ctx & { resolvePlanReview?: Function };
  ctx.resolvePlanReview = (id: string, choice: string, input?: unknown) => {
    picks.push([id, choice, input]);
    return id === "review-1" || id === "review-2";
  };
  const options = [
    { id: "execute", label: "Approve and execute", disabled: false },
    { id: "keep", label: "Approve and keep context", disabled: true },
    { id: "refine", label: "Refine", disabled: false },
  ];
  const state = () => JSON.parse(readFileSync(f.stateFile, "utf8"));
  try {
    await f.emit("plan_review_requested", { reviewId: "review-1", sessionId: "root", title: "Ship it",
      planFilePath: "/p.md", planContent: "1. Build\n2. Test", options });
    expect(state()).toMatchObject({ state: "input", question_pending: true });
    const question = (await f.request({ op: "inspect" })).question!;
    expect(question.questions).toEqual([{ id: "plan", header: "Plan review", question: "Ship it\n\n1. Build\n2. Test",
      options: [{ label: "Approve and execute" }], custom: true }]);
    // A prompt waits for the review; a choice it does not offer is refused.
    expect((await f.request({ op: "text", text: "hello" })).error).toBe("busy");
    for (const answer of [{ id: "plan", selected_options: ["Approve and keep context"] }, { id: "plan", selected_options: ["Refine"] }]) {
      expect((await f.request({ op: "answer", question_id: question.id, answers: [answer] })).error).toBe("invalid_answer");
    }
    expect((await f.request({ op: "answer", question_id: question.id,
      answers: [{ id: "plan", selected_options: ["Approve and execute"] }] })).ok).toBe(true);
    expect(picks.at(-1)).toEqual(["review-1", "execute", undefined]);
    expect((await f.request({ op: "inspect" })).question).toBeNull();
    expect(state().question_pending).toBe(false);

    // The owner's own words refine the plan.
    await f.emit("plan_review_requested", { reviewId: "review-2", sessionId: "root", title: "", planFilePath: "/p.md",
      planContent: "Plan", options });
    const refine = (await f.request({ op: "inspect" })).question!;
    expect((await f.request({ op: "answer", question_id: refine.id,
      answers: [{ id: "plan", selected_options: [], custom_input: "Add a rollback step" }] })).ok).toBe(true);
    expect(picks.at(-1)).toEqual(["review-2", "refine", { feedback: "Add a rollback step" }]);

    // Closed in the terminal: the question goes; one omp no longer holds is stale.
    await f.emit("plan_review_requested", { reviewId: "review-3", sessionId: "root", title: "", planFilePath: "/p.md",
      planContent: "Plan", options });
    const stale = (await f.request({ op: "inspect" })).question!;
    expect((await f.request({ op: "answer", question_id: stale.id,
      answers: [{ id: "plan", selected_options: ["Approve and execute"] }] })).error).toBe("stale_question");
    await f.emit("plan_review_resolved", { reviewId: "review-3", sessionId: "root", choice: "execute", by: "local" });
    expect((await f.request({ op: "inspect" })).question).toBeNull();
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("omp: a turn that ends on its login refused reads auth_failed until the next starts", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const f = await interactiveFixture();
  const state = () => JSON.parse(readFileSync(f.stateFile, "utf8"));
  const end = (errorMessage: string) => f.emit("agent_end", { messages: [{ role: "assistant", stopReason: "error", errorMessage }] });
  try {
    await f.emit("agent_start");
    await end('401 {"type":"error","error":{"type":"authentication_error","message":"OAuth token has expired"}}');
    expect(state()).toMatchObject({ state: "input", activity: "error", auth_failed: { login_renewed: false } });
    expect(state().detail).toContain("/login");
    await f.emit("agent_start");
    expect(state().auth_failed).toBeUndefined();
    await end("You have hit your usage limit");
    expect(state()).toMatchObject({ state: "limited" });
    expect(state().auth_failed).toBeUndefined();
    await f.emit("agent_start");
    await end("500 internal server error");
    expect(state().auth_failed).toBeUndefined();
    expect(state().detail).toBe("Agent error · needs attention");
    await f.emit("agent_start");
    await end('Google API error (402): Your prepayment credits are depleted. {"error":{"status":"RESOURCE_EXHAUSTED"}}');
    expect(state()).toMatchObject({ state: "input", activity: "error",
      detail: "Agent error · the model's account is out of credit" });
    expect(state().auth_failed).toBeUndefined();
    for (const other of ["prompt is too long: 402,113 tokens > 200,000 maximum", "prompt is too long: 202,402 tokens",
      "prompt is too long: 402K tokens", "500 error request_id: req_f402ab", "500 error 1b9d6bcd-a402-4b2d-9b5d-ab8dfbbd4bed"]) {
      await f.emit("agent_start");
      await end(other);
      expect(state().detail).toBe("Agent error · needs attention");
    }
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("omp changes model and effort natively, mid-turn too", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const f = await interactiveFixture();
  const set: unknown[] = [];
  const api = f.api as Record<string, unknown>;
  api.setModel = async (model: { id: string }) => { set.push(["model", model.id]); return model.id !== "keyless"; };
  api.setThinkingLevel = (level: string) => { set.push(["effort", level]); };
  (f.ctx as Record<string, unknown>).models = { resolve: (spec: string) => spec === "missing" ? undefined : { id: spec.split("/").at(-1) } };
  try {
    expect((await f.request({ op: "inspect" })) as Record<string, unknown>).toMatchObject({ choice_supported: true });
    f.setIdle(false);
    await f.emit("agent_start");
    expect((await f.request({ op: "choice", model: "anthropic/claude-x", effort: "high" } as never)).ok).toBe(true);
    expect(set).toEqual([["model", "claude-x"], ["effort", "high"]]);
    expect((await f.request({ op: "choice", effort: "loud" } as never)).error).toBe("invalid_request");
    expect((await f.request({ op: "choice", model: "missing" } as never)).error).toBe("invalid_request");
    expect((await f.request({ op: "choice", model: "keyless" } as never)).error).toBe("unavailable");
    expect((await f.request({ op: "choice" } as never)).error).toBe("invalid_request");
    expect((await f.request({ op: "choice", model: "--flag" } as never)).error).toBe("invalid_request");
    expect(set).toHaveLength(3);
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("omp names its new session from --vendetta-name once", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const flags = new Map<string, unknown>();
  let name: string | undefined;
  const named: string[] = [];
  const f = await interactiveFixture({
    registerFlag: (flag: string, options: { type: string }) => { flags.set(flag, options.type); },
    getFlag: (flag: string) => flag === "vendetta-name" ? "Fix the login" : undefined,
    getSessionName: () => name,
    setSessionName: async (value: string) => { name = value; named.push(value); },
  });
  try {
    expect(flags.get("vendetta-name")).toBe("string");
    expect(named).toEqual(["Fix the login"]);
    await f.switchSession("other");
    await f.emit("session_start");
    expect(named).toEqual(["Fix the login"]);
    expect([launchName("ok"), launchName(" padded"), launchName("two\nlines"), launchName(""), launchName("x".repeat(81))])
      .toEqual([true, false, false, false, false]);
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("omp's models are kept by the login and source they run on", async () => {
  expect(["anthropic", "openai-codex", "google-antigravity", "google-gemini-cli", "openai", "ollama"].map(loginOf))
    .toEqual(["claude", "codex", "google", "google", "native", "native"]);
  const routed = { VENDETTA_ANTHROPIC_UNIX_SOCKET: "/s/claude.sock", VENDETTA_GOOGLE_UNIX_SOCKET: "/s/agy.sock" };
  expect(["anthropic", "openai-codex", "google-antigravity", "google-gemini-cli", "openai"].map(provider => sourceOf(provider, routed)))
    .toEqual(["coordinator", "own", "coordinator", "own", "own"]);
  const listed = [
    { provider: "anthropic", id: "sonnet", name: "Sonnet" },
    { provider: "anthropic", id: "opus", name: "Opus" },
    { provider: "openai-codex", id: "gpt", name: "GPT" },
    { provider: "google-gemini-cli", id: "gemini", name: "Gemini" },
    { provider: "openai", id: "api", name: "API" },
  ];
  const session = modelsByLogin(listed, { anthropic: "opus", "openai-codex": "gpt" }, routed);
  expect(session).toEqual({
    claude: { coordinator: { default: "anthropic/opus", models: [{ id: "anthropic/sonnet", name: "Sonnet" }, { id: "anthropic/opus", name: "Opus" }] } },
    codex: { own: { default: "openai-codex/gpt", models: [{ id: "openai-codex/gpt", name: "GPT" }] } },
    google: { coordinator: { models: [] }, own: { models: [{ id: "google-gemini-cli/gemini", name: "Gemini" }] } },
    native: { own: { models: [{ id: "openai/api", name: "API" }] } },
  });
  // Another session's lists stay beside this one's; this one's replace its own.
  const kept = { claude: { own: { models: [{ id: "anthropic/haiku", name: "Haiku" }] }, coordinator: { models: [] } }, stray: {}, codex: "x" };
  const merged = mergeModels(kept, session);
  expect(merged.claude).toEqual({ own: { models: [{ id: "anthropic/haiku", name: "Haiku" }] }, coordinator: session.claude!.coordinator });
  expect(Object.keys(merged).sort()).toEqual(["claude", "codex", "google", "native"]);
  expect(mergeModels([{ id: "old/list", name: "Old" }], {})).toEqual({});
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-bylogin-"));
  try {
    await writeModels(dir, listed, {}, async () => ({ anthropic: "opus" }));
    const written = JSON.parse(readFileSync(join(dir, "omp-models.json"), "utf8"));
    expect(written.claude.own.default).toBe("anthropic/opus");
    await writeModels(dir, [{ provider: "anthropic", id: "x", name: "X" }], routed, async () => { throw new Error("no catalog"); });
    const again = JSON.parse(readFileSync(join(dir, "omp-models.json"), "utf8"));
    expect(again.claude.own.default).toBe("anthropic/opus");
    expect(again.claude.coordinator).toEqual({ models: [{ id: "anthropic/x", name: "X" }] });
    // Asked for at a time, each list this session has says it; a later session's list keeps it.
    const read = () => JSON.parse(readFileSync(join(dir, "omp-models.json"), "utf8"));
    const none = async () => ({});
    await writeModels(dir, [], routed, none, 5);
    expect(read().claude).toEqual({ own: again.claude.own, coordinator: { as_of_ms: 5, models: [] } });
    expect(read().native.own).toEqual({ as_of_ms: 5, models: [] });
    await writeModels(dir, listed, routed, none);
    expect(read().claude.coordinator).toMatchObject({ as_of_ms: 5, models: [{ id: "anthropic/sonnet" }, { id: "anthropic/opus" }] });
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("omp's models say how much they hold where omp knows", () => {
  expect(offeredModels([
    { provider: "anthropic", id: "opus", name: "Opus", contextWindow: 200_000 },
    { provider: "anthropic", id: "odd", name: "Odd", contextWindow: Infinity },
    { provider: "anthropic", id: "none", name: "None", contextWindow: 0 },
  ])).toEqual([{ id: "anthropic/opus", name: "Opus", window: 200_000 }, { id: "anthropic/odd", name: "Odd" }, { id: "anthropic/none", name: "None" }]);
});

test("omp offers its session's models to Vendetta's picker", async () => {
  expect(offeredModels([
    { provider: "anthropic", id: "claude-x", name: "Claude X" },
    { provider: "anthropic", id: "claude-x", name: "Again" },
    { provider: "openai", id: "gpt y", name: "Spaced" },
    { provider: "-p", id: "x" },
    { provider: "google", id: "gemini", name: "" },
    { id: "orphan" },
  ])).toEqual([{ id: "anthropic/claude-x", name: "Claude X" }, { id: "google/gemini", name: "google/gemini" }]);
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const f = await interactiveFixture();
  try {
    await f.emit("session_shutdown");
    let id = "cached";
    let settle = () => {};
    const ctx = f.ctx as Record<string, any>;
    ctx.models = { list: () => [{ provider: "openai", id, name: "Fixture" }] };
    ctx.modelRegistry.awaitInitialBackgroundRefresh = () => new Promise<void>(resolve => { settle = resolve; });
    await f.emit("session_start");
    const path = join(f.dir, "vendetta", "omp-models.json");
    const native = () => JSON.parse(readFileSync(path, "utf8")).native;
    // omp starts on the list it kept, and asks for a newer one behind that.
    await delay(20); // sleep-ok: nothing is written until omp's own list is renewed
    expect(existsSync(path)).toBe(false);
    id = "renewed";
    settle();
    for (let i = 0; i < 200 && !existsSync(path); i++) await delay(10);
    expect(native()).toEqual({ own: { models: [{ id: "openai/renewed", name: "Fixture" }] } });
    // A process that has run for days does not put its old list back.
    id = "days-old";
    ctx.modelRegistry.awaitInitialBackgroundRefresh = async () => {};
    await f.switchSession("later");
    await delay(20); // sleep-ok: nothing more is written
    expect(native().own.models[0].id).toBe("openai/renewed");
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("omp asked for its models by Vendetta writes them with no session, and only then", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-renews-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = dir;
  const handlers = new Map<string, Function>();
  const api = { on: (event: string, handler: Function) => handlers.set(event, handler) };
  const ctx = { cwd: dir, sessionManager: { getSessionId: () => "memory" }, models: { list: () => [{ provider: "openai", id: "new", name: "New" }] } };
  const path = join(dir, "vendetta", "omp-models.json");
  try {
    extension(api as unknown as Parameters<typeof extension>[0]);
    await handlers.get("session_shutdown")!({}, ctx);
    expect(existsSync(path)).toBe(false);
    process.env.VENDETTA_OMP_RENEWS_MODELS = "1";
    const before = Date.now();
    await handlers.get("session_shutdown")!({}, ctx);
    const { own } = JSON.parse(readFileSync(path, "utf8")).native;
    expect(own.models).toEqual([{ id: "openai/new", name: "New" }]);
    expect(own.as_of_ms).toBeGreaterThanOrEqual(before);
  } finally {
    delete process.env.VENDETTA_OMP_RENEWS_MODELS;
    if (previous === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a renewal no provider surely answered leaves the list its time", async () => {
  const listed = [{ provider: "anthropic" }, { provider: "anthropic" }, { provider: "openai" }, { provider: "local" }];
  // As omp leaves them once it has written what it got: `idle` is a provider nothing is kept of.
  const fresh = { status: "cached", stale: false, models: ["x"] }, stale = { ...fresh, stale: true };
  const idle = { status: "idle", stale: false, models: [] };
  const reached = (states: Record<string, unknown>) => providersReached(listed, {
    getProviderDiscoveryState: (provider: string) => states[provider] });
  expect(reached({ anthropic: stale, openai: { ...stale, status: "unavailable" }, local: idle })).toBe(false);
  // One that never answers, such as a server that is off, does not hold the rest up.
  expect(reached({ anthropic: fresh, openai: stale })).toBe(true);
  // Nothing to ask, or an omp that does not say.
  expect(reached({ local: idle })).toBe(true);
  expect(providersReached(listed, {})).toBe(true);
  expect(providersReached([], undefined)).toBe(true);

  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-offline-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = dir;
  process.env.VENDETTA_OMP_RENEWS_MODELS = "1";
  const handlers = new Map<string, Function>();
  const api = { on: (event: string, handler: Function) => handlers.set(event, handler) };
  let state = fresh, id = "one";
  const ctx = { cwd: dir, sessionManager: { getSessionId: () => "memory" }, modelRegistry: { getProviderDiscoveryState: () => state },
    models: { list: () => [{ provider: "openai", id, name: "Model" }] } };
  const own = () => JSON.parse(readFileSync(join(dir, "vendetta", "omp-models.json"), "utf8")).native.own;
  try {
    extension(api as unknown as Parameters<typeof extension>[0]);
    state = stale;
    await handlers.get("session_shutdown")!({}, ctx);
    expect(own()).toEqual({ models: [{ id: "openai/one", name: "Model" }] });
    state = fresh;
    await handlers.get("session_shutdown")!({}, ctx);
    const { as_of_ms } = own();
    expect(as_of_ms).toBeGreaterThan(0);
    // omp's own Claude login reads so when only its shared catalog is out of reach.
    state = stale;
    id = "two";
    await delay(2); // sleep-ok: a time of its own, were it to get one
    await handlers.get("session_shutdown")!({}, ctx);
    expect(own()).toEqual({ as_of_ms, models: [{ id: "openai/two", name: "Model" }] });
  } finally {
    delete process.env.VENDETTA_OMP_RENEWS_MODELS;
    if (previous === undefined) delete process.env.XDG_STATE_HOME; else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});

test("omp says a deploy replaced its extension only when nothing is typed", async () => {
  const dir = mkdtempSync(join(tmpdir(), "vendetta-omp-replaced-"));
  try {
    const file = join(dir, "vendetta.ts");
    writeFileSync(file, "loaded");
    const loaded = sourceDigest(file);
    expect(integrationReplaced(file, loaded, "")).toBe(false);
    writeFileSync(file, "deployed");
    expect(integrationReplaced(file, loaded, "")).toBe(true);
    expect(integrationReplaced(file, loaded, "half typed")).toBe(false);
    expect(integrationReplaced(file, loaded, undefined)).toBe(false);
    expect(integrationReplaced(file, "", "")).toBe(false);
    rmSync(file);
    expect(integrationReplaced(file, loaded, "")).toBe(false);
  } finally { rmSync(dir, { recursive: true, force: true }); }
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const f = await interactiveFixture();
  try {
    expect((await f.request({ op: "inspect" })) as Record<string, unknown>).not.toHaveProperty("replaced");
  } finally { await f.close(); global[ownerKey] = owner; }
});

const replied = (provider: string, model: string, stopReason = "stop") =>
  ({ type: "message", message: { role: "assistant", provider, model, stopReason, content: [] } });
const picked = (model: string, role?: string) => ({ type: "model_change", model, ...(role ? { role } : {}) });
const claudeChat = [picked("anthropic/claude-a"), replied("anthropic", "claude-a")];
const gemini = { provider: "google", id: "gemini-b" };

test("omp: a resumed session's model on another provider is a move only when nobody picked it", () => {
  const move = { from: "anthropic/claude-a", to: "google/gemini-b" };
  expect(modelMoved(claudeChat, gemini)).toEqual(move);
  // omp's own retry fallback is nobody's pick; `/switch` and a cycled role are the owner's.
  expect(modelMoved([...claudeChat, picked("google/gemini-b", "fallback")], gemini)).toEqual(move);
  for (const role of ["temporary", "smol", "slow"])
    expect(modelMoved([...claudeChat, picked("google/gemini-b", role)], gemini)).toBeUndefined();
  // Switched to a model whose login is then lost: back on the default is a move.
  const claude = { provider: "anthropic", id: "claude-a" };
  const switched = [...claudeChat, picked("google/gemini-b", "temporary"), replied("google", "gemini-b")];
  expect(modelMoved(switched, claude)).toEqual({ from: "google/gemini-b", to: "anthropic/claude-a" });
  expect(modelMoved(switched, gemini)).toBeUndefined();
  // After a retry fallback omp resumes on the default, as the owner left it.
  expect(modelMoved([...switched, picked("xai/grok-c", "fallback"), replied("xai", "grok-c")], claude)).toBeUndefined();
  expect(modelMoved(claudeChat, { provider: "anthropic", id: "claude-z" })).toBeUndefined();
  expect(modelMoved([...claudeChat, picked("google/gemini-b")], gemini)).toBeUndefined();
  expect(modelMoved([...claudeChat, picked("google/gemini-c", "default")], gemini)).toBeUndefined();
  // Told already: a turn, even a failed one, ran there since. Back on the pick: no move.
  const since = [...claudeChat, replied("google", "gemini-b", "error")];
  expect(modelMoved(since, gemini)).toBeUndefined();
  expect(modelMoved(since, { provider: "anthropic", id: "claude-a" })).toBeUndefined();
  expect(modelMoved([picked("anthropic/claude-a")], gemini)).toBeUndefined();
  expect(modelMoved(claudeChat, undefined)).toBeUndefined();
  expect(modelMoved([null, 3, {}], gemini)).toBeUndefined();

  expect(loginExpired('oauth refresh failed: OAuthError: 400 {"error": "invalid_grant"}')).toBe(true);
  expect(loginExpired("deleted by user")).toBe(false);
  expect(loginExpired("deduplicated duplicate credential")).toBe(false);
  expect(loginExpired(undefined)).toBe(false);
  expect(modelFlag(["omp", "--resume", "id", "--model", "google/gemini-b"])).toBe(true);
  expect(modelFlag(["omp", "--model=google/gemini-b"])).toBe(true);
  expect(modelFlag(["omp", "--resume", "id"])).toBe(false);
});

test("omp: a session resumed on another provider says so before its first turn, once", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  let live: unknown;
  const causes = [{ cause: "deleted by user", disabledAtMs: 1 }, { cause: "oauth refresh failed: PRIVATE invalid_grant", disabledAtMs: 2 }];
  const f = await interactiveFixture({}, { branch: claudeChat, model: gemini,
    authStorage: { credentials: { get: () => live, listDisabled: async () => causes } } });
  const state = () => JSON.parse(readFileSync(f.stateFile, "utf8"));
  const settled = () => delay(20);
  try {
    await settled();
    const first = state().model_moved;
    expect(first).toEqual({ from: "anthropic/claude-a", to: "google/gemini-b", login_expired: true, at_ms: expect.any(Number) });
    expect(readFileSync(f.stateFile, "utf8")).not.toContain("PRIVATE");
    // Turns keep the same move: the worker tells one once.
    for (let turn = 0; turn < 2; turn++) {
      await f.emit("before_agent_start", { systemPrompt: [] });
      await f.emit("agent_start");
      await f.emit("agent_end", { messages: [] });
      await settled();
      expect(state().model_moved).toEqual(first);
    }
    // Another session, whose model omp sets only after the switch: nothing yet,
    // then what its first prompt runs on.
    await f.switchSession("other");
    await settled();
    expect(state().model_moved).toBeUndefined();
    f.ctx.model = { provider: "anthropic", id: "claude-a" };
    await f.emit("before_agent_start", { systemPrompt: [] });
    await settled();
    expect(state().model_moved).toBeUndefined();
    // Switched to and moved, a login still there: it says nothing of a login.
    live = {};
    await f.switchSession("third");
    f.ctx.model = gemini;
    await f.emit("before_agent_start", { systemPrompt: [] });
    await settled();
    expect(state().model_moved).toMatchObject({ to: "google/gemini-b", login_expired: false });
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("a model or effort changed between turns is told as omp writes it to its session file", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  let effort = "high";
  const f = await interactiveFixture({ getThinkingLevel: () => effort });
  const file = join(f.dir, "root.jsonl");
  const told = () => JSON.parse(readFileSync(f.stateFile, "utf8")).choice_ms as number | undefined;
  const until = async (holds: () => boolean) => {
    for (let retry = 0; retry < 400 && !holds(); retry++) await delay(5);
    expect(holds()).toBe(true);
  };
  try {
    // The file comes with the first turn.
    writeFileSync(file, "{}\n");
    await f.emit("before_agent_start", { systemPrompt: [] });
    await f.emit("agent_start");
    await f.emit("agent_end", { messages: [] });
    expect(told()).toBeUndefined();
    const ended = JSON.parse(readFileSync(f.stateFile, "utf8")).updated_ms;
    f.ctx.model = { provider: "fixture", id: "another-model" };
    appendFileSync(file, "{}\n");
    await until(() => told() !== undefined);
    const model = told()!;
    effort = "low";
    appendFileSync(file, "{}\n");
    await until(() => told()! > model);
    // Anything else it writes changes nothing.
    const last = told();
    appendFileSync(file, "{}\n");
    await delay(100); // sleep-ok: nothing may be told of it
    expect(told()).toBe(last);
    // Nor is any of it news of the turn.
    expect(JSON.parse(readFileSync(f.stateFile, "utf8")).updated_ms).toBe(ended);
  } finally { await f.close(); global[ownerKey] = owner; }
});

test("a compaction omp starts by itself is told from its start to its end, and is no news of the turn", async () => {
  const ownerKey = Symbol.for("vendetta.omp.observer");
  const global = globalThis as Record<symbol, unknown>;
  const owner = global[ownerKey];
  delete global[ownerKey];
  const f = await interactiveFixture();
  const state = () => JSON.parse(readFileSync(f.stateFile, "utf8"));
  try {
    await f.emit("agent_start");
    await f.emit("agent_end", { messages: [] });
    const ended = state();
    await f.emit("auto_compaction_start", { reason: "threshold", action: "context-full" });
    expect(state().compacting_ms).toBeNumber();
    expect(state().state).toBe(ended.state);
    expect(state().updated_ms).toBe(ended.updated_ms);
    await f.emit("auto_compaction_end", { aborted: true, willRetry: false });
    expect(state().compacting_ms).toBeUndefined();
    expect(state().updated_ms).toBe(ended.updated_ms);
    // Its session file has it: the context there is read again, and the turn's end stays the last news.
    const before = state().choice_ms ?? 0;
    await f.emit("session_compact", { fromExtension: false });
    expect(state().choice_ms).toBeGreaterThan(before);
    expect(state().updated_ms).toBe(ended.updated_ms);
    // An end omp never tells is over with the next turn.
    await f.emit("auto_compaction_start");
    expect(state().compacting_ms).toBeNumber();
    await f.emit("agent_start");
    expect(state().compacting_ms).toBeUndefined();
    await f.emit("agent_end", { messages: [] });
    // Another session's is not this one's.
    await f.emit("auto_compaction_start");
    await f.switchSession("other");
    expect(state().compacting_ms).toBeUndefined();
  } finally { await f.close(); global[ownerKey] = owner; }
});
