// A running turn's `progress` events, beyond what the server fixtures pin down.
import { describe, expect, it } from "vitest";
import { type ChatState, apply, emptyState } from "./chatState";

const turn = (rev: number, responses: string[]) => ({
  id: "102",
  topic: "t1",
  from: "agent",
  ts: 1,
  kind: "text",
  text: "",
  format: "progress",
  responses,
  same: responses.map((r) => `agent:${r}`),
  rev,
});

const delta = (seq: number, base: number, rev: number, from: number, responses: string[]) => ({
  type: "progress",
  seq,
  topic: "t1",
  id: "102",
  base,
  rev,
  from,
  responses,
  same: responses.map((r) => `agent:${r}`),
  plan_unchanged: true,
  edited: 2,
});

function run(state: ChatState, frames: unknown[]): [ChatState, string[]] {
  const requests: string[] = [];
  for (const frame of frames) {
    const [next, effects] = apply(state, frame);
    state = next;
    for (const effect of effects) if (effect.type === "getMessage") requests.push(effect.id);
  }
  return [state, requests];
}

describe("progress events", () => {
  const start = {
    type: "snapshot",
    epoch: "a",
    seq: 10,
    device: "d1",
    features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 },
    groups: [],
    topics: [{ id: "t1", title: "Fix it", state: "running", master: false, manager: false, read: "0", created_ms: 1, muted: false, kept: false }],
    messages: [turn(5, ["Looking"])],
    root_read: "0",
    queues: [],
  };

  it("ignore one the copy already has, and ask once for one that does not build on it", () => {
    const [state, requests] = run(emptyState(), [start, delta(11, 4, 5, 0, ["Looking"]), delta(12, 6, 7, 1, ["Later"]), delta(13, 7, 8, 2, ["Again"])]);
    expect(requests).toEqual(["102"]);
    expect(state.messages.t1[0].responses).toEqual(["Looking"]);
  });

  it("are asked for again on a new connection, whose answer the old one's request never gets", () => {
    let [state, requests] = run(emptyState(), [start, delta(11, 6, 7, 1, ["Later"])]);
    expect(requests).toEqual(["102"]);
    [state, requests] = run(state, [
      { type: "welcome", epoch: "a", seq: 11, device: "d1", features: start.features },
      delta(12, 7, 8, 1, ["Again"]),
    ]);
    expect(requests).toEqual(["102"]);
    [state] = run(state, [{ type: "message_copy", topic: "t1", id: "102", message: turn(8, ["Looking", "Again"]) }]);
    expect(state.messages.t1[0].responses).toEqual(["Looking", "Again"]);
    expect(state.messages.t1[0].rev).toBe(8);
  });
});
