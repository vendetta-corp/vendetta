import { describe, expect, it } from "vitest";
import frames from "../../../fixtures/app/progress-plan.json";
import { apply, emptyState } from "./chatState";
import type { ChatState } from "./chatState";

const plan = frames.plan;

const snapshot = (progress: unknown[]) => ({
  type: "snapshot", epoch: "e", seq: 1, device: "d", groups: [], topics: [], root_read: "0", queues: [], messages: [], progress,
  features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 },
});

describe("Progress", () => {
  it("holds each chat's plan from the snapshot", () => {
    const [state] = apply(emptyState(), snapshot([{ topic: "t-lead", progress: plan.progress }]));
    expect(state.progress["t-lead"].id).toBe(plan.progress.id);
    expect(state.progress["t-lead"].summary.now?.text).toBe("Tests for expired tokens");
  });

  it("plays the fixture's frames into the strip, the card, the updates, and the cleared plan", () => {
    let [state] = apply(emptyState(), snapshot([]));
    let seq = 1;
    const seen: Record<string, ChatState["progress"][string] | undefined> = {};
    for (const step of frames.steps) {
      for (const frame of step.frames) [state] = apply(state, { ...frame, seq: ++seq });
      seen[step.note] = state.progress["t-lead"];
    }
    const messages = state.messages["t-lead"];
    const card = messages.find((m) => m.id === "201")!;
    expect(card.format).toBe("progress_card");
    expect(card.progress?.phases[0].items).toHaveLength(5);
    // The newest update, edited in place while newest, counted from the list before it.
    const edited = messages.find((m) => m.id === "204")!;
    expect(edited.progressUpdate?.changes.map((c) => c.kind)).toEqual(["done", "added", "done", "done", "removed"]);
    expect(messages.find((m) => m.id === "205")!.progressItem).toEqual({ plan: "p-7f3a", item: "1", text: "Fix login token refresh" });
    expect(Object.values(seen)[4]?.summary.done).toBe(5);
    // Cleared at the end: the chat has no plan.
    expect(state.progress["t-lead"]).toBeUndefined();
  });
});
