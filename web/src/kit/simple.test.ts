import { describe, expect, it } from "vitest";
import { emptyState, simpleChats, tree } from "./chatState";
import { type Message, fromWire, idleLike, simpleMachine, simpleState, simpleWorking, stateLabel, takesInput } from "./models";
import type { Topic } from "./models";

const topic = (id: string, state: Topic["state"], createdMs: number, extra: Partial<Topic> = {}): Topic => ({
  id, title: id, state, group: "g1", master: false, manager: false, read: 0, createdMs, muted: false, kept: false, ephemeral: false, reloadPending: false, ...extra,
});

describe("Simple mode's home", () => {
  it("lists a project's chats on their own, newest first, running or not: a manager's members beside it", () => {
    const state = {
      ...emptyState(),
      groups: { g1: { id: "g1", name: "shop" } },
      topics: {
        lead: topic("lead", "idle", 1, { manager: true }),
        member: topic("member", "running", 3, { managers: ["lead"] }),
        old: topic("old", "exited", 2),
        older: topic("older", "exited", 0),
        boss: topic("boss", "idle", 9, { master: true }),
      },
    };
    const [section] = tree(state).sections;
    const { shown, hidden } = simpleChats(state, section);
    expect(shown.map((t) => t.id)).toEqual(["member", "old", "lead", "older"]);
    expect(hidden).toEqual([]);
  });

  it("shows the newest few, never hiding one that works or needs the owner", () => {
    const topics: Record<string, Topic> = {};
    for (let i = 0; i < 8; i++) topics[`c${i}`] = topic(`c${i}`, i % 2 ? "exited" : "idle", 100 + i);
    topics.asking = topic("asking", "question", 1);
    topics.busy = topic("busy", "starting", 2);
    const state = { ...emptyState(), groups: { g1: { id: "g1", name: "shop" } }, topics };
    const [section] = tree(state, "", true).sections;
    const { shown, hidden } = simpleChats(state, section);
    expect(shown.map((t) => t.id)).toEqual(["c7", "c6", "c5", "c4", "busy", "asking"]);
    expect(hidden.map((t) => t.id)).toEqual(["c3", "c2", "c1", "c0"]);
  });
});

describe("Simple mode's states", () => {
  it("never tells a ready agent from one that is not running", () => {
    expect(simpleState("exited")).toBe("idle");
    expect(simpleState("unknown")).toBe("idle");
    expect(simpleState("idle")).toBe("idle");
    expect(simpleState("starting")).toBe("running");
    expect(simpleState("running")).toBe("running");
    expect(simpleState("question")).toBe("question");
    expect(simpleState("approval")).toBe("approval");
    // A manager's team at work is not a finished agent.
    expect(simpleState("team_working")).toBe("team_working");
    expect(takesInput("team_working")).toBe(true);
    expect(idleLike("team_working")).toBe(true);
    expect(stateLabel.team_working).toBe("Team working");
  });
});

describe("Simple's working line", () => {
  const sent = (ts: number, delivery?: Message["delivery"]): Message => ({ ...fromWire({ id: `o${ts}`, topic: "t", from: "owner", ts, kind: "text", text: "Go on", format: "plain" }), delivery });
  const reply = (ts: number): Message => fromWire({ id: `a${ts}`, topic: "t", from: "agent", ts, kind: "text", text: "Done", format: "markdown" });
  it("works while the agent works and starts while it starts", () => {
    expect(simpleWorking("running", [], 0)).toBe("Working");
    expect(simpleWorking("starting", [], 0)).toBe("Starting…");
    expect(simpleWorking("idle", [sent(1)], 2)).toBeUndefined();
  });
  it("says Starting… for a message just sent to a conversation that is not running, until anything else happens", () => {
    expect(simpleWorking("exited", [reply(1), sent(10_000)], 11_000)).toBe("Starting…");
    expect(simpleWorking("exited", [sent(10_000), reply(12_000)], 13_000)).toBeUndefined();
    expect(simpleWorking("exited", [sent(10_000, "rejected")], 11_000)).toBeUndefined();
    expect(simpleWorking("exited", [sent(10_000)], 10_000 + 121_000)).toBeUndefined();
    expect(simpleWorking("exited", [], 0)).toBeUndefined();
  });
});

describe("Simple's machine marks", () => {
  it("show a stopped machine, which the next message starts, as running; anything else as it is", () => {
    expect(simpleMachine({ name: "garden", state: "stopped" })).toEqual({ name: "garden", state: "running" });
    expect(simpleMachine({ name: "garden", state: "unreachable" })).toEqual({ name: "garden", state: "unreachable" });
    expect(simpleMachine(undefined)).toBeUndefined();
  });
});
