import { beforeAll, describe, expect, it } from "vitest";
import type { KeptCopy } from "../kit/media";
import { type KeptBackend, KeptMedia } from "./kept";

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

describe("KeptMedia", () => {
  it("keeps a whole download once, and plays it after with no request", async () => {
    const backend = memory();
    let downloads = 0;
    const kept = new KeptMedia({ backend, download: async () => (downloads++, bytes(10)) });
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
    const kept = new KeptMedia({ backend, download: async () => bytes(9) });
    expect(await kept.keep(blob("a", 10), "u")).toBe(false);
    expect(backend.copies.size).toBe(0);
    backend.copies.set("b", { data: bytes(5), used: 0 });
    expect(await kept.url(blob("b", 6))).toBeUndefined();
    expect(backend.copies.has("b")).toBe(false);
  });

  it("drops the least recently used over the cap, never one playing", async () => {
    const backend = memory();
    let now = 0;
    const kept = new KeptMedia({ backend, cap: 25, download: async () => bytes(10), now: () => ++now });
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
    let finish: (b: Blob) => void = () => {};
    const kept = new KeptMedia({ backend, download: () => new Promise((resolve) => (finish = resolve)) });
    const keeping = kept.keep(blob("a", 10), "u");
    await Promise.resolve();
    await Promise.resolve();
    await kept.clear();
    finish(bytes(10));
    expect(await keeping).toBe(false);
    expect(backend.copies.size).toBe(0);
  });
});
