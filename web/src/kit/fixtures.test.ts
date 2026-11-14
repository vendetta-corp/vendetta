// Replays the server-generated frame sequences in fixtures/app and checks the
// state they must leave, the same check the iOS kit runs.
import { describe, expect, it } from "vitest";
import { type ChatState, apply, emptyState, unread } from "./chatState";

interface Fixture {
  description: string;
  frames: unknown[];
  expect: unknown;
  /** Chosen messages' revision and responses at the end, by chat and ID. */
  progress?: Record<string, Record<string, { rev: number; responses: string[] }>>;
  /** Chosen messages' question card at the end, by chat and ID. */
  questions?: Record<string, Record<string, unknown>>;
  approvals?: Record<string, Record<string, unknown>>;
  /** The `get_message` requests the client sends, in order. */
  requests?: { topic?: string; id: string }[];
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
      const requests: { topic?: string; id: string }[] = [];
      for (const frame of fixture.frames) {
        const [next, effects] = apply(state, frame);
        state = next;
        for (const effect of effects) if (effect.type === "getMessage") requests.push({ ...(effect.topic ? { topic: effect.topic } : {}), id: effect.id });
      }
      expect(projection(state)).toEqual(fixture.expect);
      expect(requests).toEqual(fixture.requests ?? []);
      for (const [topic, messages] of Object.entries(fixture.questions ?? {})) {
        for (const [id, expected] of Object.entries(messages)) {
          expect(state.messages[topic]?.find((m) => m.id === id)?.question).toEqual(expected);
        }
      }
      for (const [topic, messages] of Object.entries(fixture.approvals ?? {})) {
        for (const [id, expected] of Object.entries(messages)) {
          expect(state.messages[topic]?.find((m) => m.id === id)?.approval).toEqual(expected);
        }
      }
      for (const [topic, messages] of Object.entries(fixture.progress ?? {})) {
        for (const [id, expected] of Object.entries(messages)) {
          const message = state.messages[topic]?.find((m) => m.id === id);
          expect({ rev: message?.rev ?? 0, responses: message?.responses ?? [] }).toEqual(expected);
        }
      }
    });
  }
});
