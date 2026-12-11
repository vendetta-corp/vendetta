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
/** What `keptVoice` saved, as storage would hold it, and blobs the store forgot. */
const { keptSaves, removedBlobs } = vi.hoisted(() => ({ keptSaves: [] as { clientId: string; message?: string; blobs: string[]; topic?: string; at: number }[][], removedBlobs: [] as string[] }));

vi.mock("./storage", () => ({
  BlobCache: class {
    store() {
      return "";
    }
    remove(id: string) {
      removedBlobs.push(id);
    }
    async blob() {
      return undefined;
    }
    url() {
      return undefined;
    }
    async load() {
      return undefined;
    }
    async prune() {}
    async unkeep() {}
  },
  persistStorage: async () => true,
  keptVoice: { load: async () => [], save: async (value: (typeof keptSaves)[number]) => void keptSaves.push(structuredClone(value)) },
  base64ToBlob: () => new Blob(),
  blobToBase64: async () => "",
  credentials: { load: () => null, save() {}, clear() {} },
  persistence: { load: async () => undefined, save: async () => {}, clear: async () => {} },
  readLocal: (_name: string, fallback: unknown) => fallback,
  writeLocal: vi.fn(),
}));

import { writeLocal } from "./storage";
import { AppStore, UNCONFIRMED, appLink, parseRoute, routePath } from "./store";
import { uiBusyKey } from "./slices/ui";
import { parseProviderItems } from "../kit/providers";

/** A store whose frames go to `sent` instead of a connection, and which takes frames as if from the server. */
function connected() {
  const store = new AppStore();
  const sent: Record<string, unknown>[] = [];
  Object.assign(store, { session: { send: (frame: Record<string, unknown>) => sent.push(frame) > 0, sendChecked: async (frame: Record<string, unknown>) => (sent.push(frame), "written") } });
  const receive = (frame: Record<string, unknown>) => (store as unknown as { handle: (f: Record<string, unknown>) => void }).handle(frame);
  return { store, sent, receive };
}

describe("stops and interrupts", () => {
  const link = (store: AppStore, kind: "online" | "connecting") => (store as unknown as { linkChanged: (s: { kind: string }) => void }).linkChanged({ kind });
  const asked = (sent: Record<string, unknown>[], action: string) => sent.filter((frame) => frame.type === "agents" && frame.action === action);

  it("go again once, under their own request, when their connection drops unanswered", async () => {
    for (const action of ["stop", "interrupt"] as const) {
      const { store, sent, receive } = connected();
      const done = action === "stop" ? store.stopAgent("t1") : store.interruptAgent("t1");
      link(store, "connecting");
      link(store, "online");
      expect(asked(sent, action).map((frame) => frame.request)).toEqual([asked(sent, action)[0].request, asked(sent, action)[0].request]);
      receive({ type: "agents_result", request: asked(sent, action)[0].request, action, ok: true, value: {} });
      expect(await done).toMatchObject({ kind: "done" });
    }
  });

  it("read as unknown when the one sent again goes unanswered too", async () => {
    const { store, sent } = connected();
    const done = store.stopAgent("t1");
    link(store, "connecting");
    link(store, "online");
    link(store, "connecting");
    expect(await done).toMatchObject({ kind: "uncertain" });
    link(store, "online");
    expect(asked(sent, "stop")).toHaveLength(2);
  });

  it("other changes are never sent again on their own", async () => {
    const { store, sent } = connected();
    const done = store.call("agents", "rename", { topic: "t1", title: "X" });
    link(store, "connecting");
    expect(await done).toMatchObject({ kind: "uncertain" });
    link(store, "online");
    expect(asked(sent, "rename")).toHaveLength(1);
  });
});

describe("presses", () => {
  it("carry a request of their own, which a retry of the same press reuses", () => {
    const { store, sent } = connected();
    const message = { id: "m1", topic: "t1" } as Parameters<AppStore["press"]>[1];
    store.press({ text: "Yes", data: "y" }, message);
    store.press({ text: "Yes", data: "y" }, message);
    store.press({ text: "Yes", data: "y" }, message, undefined, "r-1");
    expect(sent.map((frame) => frame.request)).toEqual([expect.any(String), expect.any(String), "r-1"]);
    expect(sent[0].request).not.toEqual(sent[1].request);
  });
});

