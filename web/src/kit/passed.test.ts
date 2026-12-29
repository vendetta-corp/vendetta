// What frames that carry no chat state ask of the app, as the kit reads them (fixtures/kit/passed.json), through web's apply.
import { describe, expect, test } from "vitest";
import * as chat from "./chatState";

const effects = (frames: Record<string, unknown>[]) => {
  let state = chat.emptyState();
  let last: chat.Effect[] = [];
  for (const frame of frames) [state, last] = chat.apply(state, frame);
  return last;
};

describe("a passed frame's effects", () => {
  test("a result, its refusal, and a failed narration's message", () => {
    expect(effects([{ type: "agents_result", request: "a2", ok: false, message: "Stopped", reason: "sandbox_stopped", uncertain: true }])).toEqual([
      { type: "result", result: { request: "a2", ok: false, value: null, message: "Stopped", uncertain: false, reason: "sandbox_stopped" } },
    ]);
    expect(effects([{ type: "narration_result", request: "n1", ok: false }])).toMatchObject([{ type: "result", result: { request: "n1", ok: false, message: "Request failed" } }]);
    expect(effects([{ type: "error", code: "busy", id: "r2", message: "Busy" }])).toEqual([{ type: "result", result: { request: "r2", ok: false, value: null, message: "Busy", uncertain: false, busy: true } }]);
  });

  test("toasts, blobs, narration parts, and tasks", () => {
    expect(effects([{ type: "toast", text: "Careful", warning: true }])).toEqual([{ type: "toast", text: "Careful", warning: true }]);
    expect(effects([{ type: "blob", blob: "b1", data: "aGk=" }])).toEqual([{ type: "blob", id: "b1", mime: "application/octet-stream", data: "aGk=" }]);
    expect(effects([{ type: "narration_part", request: "n1", index: 0, data: "AAA=", length: 3 }])).toEqual([{ type: "narrationPart", request: "n1", index: 0, mime: "audio/mpeg", data: "AAA=", length: 3 }]);
    expect(effects([{ type: "tasks", seq: 1, available: true, tasks: [], timezone: "UTC", pending: 0 }])).toMatchObject([{ type: "tasks", list: { available: true } }]);
  });

  test("a send's refusal comes from the kit", () => {
    expect(effects([{ type: "send_failed", client_id: "c1", message: "Stopped", reason: "sandbox_stopped" }])).toEqual([{ type: "sendFailed", clientId: "c1", message: "Stopped" }]);
  });

  test("a removed shared chat says so, an own one does not", () => {
    const topic = (id: string, extra: Record<string, unknown> = {}) => ({ id, title: id, state: "idle", group: "g", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...extra });
    const setup = [
      { type: "group", seq: 1, group: { id: "g", name: "groceries", shared_by: "Georgi" } },
      { type: "topic", seq: 2, topic: topic("t1", { shared: { by: "Georgi", state: "linked" } }) },
      { type: "topic", seq: 3, topic: topic("t2") },
    ];
    expect(effects([...setup, { type: "topic_deleted", seq: 4, topic: "t1" }])).toEqual([{ type: "unshared", topic: "t1", project: "groceries", by: "Georgi" }]);
    expect(effects([...setup, { type: "topic_deleted", seq: 4, topic: "t2" }])).toEqual([]);
  });
});
