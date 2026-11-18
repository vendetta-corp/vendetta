import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { draftAfter, forwardChoices, withDraft } from "./forward";
import type * as Wire from "./wire";

const DRAFT = "Issue #12 in me/app: Crash on start\nhttps://git.example.dev/me/app/issues/12\n\n";

const topic = (id: string, state: Wire.TopicState, group: string, fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id, title: id, state, group, master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

function world(): chat.ChatState {
  const [state] = chat.apply(chat.emptyState(), {
    type: "snapshot",
    epoch: "e1",
    seq: 1,
    device: "d1",
    features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 },
    groups: [
      { id: "g1", name: "app" },
      { id: "g2", name: "shop" },
    ],
    topics: [
      { ...topic("tm", "idle", "g9", { master: true }), title: "Master" },
      topic("fixer", "running", "g1", { created_ms: 10 }),
      topic("old", "exited", "g1", { created_ms: 20 }),
      topic("cart", "idle", "g2", { created_ms: 30 }),
    ],
    messages: [],
    root_read: "0",
    queues: [],
  });
  return state;
}

describe("a page's drafts", () => {
  it("leads New agent's first message, before what was left typed, once", () => {
    expect(withDraft("", DRAFT)).toBe(DRAFT);
    expect(withDraft("left over", DRAFT)).toBe(`${DRAFT}left over`);
    expect(withDraft(`${DRAFT}fix it`, DRAFT)).toBe(`${DRAFT}fix it`);
    expect(withDraft("kept", undefined)).toBe("kept");
  });

  it("goes after a chat's draft, a blank line between, once", () => {
    expect(draftAfter("", DRAFT)).toBe(DRAFT);
    expect(draftAfter("  \n", DRAFT)).toBe(DRAFT);
    expect(draftAfter("Look at this too:\n", DRAFT)).toBe(`Look at this too:\n\n${DRAFT}`);
    expect(draftAfter(`${DRAFT}and this`, DRAFT)).toBe(`${DRAFT}and this`);
  });

  it("offers the live chats in the chat list's order, the Master first, narrowed by the chat list's search", () => {
    const all = forwardChoices(world(), "");
    expect(all.map((c) => [c.topic.id, c.project])).toEqual([
      ["tm", undefined],
      ["cart", "shop"],
      ["fixer", "app"],
    ]);
    expect(forwardChoices(world(), "car").map((c) => c.topic.id)).toEqual(["cart"]);
    expect(forwardChoices(world(), "old")).toEqual([]);
  });
});
