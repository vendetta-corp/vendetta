// Replays fixtures/kit/read.json: which chats Mark as Read and Mark all as read cover, as the shared kit says.
import { describe, expect, it } from "vitest";
import fixture from "../../../fixtures/kit/read.json";
import * as chat from "./chatState";
import type * as Wire from "./wire";

describe("Mark as Read", () => {
  it("covers each target recursively, each chat once", () => {
    const topics: Wire.Topic[] = fixture.topics.map((t) => ({
      id: t.id,
      title: t.title,
      state: t.state as Wire.TopicState,
      ...(t.group ? { group: t.group } : {}),
      master: t.master,
      manager: false,
      managers: t.managers,
      read: "0",
      created_ms: t.activity,
      muted: false,
      kept: false,
      ephemeral: false,
      reload_pending: false,
    }));
    const [state] = chat.apply(chat.emptyState(), {
      type: "snapshot",
      epoch: "e1",
      seq: 1,
      device: "d1",
      features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 },
      groups: fixture.groups.map(([id, name]) => ({ id, name })),
      topics,
      messages: [],
      root_read: "0",
      queues: [],
    });
    expect(fixture.cases.length).toBeGreaterThan(0);
    for (const c of fixture.cases) expect(chat.readCovers(state, c.chats, c.projects), c.name).toEqual(c.covers);
    expect(chat.readAll(state), "mark all as read").toEqual(fixture.all.covers);
  });
});
