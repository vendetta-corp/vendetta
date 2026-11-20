import { beforeEach, describe, expect, it } from "vitest";
import { setKnownHarnesses } from "./harnesses";
import { startable } from "./models";
import { type ProjectFile, agentLine, agentSetup, canTrust, changedRefusal, declaredTree, fileNeedsOwner, placeDeclared, fileStateLine, filesOf, parseProjectFiles, pendingLine, reasonText, scheduleLine, scheduleTarget, scheduleWhen } from "./projectFiles";
import { parseStatus, targetProviders } from "./schedules";

const harness = (id: string, name: string) => ({ id, name, capabilities: ["launch", "transcripts"], efforts: [], launchable: true, running: true });

beforeEach(() => setKnownHarnesses([harness("claude", "Claude"), harness("codex", "Codex"), harness("omp", "OMP")]));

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
    expect(agentLine(lead, api.agents)).toBe("Agent Lead: claude · opus · high · manages a team");
    expect(agentLine(qa, api.agents)).toBe("Agent QA: claude · manages a team · in Lead's team");
    expect(agentLine(docs, api.agents)).toBe("Agent docs: omp · in Lead's team");
    expect(api.schedules.map(scheduleLine)).toEqual([
      "Schedule nightly: cron 0 3 * * * (Europe/Athens) · prompts lead",
      "Schedule deps: once at 2026-12-01T09:00:00+02:00 · same agent each run · codex · in /home/demo/api/backend",
      "Schedule sweep: run by hand or webhook · new agent each run · omp",
    ]);
    expect(pendingLine(api.pending[0], api.agents)).toBe("Agent docs: omp · in Lead's team");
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
    expect(reasonText("crash_loop")).toBe("kept exiting");
    expect(reasonText("start_uncertain: the pane never showed")).toBe("start_uncertain: the pane never showed");
    expect(reasonText("start_uncertain")).toBe("start uncertain");
    expect(reasonText(undefined)).toBeUndefined();
    expect(changedRefusal("changed: /home/demo/api's vendetta.toml changed since it was shown; look at it again")).toBe(true);
    expect(changedRefusal("That folder is not trusted")).toBe(false);
  });

  it("starts a declared agent while it is paused, idle-stopped, or failed", () => {
    expect(startable({ folder: "/a", id: "x", idle_stopped: false, paused: false, failed: "crash_loop" })).toBe(true);
    expect(startable({ folder: "/a", id: "x", idle_stopped: false, paused: true })).toBe(true);
    expect(startable({ folder: "/a", id: "x", idle_stopped: false, paused: false })).toBe(false);
    expect(startable({ folder: "/a", id: "x", idle_stopped: true, paused: false })).toBe(true);
    expect(startable(undefined)).toBe(false);
  });

  it("marks a schedule from a project file", () => {
    const record = (source?: unknown) => ({ schedule: { id: "s", cron: "0 3 * * *", cwd: "/a", tmux_session: "api", prompt: "p", enabled: true, ...(source ? { source } : {}) } });
    expect(parseStatus({ schedules: [record({ kind: "file", folder: "/a", id: "nightly", agent: "lead" })] }).schedules[0]?.file).toEqual({ folder: "/a", id: "nightly", agent: "lead" });
    expect(parseStatus({ schedules: [record()] }).schedules[0]?.file).toBeUndefined();
    expect(parseStatus({ schedules: [record({ kind: "hub", folder: "/a", id: "x" })] }).schedules[0]?.file).toBeUndefined();
  });
});

describe("a file schedule in words", () => {
  it("says common crons in words, with the zone and the raw cron", () => {
    expect(scheduleWhen({ id: "a", cron: "30 10 * * *", timezone: "Europe/Athens", provider: "claude" })).toBe("Daily at 10:30, Europe/Athens (30 10 * * *)");
  });

  it("leaves what it cannot say as the raw cron, and says a cron without a zone is UTC", () => {
    expect(scheduleWhen({ id: "a", cron: "0 9 * * 1", provider: "codex" })).toBe("Mondays at 09:00, UTC (no timezone given) (0 9 * * 1)");
  });

  it("says a one-time and an on-demand schedule", () => {
    expect(scheduleWhen({ id: "a", at: "2026-12-01T09:00:00+02:00", provider: "codex" })).toBe("Once at 2026-12-01T09:00:00+02:00");
    expect(scheduleWhen({ id: "a", provider: "codex" })).toBe("On demand: run now and webhooks only");
  });

  it("says what each run starts", () => {
    expect(scheduleTarget({ id: "a", agent: "lead", provider: "claude" })).toBe("Prompts declared agent lead, while it runs");
    expect(scheduleTarget({ id: "a", provider: "codex", reuse: true })).toBe("Codex, the same conversation each run");
    expect(scheduleTarget({ id: "a", provider: "omp" })).toBe("A new OMP agent each run");
    expect(scheduleTarget({ id: "a", provider: "zeta" })).toBe("A new zeta agent each run");
  });
});