describe("stopping an agent", () => {
  it("asks Vendetta to stop it instead of sending /stop, reading as stopping until the reply", async () => {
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

  it("takes a Stop the agent outlived as done: its topic shows it stopping, with no toast", async () => {
    const { store, sent, receive } = connected();
    const done = store.stopAgent("t1");
    receive({ type: "agents_result", request: sent[0].request, action: "stop", ok: true, value: { stopping: true } });
    expect(await done).toEqual({ kind: "done", value: { stopping: true } });
    expect(store.stopping.has("t1")).toBe(false);
    expect(store.toast).toBeUndefined();
  });

  it("force stops the run a Stop reached, reading as busy until the reply, and shows a refusal", async () => {
    const { store, sent, receive } = connected();
    const done = store.forceStopAgent("t1");
    expect(store.forceStopping.has("t1")).toBe(true);
    expect(sent[0]).toMatchObject({ type: "agents", action: "force_stop", args: { topic: "t1" } });
    receive({ type: "agents_result", request: sent[0].request, action: "force_stop", ok: true, value: {} });
    expect(await done).toEqual({ kind: "done", value: {} });
    expect(store.forceStopping.size).toBe(0);
    expect(store.toast).toBeUndefined();
    const refused = store.forceStopAgent("t1");
    receive({ type: "agents_result", request: sent[1].request, action: "force_stop", ok: false, uncertain: false, message: "This chat's agent is a new run. Nothing was stopped." });
    expect(await refused).toMatchObject({ kind: "failed" });
    expect(store.toast).toMatchObject({ text: "This chat's agent is a new run. Nothing was stopped.", error: true });
    expect(sent).toHaveLength(2);
  });

  it("fails offline without sending anything", async () => {
    const store = new AppStore();
    expect(await store.stopAgent("t1")).toMatchObject({ kind: "failed" });
    expect(store.toast?.error).toBe(true);
    expect(store.stopping.size).toBe(0);
  });
});

describe("interrupting an agent's turn", () => {
  it("asks Vendetta to interrupt it, reading as interrupting until the reply", async () => {
    const { store, sent, receive } = connected();
    const done = store.interruptAgent("t1");
    expect(store.interrupting.has("t1")).toBe(true);
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ type: "agents", action: "interrupt", args: { topic: "t1" } });
    receive({ type: "agents_result", request: sent[0].request, action: "interrupt", ok: true, value: {} });
    expect(await done).toEqual({ kind: "done", value: {} });
    expect(store.interrupting.has("t1")).toBe(false);
    // The chat's topic event shows it ready; success needs no toast.
    expect(store.toast).toBeUndefined();
  });

  it("shows a refusal or an unknown outcome, and never resends", async () => {
    const { store, sent, receive } = connected();
    const refused = store.interruptAgent("t1");
    receive({ type: "agents_result", request: sent[0].request, action: "interrupt", ok: false, uncertain: false, message: "The agent isn't working on a turn. Nothing was interrupted." });
    expect(await refused).toMatchObject({ kind: "failed" });
    expect(store.toast).toMatchObject({ text: "The agent isn't working on a turn. Nothing was interrupted.", error: true });
    const unknown = store.interruptAgent("t1");
    receive({ type: "agents_result", request: sent[1].request, action: "interrupt", ok: false, uncertain: true, message: "The core did not answer." });
    expect(await unknown).toMatchObject({ kind: "uncertain" });
    expect(store.toast?.error).toBe(true);
    expect(store.toast?.text).toContain("The core did not answer.");
    expect(sent).toHaveLength(2);
    expect(store.interrupting.size).toBe(0);
  });

  it("fails offline without sending anything", async () => {
    const store = new AppStore();
    expect(await store.interruptAgent("t1")).toMatchObject({ kind: "failed" });
    expect(store.toast?.error).toBe(true);
    expect(store.interrupting.size).toBe(0);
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

describe("pages", () => {
  it("sends from a page with its blob, shows its title at once, and settles when Vendetta takes it", async () => {
    const { store, sent, receive } = connected();
    const { clientId, accepted } = store.sendFromPage("t1", " 3 sets of squats ", { blob: "b7", title: "Training log" });
    expect(sent).toEqual([{ type: "send", client_id: clientId, topic: "t1", text: "3 sets of squats", page: "b7" }]);
    expect(store.state.messages.t1[0]).toMatchObject({ page: "Training log", delivery: "sending", text: "3 sets of squats" });
    receive({ type: "sent", client_id: clientId, id: "77" });
    expect(await accepted).toEqual({ kind: "done", value: "77" });
  });

  it("fails a page's send that Vendetta refuses, or that cannot leave, and never resends it", async () => {
    const { store, sent, receive } = connected();
    const refused = store.sendFromPage("t1", "hi", { blob: "b7", title: "Log" });
    receive({ type: "send_failed", client_id: refused.clientId, message: "Unknown page" });
    expect(await refused.accepted).toEqual({ kind: "failed", message: "Unknown page" });
    const offline = new AppStore().sendFromPage("t1", "hi", { blob: "b7", title: "Log" });
    expect(await offline.accepted).toMatchObject({ kind: "failed" });
    expect(await store.sendFromPage("t1", "  ", { blob: "b7", title: "Log" }).accepted).toMatchObject({ kind: "failed" });
    expect(sent).toHaveLength(1);
  });

  it("reads a page's send as uncertain when the connection drops first", async () => {
    const { store } = connected();
    const pending = store.sendFromPage("t1", "hi", { blob: "b7", title: "Log" });
    (store as unknown as { linkChanged: (s: { kind: string }) => void }).linkChanged({ kind: "connecting" });
    expect(await pending.accepted).toMatchObject({ kind: "uncertain" });
  });

  it("pins, unpins, loads, and saves through the page request", async () => {
    const { store, sent, receive } = connected();
    const answer = (index: number, fields: Record<string, unknown> = {}) => receive({ type: "page_result", request: sent[index].request, ok: true, ...fields });
    const pinned = store.pinPage("t1", "b7");
    answer(0);
    expect(await pinned).toBe(true);
    const unpinned = store.unpinPage("t1", "2026-10-31-log");
    answer(1);
    expect(await unpinned).toBe(true);
    const loaded = store.loadPageState("b7");
    answer(2, { data: { sets: [] } });
    expect(await loaded).toEqual({ kind: "done", value: { sets: [] } });
    const saved = store.savePageState("b7", { sets: [8] });
    answer(3);
    expect(await saved).toEqual({ kind: "done", value: null });
    expect(sent.map(({ type, action, args }) => ({ type, action, args }))).toEqual([
      { type: "page", action: "pin", args: { topic: "t1", blob: "b7" } },
      { type: "page", action: "unpin", args: { topic: "t1", page: "2026-10-31-log" } },
      { type: "page", action: "load", args: { blob: "b7" } },
      { type: "page", action: "save", args: { blob: "b7", data: { sets: [8] } } },
    ]);
  });

  it("opens a page by name, bound to its chat, or says why not", async () => {
    const { store, sent, receive } = connected();
    const opening = store.openPageLink("2026-10-31-log");
    expect(sent[0]).toMatchObject({ type: "page", action: "open", args: { page: "2026-10-31-log" } });
    receive({ type: "page_result", request: sent[0].request, ok: true, data: { blob: "b9", title: "Training log", topic: "t7" } });
    expect(await opening).toBe(true);
    expect(store.linkedPage).toEqual({ name: "2026-10-31-log", blob: "b9", title: "Training log", topic: "t7" });
    store.closeLinkedPage();
    const missing = store.openPageLink("gone");
    receive({ type: "page_result", request: sent[1].request, ok: false, message: "No page has that name" });
    expect(await missing).toBe(false);
    expect(store.linkedPage).toBeUndefined();
    expect(store.toast).toMatchObject({ text: "No page has that name", error: true });
  });

  it("shows a refused pin as an error", async () => {
    const { store, sent, receive } = connected();
    const refused = store.pinPage("t1", "b7");
    receive({ type: "page_result", request: sent[0].request, ok: false, message: "A chat keeps at most ten pins" });
    expect(await refused).toBe(false);
    expect(store.toast).toMatchObject({ text: "A chat keeps at most ten pins", error: true });
  });
});

describe("alerts", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  const topic = { id: "t1", title: "coach", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false };
  const alert = (id: string, age: number, sound = "alarm") => ({ id, topic: "t1", from: "agent", ts: Date.now() - age, kind: "text", text: "Start the next set", format: "plain", alert: sound });

  function synced() {
    const connection = connected();
    const played: string[] = [];
    connection.store.alerts.play = (sound) => void played.push(sound);
    connection.receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [topic], messages: [alert("90", 0, "bell")], root_read: "0", queues: [] });
    return { ...connection, played };
  }

  it("sounds an alert that arrives live within a minute, never one from a snapshot or an older one", () => {
    const { store, receive, played } = synced();
    expect(played).toEqual([]);
    receive({ type: "message", seq: 2, message: alert("100", 2_000) });
    expect(played).toEqual(["alarm"]);
    // Elsewhere in the app, a banner says so, tinted by its sound, for 8 s.
    expect(store.alertNotice).toMatchObject({ chat: "coach", sound: "alarm", message: { text: "Start the next set" } });
    expect(store.toast).toBeUndefined();
    receive({ type: "message", seq: 3, message: alert("101", 61_000, "chime") });
    receive({ type: "messages", seq: 4, messages: [{ ...alert("102", 0, "ping"), history: true }] });
    // A catch-up after a reconnect sounds only what is still fresh.
    receive({ type: "events", seq: 6, events: [{ type: "message", seq: 5, message: alert("103", 90_000, "bell") }, { type: "message", seq: 6, message: alert("104", 10_000, "ping") }] });
    expect(played).toEqual(["alarm", "ping"]);
  });

  it("names a root-chat alert's source over other screens, and an agent's alert its chat", () => {
    const { store, receive } = synced();
    const { topic: _, ...root } = alert("120", 0, "bell");
    receive({ type: "message", seq: 2, message: { ...root, origin: { kind: "process", name: "bambu-watch-p1p" } } });
    expect(store.alertNotice).toMatchObject({ chat: "From bambu-watch-p1p", source: true, sound: "bell" });
    receive({ type: "message", seq: 3, message: alert("121", 0, "chime") });
    expect(store.alertNotice).toMatchObject({ chat: "coach", sound: "chime" });
    expect(store.alertNotice?.source).toBeUndefined();
  });

  it("rings a timer once, when the edit that marks it done arrives, and never while it runs", () => {
    const { store, receive, played } = synced();
    const ends = Date.now() + 30_000;
    const timer = (state: string, extra: Record<string, unknown> = {}) => ({ ...alert("110", 0), alert: undefined, ts: Date.now(), text: "Rest", timer: { id: "a1", ends_ms: ends, state }, ...extra });
    receive({ type: "message", seq: 2, message: timer("running") });
    expect(played).toEqual([]);
    expect(store.alertNotice).toBeUndefined();
    receive({ type: "edit", seq: 3, message: timer("done", { alert: "bell", timer: { id: "a1", ends_ms: Date.now() - 500, state: "done" } }) });
    receive({ type: "edit", seq: 4, message: timer("done", { alert: "bell", edited: 1, timer: { id: "a1", ends_ms: Date.now() - 500, state: "done" } }) });
    expect(played).toEqual(["bell"]);
    expect(store.alertNotice).toMatchObject({ chat: "coach", sound: "bell", message: { text: "Rest" } });
  });

  it("cancels a timer by its ID", async () => {
    const { store, sent, receive } = connected();
    const cancelled = store.cancelTimer("a1");
    expect(sent[0]).toMatchObject({ type: "timer", action: "cancel", id: "a1" });
    receive({ type: "timer_result", request: sent[0].request, ok: true });
    expect(await cancelled).toBe(true);
    const late = store.cancelTimer("a1");
    receive({ type: "timer_result", request: sent[1].request, ok: false, message: "That timer already rang" });
    expect(await late).toBe(false);
    expect(store.toast).toMatchObject({ text: "That timer already rang", error: true });
  });

  it("stays quiet when this browser turned alert sounds off", () => {
    const { store, receive, played } = synced();
    store.setAlertSounds(false);
    receive({ type: "message", seq: 2, message: alert("100", 0) });
    expect(played).toEqual([]);
    expect(store.alertNotice?.message.text).toBe("Start the next set");
  });
});

describe("managers and their teams", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  const topic = (id: string, title: string, fields: Record<string, unknown> = {}) => ({ id, title, state: "idle", group: "g1", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

  function synced() {
    const connection = connected();
    connection.receive({
      type: "snapshot",
      epoch: "e",
      seq: 1,
      device: "d",
      features,
      groups: [{ id: "g1", name: "vendetta" }],
      topics: [topic("lead", "Lead", { manager: true }), topic("a", "Alpha", { managers: ["lead"] }), topic("c", "Charlie"), { ...topic("tm", "Master"), master: true }],
      messages: [],
      root_read: "0",
      queues: [],
    });
    return connection;
  }

  it("starts a manager with its team and request, and opens its chat as soon as Vendetta replies with it", async () => {
    const { store, sent, receive } = synced();
    const shown = vi.spyOn(store, "show");
    const started = store.createAgent({ project: "vendetta", cwd: "/p/mux", provider: "claude", manager: true, members: ["a", "c"], task: "  Ship 2.4  " });
    expect(sent[0]).toMatchObject({ type: "agents", action: "create", args: { project: "vendetta", cwd: "/p/mux", provider: "claude", manager: true, members: ["a", "c"], task: "Ship 2.4" } });
    receive({ type: "agents_result", request: sent[0].request, action: "create", ok: true, value: { topic: "new" } });
    expect(await started).toMatchObject({ kind: "done" });
    // Opened before its chat arrives, which shows it starting meanwhile.
    expect(shown).toHaveBeenCalledWith({ kind: "topic", topic: "new" });
    expect([...store.opening]).toEqual(["new"]);
    receive({ type: "topic", seq: 2, topic: { ...topic("new", "New manager", { manager: true }), state: "starting", start: { phase: "launching", since_ms: 1, manager: true } } });
    expect([...store.opening]).toEqual([]);
    expect(store.state.topics.new.start).toEqual({ phase: "launching", since_ms: 1, manager: true });
  });

  it("leaves out an empty team and request", async () => {
    const { store, sent } = synced();
    void store.createAgent({ project: "vendetta", cwd: "/p/mux", manager: true, members: [], task: "  " });
    expect(sent[0].args).toEqual({ project: "vendetta", cwd: "/p/mux", manager: true });
  });

  it("sends a manager's voice note as its request, and no photos", async () => {
    const { store, sent } = synced();
    const photo = { kind: "photo" as const, mime: "image/png", data: new Blob(["p"]) };
    void store.createAgent({ project: "vendetta", cwd: "/p/mux", manager: true, members: [], attachments: [photo], voice: { kind: "voice", mime: "audio/mp4", data: new Blob(["voice"]), fileName: "note.m4a", duration: 2 } });
    await vi.waitFor(() => expect(sent.length).toBe(1));
    expect(sent[0].args).toMatchObject({ manager: true, attachments: [{ kind: "voice", mime: "audio/mp4", duration: 2 }] });
    expect((sent[0].args as { attachments: unknown[] }).attachments).toHaveLength(1);
    expect(sent[0].args).not.toHaveProperty("task");
  });

  it("opens nothing for a refused create, and says why", async () => {
    const { store, sent, receive } = synced();
    const shown = vi.spyOn(store, "show");
    const started = store.createAgent({ project: "vendetta", cwd: "/p/mux", manager: true, members: ["lead"] });
    receive({ type: "agents_result", request: sent[0].request, action: "create", ok: false, uncertain: false, message: "A manager cannot join another team" });
    expect(await started).toMatchObject({ kind: "failed" });
    expect(shown).not.toHaveBeenCalled();
    expect([...store.opening]).toEqual([]);
    expect(store.toast).toMatchObject({ text: "A manager cannot join another team", error: true });
  });

  it("starts a plain agent with its first message, without team arguments, and opens a chat that already arrived", async () => {
    const { store, sent, receive } = synced();
    const shown = vi.spyOn(store, "show");
    const started = store.createAgent({ project: "vendetta", cwd: "/p/mux", prompt: "  Fix it  " });
    expect(sent[0].args).toEqual({ project: "vendetta", cwd: "/p/mux", prompt: "Fix it" });
    receive({ type: "topic", seq: 2, topic: { ...topic("t9", "Claude"), state: "starting", start: { phase: "launching", since_ms: 1 } } });
    receive({ type: "agents_result", request: sent[0].request, action: "create", ok: true, value: { topic: "t9" } });
    await started;
    expect(shown).toHaveBeenCalledWith({ kind: "topic", topic: "t9" });
    expect([...store.opening]).toEqual([]);
  });

  it("retries a failed start in its chat, once at a time", async () => {
    const { store, sent, receive } = synced();
    const retried = store.retryStart("t9");
    expect(sent[0]).toMatchObject({ type: "agents", action: "retry", args: { topic: "t9" } });
    expect(store.startRetries.has("t9")).toBe(true);
    expect(await store.retryStart("t9")).toMatchObject({ kind: "failed" });
    expect(sent).toHaveLength(1);
    receive({ type: "agents_result", request: sent[0].request, action: "retry", ok: true, value: { topic: "t9" } });
    expect(await retried).toMatchObject({ kind: "done" });
    expect(store.startRetries.has("t9")).toBe(false);
  });

  it("adds chats to a manager's team, warning when the manager was not told", async () => {
    const { store, sent, receive } = synced();
    const added = store.assignAgents("lead", ["c"]);
    expect(sent[0]).toMatchObject({ type: "agents", action: "assign", args: { manager: "lead", members: ["c"] } });
    receive({ type: "agents_result", request: sent[0].request, action: "assign", ok: true, value: { manager: "k-lead", members: ["k-c"], notified: true } });
    expect(await added).toMatchObject({ kind: "done" });
    expect(store.toast).toMatchObject({ text: "Added 1 agent to Lead", error: false });
    const untold = store.assignAgents("lead", ["c"]);
    receive({ type: "agents_result", request: sent[1].request, action: "assign", ok: true, value: { manager: "k-lead", members: ["k-c"], notified: false, notice_error: "Lead is waiting on an approval" } });
    await untold;
    expect(store.toast).toMatchObject({ warning: true });
    expect(store.toast?.text).toContain("Lead is waiting on an approval");
    const refused = store.assignAgents("a", ["c"]);
    receive({ type: "agents_result", request: sent[2].request, action: "assign", ok: false, uncertain: false, message: "A member of a team cannot manage one" });
    expect(await refused).toMatchObject({ kind: "failed" });
    expect(store.toast).toMatchObject({ text: "A member of a team cannot manage one", error: true });
  });

  it("deletes a chat with the agents delete action, never /delete, and says how it went", async () => {
    const { store, sent, receive } = synced();
    const one = store.deleteAgents([{ topic: "a", title: "Alpha" }]);
    expect(sent[0]).toMatchObject({ type: "agents", action: "delete", args: { topic: "a" } });
    expect(store.deleting.has("a")).toBe(true);
    receive({ type: "agents_result", request: sent[0].request, action: "delete", ok: true, value: { conversation_key: "k-a" } });
    await one;
    expect(store.deleting.has("a")).toBe(false);
    expect(store.toast?.text).toBe("Deleted Alpha");
    expect(sent.some((f) => f.type === "send")).toBe(false);
    // A history entry without a chat goes by its key; a refusal shows the server's words.
    const kept = store.deleteAgents([{ conversationKey: "k-old", title: "Old" }]);
    const second = sent.findLast((f) => f.action === "delete")!;
    expect(second).toMatchObject({ args: { conversation_key: "k-old" } });
    receive({ type: "agents_result", request: second.request, action: "delete", ok: false, uncertain: false, message: "It is kept; stop keeping it first. Nothing was deleted." });
    await kept;
    expect(store.toast).toMatchObject({ text: "It is kept; stop keeping it first. Nothing was deleted.", error: true });
  });

  it("deletes several chosen chats one at a time, in one toast", async () => {
    const { store, sent, receive } = synced();
    const done = store.deleteAgents([
      { topic: "a", title: "Alpha" },
      { topic: "c", title: "Charlie" },
    ]);
    receive({ type: "agents_result", request: sent[0].request, action: "delete", ok: true, value: { conversation_key: "k-a" } });
    await expect.poll(() => sent.length).toBe(2);
    receive({ type: "agents_result", request: sent[1].request, action: "delete", ok: false, uncertain: false, message: "It is working, asking, or waiting on an approval; wait for it, or interrupt it first. Nothing was deleted." });
    await done;
    expect(store.toast).toMatchObject({ text: "Deleted 1 of 2; It is working, asking, or waiting on an approval; wait for it, or interrupt it first. Nothing was deleted.", error: true });
  });

  it("takes chats out of their teams and dissolves teams", async () => {
    const { store, sent, receive } = synced();
    const left = store.releaseAgents(["a"]);
    expect(sent[0]).toMatchObject({ type: "agents", action: "release", args: { topics: ["a"] } });
    receive({ type: "agents_result", request: sent[0].request, action: "release", ok: true, value: { released: ["k-a"], dismissed: [], notified: true } });
    await left;
    expect(store.toast?.text).toBe("Removed from every team");
    const dissolved = store.releaseAgents(["lead"]);
    receive({ type: "agents_result", request: sent[1].request, action: "release", ok: true, value: { released: ["k-a"], dismissed: ["k-lead"], notified: false, notice_error: "Offline" } });
    await dissolved;
    expect(store.toast).toMatchObject({ warning: true });
    expect(store.toast?.text).toBe("Done, but a manager was not told: Offline");
  });

  it("takes a chat out of one manager's team, and sets a chat's managers, showing a refusal", async () => {
    const { store, sent, receive } = synced();
    const left = store.releaseAgents(["a"], "lead");
    expect(sent[0]).toMatchObject({ type: "agents", action: "release", args: { topics: ["a"], manager: "lead" } });
    receive({ type: "agents_result", request: sent[0].request, action: "release", ok: true, value: { released: ["k-a"], dismissed: [], notified: true } });
    await left;
    expect(store.toast?.text).toBe("Removed from Lead's team");
    const set = store.setManagers("a", ["lead", "c"]);
    expect(sent[1]).toMatchObject({ type: "agents", action: "managers", args: { topic: "a", managers: ["lead", "c"] } });
    receive({ type: "agents_result", request: sent[1].request, action: "managers", ok: true, value: { agent: "k-a", managers: ["k-lead", "k-c"], added: ["k-c"], removed: [], notified: true } });
    expect(await set).toMatchObject({ kind: "done" });
    expect(store.toast?.text).toBe("2 managers");
    const loop = store.setManagers("lead", ["a"]);
    receive({ type: "agents_result", request: sent[2].request, action: "managers", ok: false, uncertain: false, message: "An agent cannot join the team of a manager in its own team, at any depth" });
    expect(await loop).toMatchObject({ kind: "failed", message: "An agent cannot join the team of a manager in its own team, at any depth" });
  });

  it("selects agents, never the Master, and stops selecting", () => {
    const { store } = synced();
    expect(store.selection).toBeUndefined();
    store.startSelecting(["tm", "a"]);
    expect(store.selection).toEqual(["a"]);
    store.select(["c", "a", "tm"], true);
    expect(store.selection).toEqual(["a", "c"]);
    store.select(["a"], false);
    expect(store.selection).toEqual(["c"]);
    store.endSelecting();
    expect(store.selection).toBeUndefined();
  });
});

describe("kept voice notes", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  const note = { kind: "voice" as const, mime: "audio/wav", data: new Blob(["RIFF"]), fileName: "voice.wav", duration: 2 };

  async function synced() {
    const connection = connected();
    connection.receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [{ id: "t1", title: "Coach", state: "idle", group: "g1", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false }], messages: [], root_read: "0", queues: [] });
    // Kept notes load from storage first.
    await new Promise((resolve) => setTimeout(resolve)); // sleep-ok: no delay, one turn of the event loop.
    return connection;
  }
  const owner = (clientId: string, fields: Record<string, unknown> = {}) => ({ id: "500", topic: "t1", from: "owner", ts: Date.now(), kind: "voice", text: "", format: "plain", client_id: clientId, blobs: [{ id: "b500", mime: "audio/wav", size: 4, duration: 2 }], ...fields });

  it("keeps an owner's voice note under its message until Vendetta accepts it", async () => {
    const { store, receive } = await synced();
    store.sendVoice("t1", note);
    const [kept] = keptSaves.at(-1)!;
    expect(kept).toMatchObject({ topic: "t1", blobs: [`local-${kept.clientId}-0`] });
    receive({ type: "message", seq: 2, message: owner(kept.clientId) });
    expect(keptSaves.at(-1)).toMatchObject([{ clientId: kept.clientId, message: "500", blobs: ["b500"] }]);
    // Rejected, it stays for Retry.
    receive({ type: "outcome", seq: 3, topic: "t1", id: "500", outcome: "rejected" });
    expect(keptSaves.at(-1)).toHaveLength(1);
    receive({ type: "outcome", seq: 4, topic: "t1", id: "500", outcome: "accepted" });
    expect(keptSaves.at(-1)).toEqual([]);
  });

  it("stops keeping a note once its transcription arrives, or the owner discards it", async () => {
    const { store, receive } = await synced();
    store.sendVoice("t1", note);
    const clientId = keptSaves.at(-1)![0].clientId;
    receive({ type: "message", seq: 2, message: owner(clientId) });
    receive({ type: "edit", seq: 3, message: owner(clientId, { transcript: "Start the next set." }) });
    expect(keptSaves.at(-1)).toEqual([]);
    store.keepVoice("t1", note, "Not sent: the chat closed while recording");
    const unsent = keptSaves.at(-1)![0];
    const message = store.state.messages.t1.find((m) => m.clientId === unsent.clientId)!;
    store.discard(message);
    expect(keptSaves.at(-1)).toEqual([]);
    expect(removedBlobs).toContain(`local-${unsent.clientId}-0`);
  });

  it("remembers the voice limit Vendetta last said, for every recording to read", async () => {
    const { receive } = await synced();
    expect(writeLocal).toHaveBeenCalledWith("voiceMaxSeconds", 900);
    vi.mocked(writeLocal).mockClear();
    receive({ type: "welcome", epoch: "e", seq: 1, device: "d", features: { ...features, voice_max_seconds: 900 } });
    expect(writeLocal).not.toHaveBeenCalledWith("voiceMaxSeconds", expect.anything());
    receive({ type: "welcome", epoch: "e", seq: 1, device: "d", features: { ...features, voice_max_seconds: 120 } });
    expect(writeLocal).toHaveBeenCalledWith("voiceMaxSeconds", 120);
  });

  it("refuses voice mode without transcription", async () => {
    const { store, receive } = await synced();
    receive({ type: "welcome", epoch: "e", seq: 1, device: "d", features: { ...features, transcription: false } });
    store.startVoiceMode("t1");
    expect(store.voiceMode).toBeUndefined();
    expect(store.toast?.text).toBe("Voice is off: Vendetta has no transcription set up.");
  });

  it("keeps the newest 20, forgetting the oldest one's audio", async () => {
    const { store } = await synced();
    store.keepVoice("t1", note, "Not sent");
    const first = keptSaves.at(-1)![0].clientId;
    for (let i = 0; i < 20; i++) store.keepVoice("t1", note, "Not sent");
    const saved = keptSaves.at(-1)!;
    expect(saved).toHaveLength(20);
    expect(saved.some((k) => k.clientId === first)).toBe(false);
    expect(removedBlobs).toContain(`local-${first}-0`);
  });
});

