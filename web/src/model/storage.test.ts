import { afterEach, describe, expect, it, vi } from "vitest";

// The stores open IndexedDB when made, which tests have none of.
vi.mock("idb-keyval", () => ({ createStore: () => ({}), del: vi.fn(), get: vi.fn(), set: vi.fn(), clear: vi.fn(), keys: vi.fn() }));

import { readLocal, writeLocal } from "./storage";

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
    expect(saved.get("muxscope.homeTab")).toBe('"projects"');
    expect(readLocal("homeTab", "chats")).toBe("projects");
    saved.set("muxscope.homeTab", "not json");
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