describe("a file's section", () => {
  const file = (over: Partial<ProjectFile>): ProjectFile => ({ folder: "/p", project: "p", hash: "h", state: "trusted", trusted: true, agents: [], schedules: [], pending: [], ...over });

  it("waits on the owner while untrusted, broken, or holding something to approve", () => {
    expect(fileNeedsOwner(file({}))).toBe(false);
    expect(fileNeedsOwner(file({ state: "missing" }))).toBe(false);
    expect(fileNeedsOwner(file({ state: "untrusted", trusted: false }))).toBe(true);
    expect(fileNeedsOwner(file({ state: "invalid", error: "bad" }))).toBe(true);
    expect(fileNeedsOwner(file({ pending: [{ kind: "agent", id: "a" }] }))).toBe(true);
  });


  it("states the file with what awaits approval", () => {
    expect(fileStateLine(file({ pending: [{ kind: "agent", id: "a" }, { kind: "schedule", id: "b" }] }))).toBe("Trusted · 2 awaiting approval");
    expect(fileStateLine(file({ state: "untrusted", trusted: false, error: "bad" }))).toBe("Untrusted, invalid");
    expect(fileStateLine(file({ state: "missing" }))).toBe("Missing");
  });

  it("sums up a declared agent's setup", () => {
    expect(agentSetup({ id: "a", state: "running", provider: "claude", model: "opus", effort: "medium" })).toBe("claude · opus · medium");
    expect(agentSetup({ id: "a", state: "running", provider: "codex" })).toBe("codex");
  });
});

describe("declared agents among the project's agents, as iOS places them", () => {
  const agent = (id: string, more: Partial<ProjectFile["agents"][number]> = {}) => ({ id, provider: "claude", state: "paused", ...more }) as ProjectFile["agents"][number];
  const file = (agents: ProjectFile["agents"]): ProjectFile => ({ project: "shop", folder: "/p/shop", state: "trusted", trusted: true, hash: "h", agents, schedules: [], pending: [] }) as unknown as ProjectFile;
  const row = (id: string, depth = 0, declared?: string) => ({ topic: { id, ...(declared ? { declared: { folder: "/p/shop", id: declared } } : {}) }, depth });
  const shape = (placed: ReturnType<typeof placeDeclared>) => placed.map((p) => (p.kind === "chat" ? `${p.row.topic.id}@${p.row.depth}` : `+${p.agent.id}@${p.depth}`));

  it("adds those no chat shows, beneath their manager's chat after its team, or at the end", () => {
    const rows = [row("t-lead", 0, "lead"), row("t-a", 1), row("t-other", 0)];
    const f = file([agent("lead", { manages: true }), agent("helper", { manager: "lead" }), agent("sub", { manager: "helper" }), agent("loner")]);
    expect(shape(placeDeclared(rows, [f]))).toEqual(["t-lead@0", "t-a@1", "+helper@1", "+sub@2", "t-other@0", "+loner@0"]);
  });
  it("counts a chat history names by its conversation as showing it, and leaves superseded agents out", () => {
    const rows = [row("t-x", 0)];
    const f = file([agent("x", { conversation_key: "ck-x" }), agent("old", { state: "superseded" })]);
    expect(shape(placeDeclared(rows, [f], new Map([["ck-x", "t-x"]])))).toEqual(["t-x@0"]);
    // A chat among the project's exited ones shows its agent too.
    expect(shape(placeDeclared([], [file([agent("y")])], new Map(), [{ id: "t-y", declared: { folder: "/p/shop", id: "y" } }]))).toEqual([]);
  });
});

describe("schedule targets", () => {
  it("offer the harnesses each target can run", () => {
    setKnownHarnesses([
      { id: "alpha", name: "Alpha", capabilities: ["launch", "transcripts"], efforts: [], launchable: true, running: true },
      { id: "beta", name: "Beta", capabilities: ["launch"], efforts: [], launchable: true, running: true },
      { id: "gamma", name: "Gamma", capabilities: ["transcripts"], efforts: [], launchable: false, running: true },
    ]);
    expect(targetProviders("new")).toEqual(["alpha", "beta"]);
    expect(targetProviders("reuse")).toEqual(["alpha"]);
    expect(targetProviders("resume")).toEqual(["alpha", "beta", "gamma"]);
  });
});
