// Replays fixtures/kit/fast_create.json: the start as the kit words it, and each scenario's chat after its frames.
import { describe, expect, it } from "vitest";
import fixture from "../../../fixtures/kit/fast_create.json";
import * as chat from "./chatState";
import { startView } from "./start";
import type * as Wire from "./wire";

describe("a new agent's start", () => {
  it("words each start as the kit does", () => {
    for (const c of fixture.views as { now_ms: number; start: Wire.Start; view: Record<string, unknown> }[]) {
      const view = startView(c.start, c.now_ms)!;
      expect({ ...view, detail: view.detail ?? null }).toEqual(c.view);
    }
  });

  it("holds each scenario's start and first message", () => {
    for (const s of fixture.scenarios as { name: string; frames: unknown[]; expect: { state: string; start: Wire.Start | null; first?: { receipt?: string; delivery?: string } } }[]) {
      let state = chat.emptyState();
      for (const frame of s.frames) [state] = chat.apply(state, frame);
      const topic = state.topics.t7;
      expect(topic.state, s.name).toBe(s.expect.state);
      expect(topic.start ?? null, s.name).toEqual(s.expect.start);
      if (s.expect.first) {
        const first = state.messages.t7.find((m) => m.id === "701")!;
        expect(first.receipt, s.name).toBe(s.expect.first.receipt);
        if (s.expect.first.delivery) expect(first.delivery, s.name).toBe(s.expect.first.delivery);
      }
    }
  });
});
