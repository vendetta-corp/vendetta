import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import type * as Wire from "./wire";
import { DEFAULT_VOICE_MAX_SECONDS, KEPT_VOICE_AGE_MS, KEPT_VOICE_COUNT, type KeptVoice, boundKept, timeLeft, voiceLimit } from "./voice";

describe("the voice limit", () => {
  it("is 300 s until the server says otherwise, and only a whole positive number", () => {
    expect(DEFAULT_VOICE_MAX_SECONDS).toBe(300);
    expect(voiceLimit(undefined)).toBe(300);
    expect(voiceLimit(900)).toBe(900);
    expect(voiceLimit(8.7)).toBe(8);
    for (const bad of [0, -5, Number.NaN, Number.POSITIVE_INFINITY, "900", null]) expect(voiceLimit(bad)).toBe(300);
  });

  it("shows the time left only in the last minute, counting down to zero", () => {
    expect(timeLeft(0, 900)).toBeUndefined();
    expect(timeLeft(839.9, 900)).toBeUndefined();
    expect(timeLeft(840, 900)).toBe(60);
    expect(timeLeft(899.2, 900)).toBe(1);
    expect(timeLeft(905, 900)).toBe(0);
    // A limit under a minute shows it from the start.
    expect(timeLeft(0, 8)).toBe(8);
    expect(timeLeft(3.5, 8)).toBe(5);
  });
});

describe("kept voice notes", () => {
  const day = 24 * 3600 * 1000;
  const now = 100 * day;
  const note = (n: number, age: number): KeptVoice => ({ clientId: `c${n}`, blobs: [`local-c${n}-0`], at: now - age });

  it("keeps the newest 20 within 7 days, in their order, and says which go", () => {
    const notes = Array.from({ length: 25 }, (_, i) => note(i, i * 1000));
    const { kept, dropped } = boundKept(notes, now);
    expect(kept).toHaveLength(KEPT_VOICE_COUNT);
    expect(kept[0].clientId).toBe("c0");
    expect(dropped.map((n) => n.clientId)).toEqual(["c20", "c21", "c22", "c23", "c24"]);
    // Of notes kept at the same moment, the earliest goes first.
    const same = Array.from({ length: 21 }, (_, i) => note(i, 0));
    expect(boundKept(same, now).dropped.map((n) => n.clientId)).toEqual(["c0"]);
  });

  it("forgets notes older than 7 days, however few", () => {
    const { kept, dropped } = boundKept([note(1, KEPT_VOICE_AGE_MS + 1), note(2, KEPT_VOICE_AGE_MS), note(3, day)], now);
    expect(kept.map((n) => n.clientId)).toEqual(["c2", "c3"]);
    expect(dropped.map((n) => n.clientId)).toEqual(["c1"]);
  });
});

describe("what the server says about voice", () => {
  const snapshot = (features: Partial<Wire.Features>) =>
    chat.apply(chat.emptyState(), { type: "snapshot", epoch: "e", seq: 1, device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900, ...features }, groups: [], topics: [], messages: [], root_read: "0", queues: [] })[0];

  it("reads the limit, and offers voice only when transcription is on", () => {
    expect(snapshot({})).toMatchObject({ voiceMaxSeconds: 900, transcription: false });
    expect(chat.emptyState().transcription).toBe(false);
    expect(snapshot({ voice_max_seconds: 600, transcription: true })).toMatchObject({ voiceMaxSeconds: 600, transcription: true });
    expect(snapshot({ transcription: false }).transcription).toBe(false);
    // A welcome says it again.
    const [welcomed] = chat.apply(snapshot({ transcription: true }), { type: "welcome", epoch: "e", seq: 1, device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 120, transcription: false } });
    expect(welcomed).toMatchObject({ voiceMaxSeconds: 120, transcription: false });
  });

  it("takes a features event while connected, once, in order", () => {
    const off = snapshot({ transcription: false });
    const on = { personal_hub: false, narration: true, narration_rewrite: true, voice_max_seconds: 900, transcription: true };
    const [turned] = chat.apply(off, { type: "features", seq: 2, features: on });
    expect(turned).toMatchObject({ seq: 2, transcription: true, narration: true, narrationRewrite: true });
    // A replayed event changes nothing.
    const [replayed] = chat.apply(turned, { type: "features", seq: 2, features: { ...on, transcription: false } });
    expect(replayed.transcription).toBe(true);
    const [dropped] = chat.apply(turned, { type: "features", seq: 3, features: { ...on, narration: false, transcription: false } });
    expect(dropped).toMatchObject({ transcription: false, narration: false });
  });
});
