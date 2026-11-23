import { describe, expect, test } from "vitest";
import * as chat from "./chatState";
import { fromWire, originLabel, sameRun, senderName, sourceLabel } from "./models";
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

describe("what sounded a root-chat alert or timer", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  const topic: Wire.Topic = { id: "t1", title: "coach", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false };
  const agent = (id: string, fields: Partial<Wire.Message>): Wire.Message => ({ id, from: "agent", ts: 1_000, kind: "text", text: "P1P: the print finished.", format: "plain", ...fields }) as Wire.Message;
  const messages = [
    agent("1", { alert: "bell", origin: { kind: "process", name: "bambu-watch-p1p" } }),
    agent("2", { alert: "alarm", origin: { kind: "plugin", name: "webhooks" } }),
    agent("3", { timer: { id: "alert-1", ends_ms: 900, state: "done" }, origin: { kind: "process", name: "dryer-timer" } }),
    agent("4", { alert: "ping", origin: { kind: "process", name: "  " } }),
    agent("5", { origin: { kind: "process", name: "bambu-watch-p1p" } }),
    agent("6", { topic: "t1", alert: "chime" }),
  ];
  const state = chat.apply(chat.emptyState(), { type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [topic], messages, root_read: "0", queues: [] })[0];
  const shown = (id: string, topic?: string) => chat.find(state, topic, id)!;

  test("is named on its card, for a process and a plugin alike", () => {
    expect(sourceLabel(shown("1"))).toBe("From bambu-watch-p1p");
    expect(sourceLabel(shown("2"))).toBe("From webhooks");
    expect(sourceLabel(shown("3"))).toBe("From dryer-timer");
    expect(sourceLabel(shown("4"))).toBe("From a process");
    expect(senderName(shown("1"))).toBe("bambu-watch-p1p");
  });

  test("is nothing on a plain reply, or on an agent's own alert in its chat", () => {
    expect(sourceLabel(shown("5"))).toBeUndefined();
    expect(shown("6", "t1").origin).toBeUndefined();
    expect(sourceLabel(shown("6", "t1"))).toBeUndefined();
    expect(senderName(shown("6", "t1"))).toBe("Agent");
  });
});
