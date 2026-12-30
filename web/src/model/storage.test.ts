import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";

type StoreRef = { name: string };
const { stores, writeOps, deleteOps } = vi.hoisted(() => ({
  stores: new Map<string, Map<string, unknown>>(),
  writeOps: [] as [string, unknown][][],
  deleteOps: [] as string[][],
}));

// IndexedDB as idb-keyval sees it, one map per store, recording each batch write and delete.
vi.mock("idb-keyval", () => {
  const of = (store: StoreRef) => {
    let map = stores.get(store.name);
    if (!map) {
      map = new Map();
      stores.set(store.name, map);
    }
    return map;
  };
  return {
    createStore: (db: string): StoreRef => ({ name: db }),
    get: async (key: string, store: StoreRef) => of(store).get(key),
    set: async (key: string, value: unknown, store: StoreRef) => {
      writeOps.push([[key, value]]);
      of(store).set(key, value);
    },
    setMany: async (items: [string, unknown][], store: StoreRef) => {
      writeOps.push(items);
      for (const [k, v] of items) of(store).set(k, v);
    },
    del: async (key: string, store: StoreRef) => {
      deleteOps.push([key]);
      of(store).delete(key);
    },
    delMany: async (keyList: string[], store: StoreRef) => {
      deleteOps.push(keyList);
      for (const k of keyList) of(store).delete(k);
    },
    clear: async (store: StoreRef) => of(store).clear(),
    keys: async (store: StoreRef) => [...of(store).keys()],
    entries: async (store: StoreRef) => [...of(store).entries()],
  };
});

import * as chat from "../kit/chatState";
import { createPersistence, heldSends, readLocal, writeLocal } from "./storage";

describe("a choice kept in this browser", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("is kept under the app's prefix and read back", () => {
    const saved = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => saved.get(key) ?? null,
      setItem: (key: string, value: string) => saved.set(key, value),
      removeItem: (key: string) => saved.delete(key),
    });
    expect(readLocal("homeTab", "chats")).toBe("chats");
    writeLocal("homeTab", "projects");
    expect(saved.get("vendetta.homeTab")).toBe('"projects"');
    expect(readLocal("homeTab", "chats")).toBe("projects");
    saved.set("vendetta.homeTab", "not json");
    expect(readLocal("homeTab", "chats")).toBe("chats");
  });

  it("is the default where storage refuses, as in a private window, and saving never throws", () => {
    const refuse = () => {
      throw new Error("The operation is insecure");
    };
    vi.stubGlobal("localStorage", { getItem: refuse, setItem: refuse, removeItem: refuse });
    expect(readLocal("homeTab", "chats")).toBe("chats");
    expect(() => writeLocal("homeTab", "projects")).not.toThrow();
  });
});

describe("the owner's sends kept beside the chats", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("are kept before the page can end, each on its own", () => {
    const saved: Record<string, string> = {};
    vi.stubGlobal("localStorage", Object.defineProperties(saved, {
      getItem: { value: (key: string) => saved[key] ?? null },
      setItem: { value: (key: string, value: string) => void (saved[key] = value) },
      removeItem: { value: (key: string) => void delete saved[key] },
    }));
    writeLocal("other.held.x", "another server's");
    heldSends.keep({ a: '{"text":"one"}', b: '{"text":"two"}' });
    expect(heldSends.load()).toEqual({ a: '{"text":"one"}', b: '{"text":"two"}' });
    heldSends.drop(["a"]);
    expect(heldSends.load()).toEqual({ b: '{"text":"two"}' });
  });
});

function sampleState(): chat.ChatState {
  const topic = (id: string, title: string) => ({ id, title, state: "idle", manager: false, muted: false, kept: false, ephemeral: false, reload_pending: false, read: "0", created_ms: 1 });
  const msg = (id: string, topicId: string | undefined, text: string) => ({ id, ...(topicId ? { topic: topicId } : {}), from: "agent", ts: 1000, kind: "text", format: "plain", text, blobs: [] });
  let [state] = chat.apply(chat.emptyState(), {
    type: "snapshot",
    epoch: "e1",
    seq: 5,
    groups: [],
    topics: [topic("t1", "One"), topic("t2", "Two")],
    messages: [msg("1", undefined, "root msg"), msg("2", "t1", "chat one"), msg("3", "t2", "chat two")],
    root_read: "0",
  });
  return state;
}

