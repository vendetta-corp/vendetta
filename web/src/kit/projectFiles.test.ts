import { beforeEach, describe, expect, it } from "vitest";
import declaredFixture from "../../../fixtures/kit/declared.json";
import { setKnownHarnesses } from "./harnesses";
import { startable } from "./models";
import { type ProjectFile, agentSetup, canTrust, changedRefusal, fileKey, fileStateLine, fileView, fileWhere, filesOf, parseProjectFiles, pendingLine, placeDeclared, placeholderId, reasonText, scheduleTarget, scheduleWhen, searchPlaced } from "./projectFiles";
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
      workflows: ["review-rules"],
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
    expect(fileView(api)?.trust_summary).toEqual([
      "Agent Lead: claude · opus · high · manages a team",
      "Agent docs: omp · in Lead's team",
      "Agent Tests: codex · in QA's team",
      "Agent QA: claude · manages a team · in Lead's team",
      "Agent solo: codex",
      "Schedule nightly: cron 0 3 * * * (Europe/Athens) · prompts lead",
      "Schedule deps: once at 2026-12-01T09:00:00+02:00 · same agent each run · codex · in /home/demo/api/backend",
      "Schedule sweep: run by hand or webhook · new agent each run · omp",
      "Workflow review-rules: applies to its agents",
    ]);
    expect(pendingLine(api.pending[0], api.agents)).toBe("Agent docs: omp · in Lead's team");
    expect(pendingLine({ kind: "schedule", id: "deps", schedule: api.schedules[1] })).toBe("Schedule deps: once at 2026-12-01T09:00:00+02:00 · same agent each run · codex · in /home/demo/api/backend");
  });

  it("tells one folder's files on two workers apart", () => {
    const [a, b] = ["a", "b"].map((worker) => ({ folder: "/home/demo/api", worker }));
    expect(fileKey(a)).not.toBe(fileKey(b));
    expect(placeholderId(a, { id: "lead" })).not.toBe(placeholderId(b, { id: "lead" }));
    expect(fileWhere(a)).toBe("~/api on a");
    expect(fileWhere({ folder: "/home/demo/api" })).toBe("~/api");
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
    expect(reasonText("start_uncertain: the pane never showed")).toBe("its start was not confirmed: the pane never showed");
    expect(reasonText("other: the pane never showed")).toBe("other: the pane never showed");
    expect(reasonText("start_uncertain")).toBe("its start was not confirmed");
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

// Replays fixtures/kit/declared.json, which the kit's own tests and iOS read too.
describe("declared agents among the project's agents", () => {
  type Chat = { id: string; folder?: string; worker?: string; declared?: string; depth?: number };
  type Agent = { id: string; manager?: string; conversation_key?: string; superseded?: boolean; manages?: boolean };
  const topic = (c: Chat) => ({ id: c.id, ...(c.folder && c.declared ? { declared: { folder: c.folder, worker: c.worker, id: c.declared } } : {}) });
  type File = { folder: string; worker?: string; agents: Agent[] };
  const files = (fs: File[]) =>
    fs.map((f) => ({ project: "p", folder: f.folder, worker: f.worker, state: "trusted", trusted: true, hash: "", schedules: [], pending: [], agents: f.agents.map((a) => ({ provider: "claude", ...a, state: a.superseded ? "superseded" : "paused" })) }) as unknown as ProjectFile);
  for (const c of declaredFixture.cases as { name: string; rows?: Chat[]; files: File[]; keys?: Record<string, string>; elsewhere?: Chat[]; placed: string[] }[]) {
    it(c.name, () => {
      const rows = (c.rows ?? []).map((r) => ({ topic: topic(r), depth: r.depth ?? 0 }));
      const placed = placeDeclared(rows, files(c.files), new Map(Object.entries(c.keys ?? {})), (c.elsewhere ?? []).map(topic));
      // Web draws no manager marks: compare each row and its depth.
      expect(placed.map((p) => (p.kind === "chat" ? `${p.row.topic.id}@${p.row.depth}` : `+${p.agent.id}@${p.depth}`))).toEqual(c.placed.map((s) => s.replace(/[<!].*$/, "")));
    });
  }
});

describe("a project's search", () => {
  const row = (id: string, depth: number) => ({ topic: { id, title: id }, depth });
  const rows = [row("boss", 0), row("lead", 1), row("fix", 2), row("deploy", 2), row("other", 1), row("solo", 0)];
  const found = (query: string) => searchPlaced(placeDeclared(rows, []), query).map((p) => (p.kind === "chat" ? p.row.topic.id : p.agent.id));

  it("keeps the managers above a match, without their other members", () => expect(found("fix")).toEqual(["boss", "lead", "fix"]));
  it("keeps the team beneath a match, without what stands beside it", () => expect(found("lead")).toEqual(["boss", "lead", "fix", "deploy"]));
  it("keeps everything for spaces, and nothing for what no row holds", () => {
    expect(found(" ")).toHaveLength(6);
    expect(found("cart")).toEqual([]);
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
