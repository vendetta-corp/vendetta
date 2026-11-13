import { describe, expect, it } from "vitest";
import { soundFor } from "./alerts";
import * as chat from "./chatState";
import { fromWire } from "./models";
import { countdown, elapsed, isQuiet, parseTimer, secondsLeft } from "./timers";
import type * as Wire from "./wire";

const topic: Wire.Topic = { id: "t1", title: "coach", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false };
const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
const timer = (state: Wire.TimerState, endsMs: number, fields: Partial<Wire.Message> = {}): Wire.Message => ({
  id: "50",
  topic: "t1",
  from: "agent",
  ts: endsMs - 90_000,
  kind: "text",
  text: "Rest before set 3",
  format: "plain",
  timer: { id: "alert-7", ends_ms: endsMs, state },
  ...fields,
});

function loaded(messages: Wire.Message[] = []): chat.ChatState {
  return chat.apply(chat.emptyState(), { type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [topic], messages, root_read: "0", queues: [] })[0];
}

describe("timers", () => {
  it("reads a timer, and nothing malformed", () => {
    expect(parseTimer({ id: "a1", ends_ms: 1000, state: "running" })).toEqual({ id: "a1", endsMs: 1000, state: "running" });
    expect(parseTimer({ id: "a1", ends_ms: 1000, state: "paused" })).toBeUndefined();
    expect(parseTimer({ ends_ms: 1000, state: "done" })).toBeUndefined();
    expect(parseTimer(null)).toBeUndefined();
    expect(fromWire(timer("running", 5000)).timer).toEqual({ id: "alert-7", endsMs: 5000, state: "running" });
    expect(fromWire({ ...timer("running", 5000), from: "owner" }).timer).toBeUndefined();
  });

  it("counts down in m:ss, h:mm:ss from an hour, rounding up to the end", () => {
    expect(countdown(0)).toBe("0:00");
    expect(countdown(9)).toBe("0:09");
    expect(countdown(90)).toBe("1:30");
    expect(countdown(3599)).toBe("59:59");
    expect(countdown(3600)).toBe("1:00:00");
    expect(countdown(36_061)).toBe("10:01:01");
    const t = { id: "a", endsMs: 10_000, state: "running" as const };
    expect(secondsLeft(t, 9_001)).toBe(1);
    expect(secondsLeft(t, 10_000)).toBe(0);
    expect(secondsLeft(t, 12_000)).toBe(0);
    expect(elapsed(t, 0, 2_500)).toBe(0.25);
    expect(elapsed(t, 0, 20_000)).toBe(1);
    expect(elapsed(t, 10_000, 10_000)).toBe(1);
  });

  it("is news as it starts, as on iOS, and sounds only once it rings", () => {
    const ends = Date.now() + 60_000;
    const [state, effects] = chat.apply(loaded(), { type: "message", seq: 2, message: timer("running", ends) });
    expect(effects).toMatchObject([{ type: "incoming", message: { id: "50" } }]);
    expect(chat.unread(state, "t1")).toBe(1);
    expect(isQuiet(state.messages.t1[0].timer)).toBe(true);
    const [, quiet] = chat.apply(state, { type: "edit", seq: 3, message: timer("cancelled", ends) });
    expect(quiet).toEqual([]);
  });

  it("rings once, when the edit that marks it done first brings its alert", () => {
    const ends = Date.now() - 1_000;
    const running = chat.apply(loaded(), { type: "message", seq: 2, message: timer("running", ends) })[0];
    const [rang, effects] = chat.apply(running, { type: "edit", seq: 3, message: timer("done", ends, { alert: "chime" }) });
    expect(effects).toMatchObject([{ type: "alerted", message: { id: "50", alert: "chime", timer: { state: "done" } } }]);
    expect(chat.unread(rang, "t1")).toBe(1);
    expect(soundFor(effects[0].type === "alerted" ? effects[0].message : rang.messages.t1[0], Date.now())).toBe("chime");
    // Edited again, it does not ring again.
    expect(chat.apply(rang, { type: "edit", seq: 4, message: timer("done", ends, { alert: "chime", edited: 2 }) })[1]).toEqual([]);
  });

  it("measures a timer's minute from when it was due, and never rings from a snapshot", () => {
    const now = Date.now();
    // Set long ago, due just now: it sounds.
    const fresh = fromWire(timer("done", now - 5_000, { alert: "bell", ts: now - 3_600_000 }));
    expect(soundFor(fresh, now)).toBe("bell");
    // Due two minutes ago, as after the phone slept: it does not.
    expect(soundFor({ ...fresh, timer: { ...fresh.timer!, endsMs: now - 120_000 } }, now)).toBeUndefined();
    const [, effects] = chat.apply(chat.emptyState(), { type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [topic], messages: [timer("done", now, { alert: "bell" })], root_read: "0", queues: [] });
    expect(effects).toEqual([{ type: "resynced" }]);
  });

  it("answers a cancel with whether it took", () => {
    expect(chat.apply(chat.emptyState(), { type: "timer_result", request: "r1", ok: true })[1]).toMatchObject([{ type: "result", result: { request: "r1", ok: true } }]);
    expect(chat.apply(chat.emptyState(), { type: "timer_result", request: "r2", ok: false, message: "That timer already rang" })[1]).toMatchObject([
      { type: "result", result: { ok: false, message: "That timer already rang" } },
    ]);
  });
});
