import { describe, expect, it } from "vitest";
import { rowWorkerName, type Topic } from "./models";

const chat = (id: string, group: string | undefined, worker?: string, master = false) =>
  ({ id, group, master, worker: worker ? { id: worker, name: worker } : undefined }) as unknown as Topic;
const list = (...topics: Topic[]) => Object.fromEntries(topics.map((topic) => [topic.id, topic]));

describe("a chat row's worker, as iOS names it", () => {
  it("is none while every chat runs on one worker", () => {
    const topics = list(chat("a", "g1"), chat("b", "g2"));
    expect(rowWorkerName(topics, topics.a)).toBeUndefined();
  });

  it("is none in a project whose chats all run on one worker: its header names it", () => {
    const topics = list(chat("here", "g1"), chat("vm1", "g2", "vm"), chat("vm2", "g2", "vm"), chat("mixed", "g3", "vm"), chat("local", "g3"));
    expect(rowWorkerName(topics, topics.vm1)).toBeUndefined();
    expect(rowWorkerName(topics, topics.vm2)).toBeUndefined();
    // This worker's chats name none, so a project with one other worker's is on one too.
    expect(rowWorkerName(topics, topics.mixed)).toBeUndefined();
  });

  it("names each row's worker in a project spanning workers, and the Master's always", () => {
    const topics = list(chat("a", "g1", "vm"), chat("b", "g1", "desk"), chat("c", "g1"), chat("m", "g2", "vm", true), chat("other", "g3"));
    expect(rowWorkerName(topics, topics.a)).toBe("vm");
    expect(rowWorkerName(topics, topics.b)).toBe("desk");
    expect(rowWorkerName(topics, topics.c)).toBeUndefined();
    expect(rowWorkerName(topics, topics.m)).toBe("vm");
  });
});
