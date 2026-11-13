import { describe, expect, it } from "vitest";
import { parseDeclared, startable } from "./models";
import { type ProjectFile, agentLine, agentSetup, canTrust, changedRefusal, cronInWords, declaredTree, fileFolded, placeDeclared, fileStateLine, filesOf, parseProjectFiles, pendingLine, reasonText, scheduleLine, scheduleTarget, scheduleWhen } from "./projectFiles";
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

describe("a file schedule in words", () => {
  it("says common crons in words, with the zone and the raw cron", () => {
    expect(scheduleWhen({ id: "a", cron: "30 10 * * *", timezone: "Europe/Athens", provider: "claude" })).toBe("Daily at 10:30, Europe/Athens (30 10 * * *)");
    expect(cronInWords("0 9 * * 1")).toBe("Mondays at 09:00");
    expect(cronInWords("0 9 * * 1-5")).toBe("Weekdays at 09:00");
    expect(cronInWords("0 9 * * 0,6")).toBe("Weekends at 09:00");
    expect(cronInWords("0 9 * * 1,4")).toBe("Mondays and Thursdays at 09:00");
    expect(cronInWords("15 8 * * 7")).toBe("Sundays at 08:15");
    expect(cronInWords("*/15 * * * *")).toBe("Every 15 minutes");
    expect(cronInWords("5 * * * *")).toBe("Hourly at :05");
    expect(cronInWords("0 */6 * * *")).toBe("Every 6 hours at :00");
    expect(cronInWords("0 3 1 * *")).toBe("Monthly on the 1st at 03:00");
    expect(cronInWords("0 3 22 * *")).toBe("Monthly on the 22nd at 03:00");
    expect(cronInWords("0 3 11 * *")).toBe("Monthly on the 11th at 03:00");
    expect(cronInWords("0 12 25 12 *")).toBe("Yearly on December 25 at 12:00");
  });

  it("leaves what it cannot say as the raw cron, and says a cron without a zone is UTC", () => {
    expect(cronInWords("0 9-17 * * *")).toBe("On cron");
    expect(cronInWords("0 9 * *")).toBe("On cron");
    expect(scheduleWhen({ id: "a", cron: "0 9 * * 1", provider: "codex" })).toBe("Mondays at 09:00, UTC (no timezone given) (0 9 * * 1)");
  });

  it("says a one-time and an on-demand schedule", () => {
    expect(scheduleWhen({ id: "a", at: "2026-12-01T09:00:00+02:00", provider: "codex" })).toBe("Once at 2026-12-01T09:00:00+02:00");
    expect(scheduleWhen({ id: "a", provider: "codex" })).toBe("On demand: run now and webhooks only");
  });

  it("says what each run starts", () => {
    expect(scheduleTarget({ id: "a", agent: "lead", provider: "claude" })).toBe("Prompts declared agent lead, while it runs");
    expect(scheduleTarget({ id: "a", provider: "codex", reuse: true })).toBe("Codex, the same conversation each run");
    expect(scheduleTarget({ id: "a", provider: "omp" })).toBe("A new omp agent each run");
  });
});

describe("a file's section", () => {
  const file = (over: Partial<ProjectFile>): ProjectFile => ({ folder: "/p", project: "p", hash: "h", state: "trusted", trusted: true, agents: [], schedules: [], pending: [], ...over });

  it("is open while the file waits on the owner, folded otherwise, and the owner's choice wins", () => {
    expect(fileFolded(file({}), {})).toBe(true);
    expect(fileFolded(file({ state: "missing" }), {})).toBe(true);
    expect(fileFolded(file({ state: "untrusted", trusted: false }), {})).toBe(false);
    expect(fileFolded(file({ state: "invalid", error: "bad" }), {})).toBe(false);
    expect(fileFolded(file({ pending: [{ kind: "agent", id: "a" }] }), {})).toBe(false);
    expect(fileFolded(file({ state: "untrusted", trusted: false }), { "/p": true })).toBe(true);
    expect(fileFolded(file({}), { "/p": false })).toBe(false);
    expect(fileFolded(file({}), { "/other": false })).toBe(true);
  });

  it("states the file with what awaits approval", () => {
    expect(fileStateLine(file({ pending: [{ kind: "agent", id: "a" }, { kind: "schedule", id: "b" }] }))).toBe("Trusted · 2 awaiting approval");
    expect(fileStateLine(file({ state: "untrusted", trusted: false, error: "bad" }))).toBe("Untrusted, invalid");
    expect(fileStateLine(file({ state: "missing" }))).toBe("Missing");
  });

  it("sums up a declared agent's setup", () => {
    expect(agentSetup({ id: "a", state: "running", provider: "claude", model: "opus", effort: "medium" })).toBe("Claude Code · opus · medium effort");
    expect(agentSetup({ id: "a", state: "running", provider: "codex" })).toBe("Codex");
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
