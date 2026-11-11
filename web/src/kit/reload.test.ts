import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { fromWireTopic } from "./models";
import type * as Wire from "./wire";

const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "coach", state: "running", group: "g1", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ...fields });

describe("a session waiting to reload for new tools", () => {
  it("is carried from the wire, and false when the server leaves it out", () => {
    expect(fromWireTopic(topic({ reload_pending: true })).reloadPending).toBe(true);
    expect(fromWireTopic(topic({ reload_pending: false })).reloadPending).toBe(false);
    expect(fromWireTopic(topic()).reloadPending).toBe(false);
  });

  it("is live state: a topic event sets and clears it, and the agent's state stays its own", () => {
    const [state] = chat.apply(chat.emptyState(), {
      type: "snapshot",
      epoch: "e1",
      seq: 1,
      device: "d1",
      features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 },
      groups: [{ id: "g1", name: "muxscope" }],
      topics: [topic({ state: "approval", reload_pending: true })],
      messages: [],
      root_read: "0",
      queues: [],
    });
    expect(state.topics.t1).toMatchObject({ state: "approval", reloadPending: true });
    const [reloaded] = chat.apply(state, { type: "topic", seq: 2, topic: topic({ state: "idle", reload_pending: false }) });
    expect(reloaded.topics.t1).toMatchObject({ state: "idle", reloadPending: false });
  });
});