describe("the owner's sends", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  const snapshot = { type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [{ id: "t1", title: "Coach", state: "idle", group: "g1", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false }], messages: [], root_read: "0", queues: [] };

  /** A store whose checked sends end as `delivery`. */
  function sending(delivery: string) {
    const store = new AppStore();
    const checked: Record<string, unknown>[] = [];
    Object.assign(store, { session: { send: () => true, sendChecked: async (frame: Record<string, unknown>) => (checked.push(frame), delivery) } });
    (store as unknown as { handle: (f: Record<string, unknown>) => void }).handle(snapshot);
    return { store, checked };
  }
  // sleep-ok: no delay, one turn of the event loop for pending promise chains.
  const settled = () => new Promise((resolve) => setTimeout(resolve));
  const mine = (store: AppStore, clientId: string) => store.state.messages.t1.find((m) => m.clientId === clientId)!;

  it("go through the checked path and wait for Vendetta once written", async () => {
    const { store, checked } = sending("written");
    const clientId = store.send("Hi", "t1")!;
    await settled();
    expect(checked).toMatchObject([{ type: "send", client_id: clientId, text: "Hi" }]);
    expect(mine(store, clientId).delivery).toBe("sending");
  });

  it("read as not sent when no link could be had", async () => {
    const { store } = sending("notSent");
    const clientId = store.send("Hi", "t1")!;
    await settled();
    expect(mine(store, clientId)).toMatchObject({ delivery: "failed", error: "Offline. Not sent." });
  });

  it("read as not confirmed when the write failed", async () => {
    const { store } = sending("unconfirmed");
    const clientId = store.send("Hi", "t1")!;
    await settled();
    expect(mine(store, clientId)).toMatchObject({ delivery: "failed", error: UNCONFIRMED });
    expect(UNCONFIRMED).toBe("Not confirmed");
  });

  it("go again under their own ID when sent again, so Vendetta runs one at most once", async () => {
    const { store, checked } = sending("unconfirmed");
    const clientId = store.send("Hi", "t1")!;
    await settled();
    Object.assign(store, { session: { send: () => true, sendChecked: async (frame: Record<string, unknown>) => (checked.push(frame), "written") } });
    await store.resend(mine(store, clientId));
    await settled();
    expect(checked.map((frame) => frame.client_id)).toEqual([clientId, clientId]);
    expect(store.state.messages.t1.filter((m) => m.clientId === clientId)).toHaveLength(1);
    expect(mine(store, clientId).delivery).toBe("sending");
  });

  const link = (store: AppStore, kind: "online" | "connecting") => (store as unknown as { linkChanged: (s: { kind: string }) => void }).linkChanged({ kind });
  const receive = (store: AppStore, frame: Record<string, unknown>) => (store as unknown as { handle: (f: Record<string, unknown>) => void }).handle(frame);
  const sends = (checked: Record<string, unknown>[]) => checked.filter((frame) => frame.type === "send");
  const photo = () => ({ kind: "photo" as const, mime: "image/png", data: new Blob(["p"]) });
  /** Vendetta took the send as message `id`, and echoed it. */
  const took = (store: AppStore, clientId: string, id: string, blobs: Record<string, unknown>[] = []) => {
    receive(store, { type: "sent", client_id: clientId, id });
    receive(store, { type: "message", seq: 2, message: { id, topic: "t1", from: "owner", ts: 1, kind: blobs.length ? "image" : "text", text: "Hi", format: "plain", client_id: clientId, blobs } });
  };

  it("go again once, under their own ID, when their connection drops unanswered, and read Not confirmed only when that goes unanswered too", async () => {
    const { store, checked } = sending("written");
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    link(store, "connecting");
    // It waits as sending for the next connection.
    expect(mine(store, clientId).delivery).toBe("sending");
    link(store, "online");
    await settled();
    expect(sends(checked).map((frame) => frame.client_id)).toEqual([clientId, clientId]);
    expect(sends(checked)[1].attachments).toEqual(sends(checked)[0].attachments);
    link(store, "connecting");
    expect(mine(store, clientId)).toMatchObject({ delivery: "failed", error: UNCONFIRMED });
    link(store, "online");
    await settled();
    expect(sends(checked)).toHaveLength(2);
  });

  it("go no more once Vendetta answered, sent or refused", async () => {
    const { store, checked } = sending("written");
    const taken = store.send("Hi", "t1")!;
    const refused = store.send("Hello", "t1")!;
    await settled();
    receive(store, { type: "sent", client_id: taken, id: "m1" });
    receive(store, { type: "send_failed", client_id: refused, message: "No" });
    link(store, "connecting");
    link(store, "online");
    await settled();
    expect(sends(checked)).toHaveLength(2);
  });

  it("send a failed one with attachments again under its own ID, with the same attachments", async () => {
    const { store, checked } = sending("unconfirmed");
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    Object.assign(store, { session: { send: () => true, sendChecked: async (frame: Record<string, unknown>) => (checked.push(frame), "written") } });
    await store.resend(mine(store, clientId));
    await settled();
    expect(sends(checked).map((frame) => frame.client_id)).toEqual([clientId, clientId]);
    expect(sends(checked)[1].attachments).toEqual(sends(checked)[0].attachments);
    expect(store.state.messages.t1.filter((m) => m.clientId === clientId)).toHaveLength(1);
  });

  it("upload under IDs made from their client ID, so sending again finds what Vendetta holds", async () => {
    const store = new AppStore();
    const upload = vi.spyOn(store.videoUploads, "upload").mockResolvedValue();
    const video = { kind: "video" as const, mime: "video/mp4", data: new Blob(["v"]) };
    const file = { kind: "video" as const, mime: "video/mp4", data: new Blob(["w"]), upload: "kept" };
    await store.uploadFiles([photo(), video, file], () => {}, "c1");
    expect(upload.mock.calls.map((call) => call[0])).toEqual(["c1-1", "kept"]);
    expect(video).toMatchObject({ upload: "c1-1" });
  });

  it("keep their attachments until Vendetta passes them on", async () => {
    const { store } = sending("written");
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    took(store, clientId, "m1", [{ id: "b1", mime: "image/png", size: 1 }]);
    expect(removedBlobs).not.toContain(`local-${clientId}-0`);
    receive(store, { type: "delivered", seq: 3, id: "m1" });
    expect(removedBlobs).toContain(`local-${clientId}-0`);
  });

  it("lost in a restart, go again once per lost frame, under their own ID and with their attachments", async () => {
    const { store, checked } = sending("written");
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    took(store, clientId, "m1", [{ id: "b1", mime: "image/png", size: 1 }]);
    const lost = { type: "lost", sends: [{ client_id: clientId, id: "m1", topic: "t1" }, { client_id: clientId, id: "m1", topic: "t1" }] };
    receive(store, lost);
    await settled();
    expect(sends(checked).map((frame) => frame.client_id)).toEqual([clientId, clientId]);
    expect(sends(checked)[1].attachments).toEqual(sends(checked)[0].attachments);
    // The stale copy went: the one going again stands in its place.
    expect(store.state.messages.t1.filter((m) => m.clientId === clientId)).toMatchObject([{ delivery: "sending" }]);
    // Said again before it arrived, it is already on its way.
    receive(store, lost);
    await settled();
    expect(sends(checked)).toHaveLength(2);
    took(store, clientId, "m2");
    // On the next connection, still lost, it goes once more.
    receive(store, { ...lost, sends: [{ client_id: clientId, id: "m2", topic: "t1" }] });
    await settled();
    expect(sends(checked)).toHaveLength(3);
  });

  it("lost in a restart with attachments no longer held, read as not sent, said once per page load", async () => {
    const { store, checked } = sending("written");
    const toasts: string[] = [];
    store.showToast = (text: string) => void toasts.push(text);
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    took(store, clientId, "m1", [{ id: "b1", mime: "image/png", size: 1 }]);
    receive(store, { type: "delivered", seq: 3, id: "m1" });
    const lost = { type: "lost", sends: [{ client_id: clientId, id: "m1", topic: "t1" }] };
    receive(store, lost);
    await settled();
    await settled();
    expect(sends(checked)).toHaveLength(1);
    expect(mine(store, clientId)).toMatchObject({ delivery: "failed", error: "Not sent" });
    expect(toasts).toEqual(["Vendetta restarted before your message reached its agent. Its attachments are no longer in this browser."]);
    // Vendetta says it again on the next connection: nothing more is said or sent.
    receive(store, lost);
    await settled();
    await settled();
    expect(toasts).toHaveLength(1);
    expect(sends(checked)).toHaveLength(1);
  });

  it("send a failed page-marks send again only from its page", async () => {
    const { store, checked } = sending("written");
    const toasts: string[] = [];
    store.showToast = (text: string) => void toasts.push(text);
    void store.sendPageMarks("t1", "Look", [], [{ number: 1, plugin: "diff", page: "p", item: "i", note: "Here" }]);
    await settled();
    // Unanswered twice, it reads Not confirmed.
    for (const kind of ["connecting", "online", "connecting"] as const) link(store, kind);
    await settled();
    const failed = store.state.messages.t1.find((m) => m.pageMarks?.length)!;
    expect(failed.delivery).toBe("failed");
    await store.resend(failed);
    expect(toasts).toEqual(["Send the marks again from their page."]);
    expect(sends(checked)).toHaveLength(2);
  });

  it("read as not sent without a session", async () => {
    const store = new AppStore();
    (store as unknown as { handle: (f: Record<string, unknown>) => void }).handle(snapshot);
    const clientId = store.send("Hi", "t1")!;
    await settled();
    expect(mine(store, clientId).error).toBe("Offline. Not sent.");
  });
});

