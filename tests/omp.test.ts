import { test, expect } from "bun:test";
import { mkdtempSync, readFileSync, rmSync, existsSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import extension from "../integrations/omp";

test.each([true, false])("omp tracks root lifecycle without child interference (hasUI=%s)", async (hasUI) => {
  const dir = mkdtempSync(join(tmpdir(), "muxscope-omp-test-"));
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
  const file = join(dir, "muxscope", `omp-${process.pid}.json`);
  const state = () => JSON.parse(readFileSync(file, "utf8"));
  const history = () => {
    const historyDir = join(dir, "muxscope", "history");
    return JSON.parse(readFileSync(join(historyDir, readdirSync(historyDir).find(name => name.endsWith(".json"))!), "utf8"));
  };
  const emit = async (name: string, event = {}, context = ctx) => handlers.get(name)!(event, context);
  try {
    // The observer only uses event registration from the extension API.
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
    const switched = { ...ctx, sessionManager: { ...ctx.sessionManager, getSessionId: () => "switched" } };
    await emit("session_switch", {}, switched);
    await emit("agent_end", { messages: [] });
    expect(state().session_id).toBe("switched"); expect(state().state).toBe("idle");
    await emit("agent_start", {}, switched); expect(state().state).toBe("running");
    await emit("session_switch");
    await emit("session_shutdown"); expect(existsSync(file)).toBe(false);
    expect(history().map((entry: { activity: string }) => entry.activity)).toEqual([
      "started", "working", "input", "approval", "input", "working", "input", "working",
      "completed", "working", "error", "working", "error", "started", "working", "started", "stopped",
    ]);
    const boot = readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim();
    expect(history().every((entry: { server: string; process_start: string; pane: string; tmux_session: string }) => entry.server === `/tmp/test-socket,${process.pid},${entry.process_start},${boot}` && entry.pane === "%99" && entry.tmux_session === "$0")).toBe(true);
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
