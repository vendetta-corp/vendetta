import { describe, expect, it } from "vitest";
import { agentPlace, topicPlace, type Topic } from "./models";

describe("where a chat's agent runs, as iOS names it (#381)", () => {
  it("names its worker, then its sandbox", () => {
    expect(agentPlace("arch", undefined)).toEqual({ full: "arch", sandbox: false });
    expect(agentPlace("arch", "home")).toEqual({ full: "arch · sandbox home", sandbox: true });
    expect(agentPlace("arch", "home", "lab")).toEqual({ full: "arch · sandbox home on lab", sandbox: true });
  });

  it("off a coordinator names a sandbox alone, and a host's own agent not at all", () => {
    expect(agentPlace(undefined, "home")).toEqual({ full: "sandbox home", sandbox: true });
    expect(agentPlace(undefined, undefined)).toBeUndefined();
  });

  it("takes the worker the coordinator named when the chat names none", () => {
    const topic = { sandbox: { name: "home", state: "running" } } as unknown as Topic;
    expect(topicPlace(topic, { id: "aa", name: "vm" })?.full).toBe("vm · sandbox home");
  });
});
