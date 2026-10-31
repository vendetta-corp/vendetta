import { afterEach, describe, expect, it, vi } from "vitest";

// The stores open IndexedDB when made, which tests have none of.
vi.mock("idb-keyval", () => ({ createStore: () => ({}), del: vi.fn(), get: vi.fn(), set: vi.fn(), clear: vi.fn(), keys: vi.fn() }));

import { canvasMode } from "../kit/canvas";
import { readLocal, writeLocal } from "./storage";

describe("the canvas's chosen view in this browser", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("is kept under the app's prefix and read back", () => {
    const saved = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => saved.get(key) ?? null,
      setItem: (key: string, value: string) => saved.set(key, value),
      removeItem: (key: string) => saved.delete(key),
    });
    expect(canvasMode(readLocal("canvasMode", "chat"))).toBe("chat");
    writeLocal("canvasMode", "terminal");
    expect(saved.get("muxscope.canvasMode")).toBe('"terminal"');
    expect(canvasMode(readLocal("canvasMode", "chat"))).toBe("terminal");
    saved.set("muxscope.canvasMode", "not json");
    expect(canvasMode(readLocal("canvasMode", "chat"))).toBe("chat");
  });

  it("is the chat where storage refuses, as in a private window, and saving never throws", () => {
    const refuse = () => {
      throw new Error("The operation is insecure");
    };
    vi.stubGlobal("localStorage", { getItem: refuse, setItem: refuse, removeItem: refuse });
    expect(canvasMode(readLocal("canvasMode", "chat"))).toBe("chat");
    expect(() => writeLocal("canvasMode", "terminal")).not.toThrow();
  });
});
