import { describe, expect, test } from "vitest";
import { fromWireTopic } from "./models";
import { deletesIn, parseHistory, shownEntry } from "./support";
import type * as Wire from "./wire";

const hour = 3_600_000;
const now = Date.UTC(2026, 10, 4, 12);
const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "coach", state: "exited", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });
const entry = (fields: Partial<Wire.HistoryEntry> = {}): Wire.HistoryEntry => ({ id: "h1", title: "coach", provider: "claude", project: "peak-coach", state: "exited", updated_ms: 0, conversation_key: "k1", kept: false, ephemeral: false, ...fields });

describe("keeping conversations from auto-delete", () => {
  test("a chat carries whether it is kept, and when a stopped one is deleted", () => {
    expect(fromWireTopic(topic({ deletes_ms: now + 50 * hour }))).toMatchObject({ kept: false, ephemeral: false, deletesMs: now + 50 * hour });
    expect(fromWireTopic(topic({ kept: true }))).toMatchObject({ kept: true });
    expect(fromWireTopic(topic({ kept: true })).deletesMs).toBeUndefined();
  });

  test("only a stopped conversation that is not kept is ever deleted", () => {
    expect(fromWireTopic(topic({ state: "idle", deletes_ms: now })).deletesMs).toBeUndefined();
    expect(fromWireTopic(topic({ kept: true, deletes_ms: now })).deletesMs).toBeUndefined();
    const [live, kept, going] = parseHistory({ entries: [entry({ state: "running", deletes_ms: now }), entry({ kept: true, deletes_ms: now }), entry({ deletes_ms: now + hour })] });
    expect(live.deletesMs).toBeUndefined();
    expect(kept).toMatchObject({ kept: true });
    expect(kept.deletesMs).toBeUndefined();
    expect(going).toMatchObject({ kept: false, ephemeral: false, deletesMs: now + hour });
  });

  test("an entry is kept only when the server says so", () => {
    const [old] = parseHistory({ entries: [{ ...entry(), kept: undefined }] });
    expect(old.kept).toBe(false);
  });

  test("the countdown is in days, hours under a day, and minutes under an hour", () => {
    expect(deletesIn(undefined, now)).toBeUndefined();
    expect(deletesIn(now + 72 * hour, now)).toBe("Deletes in 3d");
    expect(deletesIn(now + 71 * hour, now)).toBe("Deletes in 2d");
    expect(deletesIn(now + 24 * hour, now)).toBe("Deletes in 1d");
    expect(deletesIn(now + 23.9 * hour, now)).toBe("Deletes in 23h");
    expect(deletesIn(now + hour, now)).toBe("Deletes in 1h");
    expect(deletesIn(now + 59 * 60_000, now)).toBe("Deletes in 59m");
    // Due, until the worker's next pass removes it.
    expect(deletesIn(now + 30_000, now)).toBe("Deletes soon");
    expect(deletesIn(now - hour, now)).toBe("Deletes soon");
  });

  test("a history entry follows its chat's newer keep, and a resumed one is no longer deleted", () => {
    const [stale] = parseHistory({ entries: [entry({ topic: "t1", deletes_ms: now + hour })] });
    const kept = fromWireTopic(topic({ kept: true }));
    expect(shownEntry(stale, new Map(), { t1: kept })).toMatchObject({ kept: true });
    expect(shownEntry(stale, new Map(), { t1: kept }).deletesMs).toBeUndefined();
    const unkept = fromWireTopic(topic({ deletes_ms: now + 2 * hour }));
    const [wasKept] = parseHistory({ entries: [entry({ topic: "t1", kept: true })] });
    expect(shownEntry(wasKept, new Map(), { t1: unkept })).toMatchObject({ kept: false, ephemeral: false, deletesMs: now + 2 * hour });
    const back = fromWireTopic(topic({ state: "running" }));
    expect(shownEntry(stale, new Map(), { t1: back })).toMatchObject({ state: "running", exited: false });
    expect(shownEntry(stale, new Map(), { t1: back }).deletesMs).toBeUndefined();
    const resuming = new Map([["k1", { key: "k1", since: now }]]);
    expect(shownEntry(stale, resuming, {}).deletesMs).toBeUndefined();
    // Nothing changed, nothing new.
    expect(shownEntry(stale, new Map(), { t1: fromWireTopic(topic({ deletes_ms: now + hour })) })).toBe(stale);
  });
});
