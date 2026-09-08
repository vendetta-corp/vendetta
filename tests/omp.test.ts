import { test, expect } from "bun:test";
import { mkdtempSync, readFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import extension from "../integrations/omp";

test("omp tracks questions, concurrent approvals, retries, root identity, and shutdown", async () => {
  const dir = mkdtempSync(join(tmpdir(), "muxscope-omp-test-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = dir;
  const handlers = new Map<string, Function>();
  const api = { on: (event: string, handler: Function) => handlers.set(event, handler) };
  const ctx = { hasUI: true, isIdle: () => true, sessionManager: { getSessionId: () => "root" } };
  const file = join(dir, "muxscope", `omp-${process.pid}.json`);
  const state = () => JSON.parse(readFileSync(file, "utf8"));
  const emit = async (name: string, event = {}, context = ctx) => handlers.get(name)!(event, context);
  try {
    extension(api as any);
    await emit("session_start"); expect(state().state).toBe("idle");
    expect(state().provider).toBe("omp"); expect(state().process_start).toMatch(/^\d+$/);
    await emit("agent_start"); expect(state().state).toBe("running");
    await emit("tool_execution_start", { toolName: "ask", toolCallId: "question" });
    expect(state().state).toBe("input");
    await emit("tool_execution_end", { toolName: "bash", toolCallId: "other" });
    expect(state().state).toBe("input");
    await emit("tool_approval_requested", { toolCallId: "permission1" });
    await emit("tool_approval_requested", { toolCallId: "permission2" });
    await emit("tool_approval_resolved", { toolCallId: "permission1" });
    expect(state().state).toBe("approval");
    await emit("tool_approval_resolved", { toolCallId: "permission2" });
    expect(state().state).toBe("input");
    await emit("tool_execution_end", { toolName: "ask", toolCallId: "question" });
    expect(state().state).toBe("running");
    const child = { ...ctx, hasUI: false, sessionManager: { getSessionId: () => "child" } };
    await emit("session_start", {}, child);
    await emit("agent_end", { messages: [] }, child);
    expect(state().session_id).toBe("root"); expect(state().state).toBe("running");
    await emit("agent_end", { messages: [] }); expect(state().state).toBe("input");
    await emit("auto_retry_start"); expect(state().state).toBe("running");
    await emit("session_shutdown"); expect(existsSync(file)).toBe(false);
  } finally {
    if (previous === undefined) delete process.env.XDG_STATE_HOME;
    else process.env.XDG_STATE_HOME = previous;
    rmSync(dir, { recursive: true, force: true });
  }
});