describe("network changes", () => {
  function watched() {
    const store = new AppStore();
    const calls: string[] = [];
    Object.assign(store, { session: { reconnect: () => calls.push("reconnect"), down: () => calls.push("down"), probe: () => calls.push("probe"), nudge: () => calls.push("nudge") } });
    store.pathChanged({ online: true, via: "wifi" });
    calls.length = 0;
    return { store, calls };
  }

  it("take the link down when offline and replace it when back", () => {
    const { store, calls } = watched();
    store.pathChanged({ online: false, via: "" });
    store.pathChanged({ online: true, via: "" });
    expect(calls).toEqual(["down", "reconnect"]);
  });

  it("replace the link when it moves to another kind, and probe it when the browser does not say which", () => {
    const { store, calls } = watched();
    store.pathChanged({ online: true, via: "cellular" }, true);
    store.pathChanged({ online: true, via: "cellular" }, true);
    store.pathChanged({ online: true, via: "" }, true);
    store.pathChanged({ online: true, via: "" }, true);
    expect(calls).toEqual(["reconnect", "reconnect", "probe"]);
  });
});

describe("a received share that ends", () => {
  const trip = { id: "r-boris-trip", project: "trip", group: "g-trip", by: "Boris", person: "boris", state: "linked" };
  const recipes = { id: "r-ana", project: "recipes", group: "g-recipes", by: "Ana", person: "ana", state: "linked" };
  const setup = () => {
    vi.useFakeTimers();
    const { store, sent, receive } = connected();
    const toasts: string[] = [];
    const show = store.showToast.bind(store);
    store.showToast = (text: string, error = false) => (toasts.push(text), show(text, error));
    receive({ type: "shares", seq: 1, given: [], received: [trip, recipes] });
    return { store, sent, receive, toasts };
  };

  it("says so itself, once, whether Vendetta's toast comes before the list or after", () => {
    for (const order of [["shares", "toast"], ["toast", "shares"]]) {
      const { receive, toasts } = setup();
      let seq = 2;
      for (const step of order) {
        if (step === "shares") receive({ type: "shares", seq: seq++, given: [], received: [recipes] });
        if (step === "toast") receive({ type: "toast", text: "Boris stopped sharing trip with you." });
      }
      vi.advanceTimersByTime(5000);
      expect(toasts.filter((t) => t.includes("stopped sharing"))).toEqual(["Boris stopped sharing trip with you."]);
      vi.useRealTimers();
    }
  });

  it("says so with no toast from Vendetta", () => {
    const { receive, toasts } = setup();
    receive({ type: "shares", seq: 2, given: [], received: [recipes] });
    vi.advanceTimersByTime(5000);
    expect(toasts).toEqual(["Boris stopped sharing trip with you."]);
    vi.useRealTimers();
  });

  it("leaving is no stopped sharing", () => {
    const { store, receive, toasts } = setup();
    void store.changeShare("leave", { id: "r-ana" });
    receive({ type: "shares", seq: 2, given: [], received: [trip] });
    receive({ type: "toast", text: "Ana stopped sharing recipes with you." });
    vi.advanceTimersByTime(5000);
    expect(toasts.filter((t) => t.includes("stopped sharing"))).toEqual([]);
    vi.useRealTimers();
  });

  it("a list reply asked for before a shares event never brings back what the event removed", async () => {
    vi.useRealTimers();
    const { store, sent, receive } = connected();
    const listed = store.refreshShares();
    const request = sent.at(-1)!.request;
    receive({ type: "shares", seq: 1, given: [], received: [recipes] });
    receive({ type: "shares_result", request, action: "list", ok: true, value: { given: [], received: [trip, recipes] } });
    await listed;
    expect(store.state.shares?.received.map((r) => r.id)).toEqual(["r-ana"]);
  });
});

