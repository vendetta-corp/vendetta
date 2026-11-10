import { describe, expect, it } from "vitest";
import { emptyState, simpleChats, tree } from "./chatState";
import type { Topic } from "./models";

const topic = (id: string, state: Topic["state"], createdMs: number, extra: Partial<Topic> = {}): Topic => ({
  id, title: id, state, group: "g1", master: false, manager: false, read: 0, createdMs, muted: false, kept: false, ...extra,
});

describe("Simple mode's home", () => {
  it("lists a project's chats on their own: a manager's members beside it, live newest first, then the ended ones", () => {
    const state = {
      ...emptyState(),
      groups: { g1: { id: "g1", name: "shop" } },
      topics: {
        lead: topic("lead", "idle", 1, { manager: true }),
        member: topic("member", "running", 3, { managedBy: "lead" }),
        old: topic("old", "exited", 2),
        older: topic("older", "exited", 1),
        boss: topic("boss", "idle", 9, { master: true }),
      },
    };
    const [section] = tree(state).sections;
    const { live, ended } = simpleChats(state, section);
    expect(live.map((t) => t.id)).toEqual(["member", "lead"]);
    expect(ended.map((t) => t.id)).toEqual(["old", "older"]);
  });
});
