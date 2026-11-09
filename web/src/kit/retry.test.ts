import { describe, expect, it } from "vitest";
import { BUSY_RETRY_MS, isRead } from "./retry";

describe("which requests are asked again when busy", () => {
  it("reads are; changes never are", () => {
    for (const [kind, action] of [["people", "list"], ["shares", "list"], ["jobs", "list"], ["projects", "list"], ["agents", "options"], ["agents", "history"], ["agents", "projects"], ["schedule", "list"], ["claude_login", ""]]) expect(isRead(kind, action), `${kind} ${action}`).toBe(true);
    for (const [kind, action] of [["agents", "create"], ["agents", "delete"], ["projects", "create"], ["people", "add"], ["shares", "share"], ["schedule", "run"], ["task", "mutate"], ["page", "save"], ["narrate", ""]]) expect(isRead(kind, action), `${kind} ${action}`).toBe(false);
  });
  it("pauses add up to about ten seconds", () => {
    expect(BUSY_RETRY_MS.reduce((a, b) => a + b, 0)).toBe(10_000);
  });
});