describe("jobs after a reconnect", () => {
  // As the worker gives a people_add just started on the admin's own sandbox.
  const adding = { id: "j1", kind: "people_add", person: null, target: "mira", step: null, steps: ["user", "home"], state: "running", started_ms: 1 };

  it("a jobs list brings back a job whose events were missed, with no person or step", async () => {
    const { store, sent, receive } = connected();
    const listed = store.refreshJobs();
    const asked = sent.at(-1)!;
    expect(asked).toMatchObject({ type: "jobs", action: "list" });
    receive({ type: "jobs_result", request: asked.request, action: "list", ok: true, value: { jobs: [adding] } });
    await listed;
    expect(store.state.jobs).toEqual([{ id: "j1", kind: "people_add", target: "mira", steps: ["user", "home"], labels: [], step_label: "Starting", state: "running", started_ms: 1 }]);
  });

  it("a list reply asked for before a jobs event never replaces what the event said", async () => {
    const { store, sent, receive } = connected();
    const listed = store.refreshJobs();
    const request = sent.at(-1)!.request;
    receive({ type: "jobs", seq: 1, jobs: [{ ...adding, step: "home" }] });
    receive({ type: "jobs_result", request, action: "list", ok: true, value: { jobs: [adding] } });
    await listed;
    expect(store.state.jobs?.[0].step).toBe("home");
  });
});

