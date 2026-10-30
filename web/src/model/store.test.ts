import { describe, expect, it, vi } from "vitest";

// The store reads the page's address, focus, and events when it is made.
vi.hoisted(() => {
  const events = { addEventListener() {}, removeEventListener() {} };
  Object.assign(globalThis, {
    window: { ...events },
    document: { ...events, visibilityState: "visible", hasFocus: () => true, title: "", documentElement: { dataset: {}, style: { setProperty() {}, removeProperty() {} } } },
    location: { hash: "", pathname: "/", search: "" },
  });
});
vi.mock("./speech", () => ({ Speaker: class {}, VoiceMode: class {} }));
vi.mock("./storage", () => ({
  BlobCache: class {},
  base64ToBlob: () => new Blob(),
  blobToBase64: async () => "",
  credentials: { load: () => null, save() {}, clear() {} },
  persistence: { load: async () => undefined, save: async () => {}, clear: async () => {} },
  readLocal: (_name: string, fallback: unknown) => fallback,
  writeLocal() {},
}));

import { AppStore } from "./store";

/** A store whose frames go to `sent` instead of a connection, and which takes frames as if from the server. */
function connected() {
  const store = new AppStore();
  const sent: Record<string, unknown>[] = [];
  Object.assign(store, { session: { send: (frame: Record<string, unknown>) => sent.push(frame) > 0 } });
  const receive = (frame: Record<string, unknown>) => (store as unknown as { handle: (f: Record<string, unknown>) => void }).handle(frame);
  return { store, sent, receive };
}

describe("stopping an agent", () => {
  it("asks Muxscope to stop it instead of sending /stop, reading as stopping until the reply", async () => {
    const { store, sent, receive } = connected();
    const done = store.stopAgent("t1");
    expect(store.stopping.has("t1")).toBe(true);
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ type: "agents", action: "stop", args: { topic: "t1" } });
    expect(sent.some((frame) => frame.type === "send")).toBe(false);
    receive({ type: "agents_result", request: sent[0].request, action: "stop", ok: true, value: {} });
    expect(await done).toEqual({ kind: "done", value: {} });
    expect(store.stopping.has("t1")).toBe(false);
    // The chat's topic event says it exited; success needs no toast.
    expect(store.toast).toBeUndefined();
  });

  it("shows a refusal or an unknown outcome, and never resends", async () => {
    const { store, sent, receive } = connected();
    const refused = store.stopAgent("t1");
    receive({ type: "agents_result", request: sent[0].request, action: "stop", ok: false, uncertain: false, message: "Answer the question first. Nothing was stopped." });
    expect(await refused).toMatchObject({ kind: "failed" });
    expect(store.toast).toMatchObject({ text: "Answer the question first. Nothing was stopped.", error: true });
    const unknown = store.stopAgent("t1");
    receive({ type: "agents_result", request: sent[1].request, action: "stop", ok: false, uncertain: true, message: "The core did not answer." });
    expect(await unknown).toMatchObject({ kind: "uncertain" });
    expect(store.toast?.error).toBe(true);
    expect(store.toast?.text).toContain("The core did not answer.");
    expect(sent).toHaveLength(2);
    expect(store.stopping.size).toBe(0);
  });

  it("fails offline without sending anything", async () => {
    const store = new AppStore();
    expect(await store.stopAgent("t1")).toMatchObject({ kind: "failed" });
    expect(store.toast?.error).toBe(true);
    expect(store.stopping.size).toBe(0);
  });
});

