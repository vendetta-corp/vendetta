// Replays the server-generated frame sequences in fixtures/app and checks the
// state they must leave, the same check the iOS kit runs.
import { describe, expect, it } from "vitest";
import { type ChatState, apply, emptyState, unread } from "./chatState";

interface Fixture {
  description: string;
  frames: unknown[];
  expect: unknown;
}

const fixtures = import.meta.glob<Fixture>("../../../fixtures/app/*.json", { eager: true, import: "default" });

/** The parts of a state the fixtures pin down. */
function projection(state: ChatState) {
  return {
    topics: Object.values(state.topics)
      .sort((a, b) => a.id.localeCompare(b.id))
      .map((t) => ({ id: t.id, title: t.title, state: t.state, read: t.read })),
    messages: Object.fromEntries(
      Object.entries(state.messages).map(([key, list]) => [
        key,
        list.map((m) => ({
          id: m.id,
          from: m.from,
          text: m.text,
          history: !!m.history,
          ...(m.from === "owner" && m.delivery ? { delivery: m.delivery } : {}),
          ...(m.from === "owner" && m.receipt ? { receipt: m.receipt } : {}),
        })),
      ]),
    ),
    queues: Object.fromEntries(Object.values(state.queues).map((q) => [q.topic, q.items.map((i) => i.id)])),
    unread: Object.fromEntries(Object.keys(state.topics).map((t) => [t, unread(state, t)])),
  };
}

describe("server fixtures", () => {
  it("are present", () => expect(Object.keys(fixtures).length).toBeGreaterThan(0));
  for (const [file, fixture] of Object.entries(fixtures)) {
    it(`${file.split("/").pop()}: ${fixture.description}`, () => {
      let state = emptyState();
      for (const frame of fixture.frames) [state] = apply(state, frame);
      expect(projection(state)).toEqual(fixture.expect);
    });
  }
});
