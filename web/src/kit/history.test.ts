import { describe, expect, test } from "vitest";
import { historyMoved } from "./support";
import type * as Wire from "./wire";
import { engineTopic } from "../test/topic";

const topic = (id: string, state: Wire.TopicState, fields: Partial<Wire.Topic> = {}) => engineTopic({ id, title: id, state, master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

describe("when a held history is read again", () => {
  const ceo = topic("t1", "running");
  const lead = topic("t2", "idle");
  const before = { t1: ceo, t2: lead };

  test("a turn's end, a new chat, or one gone moves history", () => {
    expect(historyMoved(before, { ...before, t1: topic("t1", "idle") })).toBe(true);
    expect(historyMoved(before, { ...before, t3: topic("t3", "starting") })).toBe(true);
    expect(historyMoved(before, { t1: ceo })).toBe(true);
  });

  test("the same chats, or a change that keeps each state, do not", () => {
    expect(historyMoved(before, before)).toBe(false);
    expect(historyMoved(before, { ...before })).toBe(false);
    expect(historyMoved(before, { ...before, t2: topic("t2", "idle", { title: "Renamed" }) })).toBe(false);
  });
});