describe("split chat persistence", () => {
  const store = { name: "test-state" } as unknown as Parameters<typeof createPersistence>[0];
  const kv = () => stores.get("test-state") ?? new Map<string, unknown>();
  const writtenKeys = () => writeOps.flatMap((batch) => batch.map(([k]) => k));
  const deletedKeys = () => deleteOps.flat();
  const clearOps = () => {
    writeOps.length = 0;
    deleteOps.length = 0;
  };

  beforeEach(() => {
    for (const m of stores.values()) m.clear();
    clearOps();
  });

  it("stores meta and each chat under its own key and restores them", async () => {
    const p = createPersistence(store);
    const state = sampleState();
    await p.save(state);

    expect([...kv().keys()].sort()).toEqual(["chat:", "chat:t1", "chat:t2", "meta"]);
    expect(kv().has("chat")).toBe(false);

    const restored = await createPersistence(store).load();
    expect(restored).toEqual(state);
  });

  it("does not rewrite unchanged chats or metadata on subsequent flushes", async () => {
    const p = createPersistence(store);
    const state = sampleState();
    await p.save(state);
    clearOps();

    // Flushing the identical state writes nothing at all.
    await p.save(state);
    expect(writeOps).toHaveLength(0);
    expect(deleteOps).toHaveLength(0);
  });

  it("writes only the touched chat's key when a change touches one chat", async () => {
    const p = createPersistence(store);
    let state = sampleState();
    await p.save(state);
    clearOps();

    // Local outgoing message changes only t1's Message[], leaving meta and other chats untouched.
    state = chat.addOutgoing(state, { clientId: "c1", topic: "t1", text: "hi", kind: "text", blobs: [] });
    await p.save(state);
    expect(writtenKeys()).toEqual(["chat:t1"]);
    expect(deletedKeys()).toEqual([]);
    clearOps();

    // Server frame for t1 with a new seq writes only meta and chat:t1, never chat:t2 or chat:.
    [state] = chat.apply(state, { type: "message", seq: 6, message: { id: "10", topic: "t1", from: "agent", ts: 2000, kind: "text", format: "plain", text: "reply", blobs: [] } });
    await p.save(state);
    expect(writtenKeys().sort()).toEqual(["chat:t1", "meta"]);
    expect(deletedKeys()).toEqual([]);
    clearOps();

    // A frame that leaves ChatState unchanged (pong) writes nothing.
    [state] = chat.apply(state, { type: "pong" });
    await p.save(state);
    expect(writeOps).toHaveLength(0);
  });

  it("deletes keys of removed chats", async () => {
    const p = createPersistence(store);
    let state = sampleState();
    await p.save(state);
    clearOps();

    [state] = chat.apply(state, { type: "topic_deleted", seq: 6, topic: "t2" });
    await p.save(state);

    expect(writtenKeys()).toEqual(["meta"]);
    expect(deletedKeys().sort()).toEqual(["chat:t2"]);
    expect(kv().has("chat:t2")).toBe(false);
    expect(await createPersistence(store).load()).toEqual(state);
  });

  it("drops the old single chat key and incompatible versions while keeping keptVoice", async () => {
    kv().set("keptVoice", [{ clientId: "k1", blobs: [], at: 1 }]);
    kv().set("chat", { version: 3, meta: "{}", chats: {} });
    stores.set("test-state", kv());

    // Old single key alone is ignored and dropped without migration.
    const p = createPersistence(store);
    expect(await p.load()).toBeUndefined();
    expect(kv().has("chat")).toBe(false);
    expect(kv().has("keptVoice")).toBe(true);

    // Split layout alongside a leftover single key restores split keys and drops the old one.
    const state = sampleState();
    await p.save(state);
    kv().set("chat", { stale: true });
    const loaded = await createPersistence(store).load();
    await Promise.resolve();
    expect(loaded).toEqual(state);
    expect(kv().has("chat")).toBe(false);
    expect(kv().has("keptVoice")).toBe(true);

    // Incompatible meta version clears split keys and preserves keptVoice.
    kv().set("meta", { version: 2, meta: "{}" });
    expect(await createPersistence(store).load()).toBeUndefined();
    await Promise.resolve();
    expect([...kv().keys()]).toEqual(["keptVoice"]);
  });

  it("clears split state keys without touching keptVoice", async () => {
    const p = createPersistence(store);
    await p.save(sampleState());
    kv().set("keptVoice", [{ clientId: "k1", blobs: [], at: 1 }]);
    await p.clear();
    expect([...kv().keys()]).toEqual(["keptVoice"]);
  });
});
