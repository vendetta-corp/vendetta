import { describe, expect, test } from "vitest";
import { agentState, idleLike, needsAttention, simpleState, stateLabel, takesInput } from "./models";
import { countsLabel } from "./projects";
import { limitResets } from "./support";
import type * as Wire from "./wire";
import { engineTopic } from "../test/topic";

const minute = 60_000;
const now = Date.UTC(2026, 11, 1, 12);
const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "meals", state: "limited", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

describe("a chat at its usage limit", () => {
  test("is its own state: Usage limit, kept in Simple mode, never needing the owner or idle, and it takes a prompt", () => {
    expect(agentState("limited")).toBe("limited");
    expect(stateLabel.limited).toBe("Usage limit");
    expect(simpleState("limited")).toBe("limited");
    expect(needsAttention("limited")).toBe(false);
    expect(idleLike("limited")).toBe(false);
    expect(takesInput("limited")).toBe(true);
  });

  test("carries when its limit resets, only while limited", () => {
    expect(engineTopic(topic({ limit_resets_ms: now + 130 * minute }))).toMatchObject({ state: "limited", limitResetsMs: now + 130 * minute });
    expect(engineTopic(topic()).limitResetsMs).toBeUndefined();
    expect(engineTopic(topic({ state: "idle", limit_resets_ms: now + 130 * minute })).limitResetsMs).toBeUndefined();
  });

  test("says when its limit resets, counting down; nothing when unknown", () => {
    expect(limitResets(now + 130 * minute, now)).toBe("Resets in 2h 10m");
    expect(limitResets(now + 30 * minute, now)).toBe("Resets in 30m");
    expect(limitResets(now + 26 * 60 * minute, now)).toBe("Resets in 1d 2h");
    expect(limitResets(now - minute, now)).toBe("Resets soon");
    expect(limitResets(undefined, now)).toBeUndefined();
  });

  test("a project counts it after work and before ready", () => {
    expect(countsLabel({ counts: { running: 1, limited: 2, idle: 1 }, exited: 1 }, stateLabel)).toBe("1 running, 2 usage limit, 1 ready, 1 exited");
  });
});
