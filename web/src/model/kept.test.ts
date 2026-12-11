import { beforeAll, describe, expect, it, vi } from "vitest";
import type { KeptCopy } from "../kit/media";
import { KEPT_TRIES, type KeptBackend, KeptMedia, type Piece, backoff, rangeAnswer } from "./kept";

beforeAll(() => {
  let n = 0;
  globalThis.URL.createObjectURL ??= () => `blob:test/${++n}`;
  globalThis.URL.revokeObjectURL ??= () => {};
});

function memory(): KeptBackend & { copies: Map<string, { data: Blob; used: number }> } {
  const copies = new Map<string, { data: Blob; used: number }>();
  return {
    copies,
    read: async (id) => copies.get(id),
    write: async (id, value) => void copies.set(id, value),
    use: async (id, used) => {
      const c = copies.get(id);
      if (c) c.used = used;
    },
    remove: async (id) => void copies.delete(id),
    list: async (): Promise<KeptCopy[]> => [...copies].map(([id, c]) => ({ id, bytes: c.data.size, used: c.used })),
    clear: async () => copies.clear(),
  };
}

const bytes = (n: number) => new Blob([new Uint8Array(n)], { type: "video/mp4" });
const blob = (id: string, size: number) => ({ id, mime: "video/mp4", size });
/** A whole answer of `n` bytes. */
const whole = (n: number): Piece => ({ answer: "restart", data: bytes(n) });
const fast = { backoffMs: 1, pauseMs: 2 };

describe("KeptMedia", () => {
  it("keeps a whole download once, and plays it after with no request", async () => {
    const backend = memory();
    let downloads = 0;
    const kept = new KeptMedia({ backend, download: async () => (downloads++, whole(10)) });
    expect(await kept.url(blob("a", 10))).toBeUndefined();
    const [one, two] = [kept.keep(blob("a", 10), "u"), kept.keep(blob("a", 10), "u")];
    expect(await one).toBe(true);
    expect(await two).toBe(true);
    expect(downloads).toBe(1);
    const url = await kept.url(blob("a", 10));
    expect(url).toMatch(/^blob:/);
    expect(await kept.url(blob("a", 10))).toBe(url);
    expect(await kept.keep(blob("a", 10), "u")).toBe(true);
    expect(downloads).toBe(1);
  });

  it("keeps nothing of a download whose size is not the blob's, and drops a stored copy that is not", async () => {
    const backend = memory();
    const kept = new KeptMedia({ backend, ...fast, download: async () => whole(9) });
    expect(await kept.keep(blob("a", 10), "u")).toBe(false);
    expect(backend.copies.size).toBe(0);
    backend.copies.set("b", { data: bytes(5), used: 0 });
    expect(await kept.url(blob("b", 6))).toBeUndefined();
    expect(backend.copies.has("b")).toBe(false);
  });

  it("drops the least recently used over the cap, never one playing", async () => {
    const backend = memory();
    let now = 0;
    const kept = new KeptMedia({ backend, cap: 25, download: async () => whole(10), now: () => ++now });
    await kept.keep(blob("a", 10), "u");
    await kept.keep(blob("b", 10), "u");
    kept.opened("a");
    await kept.keep(blob("c", 10), "u");
    expect([...backend.copies.keys()].sort()).toEqual(["a", "c"]);
    kept.closed("a");
    // Used just now: c is older.
    await kept.url(blob("a", 10));
    await kept.keep(blob("d", 10), "u");
    expect([...backend.copies.keys()].sort()).toEqual(["a", "d"]);
  });

  it("keeps nothing from a download that finishes after a clear", async () => {
    const backend = memory();
    let finish: (piece: Piece) => void = () => {};
    const kept = new KeptMedia({ backend, download: () => new Promise((resolve) => (finish = resolve)) });
    const keeping = kept.keep(blob("a", 10), "u");
    await Promise.resolve();
    await Promise.resolve();
    await kept.clear();
    finish(whole(10));
    expect(await keeping).toBe(false);
    expect(backend.copies.size).toBe(0);
  });

  it("goes on from what came when a try is cut, asking for a new URL, to the exact bytes", async () => {
    const backend = memory();
    const source = new Uint8Array(30).map((_, i) => i);
    const asked: [string, number][] = [];
    let n = 0;
    const kept = new KeptMedia({
      backend,
      ...fast,
      download: async (url, from) => {
        asked.push([url, from]);
        // Each try carries 12 bytes before the link drops.
        return { answer: "append", data: new Blob([source.slice(from, from + 12)]) };
      },
    });
    expect(await kept.keep(blob("a", 30), "u0", async () => `u${++n}`)).toBe(true);
    expect(asked).toEqual([["u0", 0], ["u1", 12], ["u2", 24]]);
    const copy = new Uint8Array(await backend.copies.get("a")!.data.arrayBuffer());
    expect([...copy]).toEqual([...source]);
  });

  it("stops after tries that add nothing, and a whole answer starts again", async () => {
    const backend = memory();
    let tries = 0;
    const failing = new KeptMedia({ backend, ...fast, download: async () => (tries++, { answer: "refused", data: new Blob() }) });
    expect(await failing.keep(blob("a", 10), "u")).toBe(false);
    expect(tries).toBe(KEPT_TRIES);
    const answers: Piece[] = [{ answer: "append", data: bytes(4) }, whole(10)];
    const restarted = new KeptMedia({ backend, ...fast, download: async () => answers.shift()! });
    expect(await restarted.keep(blob("b", 10), "u")).toBe(true);
    expect(backend.copies.get("b")!.data.size).toBe(10);
  });

  it("waits while its stream is short of data, the try aborted and not a failure", async () => {
    const backend = memory();
    const signals: AbortSignal[] = [];
    const kept = new KeptMedia({
      backend,
      ...fast,
      download: (_url, from, signal) => {
        signals.push(signal);
        if (signals.length > 1) return Promise.resolve({ answer: "append", data: bytes(10 - from) });
        // The first try hangs until aborted, having carried 3 bytes.
        return new Promise((resolve) => signal.addEventListener("abort", () => resolve({ answer: "append", data: bytes(3) })));
      },
    });
    const keeping = kept.keep(blob("a", 10), "u");
    await vi.waitFor(() => expect(signals).toHaveLength(1));
    kept.hold("a", true);
    await vi.waitFor(() => expect(signals[0].aborted).toBe(true));
    // sleep-ok: a window in which a held download must not start again.
    await new Promise((r) => setTimeout(r, 40));
    expect(signals.length).toBe(1);
    expect(signals[0].aborted).toBe(true);
    kept.hold("a", false);
    expect(await keeping).toBe(true);
    expect(signals.length).toBe(2);
  });

  it("reads a range answer as iOS does", () => {
    expect(rangeAnswer(206, "bytes 12-29/30", 12)).toBe("append");
    expect(rangeAnswer(206, "bytes 0-29/30", 12)).toBe("refused");
    expect(rangeAnswer(206, null, 0)).toBe("refused");
    expect(rangeAnswer(200, null, 12)).toBe("restart");
    expect(rangeAnswer(503, null, 0)).toBe("refused");
    expect([1, 2, 3, 4, 5].map(backoff)).toEqual([1, 2, 4, 8, 8]);
  });
});
