import { describe, expect, it } from "vitest";
import { parseDeclared, startable } from "./models";
import { agentLine, canTrust, changedRefusal, declaredTree, filesOf, parseProjectFiles, pendingLine, reasonText, scheduleLine } from "./projectFiles";
import { parseSchedule } from "./schedules";

describe("project files", () => {
  const files = parseProjectFiles([
    {
      folder: "/home/demo/api",
      project: "api",
      hash: "h1",
      state: "trusted",
      agents: [
        { id: "lead", name: "Lead", state: "running", conversation_key: "claude:1", provider: "claude", model: "opus", effort: "high", manages: true },
        { id: "docs", state: "awaiting_approval", manager: "lead", provider: "omp" },
        { id: "tests", name: "Tests", state: "failed", reason: "crash_loop", manager: "qa", provider: "codex" },
        { id: "qa", name: "QA", state: "paused", manager: "lead", provider: "claude", manages: true },
        { id: "solo", state: "waiting", provider: "codex" },
      ],
      schedules: [
        { id: "nightly", cron: "0 3 * * *", timezone: "Europe/Athens", agent: "lead", provider: "claude" },
        { id: "deps", at: "2026-12-01T09:00:00+02:00", provider: "codex", reuse: true, cwd: "/home/demo/api/backend" },
        { id: "sweep", provider: "omp" },
      ],
      pending: [{ kind: "agent", id: "docs", agent: { id: "docs", state: "awaiting_approval", manager: "lead", provider: "omp" } }],
    },
    { folder: "/home/demo/shop", project: "shop", state: "invalid", error: "agents.lead: unknown key `nme`" },
  ]);

  it("reads each file with the lists the wire leaves out when empty", () => {
    const [api, shop] = files;
    expect(api.hash).toBe("h1");
    expect(api.schedules.map((s) => s.id)).toEqual(["nightly", "deps", "sweep"]);
    expect(shop).toMatchObject({ project: "shop", state: "invalid", error: "agents.lead: unknown key `nme`", agents: [], schedules: [], pending: [], hash: "" });
    expect(filesOf(files, "api")).toHaveLength(1);
    expect(filesOf(undefined, "api")).toEqual([]);
  });

  it("says exactly what trusting or approving starts", () => {
    const [api] = files;
    const [lead, docs, , qa] = api.agents;
    expect(agentLine(lead, api.agents)).toBe("Agent Lead (lead): Claude Code, opus, high effort, manages a team");
    expect(agentLine(qa, api.agents)).toBe("Agent QA (qa): Claude Code, manages a team, in Lead’s team");
    expect(agentLine(docs, api.agents)).toBe("Agent docs: omp, in Lead’s team");
    expect(api.schedules.map(scheduleLine)).toEqual([
      "Schedule nightly: cron 0 3 * * * (Europe/Athens), prompts lead",
      "Schedule deps: once at 2026-12-01T09:00:00+02:00, the same Codex agent each run in /home/demo/api/backend",
      "Schedule sweep: on demand, a new omp agent each run",
    ]);
    expect(pendingLine(api.pending[0], api.agents)).toBe("Agent docs: omp, in Lead’s team");
    expect(pendingLine({ kind: "schedule", id: "deps", schedule: api.schedules[1] })).toBe(scheduleLine(api.schedules[1]));
  });

  it("nests declared agents beneath their declared managers at any depth, and never loses one in a loop", () => {
    const rows = declaredTree(files[0].agents);
    expect(rows.map((r) => `${r.depth}${r.agent.id}`)).toEqual(["0lead", "1docs", "1qa", "2tests", "0solo"]);
    const loop = declaredTree([
      { id: "a", state: "running", manager: "b", provider: "claude" },
      { id: "b", state: "running", manager: "a", provider: "claude" },
      { id: "c", state: "running", manager: "gone", provider: "claude" },
    ]);
    expect(loop.map((r) => `${r.depth}${r.agent.id}`)).toEqual(["0a", "0b", "0c"]);
  });

  it("offers Trust only for an untrusted folder whose file checks", () => {
    const trustable = parseProjectFiles([
      { folder: "/a", project: "a", state: "untrusted", trusted: false },
      { folder: "/b", project: "b", state: "untrusted", trusted: false, error: "bad" },
      { folder: "/c", project: "c", state: "invalid", trusted: true, error: "bad" },
      { folder: "/d", project: "d", state: "missing", trusted: true },
    ]).map(canTrust);
    expect(trustable).toEqual([true, false, false, false]);
  });

  it("says why an agent failed, and knows a changed file's refusal", () => {
    expect(reasonText("crash_loop")).toBe("kept exiting soon after starting");
    expect(reasonText("start_uncertain: the pane never showed")).toBe("its start is uncertain: the pane never showed");
    expect(reasonText("start_uncertain")).toBe("its start is uncertain");
    expect(reasonText(undefined)).toBeUndefined();
    expect(changedRefusal("changed: /home/demo/api's muxscope.toml changed since it was shown; look at it again")).toBe(true);
    expect(changedRefusal("That folder is not trusted")).toBe(false);
  });

  it("reads a chat's declared, startable while paused or failed", () => {
    expect(parseDeclared({ folder: "/a", id: "lead", paused: true })).toEqual({ folder: "/a", id: "lead", paused: true });
    expect(parseDeclared({ folder: "/a" })).toBeUndefined();
    expect(startable(parseDeclared({ folder: "/a", id: "x", paused: false, failed: "crash_loop" }))).toBe(true);
    expect(startable(parseDeclared({ folder: "/a", id: "x", paused: false }))).toBe(false);
    expect(startable(undefined)).toBe(false);
  });

  it("marks a schedule from a project file", () => {
    const record = (source?: unknown) => ({ schedule: { id: "s", cron: "0 3 * * *", cwd: "/a", tmux_session: "api", prompt: "p", enabled: true, ...(source ? { source } : {}) } });
    expect(parseSchedule(record({ kind: "file", folder: "/a", id: "nightly", agent: "lead" }))?.file).toEqual({ folder: "/a", id: "nightly", agent: "lead" });
    expect(parseSchedule(record())?.file).toBeUndefined();
    expect(parseSchedule(record({ kind: "hub", folder: "/a", id: "x" }))?.file).toBeUndefined();
  });
});