describe("a request refused as busy", () => {
  it("is asked again after a pause when it only reads, and settles with the answer", async () => {
    vi.useFakeTimers();
    const { store, sent, receive } = connected();
    const listed = store.refreshJobs();
    expect(sent.at(-1)).toMatchObject({ type: "jobs", action: "list" });
    receive({ type: "error", code: "busy", request: "jobs", id: sent.at(-1)!.request, message: "Too many requests at once; try again shortly" });
    await vi.advanceTimersByTimeAsync(400);
    expect(sent).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(200);
    expect(sent).toHaveLength(2);
    expect(sent[1]).toMatchObject({ type: "jobs", action: "list" });
    expect(sent[1].request).not.toBe(sent[0].request);
    receive({ type: "jobs_result", request: sent[1].request, action: "list", ok: true, value: { jobs: [{ id: "j1", kind: "people_add", target: "mira", steps: [], state: "running", started_ms: 1 }] } });
    await listed;
    expect(store.state.jobs?.map((j) => j.id)).toEqual(["j1"]);
    vi.useRealTimers();
  });

  it("stops after about ten seconds of pauses", async () => {
    vi.useFakeTimers();
    const { store, sent, receive } = connected();
    const outcome = store.call("projects", "list");
    for (let i = 0; i < 10; i++) {
      receive({ type: "error", code: "busy", request: "projects", id: sent.at(-1)!.request, message: "busy" });
      await vi.advanceTimersByTimeAsync(5000);
    }
    expect(sent).toHaveLength(6);
    expect(await outcome).toMatchObject({ kind: "failed", busy: true });
    vi.useRealTimers();
  });

  it("is never sent again when it changes something", async () => {
    vi.useFakeTimers();
    const { store, sent, receive } = connected();
    const outcome = store.call("agents", "create", { project: "shop" });
    receive({ type: "error", code: "busy", request: "agents", id: sent.at(-1)!.request, message: "Too many requests at once; try again shortly" });
    await vi.advanceTimersByTimeAsync(20_000);
    expect(sent).toHaveLength(1);
    expect(await outcome).toMatchObject({ kind: "failed", busy: true, message: "Too many requests at once; try again shortly" });
    vi.useRealTimers();
  });
});

describe("a sandbox changing state", () => {
  it("reads again every sandbox project list shown, one's own and another person's", () => {
    const { store, sent, receive } = connected();
    Object.assign(store, { sandboxes: { "": [], ana: [] } });
    receive({ type: "sandboxes", seq: 1 });
    const lists = sent.filter((f) => f.type === "projects" && f.action === "list").map((f) => (f.args as { person?: string } | undefined)?.person ?? "");
    expect(lists.sort()).toEqual(["", "ana"]);
  });
});

describe("a project record changing", () => {
  it("reads the projects again once they were read, and not before", () => {
    const { store, sent, receive } = connected();
    receive({ type: "projects", seq: 1 });
    expect(sent.filter((f) => f.type === "agents" && f.action === "projects")).toHaveLength(0);
    Object.assign(store, { projects: [] });
    receive({ type: "projects", seq: 2 });
    expect(sent.filter((f) => f.type === "agents" && f.action === "projects")).toHaveLength(1);
  });
});

describe("routes", () => {
  it("opens iOS's screens by their paths", () => {
    expect(parseRoute("#/people")).toEqual({ kind: "people" });
    expect(parseRoute("#/hosts")).toEqual({ kind: "hosts" });
    expect(parseRoute("#/hosts/_/lab")).toEqual({ kind: "hosts", worker: "", host: "lab" });
    expect(parseRoute("#/hosts/vm/box")).toEqual({ kind: "hosts", worker: "vm", host: "box" });
    expect(routePath({ kind: "hosts", worker: "", host: "lab" })).toBe("hosts/_/lab");
    expect(routePath({ kind: "hosts", worker: "vm", host: "box" })).toBe("hosts/vm/box");
    expect(parseRoute("#/people/ana")).toEqual({ kind: "people", person: "ana" });
    expect(parseRoute("#/people/ana/pinebox")).toEqual({ kind: "people", project: "pinebox", owner: "ana" });
    expect(parseRoute("#/project/vendetta/sharing")).toEqual({ kind: "people", project: "vendetta" });
    expect(parseRoute("#/sharing")).toEqual({ kind: "home" });
    expect(routePath({ kind: "people", project: "vendetta" })).toBe("project/vendetta/sharing");
    expect(routePath({ kind: "people", project: "pinebox", owner: "ana" })).toBe("people/ana/pinebox");
    expect(parseRoute("#/connections")).toEqual({ kind: "settings", section: "connections" });
    expect(parseRoute("#/shortcuts")).toEqual({ kind: "settings", section: "shortcuts" });
    expect(parseRoute("#/items/vendetta/shared-tools")).toEqual({ kind: "items", plugin: "vendetta", page: "shared-tools" });
    expect(parseRoute("#/items/github")).toEqual({ kind: "settings", section: "connections" });
    expect(routePath({ kind: "items", plugin: "vendetta", page: "shared-tools" })).toBe("items/vendetta/shared-tools");
    expect(routePath({ kind: "settings", section: "connections" })).toBe("connections");
    expect(routePath({ kind: "settings" })).toBe("settings");
  });

  it("takes vendetta:// links to this app's screens, and nothing else", () => {
    expect(appLink("vendetta://voice")).toBe("#/voice");
    expect(appLink("vendetta://voice/t4")).toBe("#/voice/t4");
    expect(appLink("vendetta://topic/abc")).toBe("#/topic/abc");
    expect(appLink("vendetta://people/ana")).toBe("#/people/ana");
    expect(appLink("vendetta://project/vendetta/sharing")).toBe("#/project/vendetta/sharing");
    expect(appLink("vendetta://sharing")).toBeUndefined();
    expect(appLink("vendetta://claude-login")).toBeUndefined();
    expect(appLink("vendetta://pair?url=x&code=y")).toBeUndefined();
    expect(appLink("vendetta://nowhere")).toBeUndefined();
    expect(appLink("vendetta://page/diff/change-c7f3a")).toBe("#/p/diff/change-c7f3a");
    expect(appLink("vendetta://page/diff")).toBeUndefined();
    expect(appLink("https://example.com")).toBeUndefined();
  });
});

