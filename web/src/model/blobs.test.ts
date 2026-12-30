import { beforeEach, describe, expect, it, vi } from "vitest";

/** IndexedDB as idb-keyval sees it, one map per store, which tests read directly. */
const { stores } = vi.hoisted(() => ({ stores: new Map<string, Map<string, unknown>>() }));
vi.mock("idb-keyval", () => {
  const of = (store: { name: string }) => {
    if (!stores.has(store.name)) stores.set(store.name, new Map());
    return stores.get(store.name)!;
  };
  return {
    createStore: (db: string) => ({ name: db }),
    get: async (key: string, store: { name: string }) => of(store).get(key),
    set: async (key: string, value: unknown, store: { name: string }) => {
      // Written after the call returns, as IndexedDB does.
      await undefined;
      of(store).set(key, value);
    },
    del: async (key: string, store: { name: string }) => void of(store).delete(key),
    clear: async (store: { name: string }) => of(store).clear(),
    keys: async (store: { name: string }) => [...of(store).keys()],
    entries: async (store: { name: string }) => [...of(store).entries()],
  };
});

import { BlobCache, DOWNLOADS_LIMIT, overLimit, persistStorage } from "./storage";

const downloads = () => stores.get("vendetta-blobs.new") ?? new Map();
const outbox = () => stores.get("vendetta-outbox.new") ?? new Map();
const index = () => stores.get("vendetta-blob-index.new") ?? new Map();
const bytes = (n: number) => new Blob([new Uint8Array(n)]);
// sleep-ok: no delay, one turn of the event loop for pending promise chains.
const settle = () => new Promise((resolve) => setTimeout(resolve));

beforeEach(() => {
  for (const store of stores.values()) store.clear();
  vi.stubGlobal("URL", { createObjectURL: () => "blob:x", revokeObjectURL() {} });
});

describe("the download bound", () => {
  it("is 256 MiB, least recently used going first", () => {
    expect(DOWNLOADS_LIMIT).toBe(256 * 1024 * 1024);
    const used = (size: number, at: number) => ({ size, used: at });
    expect(overLimit([["a", used(40, 3)], ["b", used(40, 1)], ["c", used(40, 2)]], 100)).toEqual(["b"]);
    expect(overLimit([["a", used(40, 3)], ["b", used(40, 1)], ["c", used(40, 2)]], 40)).toEqual(["b", "c"]);
    expect(overLimit([["a", used(40, 3)]], 100)).toEqual([]);
  });
});

describe("attachments in this browser", () => {
  it("keep uploads not yet sent apart from downloads, never bounded", async () => {
    const cache = new BlobCache(100);
    cache.store("local-c1-0", bytes(500));
    cache.store("b1", bytes(60));
    await settle();
    expect([...outbox().keys()]).toEqual(["local-c1-0"]);
    expect([...downloads().keys()]).toEqual(["b1"]);
    await cache.prune();
    expect(outbox().has("local-c1-0")).toBe(true);
    expect(await cache.blob("local-c1-0")).toBeDefined();
  });

  it("forget the least recently used downloads past the bound", async () => {
    vi.useFakeTimers();
    const cache = new BlobCache(100);
    cache.store("old", bytes(60));
    await vi.advanceTimersByTimeAsync(10);
    cache.store("read", bytes(30));
    await vi.advanceTimersByTimeAsync(10);
    cache.store("new", bytes(30));
    await vi.advanceTimersByTimeAsync(10);
    // Reading one makes it the last to go.
    await cache.blob("old");
    await vi.advanceTimersByTimeAsync(10);
    cache.store("newest", bytes(30));
    await vi.advanceTimersByTimeAsync(2100);
    vi.useRealTimers();
    expect([...downloads().keys()].sort()).toEqual(["newest", "old"]);
    expect([...index().keys()].sort()).toEqual(["newest", "old"]);
  });

  it("count downloads the index never saw", async () => {
    downloads().set("untracked", bytes(80));
    stores.set("vendetta-blobs.new", downloads());
    const cache = new BlobCache(100);
    cache.store("fresh", bytes(50));
    await settle();
    await cache.prune();
    expect([...downloads().keys()]).toEqual(["fresh"]);
  });

  it("keep a voice note until Vendetta has it, then bound it as a download", async () => {
    const cache = new BlobCache(100);
    cache.store("b9", bytes(10), true);
    await settle();
    expect(outbox().has("b9")).toBe(true);
    await cache.unkeep("b9");
    expect(outbox().has("b9")).toBe(false);
    expect(downloads().has("b9")).toBe(true);
    expect(index().get("b9")).toMatchObject({ size: 10 });
  });

  it("say once an upload's bytes are kept", async () => {
    const cache = new BlobCache(100);
    cache.store("local-c3-0", bytes(5));
    expect(outbox().has("local-c3-0")).toBe(false);
    await cache.stored(["local-c3-0", "local-other-0"]);
    expect(outbox().has("local-c3-0")).toBe(true);
  });

  it("forget an attachment wherever it is kept", async () => {
    const cache = new BlobCache(100);
    cache.store("local-c2-0", bytes(5));
    cache.store("b2", bytes(5));
    await settle();
    cache.remove("local-c2-0");
    cache.remove("b2");
    await settle();
    expect(outbox().size + downloads().size + index().size).toBe(0);
  });

  it("clear everything on unpairing", async () => {
    const cache = new BlobCache(100);
    cache.store("local-c3-0", bytes(5));
    cache.store("b3", bytes(5));
    await settle();
    await cache.clear();
    expect(outbox().size + downloads().size + index().size).toBe(0);
  });
});

describe("persistent storage", () => {
  it("is asked for, and a browser without it reads as not granted", async () => {
    const persist = vi.fn(async () => true);
    vi.stubGlobal("navigator", { storage: { persist } });
    expect(await persistStorage()).toBe(true);
    expect(persist).toHaveBeenCalled();
    vi.stubGlobal("navigator", {});
    expect(await persistStorage()).toBe(false);
  });
});
