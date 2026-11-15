import { describe, expect, it } from "vitest";
import { cleared } from "./push";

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