describe("a frame the client cannot apply", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  it("drops the state held and has the server send everything again, once; then says so and keeps the link", async () => {
    const { store, receive } = connected();
    let resyncs = 0;
    Object.assign((store as unknown as { session: Record<string, unknown> }).session, { resync: () => void resyncs++ });
    vi.spyOn(console, "warn").mockImplementation(() => {});
    receive({ type: "snapshot", epoch: "e", seq: 5, device: "d", features, groups: [], topics: [{ id: "t1", title: "One", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false }], messages: [], root_read: "0", queues: [] });
    expect(store.state.seq).toBe(5);
    // The same build is served: not a stale page.
    vi.stubGlobal("fetch", async () => new Response("<html></html>"));
    store.frameFailed(new Error("unreadable"), { type: "snapshot" });
    await vi.waitFor(() => expect(resyncs).toBe(1));
    expect(store.state.seq).toBe(0);
    expect(Object.keys(store.state.topics)).toEqual([]);
    // Again soon after: said, and no loop.
    store.frameFailed(new Error("still unreadable"), { type: "snapshot" });
    expect(resyncs).toBe(1);
    expect(store.toast).toMatchObject({ error: true, text: "Couldn’t read a snapshot update from Vendetta: still unreadable" });
    vi.unstubAllGlobals();
  });
});

describe("the browser's own notifications", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  it("never for a turn's in-between responses, only for its reply", () => {
    const shown: { title: string; body?: string }[] = [];
    class FakeNotification {
      static permission = "granted";
      onclick: (() => void) | null = null;
      constructor(title: string, options: { body?: string }) {
        shown.push({ title, body: options.body });
      }
      close() {}
    }
    vi.stubGlobal("Notification", FakeNotification);
    if (typeof window !== "undefined") (window as unknown as { Notification: unknown }).Notification = FakeNotification;
    const { store, receive } = connected();
    Object.assign(store, { notificationsEnabled: true, pushEnabled: false, foreground: false });
    const topic = { id: "t1", title: "tq-i-toi", state: "running", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false };
    receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [topic], messages: [], root_read: "0", queues: [] });
    const message = (id: string, fields: Record<string, unknown>) => ({ id, topic: "t1", from: "agent", ts: Date.now(), kind: "text", text: "", format: "markdown", ...fields });
    receive({ type: "message", seq: 2, message: message("10", { format: "progress", responses: ["By V I'll take it you mean B…"] }) });
    receive({ type: "message", seq: 3, message: message("11", { format: "progress", text: "Reading the logs" }) });
    expect(shown).toEqual([]);
    receive({ type: "message", seq: 4, message: message("12", { text: "It means B." }) });
    expect(shown).toEqual([{ title: "tq-i-toi", body: "It means B." }]);
    vi.unstubAllGlobals();
  });

  it("shows a message for another chat in the page while the tab is in front, never the browser's", () => {
    const shown: string[] = [];
    class FakeNotification {
      static permission = "granted";
      onclick: (() => void) | null = null;
      constructor(title: string) {
        shown.push(title);
      }
      close() {}
    }
    vi.stubGlobal("Notification", FakeNotification);
    if (typeof window !== "undefined") (window as unknown as { Notification: unknown }).Notification = FakeNotification;
    const { store, receive } = connected();
    Object.assign(store, { notificationsEnabled: true, pushEnabled: true, foreground: true, route: { kind: "topic", topic: "t2" } });
    const topic = { id: "t1", title: "tq-i-toi", state: "running", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false };
    receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [topic], messages: [], root_read: "0", queues: [] });
    receive({ type: "message", seq: 2, message: { id: "12", topic: "t1", from: "agent", ts: Date.now(), kind: "text", text: "It means B.", format: "markdown" } });
    expect(shown).toEqual([]);
    expect(store.alertNotice).toMatchObject({ chat: "tq-i-toi", text: "It means B.", message: { topic: "t1" } });
    expect(store.alertNotice?.sound).toBeUndefined();
    // The chat list shows it already, as the server pushes nothing there.
    store.dismissAlertNotice();
    Object.assign(store, { route: { kind: "home" } });
    receive({ type: "message", seq: 3, message: { id: "13", topic: "t1", from: "agent", ts: Date.now(), kind: "text", text: "And C.", format: "markdown" } });
    expect(store.alertNotice).toBeUndefined();
    expect(shown).toEqual([]);
    vi.unstubAllGlobals();
  });
});

