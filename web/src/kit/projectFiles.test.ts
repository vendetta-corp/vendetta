import { describe, expect, it } from "vitest";
import { parseDeclared, startable } from "./models";
import { changedRefusal, declaredTree, filesOf, parseProjectFiles, reasonText } from "./projectFiles";
import { parseSchedule } from "./schedules";

describe("project files", () => {
  const files = parseProjectFiles([
    {
      folder: "/home/demo/api",
      project: "api",
      hash: "h1",
      state: "trusted",
      agents: [
        { id: "lead", name: "Lead", state: "running", conversation_key: "claude:1" },
        { id: "docs", state: "awaiting_approval", manager: "lead" },
        { id: "tests", name: "Tests", state: "failed", reason: "crash_loop", manager: "qa" },
        { id: "qa", name: "QA", state: "paused", manager: "lead" },
        { id: "odd", state: "dancing" },
      ],
      schedules: ["nightly", 3],
      pending: [{ kind: "agent", id: "docs" }, { kind: "schedule" }],
    },
    { folder: "/home/demo/shop", state: "invalid", error: "agents.lead: unknown key `nme`" },
    { folder: "/home/demo/bad", state: "exploded" },
  ]);

  it("reads every file it can, its agents, schedules, and pending items, and leaves out the rest", () => {
    expect(files.map((f) => f.folder)).toEqual(["/home/demo/api", "/home/demo/shop"]);
    const [api, shop] = files;
    expect(api.hash).toBe("h1");
    expect(api.schedules).toEqual(["nightly"]);
    expect(api.pending).toEqual([{ kind: "agent", id: "docs" }]);
    // A state this client does not know is never running or startable.
    expect(api.agents.find((a) => a.id === "odd")?.state).toBe("waiting");
    expect(shop).toMatchObject({ project: "shop", state: "invalid", error: "agents.lead: unknown key `nme`", agents: [], hash: "" });
    expect(filesOf(files, "api")).toHaveLength(1);
    expect(filesOf(undefined, "api")).toEqual([]);
  });

  it("nests declared agents beneath their declared managers at any depth, and never loses one in a loop", () => {
    const rows = declaredTree(files[0].agents);
    expect(rows.map((r) => `${r.depth}${r.agent.id}`)).toEqual(["0lead", "1docs", "1qa", "2tests", "0odd"]);
    const loop = declaredTree([
      { id: "a", state: "running", manager: "b" },
      { id: "b", state: "running", manager: "a" },
      { id: "c", state: "running", manager: "gone" },
    ]);
    expect(loop.map((r) => `${r.depth}${r.agent.id}`)).toEqual(["0a", "0b", "0c"]);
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