describe("chat pictures", () => {
  it("sets an emoji, an image as plain base64, or removes the picture, through the agents request", async () => {
    const { store, sent, receive } = connected();
    const answer = (index: number) => receive({ type: "agents_result", request: sent[index].request, action: "avatar", ok: true, value: {} });
    const emoji = store.setAvatar("t1", { emoji: "🦊" });
    answer(0);
    expect(await emoji).toBe(true);
    const image = store.setAvatar("t1", { image: "data:image/jpeg;base64,/9j/4AAQ", mime: "image/jpeg" });
    answer(1);
    expect(await image).toBe(true);
    const removed = store.setAvatar("master", null);
    answer(2);
    expect(await removed).toBe(true);
    expect(sent.map(({ type, action, args }) => ({ type, action, args }))).toEqual([
      { type: "agents", action: "avatar", args: { topic: "t1", emoji: "🦊" } },
      { type: "agents", action: "avatar", args: { topic: "t1", image: "/9j/4AAQ", mime: "image/jpeg" } },
      { type: "agents", action: "avatar", args: { topic: "master" } },
    ]);
    expect(store.toast).toBeUndefined();
  });

  it("shows a refused picture as an error", async () => {
    const { store, sent, receive } = connected();
    const refused = store.setAvatar("t1", { emoji: "🦊" });
    receive({ type: "error", code: "request", request: "agents", id: sent[0].request, message: "A chat picture must be at most 512 KiB" });
    expect(await refused).toBe(false);
    expect(store.toast).toMatchObject({ text: "A chat picture must be at most 512 KiB", error: true });
  });
});

describe("slash commands", () => {
  const list = { live: true, commands: [{ name: "compact", description: "Free up context", hint: null, source: "builtin" }] };
  const commandRequests = (sent: Record<string, unknown>[]) => sent.filter((frame) => frame.type === "agents" && frame.action === "commands");
  const online = (store: AppStore, kind: "online" | "connecting") => (store as unknown as { linkChanged: (s: { kind: string }) => void }).linkChanged({ kind });

  it("asks once per chat and reuses the list for ten minutes", async () => {
    vi.useFakeTimers();
    try {
      const { store, sent, receive } = connected();
      const loading = store.loadCommands("t1");
      expect(store.commands.get("t1")).toEqual({ loading: true });
      void store.loadCommands("t1");
      expect(commandRequests(sent)).toHaveLength(1);
      expect(commandRequests(sent)[0]).toMatchObject({ args: { topic: "t1" } });
      receive({ type: "agents_result", request: commandRequests(sent)[0].request, action: "commands", ok: true, value: list });
      await loading;
      expect(store.commands.get("t1")).toMatchObject({ loading: false, list: { live: true, commands: [{ name: "compact" }] } });
      vi.advanceTimersByTime(9 * 60_000);
      await store.loadCommands("t1");
      expect(commandRequests(sent)).toHaveLength(1);
      // Another chat has its own list.
      void store.loadCommands("t2");
      expect(commandRequests(sent)).toHaveLength(2);
      // Past ten minutes it asks again, showing the old list until the new one comes.
      vi.advanceTimersByTime(2 * 60_000);
      void store.loadCommands("t1");
      expect(commandRequests(sent)).toHaveLength(3);
      expect(store.commands.get("t1")).toMatchObject({ loading: true, list: { commands: [{ name: "compact" }] } });
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows nothing when refused, without a toast, and asks again next time", async () => {
    const { store, sent, receive } = connected();
    const refused = store.loadCommands("t1");
    receive({ type: "agents_result", request: commandRequests(sent)[0].request, action: "commands", ok: false, message: "That chat has no conversation" });
    await refused;
    expect(store.commands.get("t1")).toEqual({ loading: false });
    expect(store.toast).toBeUndefined();
    void store.loadCommands("t1");
    expect(commandRequests(sent)).toHaveLength(2);
  });

  it("drops every list on a new connection, and a reply from the old one", async () => {
    const { store, sent, receive } = connected();
    const first = store.loadCommands("t1");
    receive({ type: "agents_result", request: commandRequests(sent)[0].request, action: "commands", ok: true, value: list });
    await first;
    const pending = store.loadCommands("t2");
    online(store, "connecting");
    online(store, "online");
    await pending;
    expect(store.commands.size).toBe(0);
    void store.loadCommands("t1");
    expect(commandRequests(sent)).toHaveLength(3);
  });
});
