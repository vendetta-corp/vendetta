import { describe, expect, it } from "vitest";
import { cleared, parsePushLink, resolvePush } from "./push";

describe("closing stale notices", () => {
  it("closes a chat's notices up to its read, and an answered question's", () => {
    const reply = { topic: "t1", message: "100" };
    const later = { topic: "t1", message: "200" };
    expect(cleared(reply, { topic: "t1", upto: "150" })).toBe(true);
    expect(cleared(later, { topic: "t1", upto: "150" })).toBe(false);
    expect(cleared({ topic: "t2", message: "100" }, { topic: "t1", upto: "150" })).toBe(false);
    expect(cleared({ topic: null, message: "100" }, { topic: null, upto: "150" })).toBe(true);
    expect(cleared(later, { topic: "t1", message: "200" })).toBe(true);
    expect(cleared(reply, { topic: "t1", message: "200" })).toBe(false);
    // An older notice that names no message goes with its chat.
    expect(cleared({ topic: "t1" }, { topic: "t1", upto: "1" })).toBe(true);
    // Message ids pass 2^53: compared exactly.
    expect(cleared({ topic: "t1", message: "1794748660031001" }, { topic: "t1", upto: "1794748660031000" })).toBe(false);
  });
});

describe("the chat a clicked push opens", () => {
  const topics = {
    wt1: { id: "wt1", fleetKey: "k1" },
    wt2: { id: "wt2", fleetKey: "k2" },
    solo: { id: "solo" },
  };

  it("finds its chat by fleet key, whatever the sender's id for it", () => {
    expect(resolvePush({ topic: "t1", fleetKey: "k1" }, topics)).toEqual({ topic: "wt1" });
    expect(resolvePush({ topic: "wt2", fleetKey: "k1" }, topics)).toEqual({ topic: "wt1" });
  });

  it("opens a chat by id when no key says otherwise, the root chat when it names none", () => {
    expect(resolvePush({ topic: "wt2" }, topics)).toEqual({ topic: "wt2" });
    expect(resolvePush({ topic: "solo", fleetKey: "k9" }, topics)).toEqual({ topic: "solo" });
    expect(resolvePush({}, topics)).toEqual({});
  });

  it("waits for a chat not listed yet", () => {
    expect(resolvePush({ topic: "t9", fleetKey: "k9" }, topics)).toBe("wait");
    expect(resolvePush({ topic: "t9" }, topics)).toBe("wait");
    expect(resolvePush({ topic: "wt2", fleetKey: "k9" }, topics)).toBe("wait");
  });

  it("reads the page the service worker opens", () => {
    expect(parsePushLink("#/push/t1/fleet-t1")).toEqual({ topic: "t1", fleetKey: "fleet-t1" });
    expect(parsePushLink("#/push/root")).toEqual({ topic: undefined, fleetKey: undefined });
    expect(parsePushLink("#/topic/t1")).toBeUndefined();
  });
});
