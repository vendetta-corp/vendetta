import { describe, expect, it } from "vitest";
import { duration, evictions, frameIndex, speedLabel, timeLabel, frameStep, framesPerSecond, grantFresh, parseMediaResult, refreshDelay, resolveMediaUrl, streamFailure, wholeCopy } from "./media";

describe("media grants", () => {
  it("resolves a path against the endpoint's origin, wss as https", () => {
    expect(resolveMediaUrl("/media/t/a.mp4", "wss://box.tail.ts.net:8443/v1?x=1")).toBe("https://box.tail.ts.net:8443/media/t/a.mp4");
    expect(resolveMediaUrl("/media/t/a.mp4", "ws://127.0.0.1:8797/v1")).toBe("http://127.0.0.1:8797/media/t/a.mp4");
    expect(resolveMediaUrl("https://cdn.example/a.mp4", undefined)).toBe("https://cdn.example/a.mp4");
    expect(resolveMediaUrl("/media/a", undefined)).toBeUndefined();
    expect(resolveMediaUrl("/media/a", "ftp://x/")).toBeUndefined();
  });

  it("reads a grant, a gone copy, and a refusal", () => {
    expect(parseMediaResult({ type: "media_result", request: "r", ok: true, url: "/media/t/a.mp4", expires_ms: 99 }, "wss://h/v1")).toEqual({ kind: "url", url: "https://h/media/t/a.mp4", expires: 99 });
    // No expiry said: an hour, as iOS takes it.
    expect(parseMediaResult({ ok: true, url: "/m" }, "ws://h/v1", 1000)).toEqual({ kind: "url", url: "http://h/m", expires: 3_601_000 });
    expect(parseMediaResult({ ok: false, gone: true, message: "This media is no longer kept" }, "ws://h")).toEqual({ kind: "gone", message: "This media is no longer kept" });
    expect(parseMediaResult({ ok: false }, "ws://h")).toEqual({ kind: "refused", message: "This video can't be played." });
    // A grant with no URL is none.
    expect(parseMediaResult({ ok: true, gone: true }, "ws://h")?.kind).toBe("gone");
    expect(parseMediaResult({ type: "blob" }, "ws://h")).toBeUndefined();
    expect(parseMediaResult(null, "ws://h")).toBeUndefined();
  });

  it("hands out a URL while it has more than five minutes left, and asks again five minutes before expiry, never within a minute", () => {
    const now = 1_000_000;
    expect(grantFresh({ kind: "url", url: "u", expires: now + 5 * 60_000 + 1 }, now)).toBe(true);
    expect(grantFresh({ kind: "url", url: "u", expires: now + 5 * 60_000 }, now)).toBe(false);
    expect(grantFresh({ kind: "gone", message: "" }, now)).toBe(false);
    expect(refreshDelay(now + 3_600_000, now)).toBe(55 * 60_000);
    expect(refreshDelay(now + 60_000, now)).toBe(60_000);
  });

  it("reads a player's failure by the URL's status", () => {
    expect(streamFailure(404, true)).toBe("renew");
    expect(streamFailure(410, false)).toBe("gone");
    expect(streamFailure(206, true)).toBe("unplayable");
    expect(streamFailure(200, false)).toBe("retry");
    expect(streamFailure(undefined, true)).toBe("retry");
    expect(streamFailure(500, true)).toBe("retry");
  });
});

describe("kept copies", () => {
  it("drops the least recently used first, past the cap, never one kept or playing", () => {
    const copies = [
      { id: "a", bytes: 400, used: 3 },
      { id: "b", bytes: 400, used: 1 },
      { id: "c", bytes: 400, used: 2 },
    ];
    expect(evictions(copies, 1000)).toEqual(["b"]);
    expect(evictions(copies, 1000, new Set(["b"]))).toEqual(["c"]);
    expect(evictions(copies, 300)).toEqual(["b", "c", "a"]);
    expect(evictions(copies, 1200)).toEqual([]);
  });

  it("keeps a download only when it is as long as the blob says", () => {
    expect(wholeCopy(10, 10)).toBe(true);
    expect(wholeCopy(9, 10)).toBe(false);
    expect(wholeCopy(0, 0)).toBe(false);
  });
});

describe("frames", () => {
  it("reads the blob's frame rate, else 30", () => {
    expect(framesPerSecond(25)).toBe(25);
    expect(framesPerSecond(undefined)).toBe(30);
    expect(framesPerSecond(0)).toBe(30);
    expect(framesPerSecond(Number.NaN)).toBe(30);
  });

  it("steps one frame at a time, halfway into each, within the first and last frames", () => {
    expect(frameStep(0, 1, 25)).toBeCloseTo(1.5 / 25);
    expect(frameStep(1.5 / 25, 1, 25)).toBeCloseTo(2.5 / 25);
    expect(frameStep(2.5 / 25, -1, 25)).toBeCloseTo(1.5 / 25);
    expect(frameStep(1 / 25, -1, 25)).toBeCloseTo(0.5 / 25);
    expect(frameStep(0, -1, 25)).toBeCloseTo(0.5 / 25);
    // Exactly on a frame's start counts as that frame.
    expect(frameStep(2 / 25, 1, 25)).toBeCloseTo(3.5 / 25);
    // Never past the last frame, of the shorter length known.
    expect(frameStep(3.99, 5, 25, 4)).toBeCloseTo(4 - 0.5 / 25);
    expect(frameStep(3.5, 50, 25, 4.2, 4000)).toBeCloseTo(4 - 0.5 / 25);
    expect(frameIndex(0.999, 25)).toBe(24);
  });
});

describe("labels", () => {
  it("reads a place to the tenth, and speeds as multiples", () => {
    expect(timeLabel(0)).toBe("0:00.0");
    expect(timeLabel(1_250)).toBe("0:01.2");
    expect(timeLabel(61_990)).toBe("1:01.9");
    expect(timeLabel(3_725_400)).toBe("1:02:05.4");
    expect(speedLabel(0.25)).toBe("0.25×");
    expect(speedLabel(1)).toBe("1×");
  });
});

describe("duration", () => {
  it("reads as m:ss, or h:mm:ss past an hour, rounded", () => {
    expect(duration(0)).toBe("0:00");
    expect(duration(4_499)).toBe("0:04");
    expect(duration(4_500)).toBe("0:05");
    expect(duration(61_000)).toBe("1:01");
    expect(duration(3_725_000)).toBe("1:02:05");
    expect(duration(-5)).toBe("0:00");
  });
});
