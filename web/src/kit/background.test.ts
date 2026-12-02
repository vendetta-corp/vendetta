import { describe, expect, test } from "vitest";
import { backgroundWords } from "./support";
import type * as Wire from "./wire";
import { engineTopic } from "../test/topic";

const minute = 60_000;
const now = Date.UTC(2026, 11, 2, 12);
const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "meals", state: "running", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

describe("a chat running only for background work", () => {
  test("carries its jobs and when its turn ended, only while running", () => {
    expect(engineTopic(topic({ background: { jobs: 2, since_ms: now - 12 * minute } }))).toMatchObject({ backgroundJobs: 2, backgroundSinceMs: now - 12 * minute });
    expect(engineTopic(topic()).backgroundJobs).toBeUndefined();
    expect(engineTopic(topic({ state: "idle", background: { jobs: 2, since_ms: now } })).backgroundJobs).toBeUndefined();
  });

  test("says its jobs and the time since its turn ended, the same on every open", () => {
    expect(backgroundWords(2, now - 12 * minute, now)).toBe("Background · 2 jobs · 12m");
    expect(backgroundWords(1, now - 12 * minute, now)).toBe("Background · 1 job · 12m");
    expect(backgroundWords(1, now - 10_000, now)).toBe("Background · 1 job · just now");
    expect(backgroundWords(0, undefined, now)).toBe("Background");
  });

  test("carries the worker's turn start only while a turn runs", () => {
    expect(engineTopic(topic({ turn_started_ms: now - 15 * minute })).turnStartedMs).toBe(now - 15 * minute);
    expect(engineTopic(topic({ state: "idle", turn_started_ms: now })).turnStartedMs).toBeUndefined();
    expect(engineTopic(topic({ background: { jobs: 1, since_ms: now }, turn_started_ms: now })).turnStartedMs).toBeUndefined();
  });
});
