import { describe, expect, test } from "vitest";
import { fromWire, originLabel, sameRun, senderName } from "./models";
import type * as Wire from "./wire";

const owner = (fields: Partial<Wire.Message> = {}): Wire.Message => ({ id: "1", topic: "t2", from: "owner", ts: 1_000, kind: "text", text: "Hello", format: "markdown", ...fields }) as Wire.Message;

describe("prompts the owner did not send", () => {
  test("carry who sent them, and are never the owner's to track", () => {
    const update = fromWire(owner({ origin: { kind: "worker", name: "Team update" }, receipt: "waiting" }));
    expect(update.origin).toEqual({ kind: "worker", name: "Team update" });
    expect(update.delivery).toBeUndefined();
    expect(update.receipt).toBeUndefined();
    const brief = fromWire(owner({ origin: { kind: "agent", name: "Fix the HUD resize", topic: "t2" } }));
    expect(brief.origin).toEqual({ kind: "agent", name: "Fix the HUD resize", topic: "t2" });
    // The owner's own prompt is still tracked.
    const mine = fromWire(owner({ receipt: "waiting" }));
    expect(mine.origin).toBeUndefined();
    expect(mine).toMatchObject({ delivery: "queued", receipt: "waiting" });
  });

  test("only an owner-side message with a known kind has an origin", () => {
    expect(fromWire(owner({ from: "agent", origin: { kind: "worker" } })).origin).toBeUndefined();
    expect(fromWire(owner({ origin: { kind: "owner" } as unknown as Wire.Origin })).origin).toBeUndefined();
    expect(fromWire(owner({ origin: { kind: "schedule", name: "  " } })).origin).toEqual({ kind: "schedule" });
  });

  test("are labeled with their sender", () => {
    expect(originLabel({ kind: "worker", name: "Team update" })).toEqual({ lead: "Team update" });
    expect(originLabel({ kind: "agent", name: "Review agent", topic: "t9" })).toEqual({ lead: "From", name: "Review agent" });
    expect(originLabel({ kind: "agent" })).toEqual({ lead: "From another agent" });
    expect(originLabel({ kind: "schedule", name: "daily-seo" })).toEqual({ lead: "Schedule", name: "daily-seo" });
    expect(originLabel({ kind: "dictation" })).toEqual({ lead: "Dictation" });
    expect(originLabel({ kind: "plugin", name: "Changes" })).toEqual({ lead: "Changes" });
    expect(senderName(fromWire(owner({ origin: { kind: "agent", name: "Review agent" } })))).toBe("Review agent");
    expect(senderName(fromWire(owner({ origin: { kind: "schedule", name: "daily-seo" } })))).toBe("Schedule daily-seo");
    expect(senderName(fromWire(owner()))).toBe("You");
  });

  test("start their own run, apart from the owner's prompts", () => {
    const mine = fromWire(owner());
    const update = fromWire(owner({ id: "2", ts: 2_000, origin: { kind: "worker", name: "Team update" } }));
    const another = fromWire(owner({ id: "3", ts: 3_000, origin: { kind: "worker", name: "Team update" } }));
    expect(sameRun(mine, update)).toBe(false);
    expect(sameRun(update, another)).toBe(true);
  });
});
