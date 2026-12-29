// Replays fixtures/kit/written.json through the web kit's ChatState and LogBook,
// verifying liveTextFrame, apply, unlinked, drawLogged, writing, and row object identity (keptRows).
import { describe, expect, it } from "vitest";
import fixture from "../../../fixtures/kit/written.json";
import { apply, drawLogged, emptyState, liveTextFrame, rows, unlinked } from "./chatState";
import { newBook } from "./log";

describe("written fixture", () => {
  it("asks, grows, becomes its row under the same ID, keeps earlier row identity, and clears on unlinked", () => {
    let state = emptyState();
    [state] = apply(state, {
      type: "snapshot",
      epoch: "e1",
      seq: 1,
      device: "d1",
      features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 0, live_text: true },
      groups: [],
      topics: [
        {
          id: "t1",
          title: "Agent",
          state: "running",
          group: "g",
          master: false,
          manager: false,
          read: "0",
          created_ms: 1000,
          muted: false,
          kept: false,
          ephemeral: false,
          reload_pending: false,
          log: { worker: "w1", chat: "c" },
        },
      ],
      messages: [],
      lines: [{ topic: "t1", active_ms: 1000, unread: 0, read_n: 0, newest_n: 1, log_chat: "c" }],
      root_read: "0",
      queues: [],
    });

    expect(liveTextFrame(state, "t1")).toEqual({ type: "live_text", topic: "t1" });
    expect(liveTextFrame(state, undefined)).toEqual({ type: "live_text" });

    const book = newBook("");
    book.connected();
    book.open("w1", "c");
    let rev = 0;
    let last = undefined as ReturnType<typeof rows> | undefined;

    for (const step of fixture.steps) {
      if ("rows" in step && step.rows) {
        rev++;
        const answerAsks = () => {
          for (const ask of JSON.parse(book.asks()) as { id: string; action: string }[]) {
            if (ask.action === "computers") {
              book.answered(ask.id, JSON.stringify({ computers: [{ worker: "w1", name: "desk", at: { epoch: "e1", rev, seen: rev } }] }));
            } else if (ask.action === "page") {
              book.answered(ask.id, JSON.stringify({ rows: step.rows, more: false, at: { epoch: "e1", rev, seen: rev } }));
            } else if (ask.action === "changes") {
              book.answered(ask.id, JSON.stringify({ rows: step.rows, chats: [], gone: [], at: { epoch: "e1", rev, seen: rev } }));
            }
          }
        };
        book.connected();
        answerAsks();
        book.told("w1");
        answerAsks();
      } else if ("frame" in step && step.frame) {
        [state] = apply(state, step.frame);
      } else if ("unlinked" in step && step.unlinked) {
        unlinked(state);
      }

      drawLogged(state, "t1", book);
      const firstBefore = last?.shown[0];
      const drawn = rows(state, "t1", { rows: 60, showThinking: true, showToolCalls: true, running: true }, last);
      expect(
        drawn.shown.map((m) => ({ id: m.id, text: m.text, ...(m.writing ? { writing: true } : {}) })),
        step.what,
      ).toEqual(step.draws);

      // Earlier row keeps the exact same object reference as the writing block grows.
      if (step.what === "it grows") {
        expect(drawn.shown[0]).toBe(firstBefore);
      }
      last = drawn;
    }
  });
});