describe("plugin pages", () => {
  const page = { type: "ui_page", plugin: "dashboard", page: "overview", rev: 4, title: "Overview", root: "top", nodes: { top: { kind: "stack", children: ["a"] }, a: { kind: "text", text: "one" }, b: { kind: "text", text: "kept" } } };

  it("routes a plugin page by its address", () => {
    expect(parseRoute("#/p/dashboard/overview")).toEqual({ kind: "plugin", plugin: "dashboard", page: "overview" });
    expect(routePath({ kind: "plugin", plugin: "dashboard", page: "overview" })).toBe("p/dashboard/overview");
    expect(parseRoute("#/overview")).toEqual({ kind: "home" });
  });

  it("asks once for a page shown twice, takes only its newest ask's reply, and applies patches that follow on", () => {
    const { store, sent, receive } = connected();
    store.openUiPage("dashboard", "overview");
    store.openUiPage("dashboard", "overview");
    expect(sent.filter((f) => f.type === "ui_open")).toHaveLength(1);
    expect(store.uiPages.get("dashboard/overview")?.status).toBe("loading");
    receive({ ...page, request: "stale" });
    expect(store.uiPages.get("dashboard/overview")?.status).toBe("loading");
    receive({ ...page, request: sent[0].request });
    const held = store.uiPages.get("dashboard/overview")!.data!;
    expect(held.rev).toBe(4);
    receive({ type: "ui_patch", plugin: "dashboard", page: "overview", rev: 5, set: { a: { kind: "text", text: "two" }, c: null }, title: "Now" });
    const next = store.uiPages.get("dashboard/overview")!.data!;
    expect(next).toMatchObject({ rev: 5, title: "Now", nodes: { a: { text: "two" } } });
    // What the patch left alone stays the same object.
    expect(next.nodes.b).toBe(held.nodes.b);
    // One already held changes nothing.
    receive({ type: "ui_patch", plugin: "dashboard", page: "overview", rev: 5, set: { a: { kind: "text", text: "old" } } });
    expect(store.uiPages.get("dashboard/overview")!.data!.nodes.a.text).toBe("two");
  });

  it("asks for the page again after a gap, on a new connection, and stops when no screen shows it", () => {
    const { store, sent, receive } = connected();
    store.openUiPage("dashboard", "overview");
    receive({ ...page, request: sent[0].request });
    receive({ type: "ui_patch", plugin: "dashboard", page: "overview", rev: 7, set: { a: { kind: "text", text: "skipped" } } });
    const opens = sent.filter((f) => f.type === "ui_open");
    expect(opens).toHaveLength(2);
    expect(store.uiPages.get("dashboard/overview")!.data!.rev).toBe(4);
    store.reopenUiPages();
    expect(sent.filter((f) => f.type === "ui_open")).toHaveLength(3);
    store.closeUiPage("dashboard", "overview");
    expect(sent.at(-1)).toEqual({ type: "ui_close", plugin: "dashboard", page: "overview" });
    receive({ type: "ui_patch", plugin: "dashboard", page: "overview", rev: 5, set: { a: { kind: "text", text: "late" } } });
    expect(store.uiPages.get("dashboard/overview")!.data!.nodes.a.text).toBe("one");
  });

  it("shows the contributions it can follow, and a gone page as gone", () => {
    const { store, sent, receive } = connected();
    receive({ type: "ui", version: 1, contributions: [{ plugin: "notes", id: "note", slot: "chat_menu", label: "Add note", on: { action: "note" } }, { plugin: "x", id: "bad", slot: "nav", label: "Bad", on: { navigate: { nowhere: {} } } }] });
    expect(store.uiContributions().map((c) => c.id)).toEqual(["note"]);
    store.openUiPage("dashboard", "overview");
    receive({ type: "ui_page", plugin: "dashboard", page: "overview", gone: true });
    expect(store.uiPages.get("dashboard/overview")?.status).toBe("gone");
    expect(sent.some((f) => f.type === "ui_open")).toBe(true);
  });

  it("keeps the contributions it holds when the same list comes again", () => {
    const { store, receive } = connected();
    const frame = { type: "ui", version: 1, contributions: [{ plugin: "notes", id: "note", slot: "chat_menu", label: "Add note", on: { action: "note" } }] };
    receive(frame);
    const held = store.uiSlots;
    receive({ ...frame, seq: 9 });
    expect(store.uiSlots).toBe(held);
    receive({ ...frame, contributions: [{ ...frame.contributions[0], label: "Note" }] });
    expect(store.uiSlots).not.toBe(held);
  });

  it("runs an action and shows its notice", async () => {
    const { store, sent, receive } = connected();
    const shown: string[] = [];
    store.showToast = (text: string) => void shown.push(text);
    const done = store.uiAction("notes", "note", { context: { topic: "t4" } });
    expect(sent[0]).toMatchObject({ type: "ui_action", plugin: "notes", node: "note", context: { topic: "t4" } });
    receive({ type: "ui_action_result", request: sent[0].request, ok: true, notice: "Noted" });
    expect((await done).kind).toBe("done");
    expect(shown).toEqual(["Noted"]);
  });

  it("names a node's action and its ask's choice, busy while it runs, and leaves an inline refusal to the caller", async () => {
    const { store, sent, receive } = connected();
    const shown: string[] = [];
    store.showToast = (text: string) => void shown.push(text);
    const done = store.uiAction("toolbox", "tool:mcp:almanac", { page: "share-ana", item: 0, choice: 1, inline: true });
    expect(sent[0]).toMatchObject({ type: "ui_action", plugin: "toolbox", page: "share-ana", node: "tool:mcp:almanac", item: 0, choice: 1 });
    expect(store.uiBusy.has(uiBusyKey("toolbox", "tool:mcp:almanac", { page: "share-ana", item: 0 }))).toBe(true);
    receive({ type: "ui_action_result", request: sent[0].request, ok: false, message: "No such person" });
    expect(await done).toMatchObject({ kind: "failed", message: "No such person" });
    expect(store.uiBusy.size).toBe(0);
    expect(shown).toEqual([]);
  });

  it("reads a source's items from its action's reply", async () => {
    const { store, sent, receive } = connected();
    const done = store.uiAction("github", "github-source", { context: { query: "shop" }, inline: true, timeout: 35 });
    expect(sent[0]).toMatchObject({ type: "ui_action", plugin: "github", node: "github-source", context: { query: "shop" } });
    expect(sent[0].page).toBeUndefined();
    receive({ type: "ui_action_result", request: sent[0].request, ok: true, items: [{ id: "1", title: "me/shop", clone_url: "https://git.test/me/shop.git" }], cursor: "2" });
    const outcome = await done;
    expect(outcome.kind === "done" && parseProviderItems(outcome.value)).toEqual({ items: [{ id: "1", title: "me/shop", clone_url: "https://git.test/me/shop.git" }], cursor: "2" });
  });
});

describe("Home Screen pins", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  const snapshot = (fields: Record<string, unknown> = {}) => ({ type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [], messages: [], root_read: "0", queues: [], ...fields });
  const gym = { page: "gym-log-1a2b3c", title: "Gym log", blob: "b1", glance: "Today: 12 sets", topic: "t7" };
  const plan = { page: "2026-10-31-plan", title: "Weekly plan", blob: "b2" };

  it("takes the snapshot's list, a home event's in its place, and none from a snapshot without it", () => {
    const { store, receive } = connected();
    receive(snapshot({ home: [gym] }));
    expect(store.homePins).toEqual([gym]);
    expect(writeLocal).toHaveBeenCalledWith("homePins", [gym]);
    const before = store.homePins;
    receive({ type: "home", seq: 2, pins: [gym] });
    // The same list keeps its value, so views read it as unchanged.
    expect(store.homePins).toBe(before);
    receive({ type: "home", seq: 3, pins: [gym, plan] });
    expect(store.homePins.map((p) => p.page)).toEqual([gym.page, plan.page]);
    receive({ type: "events", events: [{ type: "home", seq: 4, pins: [plan] }] });
    expect(store.homePins).toEqual([plan]);
    receive(snapshot({ seq: 5 }));
    expect(store.homePins).toEqual([]);
  });

  it("pins and unpins by page name, and says when the server refused", async () => {
    const { store, sent, receive } = connected();
    const pinned = store.homePin(gym.page);
    expect(sent[0]).toMatchObject({ type: "page", action: "home_pin", args: { page: gym.page } });
    receive({ type: "page_result", request: sent[0].request, ok: true });
    expect(await pinned).toBe(true);
    const unpinned = store.homeUnpin(gym.page);
    expect(sent[1]).toMatchObject({ type: "page", action: "home_unpin", args: { page: gym.page } });
    receive({ type: "page_result", request: sent[1].request, ok: false, message: "That is not a page" });
    expect(await unpinned).toBe(false);
    expect(store.toast).toMatchObject({ text: "That is not a page", error: true });
  });
});

describe("restarting an agent", () => {
  it("sends restart, reading as busy until the reply, and says Restarted", async () => {
    const { store, sent, receive } = connected();
    const done = store.restartAgent("t1");
    expect(store.restarting.has("t1")).toBe(true);
    expect(sent[0]).toMatchObject({ type: "agents", action: "restart", args: { topic: "t1" } });
    expect(sent[0].args).not.toHaveProperty("force");
    receive({ type: "agents_result", request: sent[0].request, action: "restart", ok: true, value: { resending: 1 } });
    expect(await done).toEqual({ kind: "done", value: { resending: 1 } });
    expect(store.restarting.size).toBe(0);
    expect(store.toast).toMatchObject({ text: "Restarted", error: false });
  });

  it("leaves a busy refusal to the caller to ask about, and shows any other", async () => {
    const { store, sent, receive } = connected();
    const busy = store.restartAgent("t1");
    receive({ type: "agents_result", request: sent[0].request, action: "restart", ok: false, uncertain: false, message: "busy: It is working on a turn." });
    expect(await busy).toMatchObject({ kind: "failed", message: "busy: It is working on a turn." });
    expect(store.toast).toBeUndefined();
    const forced = store.restartAgent("t1", true);
    expect(sent[1]).toMatchObject({ type: "agents", action: "restart", args: { topic: "t1", force: true } });
    receive({ type: "agents_result", request: sent[1].request, action: "restart", ok: false, uncertain: false, message: "No live agent has this conversation." });
    expect(await forced).toMatchObject({ kind: "failed" });
    expect(store.toast).toMatchObject({ text: "No live agent has this conversation.", error: true });
    expect(sent).toHaveLength(2);
  });
});

describe("a chat whose history could not be read", () => {
  const topic = (fields: Record<string, unknown> = {}) => ({ id: "t", title: "Watering plan", state: "exited", group: "g1", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

  it("reads its topic's history, and Retry asks for it again", () => {
    const { store, sent, receive } = connected();
    receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features: {}, groups: [{ id: "g1", name: "garden" }], topics: [topic({ history: "failed" })], messages: [], root_read: "0", queues: [] });
    expect(store.state.topics.t.history).toBe("failed");
    store.retryHistory("t");
    expect(sent).toContainEqual({ type: "retry_history", topic: "t" });
    receive({ type: "topic", seq: 2, topic: topic({ history: "retrying" }) });
    expect(store.state.topics.t.history).toBe("retrying");
    receive({ type: "topic", seq: 3, topic: topic() });
    expect(store.state.topics.t.history).toBeUndefined();
  });
});
