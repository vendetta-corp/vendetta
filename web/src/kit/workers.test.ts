import { describe, expect, it } from "vitest";
import { agentPlace, topicPlace, type Topic } from "./models";

describe("where a chat's agent runs, as iOS names it (#381)", () => {
  it("names its worker, then its sandbox", () => {
    expect(agentPlace("arch", undefined)).toEqual({ short: "arch", full: "arch", sandbox: false });
    expect(agentPlace("arch", "home")).toEqual({ short: "arch/home", full: "arch · sandbox home", sandbox: true });
  });

  it("off a coordinator names a sandbox alone, and a host's own agent not at all", () => {
    expect(agentPlace(undefined, "home")).toEqual({ short: "home", full: "sandbox home", sandbox: true });
    expect(agentPlace(undefined, undefined)).toBeUndefined();
  });

  it("takes the worker the coordinator named when the chat names none", () => {
    const topic = { sandbox: { name: "home", state: "running" } } as unknown as Topic;
    expect(topicPlace(topic, { id: "aa", name: "vm" })?.full).toBe("vm · sandbox home");
  });
});
