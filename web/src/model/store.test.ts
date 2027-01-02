import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as chat from "../kit/chatState";
import { newBook } from "../kit/log";
import * as kit from "../kit/rust";
import * as tasks from "../kit/tasks";
import { asideSending } from "../kit/chatState";
import type { HistoryEntry } from "../kit/support";

// The store reads the page's address, focus, and events when it is made.
const { winEmit, docEmit, clearListeners } = vi.hoisted(() => {
  const mk = () => {
    const map = new Map<string, Set<(e: Event) => void>>();
    return {
      addEventListener(type: string, fn: (e: Event) => void) {
        let set = map.get(type);
        if (!set) map.set(type, (set = new Set()));
        set.add(fn);
      },
      removeEventListener(type: string, fn: (e: Event) => void) {
        map.get(type)?.delete(fn);
      },
      dispatchEvent(event: Event) {
        map.get(event.type)?.forEach((fn) => fn(event));
        return true;
      },
      clear() {
        map.clear();
      },
    };
  };
  const win = mk();
  const doc = mk();
  Object.assign(globalThis, {
    window: win,
    document: { ...doc, visibilityState: "visible", hasFocus: () => true, title: "", documentElement: { dataset: {}, style: { setProperty() {}, removeProperty() {} } } },
    location: { hash: "", pathname: "/", search: "" },
    history: { state: null, replaceState() {} },
  });
  return {
    winEmit: (type: string) => win.dispatchEvent(new Event(type)),
    docEmit: (type: string) => doc.dispatchEvent(new Event(type)),
    clearListeners: () => {
      win.clear();
      doc.clear();
    },
  };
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
    async stored() {}
  },
  persistStorage: async () => true,
  heldSends: { load: () => ({}), keep() {}, drop() {} },
  keptVoice: { load: async () => [], save: async (value: (typeof keptSaves)[number]) => void keptSaves.push(structuredClone(value)) },
  base64ToBlob: () => new Blob(),
  blobToBase64: async (data?: Blob) => {
    // One changed on disk since it was attached can't be read.
    if (data && "changed" in data) throw new Error("changed");
    return "";
  },
  credentials: { load: () => null, save() {}, clear() {} },
  persistence: { load: async () => undefined, save: vi.fn(async () => {}), clear: async () => {} },
  readLocal: (_name: string, fallback: unknown) => fallback,
  readHere: (_name: string, fallback: unknown) => fallback,
  writeHere: vi.fn(),
  refusedKept: { load: async () => [], save() {} },
  writeLocal: vi.fn(),
}));

import { heldSends, persistence, writeHere } from "./storage";
import { AppStore, UNCONFIRMED, appLink, parseRoute, routePath } from "./store";
import { uiBusyKey } from "./slices/ui";
import { standInWorker } from "../test/notices";
import { here } from "./servers";

const made: AppStore[] = [];
// A save a finished test still had due would count in a later test's.
afterEach(() => {
  for (const store of made.splice(0)) clearTimeout(store.saveTimer);
});

function newStore() {
  const store = new AppStore();
  made.push(store);
  return store;
}

/** A store whose frames go to `sent` instead of a connection, and which takes frames as if from the server. */
function connected() {
  const store = newStore();
  const sent: Record<string, unknown>[] = [];
  Object.assign(store, { session: { send: (frame: Record<string, unknown>) => sent.push(frame) > 0, sendChecked: async (frame: Record<string, unknown>) => (sent.push(frame), "written"), nudge() {} } });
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

describe("a conversation link no chat here is known by", () => {
  const link = (store: AppStore, kind: "online" | "connecting") => (store as unknown as { linkChanged: (s: { kind: string }) => void }).linkChanged({ kind });
  const hash = "0123456789abcdef0123456789abcdef";
  const topic = { id: "t1", title: "CTO", state: "idle", master: false, manager: false, read: "0", created_ms: 1, muted: false, kept: false, ephemeral: false, reload_pending: false };
  /** A store asked to open the link: its questions to the server, the toasts it showed, and how to answer the last one. */
  function opening() {
    vi.useFakeTimers();
    const { store, sent, receive } = connected();
    link(store, "online");
    const toasts: string[] = [];
    store.showToast = ((text: string) => void toasts.push(text)) as AppStore["showToast"];
    const done = store.openConversation(hash);
    const asked = () => sent.filter((frame) => frame.type === "agents" && frame.action === "conversation");
    const answer = async (fields: Record<string, unknown>) => {
      receive({ type: "agents_result", request: asked().at(-1)!.request, action: "conversation", ...fields });
      await vi.advanceTimersByTimeAsync(0);
    };
    return { store, receive, toasts, done, asked, answer };
  }
  afterEach(() => {
    vi.useRealTimers();
    location.hash = "";
  });

  it("ends at a refusal, in its own words, as from an older server", async () => {
    const { toasts, done, asked, answer } = opening();
    await answer({ ok: false, message: "Unsupported agent action" });
    await done;
    expect(toasts).toEqual(["Unsupported agent action"]);
    expect(asked()).toHaveLength(1);
  });

  it("ends at the server's reason, as for a removed worker's chat", async () => {
    const { toasts, done, asked, answer } = opening();
    await answer({ ok: true, value: { reason: "Vendetta can't find that conversation" } });
    await done;
    expect(toasts).toEqual(["Vendetta can't find that conversation"]);
    expect(asked()).toHaveLength(1);
  });

  it("asks again when no answer came, or the connection dropped", async () => {
    const { store, receive, toasts, done, asked, answer } = opening();
    await vi.advanceTimersByTimeAsync(8_600);
    expect(asked()).toHaveLength(2);
    link(store, "connecting");
    await vi.advanceTimersByTimeAsync(600);
    link(store, "online");
    await vi.advanceTimersByTimeAsync(600);
    expect(asked()).toHaveLength(3);
    receive({ type: "topic", seq: 1, topic });
    await answer({ ok: true, value: { topic: "t1" } });
    await done;
    expect(toasts).toEqual([]);
    expect(store.focus).toMatchObject({ topic: "t1" });
  });

  it("says it can't find a chat the server names and never tells of", async () => {
    const { toasts, done, asked, answer } = opening();
    for (let tries = 0; !toasts.length && tries < 20; tries++) {
      await answer({ ok: true, value: { topic: "hidden" } });
      await vi.advanceTimersByTimeAsync(500);
    }
    await done;
    expect(toasts).toEqual(["Vendetta can't find that conversation"]);
    expect(asked().length).toBeLessThan(13);
  });
});

describe("a tapped alert", () => {
  it("opens its agent's own chat offline, from the chats held", async () => {
    const { store, sent, receive } = connected();
    const chat = (id: string, fleet_key: string) => ({ id, title: id, state: "idle", master: false, manager: false, read: "0", created_ms: 1, muted: false, kept: false, ephemeral: false, reload_pending: false, conversation: "a".repeat(32), fleet_key });
    const topics = [chat("boxed", "b".repeat(32)), chat("host", "c".repeat(32))];
    receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features: {}, groups: [], topics, messages: [], root_read: "0", queues: [] });
    for (const [topic, name] of [["host", "c"], ["boxed", "b"]]) {
      await store.openReferenced({ hash: name.repeat(32) });
      expect(store.focus).toMatchObject({ topic });
    }
    expect(sent.filter((frame) => frame.type === "agents")).toEqual([]);
    location.hash = "";
  });
});

describe("a tapped mention", () => {
  it("opens the copy it names offline, never the session's other one", () => {
    const { store, sent, receive } = connected();
    const chat = (id: string, fleet_key: string) => ({ id, title: id, state: "idle", master: false, manager: false, read: "0", created_ms: 1, muted: false, kept: false, ephemeral: false, reload_pending: false, conversation: "a".repeat(32), fleet_key });
    const copies = [["host", "b"], ["boxed", "c"]] as const;
    const messages = copies.map(([topic, name], at) => ({
      id: String(at + 1), topic: "lead", from: "owner", ts: at + 1, kind: "text", format: "plain", rev: 0,
      text: `ask @Helper\n\nVendetta references:\n- @Helper: Vendetta agent (claude), link vendetta://conversation/${name.repeat(32)}, conversation_key ${topic}`,
    }));
    receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features: {}, groups: [], topics: [chat("lead", "d".repeat(32)), ...copies.map(([id, name]) => chat(id, name.repeat(32)))], messages, root_read: "0", queues: [] });
    for (const [at, [topic]] of copies.entries()) {
      const message = store.state.messages.lead[at];
      store.openReference(message.mentions![0].link, message.refs);
      expect(store.focus).toMatchObject({ topic });
    }
    expect(sent.filter((frame) => frame.type === "agents")).toEqual([]);
    location.hash = "";
  });
});

describe("the chat looked at in command mode", () => {
  it("is named by its own key, never the hash its session's copy shares", () => {
    const { store, sent, receive } = connected();
    const chat = (id: string, fleet_key?: string) => ({ id, title: id, state: "idle", master: false, manager: false, read: "0", created_ms: 1, muted: false, kept: false, ephemeral: false, reload_pending: false, conversation: "a".repeat(32), ...(fleet_key && { fleet_key }) });
    const topics = [chat("host", "b".repeat(32)), chat("boxed", "c".repeat(32)), chat("plain")];
    receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features: {}, groups: [], topics, messages: [], root_read: "0", queues: [] });
    store.command = { since: 1 };
    const told = () => sent.filter((frame) => frame.type === "command").at(-1);
    for (const [topic, name] of [["boxed", "c"], ["host", "b"], ["plain", "a"]]) {
      store.lookAt(topic);
      expect(told()).toEqual({ type: "command", on: true, looking_at: name.repeat(32) });
    }
    store.lookAt(undefined);
    expect(told()).toEqual({ type: "command", on: true });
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

  it("waits as long as the server does for what stops or starts an agent", async () => {
    vi.useFakeTimers();
    try {
      const { store, sent, receive } = connected();
      const entry = { id: "h1", title: "Shopping", conversationKey: "c1" } as HistoryEntry;
      const asked = [() => store.stopAgent("t1"), () => store.forceStopAgent("t1"), () => store.restartAgent("t1"), () => store.resumeAgent(entry)];
      for (const ask of asked) {
        const done = ask();
        const { request, action } = sent.at(-1)!;
        await vi.advanceTimersByTimeAsync(185_000);
        receive({ type: "agents_result", request, action, ok: true, value: {} });
        expect(await done, String(action)).toMatchObject({ kind: "done" });
      }
    } finally {
      vi.useRealTimers();
    }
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
    const store = newStore();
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
    const store = newStore();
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
    const offline = newStore().sendFromPage("t1", "hi", { blob: "b7", title: "Log" });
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
    expect(store.linkedPage).toEqual({ name: "2026-10-31-log", blob: "b9", title: "Training log", topic: "t7", note: null });
    store.closeLinkedPage();
    const missing = store.openPageLink("gone");
    receive({ type: "page_result", request: sent[1].request, ok: false, message: "No page has that name" });
    expect(await missing).toBe(false);
    expect(store.linkedPage).toBeUndefined();
    expect(store.toast).toMatchObject({ text: "No page has that name", error: true });
  });

  it("opens a page from the chat its link is in, else the link as any other", async () => {
    const { store, sent, receive } = connected();
    const tab = vi.fn();
    vi.stubGlobal("window", Object.assign(Object.create(window), { open: tab }));
    const href = "https://hub.example/?page=plan";
    const opening = store.openPageLink("plan", { topic: "t7", href });
    expect(sent[0]).toMatchObject({ type: "page", action: "open", args: { page: "plan", topic: "t7" } });
    receive({ type: "page_result", request: sent[0].request, ok: true, data: { blob: "b9", title: "Plan", topic: "t7" } });
    expect(await opening).toBe(true);
    expect(tab).not.toHaveBeenCalled();
    store.closeLinkedPage();
    const refused = store.openPageLink("plan", { topic: "t7", href });
    receive({ type: "page_result", request: sent[1].request, ok: false, reason: "page_not_shown", message: "This chat's agent has no page of that name." });
    expect(await refused).toBe(false);
    expect(tab.mock.calls).toEqual([[href, "_blank", "noopener,noreferrer"]]);
    expect([store.linkedPage, store.toast]).toEqual([undefined, undefined]);
    vi.unstubAllGlobals();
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
    receive({ type: "message", seq: 4, message: { ...alert("102", 0, "ping"), history: true } });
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

  it("sends a manager's request with its photos, or its voice note alone", async () => {
    const { store, sent } = synced();
    const manager = { project: "vendetta", cwd: "/p/mux", manager: true, members: [] };
    void store.createAgent({ ...manager, task: "Crop it", attachments: [{ kind: "photo", mime: "image/png", data: new Blob(["p"]) }] });
    await vi.waitFor(() => expect(sent.length).toBe(1));
    expect(sent[0].args).toMatchObject({ manager: true, task: "Crop it", attachments: [{ kind: "photo", mime: "image/png" }] });
    void store.createAgent({ ...manager, voice: { kind: "voice", mime: "audio/mp4", data: new Blob(["voice"]), fileName: "note.m4a", duration: 2 } });
    await vi.waitFor(() => expect(sent.length).toBe(2));
    expect(sent[1].args).toMatchObject({ manager: true, attachments: [{ kind: "voice", mime: "audio/mp4", duration: 2 }] });
    expect(sent[1].args).not.toHaveProperty("task");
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
    expect(store.toast).toMatchObject({ text: "Added to Lead's team", error: false });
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
    expect(sent[0]).toMatchObject({ type: "agents", action: "delete", args: { topic: "a", waits: true } });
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

  it("says when a deleted agent's turn may go on, naming the chat among several", async () => {
    const { store, sent, receive } = synced();
    const one = store.deleteAgents([{ topic: "a", title: "Alpha" }]);
    receive({ type: "agents_result", request: sent[0].request, action: "delete", ok: true, value: { conversation_key: "k-a", continues: "Its turn may go on." } });
    await one;
    expect(store.toast).toMatchObject({ text: "Deleted Alpha. Its turn may go on.", warning: true, error: false });
    const deletions = () => sent.filter((f) => f.action === "delete");
    const several = store.deleteAgents([
      { topic: "c", title: "Charlie" },
      { conversationKey: "k-old", title: "Old" },
    ]);
    receive({ type: "agents_result", request: deletions()[1].request, action: "delete", ok: true, value: { conversation_key: "k-c", continues: "Its turn may go on." } });
    await expect.poll(() => deletions().length).toBe(3);
    receive({ type: "agents_result", request: deletions()[2].request, action: "delete", ok: true, value: { conversation_key: "k-old" } });
    await several;
    expect(store.toast).toMatchObject({ text: "Deleted 2 chats. Charlie: Its turn may go on.", warning: true });
  });

  it("keeps a refusal that says whose turn goes on as long as a warning", async () => {
    const { store, sent, receive } = synced();
    const deletions = () => sent.filter((f) => f.action === "delete");
    const refuse = (request: unknown) => receive({ type: "agents_result", request, action: "delete", ok: false, uncertain: false, message: "It is kept." });
    vi.useFakeTimers();
    try {
      const refused = store.deleteAgents([{ topic: "c", title: "Charlie" }]);
      refuse(deletions()[0].request);
      await refused;
      expect(store.toast).toMatchObject({ text: "It is kept.", error: true });
      vi.advanceTimersByTime(3000);
      expect(store.toast).toBeUndefined();
      const several = store.deleteAgents([
        { topic: "a", title: "Alpha" },
        { topic: "c", title: "Charlie" },
      ]);
      receive({ type: "agents_result", request: deletions()[1].request, action: "delete", ok: true, value: { conversation_key: "k-a", continues: "Its turn may go on." } });
      await vi.waitFor(() => expect(deletions().length).toBe(3));
      refuse(deletions()[2].request);
      await several;
      expect(store.toast).toMatchObject({ text: "Deleted 1 of 2. Charlie was not deleted: It is kept. Alpha: Its turn may go on.", error: true });
      expect(store.toast?.warning).toBeUndefined();
      vi.advanceTimersByTime(8000);
      expect(store.toast).toBeDefined();
      vi.advanceTimersByTime(2000);
      expect(store.toast).toBeUndefined();
    } finally {
      vi.useRealTimers();
    }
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
    expect(store.toast).toMatchObject({ text: "Deleted 1 of 2. Charlie was not deleted: It is working, asking, or waiting on an approval; wait for it, or interrupt it first.", error: true });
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
    expect(writeHere).toHaveBeenCalledWith("voiceMaxSeconds", 900);
    vi.mocked(writeHere).mockClear();
    receive({ type: "welcome", epoch: "e", seq: 1, device: "d", features: { ...features, voice_max_seconds: 900 } });
    expect(writeHere).not.toHaveBeenCalledWith("voiceMaxSeconds", expect.anything());
    receive({ type: "welcome", epoch: "e", seq: 1, device: "d", features: { ...features, voice_max_seconds: 120 } });
    expect(writeHere).toHaveBeenCalledWith("voiceMaxSeconds", 120);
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

  it("keeps every one that waits for its server", async () => {
    const { store } = await synced();
    Object.assign(store, { link: { kind: "waiting" }, session: { send: () => true, sendChecked: async () => "notSent" } });
    for (let i = 0; i < 22; i++) store.send("", "t1", undefined, [note]);
    await vi.waitFor(() => expect(store.state.messages.t1.filter((m) => m.receipt === "waiting")).toHaveLength(22));
    const first = store.state.messages.t1[0].clientId;
    store.keepVoice("t1", note, "Not sent");
    expect(keptSaves.at(-1)).toHaveLength(23);
    expect(removedBlobs).not.toContain(`local-${first}-0`);
  });
});

describe("the owner's sends", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  const snapshot = { type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [{ id: "t1", title: "Coach", state: "idle", group: "g1", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false }], messages: [], root_read: "0", queues: [] };

  /** A store whose checked sends end as `delivery`. */
  function sending(delivery: string) {
    const store = newStore();
    const checked: Record<string, unknown>[] = [];
    Object.assign(store, { link: { kind: "online" }, session: { send: () => true, sendChecked: async (frame: Record<string, unknown>) => (checked.push(frame), delivery) } });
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

  const waiting = { delivery: "sending", receipt: "waiting", cancellable: true, reason: "Its chat can't be reached. It goes by itself once it can." };
  /** The server is away, then back with what it holds. */
  const away = (store: AppStore) => {
    link(store, "connecting");
    Object.assign(store, { session: { send: () => false, sendChecked: async () => "notSent" } });
  };
  const back = (store: AppStore, checked: Record<string, unknown>[], sent = (frame: Record<string, unknown>): unknown => frame) => {
    Object.assign(store, { session: { send: () => true, sendChecked: async (frame: Record<string, unknown>) => (sent(frame), checked.push(frame), "written") } });
    link(store, "online");
    receive(store, snapshot);
  };

  it("wait while no link can be had, however long, and go once in the order written", async () => {
    const { store, checked } = sending("written");
    away(store);
    const upload = vi.spyOn(store.videoUploads, "upload").mockResolvedValue();
    const mentions = [{ kind: "agent" as const, id: "t1" }];
    const ids = [
      store.send("First @Coach", "t1", undefined, [], mentions)!,
      store.send("", "t1", undefined, [{ kind: "video", mime: "video/mp4", data: new Blob(["v"]) }])!,
      store.send("", "t1", undefined, [{ ...photo(), kind: "voice" as const }])!,
      store.send("Last", "t1")!,
    ];
    await settled();
    for (const id of ids) expect(mine(store, id)).toMatchObject({ delivery: "sending", receipt: "waiting", cancellable: true });
    expect(mine(store, ids[0])).toMatchObject(waiting);
    expect(upload).not.toHaveBeenCalled();
    vi.setSystemTime(Date.now() + 3 * 24 * 60 * 60 * 1000);
    try {
      back(store, checked);
      await vi.waitFor(() => expect(sends(checked)).toHaveLength(4));
      // A second snapshot has none go twice.
      receive(store, snapshot);
      await settled();
      expect(sends(checked).map((frame) => frame.client_id)).toEqual(ids);
      expect(sends(checked)[0].mentions).toEqual(mentions);
      expect(sends(checked)[2].attachments).toHaveLength(1);
      expect(mine(store, ids[0]).receipt).toBeUndefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it("written to a group whose keeper is away go in order as soon as it is back", async () => {
    const { store, checked } = sending("written");
    const group = (seq: number, away: boolean) =>
      receive(store, { type: "topic", seq, topic: { ...snapshot.topics[0], group_chat: { members: [], asks: [], away } } });
    group(2, true);
    const ids = [store.send("First", "t1")!, store.send("Second", "t1")!];
    await settled();
    for (const id of ids) expect(mine(store, id)).toMatchObject({ receipt: "waiting", cancellable: true });
    expect(mine(store, ids[0]).reason).toContain("The group can't be reached");
    expect(sends(checked)).toEqual([]);
    group(3, false);
    await vi.waitFor(() => expect(sends(checked)).toHaveLength(2));
    expect(sends(checked).map((frame) => frame.client_id)).toEqual(ids);
  });

  it.each([
    ["never looked away", []],
    ["was away and back before the refusal came", [true, false]],
  ])("refused by a group that %s go again after a rest, once and in order", async (_, looks) => {
    const { store, checked } = sending("written");
    let seq = 2;
    const group = (away: boolean) =>
      receive(store, { type: "topic", seq: seq++, topic: { ...snapshot.topics[0], group_chat: { members: [], asks: [], away } } });
    group(false);
    const ids = [store.send("First", "t1")!, store.send("Second", "t1")!];
    await vi.waitFor(() => expect(sends(checked)).toHaveLength(2));
    vi.useFakeTimers();
    try {
      for (const away of looks) group(away);
      for (const id of ids) receive(store, { type: "send_failed", client_id: id, reason: "starting", message: "The group can't be reached" });
      for (const id of ids) expect(mine(store, id)).toMatchObject({ receipt: "waiting", cancellable: true });
      // Nothing else that comes has them go earlier.
      group(false);
      await vi.advanceTimersByTimeAsync(1500);
      expect(sends(checked)).toHaveLength(2);
      await vi.advanceTimersByTimeAsync(1000);
      expect(sends(checked).map((frame) => frame.client_id)).toEqual([...ids, ...ids]);
      await vi.advanceTimersByTimeAsync(10_000);
      expect(sends(checked)).toHaveLength(4);
    } finally {
      vi.useRealTimers();
    }
  });

  it("written as the link dies go in the order written, though the next link is there before the last is given up", async () => {
    const { store, checked } = sending("written");
    let giveUp = (_: string) => {};
    const first = vi.fn(() => new Promise<string>((resolve) => (giveUp = resolve)));
    Object.assign(store, { session: { send: () => true, sendChecked: first } });
    const ids = [store.send("First", "t1")!, store.send("Second", "t1")!];
    await settled();
    expect(first).toHaveBeenCalledTimes(1);
    back(store, checked);
    giveUp("notSent");
    await vi.waitFor(() => expect(sends(checked)).toHaveLength(2));
    expect(sends(checked).map((frame) => frame.client_id)).toEqual(ids);
  });

  it("that wait are taken back in this browser, and never go", async () => {
    const { store, checked } = sending("written");
    away(store);
    const clientId = store.send("Hi", "t1")!;
    await settled();
    expect(store.cancelWaiting(mine(store, clientId))).toBe(true);
    expect(store.state.messages.t1 ?? []).toEqual([]);
    back(store, checked);
    await settled();
    expect(sends(checked)).toEqual([]);
  });

  it("written as earlier ones of their chat still go wait their turn, and go though the link drops between", async () => {
    const { store, checked } = sending("written");
    away(store);
    let uploaded = () => {};
    vi.spyOn(store.videoUploads, "upload").mockImplementation(() => new Promise<void>((resolve) => (uploaded = resolve)));
    const video = store.send("", "t1", undefined, [{ kind: "video", mime: "video/mp4", data: new Blob(["v"]) }])!;
    const second = store.send("Second", "t1")!;
    back(store, checked);
    await vi.waitFor(() => expect(store.uploading.has(video)).toBe(true));
    const third = store.send("Third", "t1")!;
    for (const id of [second, third]) expect(mine(store, id)).toMatchObject({ receipt: "waiting", reason: "It goes after the ones before it." });
    away(store);
    expect(mine(store, second)).toMatchObject(waiting);
    back(store, checked);
    await settled();
    expect(sends(checked)).toEqual([]);
    uploaded();
    await vi.waitFor(() => expect(sends(checked).map((frame) => frame.client_id)).toEqual([video, second, third]));
  });

  it("that waited for a chat since deleted are said, with their words", async () => {
    const { store, checked } = sending("written");
    const toasts: string[] = [];
    store.showToast = (text: string) => void toasts.push(text);
    away(store);
    store.send("Ship it", "t1");
    await settled();
    link(store, "online");
    receive(store, { ...snapshot, topics: [] });
    await settled();
    expect(toasts).toEqual(["“Coach” is no longer on this server. Your message there was not sent: Ship it"]);
    expect(sends(checked)).toEqual([]);
  });

  it("are said with their words when an event deletes their chat, on their way too, and the refusal says no more", async () => {
    const { store, checked } = sending("written");
    const toasts: string[] = [];
    store.showToast = (text: string) => void toasts.push(text);
    const went = store.send("On its way", "t1")!;
    await settled();
    away(store);
    store.send("Ship it", "t1");
    await settled();
    link(store, "online");
    receive(store, { type: "events", events: [{ type: "topic_deleted", seq: 2, topic: "t1" }] });
    receive(store, { type: "send_failed", client_id: went, message: "Unknown topic" });
    await settled();
    expect(toasts).toEqual([
      "“Coach” is no longer on this server. Your message there was not confirmed: On its way",
      "“Coach” is no longer on this server. Your message there was not sent: Ship it",
    ]);
    expect(sends(checked)).toHaveLength(1);
    expect(asideSending(store.state, went)).toBeUndefined();
  });

  it("go on past one whose attachment can't be read, and take the kept copy of a file changed since", async () => {
    const { store, checked } = sending("written");
    vi.spyOn(store, "savedAttachments").mockImplementation(async (message) => (message.text === "kept" ? [{ ...file(), data: new Blob(["old"]) }] : undefined));
    away(store);
    const file = () => ({ kind: "document" as const, mime: "text/plain", data: Object.assign(new Blob(["old"]), { changed: true }), fileName: "a.txt" });
    const lost = store.send("lost", "t1", undefined, [file()])!;
    store.send("kept", "t1", undefined, [file()]);
    store.send("after", "t1");
    await settled();
    back(store, checked);
    await vi.waitFor(() => expect(sends(checked).map((frame) => frame.text)).toEqual(["kept", "after"]));
    expect(mine(store, lost)).toMatchObject({ delivery: "failed", error: "Its attachment can't be read." });
  });

  it("wait on while their chat's computer is away, and go once it is linked", async () => {
    const { store, checked } = sending("written");
    away(store);
    store.send("Hi", "t1");
    await settled();
    let unreachable = true;
    Object.assign(store, { endpoints: { workerUnreachable: () => unreachable } });
    const topics = [{ ...snapshot.topics[0], worker: { id: "w2", name: "vm" } }];
    Object.assign(store, { session: { send: () => true, sendChecked: async (frame: Record<string, unknown>) => (checked.push(frame), "written") } });
    link(store, "online");
    receive(store, { ...snapshot, topics });
    await settled();
    expect(sends(checked)).toEqual([]);
    unreachable = false;
    store.sendAllWaiting();
    await vi.waitFor(() => expect(sends(checked)).toHaveLength(1));
  });

  it("wait for the next connection when the write failed, as the server may have them", async () => {
    const { store, checked } = sending("unconfirmed");
    const clientId = store.send("Hi", "t1")!;
    await settled();
    expect(mine(store, clientId)).toMatchObject({ delivery: "sending" });
    expect(mine(store, clientId).error).toBeUndefined();
    back(store, checked);
    await settled();
    expect(sends(checked).map((frame) => frame.client_id)).toEqual([clientId, clientId]);
    expect(store.state.messages.t1.filter((m) => m.clientId === clientId)).toHaveLength(1);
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

  /** The server answers after a dropped connection, with what `checked` hears. */
  const again = async (store: AppStore) => {
    link(store, "connecting");
    link(store, "online");
    receive(store, { ...snapshot, seq: (store.state.seq ?? 1) + 1, features: { ...snapshot.features, send_age: true } });
    await settled();
    await settled();
  };

  it("go again at each connection, with their files and how long ago they went, until their outcome is known", async () => {
    const { store, checked } = sending("written");
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    expect(sends(checked)[0].ago_ms).toBeUndefined();
    for (const times of [2, 3]) {
      await again(store);
      expect(sends(checked)).toHaveLength(times);
      expect(mine(store, clientId).delivery).toBe("sending");
    }
    expect(new Set(sends(checked).map((frame) => frame.client_id))).toEqual(new Set([clientId]));
    expect(sends(checked)[2]).toMatchObject({ attachments: sends(checked)[0].attachments, ago_ms: expect.any(Number) });
    // The server has it, and may lose it still.
    took(store, clientId, "m1", [{ id: "b1", mime: "image/png", size: 1 }]);
    await again(store);
    expect(sends(checked)).toHaveLength(4);
    expect(removedBlobs).not.toContain(`local-${clientId}-0`);
    receive(store, { type: "sent", client_id: clientId, id: "m1", outcome: "accepted" });
    expect(removedBlobs).toContain(`local-${clientId}-0`);
    await again(store);
    expect(sends(checked)).toHaveLength(4);
    expect(store.state.messages.t1.filter((m) => m.clientId === clientId)).toHaveLength(1);
  });

  it("read as not confirmed when the server says they may have arrived, and go as new at the owner's word", async () => {
    const { store, checked } = sending("written");
    const clientId = store.send("Hi", "t1")!;
    await settled();
    await again(store);
    receive(store, { type: "send_failed", client_id: clientId, unsure: true, message: "It may have arrived." });
    expect(mine(store, clientId)).toMatchObject({ delivery: "failed", error: UNCONFIRMED });
    expect(UNCONFIRMED).toBe("Not confirmed");
    await again(store);
    expect(sends(checked)).toHaveLength(2);
    await store.resend(mine(store, clientId));
    await settled();
    expect(sends(checked)).toHaveLength(3);
    expect(sends(checked)[2]).toMatchObject({ client_id: clientId, text: "Hi" });
    expect(sends(checked)[2].ago_ms).toBeUndefined();
  });

  it("go as a new message in their place, with their files, when their row says they may have arrived", async () => {
    const { store, checked } = sending("written");
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    receive(store, { type: "send_failed", client_id: clientId, unsure: true, message: "It may have arrived." });
    const saved = JSON.parse(chat.saveSend(store.state, clientId)!) as Record<string, unknown>;
    expect(saved.went_to).toEqual([""]);
    store.state = chat.loadSend(store.state, clientId, JSON.stringify({ ...saved, went_to: ["unknown"] }));
    expect(chat.mayRunTwice(store.state, clientId)).toBe(true);
    const drop = vi.spyOn(heldSends, "drop");
    store.record([clientId]);
    await store.resend(mine(store, clientId));
    await settled();
    expect(sends(checked)).toHaveLength(2);
    const next = sends(checked)[1].client_id as string;
    expect(next).not.toBe(clientId);
    expect(sends(checked)[1]).toMatchObject({ text: "Hi", attachments: sends(checked)[0].attachments });
    expect(sends(checked)[1].ago_ms).toBeUndefined();
    // Nothing brings the old one back.
    expect(store.state.messages.t1.filter((m) => m.from === "owner").map((m) => m.clientId)).toEqual([next]);
    expect(drop).toHaveBeenCalledWith([clientId]);
    expect(removedBlobs).toContain(`local-${clientId}-0`);
    expect(removedBlobs).not.toContain(`local-${next}-0`);
    drop.mockRestore();
  });

  it("from a page are unknown to it when nothing confirmed them, and go on by themselves", async () => {
    const { store, checked } = sending("written");
    const heard = store.sendPageMarks("t1", "Fix these", [], []);
    await settled();
    link(store, "connecting");
    expect(await heard).toMatchObject({ kind: "uncertain" });
    await again(store);
    expect(sends(checked)).toHaveLength(2);
    expect(sends(checked)[1]).toMatchObject({ client_id: sends(checked)[0].client_id, page_marks: [] });
  });

  it("are kept before they are written, as the page may end meanwhile", async () => {
    const { store } = sending("written");
    const kept: string[] = [];
    const keep = vi.spyOn(heldSends, "keep").mockImplementation((sends) => void kept.push(...Object.keys(sends)));
    const seen: boolean[] = [];
    Object.assign((store as unknown as { session: object }).session, { sendChecked: async (frame: Record<string, unknown>) => (seen.push(kept.includes(String(frame.client_id))), "written") });
    store.send("Hello", "t1");
    await settled();
    expect(seen).toEqual([true]);
    keep.mockRestore();
  });

  it("go only once this browser kept their files, so a refusal finds them however soon the page ends", async () => {
    const { store, checked } = sending("written");
    let keep = () => {};
    const stored = vi.spyOn(store.blobs, "stored").mockReturnValue(new Promise<void>((resolve) => (keep = resolve)));
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    expect(stored).toHaveBeenCalledWith([`local-${clientId}-0`]);
    expect(sends(checked)).toHaveLength(0);
    keep();
    await settled();
    expect(sends(checked).map((frame) => frame.client_id)).toEqual([clientId]);
  });

  it("say so instead of going when they carry more inline than a frame takes", async () => {
    const { store, checked } = sending("written");
    const big = () => ({ kind: "document" as const, mime: "application/pdf", data: Object.assign(new Blob(["x"]), {}) });
    const files = [big(), big()];
    for (const file of files) Object.defineProperty(file.data, "size", { value: 19 * 1024 * 1024 });
    const clientId = store.send("Two papers", "t1", undefined, files)!;
    await settled();
    expect(sends(checked)).toHaveLength(0);
    expect(mine(store, clientId)).toMatchObject({ delivery: "failed", error: expect.stringContaining("32 MB together") });
    // Those behind it go.
    store.send("Next", "t1");
    await settled();
    expect(sends(checked)).toHaveLength(1);
  });

  it("stay kept, and go, when the state held is dropped or their chat is not found", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    const held: Record<string, string> = {};
    const spies = [
      vi.spyOn(heldSends, "load").mockImplementation(() => ({ ...held })),
      vi.spyOn(heldSends, "keep").mockImplementation((sends) => void Object.assign(held, sends)),
      vi.spyOn(heldSends, "drop").mockImplementation((ids) => ids.forEach((id) => delete held[id])),
    ];
    const { store, checked } = sending("written");
    const clientId = store.send("Hello", "t1")!;
    await settled();
    Object.assign((store as unknown as { session: object }).session, { resync() {} });
    store.startOver();
    store.settleHeld();
    expect(Object.keys(held)).toEqual([clientId]);
    await settled();
    receive(store, snapshot);
    await again(store);
    expect(sends(checked).map((frame) => frame.client_id)).toEqual([clientId, clientId]);
    chatAway(store).leaves();
    store.settleHeld();
    expect(Object.keys(held)).toEqual([clientId]);
    spies.forEach((spy) => spy.mockRestore());
  });

  it("go no more once refused", async () => {
    const { store, checked } = sending("written");
    const refused = store.send("Hello", "t1")!;
    await settled();
    receive(store, { type: "send_failed", client_id: refused, message: "No" });
    await again(store);
    expect(sends(checked)).toHaveLength(1);
  });

  it("send a failed one with attachments again under its own ID, with the same attachments", async () => {
    const { store, checked } = sending("written");
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    receive(store, { type: "send_failed", client_id: clientId, message: "Try again" });
    await store.resend(mine(store, clientId));
    await settled();
    expect(sends(checked).map((frame) => frame.client_id)).toEqual([clientId, clientId]);
    expect(sends(checked)[1].attachments).toEqual(sends(checked)[0].attachments);
    expect(store.state.messages.t1.filter((m) => m.clientId === clientId)).toHaveLength(1);
  });

  /** The owner's Send again of a clip its server refused, its upload ending as `uploaded` is called. */
  async function clipAgain() {
    const { store, checked } = sending("written");
    let uploaded = () => {};
    const upload = vi.spyOn(store.videoUploads, "upload").mockResolvedValue();
    const clientId = store.send("Hi", "t1", undefined, [{ kind: "video", mime: "video/mp4", data: new Blob(["v"]) }])!;
    await settled();
    await settled();
    expect(sends(checked)).toHaveLength(1);
    receive(store, { type: "send_failed", client_id: clientId, message: "Try again" });
    upload.mockImplementation(() => new Promise<void>((resolve) => (uploaded = resolve)));
    const again = async () => {
      void store.resend(mine(store, clientId));
      await settled();
      expect(store.uploading.has(clientId)).toBe(true);
    };
    const ends = async () => {
      uploaded();
      await settled();
      await settled();
    };
    return { store, checked, clientId, again, ends };
  }

  it("go no more once their outcome is known as their file goes up again", async () => {
    for (const ended of [false, true]) {
      const { store, checked, clientId, again, ends } = await clipAgain();
      await again();
      took(store, clientId, "m1");
      if (ended) receive(store, { type: "outcome", seq: 3, topic: "t1", id: "m1", outcome: "accepted" });
      await ends();
      expect(sends(checked)).toHaveLength(ended ? 1 : 2);
      expect(mine(store, clientId).delivery).not.toBe("failed");
    }
  });

  /** A just-started coordinator names the chat by another ID, which it alone takes, and by no key until `back`. */
  function chatAway(store: AppStore) {
    const [topic] = snapshot.topics;
    receive(store, { ...snapshot, topics: [{ ...topic, fleet_key: "conversation-a" }] });
    const session = (store as unknown as { session: { sendChecked: (frame: Record<string, unknown>) => Promise<string> } }).session;
    const write = session.sendChecked;
    session.sendChecked = async (frame) => {
      const delivery = await write(frame);
      if (!store.state.topics[String(frame.topic)]) receive(store, { type: "send_failed", client_id: frame.client_id, message: "That chat is gone" });
      return delivery;
    };
    return {
      leaves: () => {
        receive(store, { ...snapshot, epoch: "f", topics: [{ ...topic, id: "t2" }] });
        expect(Object.values(store.state.messages).flat()).toEqual([]);
      },
      back: () => receive(store, { type: "topic", seq: 2, topic: { ...topic, id: "t2", fleet_key: "conversation-a" } }),
    };
  }

  it("go to their chat's new ID, or once it is back, when a snapshot sets it aside as their file goes up", async () => {
    for (const early of [true, false]) {
      const { store, checked } = sending("written");
      const { leaves, back } = chatAway(store);
      let uploaded = () => {};
      vi.spyOn(store.videoUploads, "upload").mockImplementation(() => new Promise<void>((resolve) => (uploaded = resolve)));
      const clientId = store.send("Hi", "t1", undefined, [{ kind: "video", mime: "video/mp4", data: new Blob(["v"]) }])!;
      await settled();
      leaves();
      if (early) back();
      uploaded();
      await settled();
      await settled();
      if (!early) {
        expect(sends(checked)).toEqual([]);
        // It waits for its chat, and goes by itself; what went up is there.
        back();
        await settled();
        uploaded();
        await vi.waitFor(() => expect(sends(checked)).toHaveLength(1));
      }
      expect(sends(checked)).toMatchObject([{ client_id: clientId, topic: "t2" }]);
      expect(store.state.messages.t2).toMatchObject([{ clientId, delivery: "sending" }]);
    }
  });

  it("as a reply with a file name what it replies to, when its chat is back under another ID", async () => {
    const { store, checked } = sending("written");
    const { leaves, back } = chatAway(store);
    receive(store, { type: "message", seq: 2, message: { id: "700", topic: "t1", from: "agent", ts: 5, kind: "text", text: "Done", format: "markdown", anchor: "a1", blobs: [] } });
    let uploaded = () => {};
    vi.spyOn(store.videoUploads, "upload").mockImplementation(() => new Promise<void>((resolve) => (uploaded = resolve)));
    store.send("Hi", "t1", "700", [{ kind: "video", mime: "video/mp4", data: new Blob(["v"]) }]);
    await settled();
    leaves();
    back();
    uploaded();
    await settled();
    await settled();
    expect(sends(checked)).toMatchObject([{ topic: "t2", reply_to: "700" }]);
  });

  it("upload under IDs made from their client ID, so sending again finds what Vendetta holds", async () => {
    const store = newStore();
    const upload = vi.spyOn(store.videoUploads, "upload").mockResolvedValue();
    const video = { kind: "video" as const, mime: "video/mp4", data: new Blob(["v"]) };
    const file = { kind: "video" as const, mime: "video/mp4", data: new Blob(["w"]), upload: "kept" };
    await store.uploadFiles([photo(), video, file], () => {}, "c1");
    expect(upload.mock.calls.map((call) => call[0])).toEqual(["c1-1", "kept"]);
    expect(video).toMatchObject({ upload: "c1-1" });
  });

  it("lost in a restart, go again on the same connection with their attachments, and show once", async () => {
    const { store, checked } = sending("written");
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    took(store, clientId, "m1", [{ id: "b1", mime: "image/png", size: 1 }]);
    receive(store, { type: "delivered", seq: 3, id: "m1" });
    receive(store, { type: "lost", sends: [{ client_id: clientId, id: "m1", topic: "t1" }] });
    await settled();
    await settled();
    expect(sends(checked).map((frame) => frame.client_id)).toEqual([clientId, clientId]);
    expect(sends(checked)[1].attachments).toEqual(sends(checked)[0].attachments);
    receive(store, { type: "message", seq: 4, message: { id: "m2", topic: "t1", from: "owner", ts: 1, kind: "text", text: "Hi", format: "plain", client_id: clientId, outcome: "accepted" } });
    expect(store.state.messages.t1.filter((m) => m.clientId === clientId)).toMatchObject([{ id: "m2" }]);
  });

  it("lost in a restart with attachments no longer held, read as not sent", async () => {
    const { store, checked } = sending("written");
    const clientId = store.send("Hi", "t1", undefined, [photo()])!;
    await settled();
    took(store, clientId, "m1", [{ id: "b1", mime: "image/png", size: 1 }]);
    store.localUploads.clear();
    vi.spyOn(store, "savedAttachments").mockResolvedValue(undefined);
    receive(store, { type: "lost", sends: [{ client_id: clientId, id: "m1", topic: "t1" }] });
    await settled();
    await settled();
    expect(sends(checked)).toHaveLength(1);
    expect(mine(store, clientId).delivery).toBe("failed");
  });

  it("send a refused page-marks send again as it was", async () => {
    const { store, checked } = sending("written");
    const marks = [{ number: 1, plugin: "diff", page: "p", item: "i", note: "Here" }];
    void store.sendPageMarks("t1", "Look", [{ page: "p" } as never], marks);
    await settled();
    const { client_id: id } = sends(checked)[0];
    expect(store.state.messages.t1.find((m) => m.clientId === id)?.pageMarks).toHaveLength(1);
    await again(store);
    expect(sends(checked)[1].page_marks).toEqual([{ page: "p" }]);
  });

  it("wait without a session", async () => {
    const store = newStore();
    (store as unknown as { handle: (f: Record<string, unknown>) => void }).handle(snapshot);
    const clientId = store.send("Hi", "t1")!;
    await settled();
    expect(mine(store, clientId)).toMatchObject(waiting);
  });
});

describe("network changes", () => {
  function watched() {
    const store = newStore();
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

describe("a request refused as busy", () => {
  it("is asked again after a pause when it only reads, and settles with the answer", async () => {
    vi.useFakeTimers();
    const { store, sent, receive } = connected();
    const listed = store.call("schedule", "list");
    expect(sent.at(-1)).toMatchObject({ type: "schedule", action: "list" });
    receive({ type: "error", code: "busy", request: "schedule", id: sent.at(-1)!.request, message: "Too many requests at once; try again shortly" });
    await vi.advanceTimersByTimeAsync(400);
    expect(sent).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(200);
    expect(sent).toHaveLength(2);
    expect(sent[1]).toMatchObject({ type: "schedule", action: "list" });
    // Under the same ID: Vendetta ran nothing of the first.
    expect(sent[1].request).toBe(sent[0].request);
    receive({ type: "schedule_result", request: sent[1].request, action: "list", ok: true, value: { schedules: [] } });
    expect(await listed).toMatchObject({ kind: "done", value: { schedules: [] } });
    vi.useRealTimers();
  });

  it("stops after about ten seconds of pauses", async () => {
    vi.useFakeTimers();
    const { store, sent, receive } = connected();
    const outcome = store.call("agents", "projects");
    for (let i = 0; i < 10; i++) {
      receive({ type: "error", code: "busy", request: "agents", id: sent.at(-1)!.request, message: "busy" });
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
    expect(parseRoute("#/people")).toEqual({ kind: "home" });
    expect(parseRoute("#/hosts")).toEqual({ kind: "home" });
    expect(parseRoute("#/sharing")).toEqual({ kind: "home" });
    expect(parseRoute("#/shortcuts")).toEqual({ kind: "settings", section: "shortcuts" });
    expect(routePath({ kind: "settings", section: "shortcuts" })).toBe("shortcuts");
    expect(routePath({ kind: "settings" })).toBe("settings");
  });

  it("takes vendetta:// links to this app's screens, and nothing else", () => {
    expect(appLink("vendetta://voice")).toBeUndefined();
    expect(appLink("vendetta://voice/t4")).toBeUndefined();
    expect(appLink("vendetta://topic/abc")).toBe("#/topic/abc");
    expect(appLink("vendetta://people/ana")).toBeUndefined();
    expect(appLink("vendetta://sharing")).toBeUndefined();
    expect(appLink("vendetta://claude-login")).toBeUndefined();
    expect(appLink("vendetta://pair?url=x&code=y")).toBeUndefined();
    expect(appLink("vendetta://nowhere")).toBeUndefined();
    expect(appLink("vendetta://page/diff/change-c7f3a")).toBe("#/p/diff/change-c7f3a");
    expect(appLink("vendetta://page/diff")).toBeUndefined();
    expect(appLink("https://example.com")).toBeUndefined();
  });
});

describe("a frame that fails somewhere", () => {
  const SECRET = "HUSH-HUSH";
  const topic = (id: string, more: object = {}) => ({ id, title: id, state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...more });
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900, live_text: true };
  const snapshot = (more: object = {}) => ({ type: "snapshot", epoch: "e", seq: 5, device: "d", features, groups: [], topics: [topic("t1"), topic("t2")], messages: [], root_read: "0", queues: [], ...more });
  const message = (id: number, topic = "t1") => ({ id: String(id), topic, from: "agent", ts: id, kind: "text", text: `${SECRET} ${id}`, format: "plain" });
  const events = (seq: number, more: object[] = []) => ({ type: "events", seq, events: [{ type: "message", seq, message: message(seq) }, ...more] });
  const engine = () => kit.ChatEngine.prototype;
  /** Fails with words of a message in the error, as `JSON.parse` quotes what it read. */
  const fails = (): never => {
    throw new SyntaxError(`Unexpected token 'H', "${SECRET}" is not valid JSON`);
  };

  let said: string[] = [];
  let toasts: string[] = [];
  let resyncs = 0;
  beforeEach(() => {
    [said, toasts, resyncs] = [[], [], 0];
    vi.stubGlobal("fetch", async () => new Response("<html></html>"));
    for (const level of ["error", "warn"] as const) vi.spyOn(console, level).mockImplementation((...words) => void said.push(words.map((word) => (word instanceof Error ? `${word.stack} ${word.message}` : String(word))).join(" ")));
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  function started(more: object = {}) {
    const { store, sent, receive } = connected();
    Object.assign((store as unknown as { session: object }).session, { resync: () => void resyncs++ });
    const show = store.showToast.bind(store);
    store.showToast = (text: string, error?: boolean) => (toasts.push(text), show(text, error));
    receive(snapshot(more));
    return { store, sent, receive };
  }
  const texts = (store: AppStore, id = "t1") => (store.state.messages[id] ?? []).map((m) => Number(m.id));
  /** What was said: once in a toast, with the frame and the step, and never a word of a message. */
  const saidOnce = (what: string) => {
    expect(toasts).toEqual([`Couldn't read an update from Vendetta: ${what}`]);
    expect(said.some((line) => line.includes(what))).toBe(true);
    expect([...said, ...toasts].join("\n")).not.toContain(SECRET);
  };

  it("in the engine, halfway: the state is read whole from it, and the server asked again", () => {
    const { store, receive } = started();
    const real = engine().apply;
    vi.spyOn(engine(), "apply").mockImplementationOnce(function (this: kit.ChatEngine, text) {
      real.call(this, text);
      return fails();
    });
    receive(events(6));
    expect(texts(store)).toEqual([6]);
    receive(events(7));
    expect(texts(store)).toEqual([6, 7]);
    expect(resyncs).toBe(1);
    saidOnce("events (message), engine: SyntaxError");
  });

  it("in an engine that is dead after it: the store starts over at once, and takes the next ones", async () => {
    const { store, receive } = started();
    vi.spyOn(engine(), "apply").mockImplementationOnce(fails);
    vi.spyOn(engine(), "everything").mockImplementationOnce(fails);
    receive(events(6));
    expect(store.state.seq).toBe(0);
    receive(snapshot({ seq: 6, messages: [message(6)] }));
    receive(events(7));
    expect(texts(store)).toEqual([6, 7]);
    await vi.waitFor(() => expect(resyncs).toBe(1));
    saidOnce("events (message), engine: SyntaxError");
  });

  it("in reading the engine's report, or in making the state of it: no gap is left", () => {
    for (const [report, step] of [
      [(json: string) => `${SECRET}${json}`, "report: SyntaxError"],
      [() => "", "report: SyntaxError"],
      [(json: string) => JSON.stringify({ ...JSON.parse(json), chats: undefined }), "state: TypeError"],
    ] as const) {
      const { store, receive } = started();
      const real = engine().apply;
      const spy = vi.spyOn(engine(), "apply").mockImplementationOnce(function (this: kit.ChatEngine, text) {
        return report(real.call(this, text));
      });
      receive(events(6, [{ type: "topic", seq: 7, topic: topic("t3") }]));
      expect(texts(store)).toEqual([6]);
      expect(store.state.topics.t3).toBeDefined();
      receive(events(8));
      expect(texts(store)).toEqual([6, 8]);
      expect(resyncs).toBe(1);
      saidOnce(`events (message, topic), ${step}`);
      spy.mockRestore();
      [said.length, toasts.length, resyncs] = [0, 0, 0];
    }
  });

  it("in reading one effect: the others are carried out, and nothing is asked again", () => {
    const { store, receive } = started();
    const notify = vi.spyOn(store, "notify").mockImplementation(() => {});
    vi.spyOn(tasks, "parseTaskList").mockImplementationOnce(fails);
    const list = { type: "tasks", available: true, tasks: [], timezone: "UTC", pending: 0 };
    receive({ ...events(6), events: [list, ...events(6).events] });
    expect(notify).toHaveBeenCalledTimes(1);
    receive(events(7));
    expect(texts(store)).toEqual([6, 7]);
    expect(resyncs).toBe(0);
    saidOnce("events (tasks, message), reading tasks: SyntaxError");
  });

  it("in carrying out one effect, or taking one event: the others are taken", () => {
    const { store, receive } = started();
    const notify = vi.spyOn(store, "notify").mockImplementationOnce(fails).mockImplementation(() => {});
    receive(events(6, [{ type: "message", seq: 7, message: message(7, "t2") }]));
    expect(notify).toHaveBeenCalledTimes(2);
    expect([texts(store), texts(store, "t2")]).toEqual([[6], [7]]);
    saidOnce("events (message), effect incoming: SyntaxError");
    vi.spyOn(store, "pageStateHeard").mockImplementationOnce(fails);
    receive(events(8, [{ type: "page_state" }]));
    receive(events(9));
    expect(texts(store)).toEqual([6, 8, 9]);
    expect(notify).toHaveBeenCalledTimes(4);
    expect(said.at(-1)).toContain("events (message, page_state), event page_state: SyntaxError");
    expect(toasts).toHaveLength(1);
    expect(resyncs).toBe(0);
  });

  it("in a listener: the others hear of it", () => {
    const { store, receive } = started();
    let heard = 0;
    store.subscribe(fails);
    store.subscribe(() => heard++);
    receive(events(6));
    receive(events(7));
    expect(heard).toBeGreaterThanOrEqual(2);
    expect(texts(store)).toEqual([6, 7]);
    expect(toasts).toEqual([]);
    expect(said.length).toBeGreaterThan(0);
    expect(said.join("\n")).not.toContain(SECRET);
  });

  it("each time: said once a minute, and the server asked no more often", () => {
    vi.useFakeTimers();
    const { store, receive } = started();
    const real = engine().apply;
    const spy = vi.spyOn(engine(), "apply").mockImplementation(function (this: kit.ChatEngine, text) {
      return `${real.call(this, text)}!`;
    });
    for (let seq = 6; seq < 26; seq++) receive(events(seq));
    expect(texts(store)).toHaveLength(20);
    expect([toasts.length, resyncs]).toEqual([1, 1]);
    vi.advanceTimersByTime(60_000);
    expect([toasts.length, resyncs]).toEqual([1, 2]);
    receive(events(26));
    expect([toasts.length, resyncs]).toEqual([2, 2]);
    spy.mockRestore();
  });

  it("names what has no plain name as unnamed, in whatever shape it comes", () => {
    const { store, receive } = started();
    vi.spyOn(engine(), "apply").mockImplementationOnce(fails);
    receive({ type: "events", events: [null, 5, { type: SECRET }, { type: "read" }] });
    receive(events(7));
    expect(texts(store)).toEqual([7]);
    saidOnce("events (unnamed, read), engine: SyntaxError");
  });

  describe("after the drawing of a logged chat changed the engine", () => {
    /** A message sent here, whose row the log has by now, as the drawing finds out. */
    function drawn() {
      const { store, sent, receive } = started({ topics: [topic("t1", { log: { worker: "w1", chat: "c" } }), topic("t2")], lines: [{ topic: "t1", active_ms: 1, unread: 0, read_n: 1, newest_n: 1, log_chat: "c" }] });
      store.link = { kind: "online" };
      const clientId = store.send("Hi", "t1")!;
      const book = newBook("");
      book.connected();
      book.open("w1", "c");
      const at = { epoch: "e1", rev: 1, seen: 1 };
      const row = { chat: "c", key: 1, rev: 1, n: 1, kind: "message", state: "read", ts: 1000, source: clientId, request: clientId, message: { id: "c.1", topic: "c", from: "owner", ts: 1000, kind: "text", text: "Hi", format: "plain" } };
      for (let turn = 0; turn < 3; turn++)
        for (const ask of JSON.parse(book.asks()) as { id: string; action: string }[]) book.answered(ask.id, JSON.stringify(ask.action === "computers" ? { computers: [{ worker: "w1", name: "desk", at }] } : { rows: [row], more: false, chats: [], gone: [], at }));
      const mine = () => store.state.messages.t1.find((m) => m.clientId === clientId)?.delivery;
      expect(mine()).toBe("sending");
      chat.drawLogged(store.state, "t1", book);
      return { store, sent, receive, mine };
    }

    it("marking a chat read that has nothing unread keeps the change, and the next frame is applied", () => {
      for (const mark of [(store: AppStore) => store.markRead("t2"), (store: AppStore) => store.markReadCovering(["t2"])]) {
        const { store, sent, receive, mine } = drawn();
        mark(store);
        expect(mine()).toBe("accepted");
        expect(sent.filter((frame) => frame.type === "read")).toEqual([]);
        receive({ type: "events", seq: 6, events: [{ type: "message", seq: 6, message: message(6, "t2") }] });
        expect(texts(store, "t2")).toEqual([6]);
        expect(toasts.filter((text) => text !== "Nothing unread")).toEqual([]);
      }
    });

    it("live text keeps the change", () => {
      const { store, receive, mine } = drawn();
      receive({ type: "reply_text", topic: "t1", reset: true, blocks: [{ block: "k.1", at: 0, text: "Look" }] });
      expect(mine()).toBe("accepted");
      const before = store.state;
      let heard = 0;
      store.subscribe(() => heard++);
      receive({ type: "reply_text", topic: "t1", blocks: [{ block: "k.1", at: 4, text: "ing" }] });
      expect(store.state).toBe(before);
      expect(heard).toBe(0);
      expect(toasts).toEqual([]);
    });
  });
});

describe("the browser's own notifications", () => {
  const features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
  const topic = { id: "t1", title: "tq-i-toi", state: "running", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false };
  /** A store on one chat with notifications granted, and the notices its page hands the service worker. */
  function notifying(fields: Record<string, unknown>) {
    const shown: Record<string, unknown>[] = [];
    vi.stubGlobal("Notification", { permission: "granted" });
    if (typeof window !== "undefined") (window as unknown as { Notification: unknown }).Notification = { permission: "granted" };
    vi.stubGlobal("location", { ...location, href: "https://web.example/" });
    standInWorker((notice) => shown.push({ ...notice }));
    const { store, receive } = connected();
    Object.assign(store, { pushEnabled: true });
    receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [topic, { ...topic, id: "t3", title: "Quiet one", muted: true }], messages: [], root_read: "0", queues: [] });
    // After the connection's own try at push, which finds none here.
    Object.assign(store, { pushInPage: { why: "refused" }, foreground: false, ...fields });
    let seq = 1;
    const message = (id: string, said: Record<string, unknown>) => receive({ type: "message", seq: ++seq, message: { id, topic: "t1", from: "agent", ts: Date.now(), kind: "text", text: "", format: "markdown", ...said } });
    /** The notices handed over, once the last of those expected is: they go in order, so none came before unseen. */
    const handed = (...notices: Record<string, unknown>[]) => vi.waitFor(() => expect(shown).toMatchObject(notices));
    return { store, message, handed };
  }
  afterEach(() => {
    vi.unstubAllGlobals();
    Reflect.deleteProperty(navigator, "serviceWorker");
  });

  it("never for a turn's in-between responses, a worker's note, a Progress card, or a countdown, only for what a push would announce", async () => {
    const { message, handed } = notifying({});
    message("10", { format: "progress", responses: ["By V I'll take it you mean B…"] });
    message("11", { format: "progress", text: "Reading the logs" });
    message("12", { format: "progress_card", text: "Plan" });
    message("13", { quiet: true, text: "Reloaded" });
    message("14", { text: "Rest", timer: { id: "1", ends_ms: Date.now() + 60_000, state: "running" } });
    message("15", { topic: "t3", text: "Muted" });
    message("16", { text: "It means B." });
    await handed({ title: "tq-i-toi", body: "It means B.", topic: "t1", fleet_key: null, message: "16", rings: false });
  });

  it("rings for a question, and for a muted chat's approval", async () => {
    const { message, handed } = notifying({});
    message("20", { text: "Which one?", format: "question" });
    message("21", { topic: "t3", text: "Run the deploy?", approval: { tool: "Bash" }, buttons: [[{ text: "Allow", data: "a" }]] });
    await handed({ message: "20", rings: true }, { message: "21", rings: true });
  });

  it("is shown by the page where pushes are on and bring nothing, and left to them where they come", async () => {
    const { store, message, handed } = notifying({ pushInPage: undefined });
    message("30", { text: "Pushed." });
    store.pushInPage = { why: "refused" };
    message("31", { text: "Not pushed." });
    await handed({ message: "31" });
  });

  it("not in front, answers that it shows no notice, and is still a tab a click opens in", () => {
    const { store } = notifying({});
    Object.assign(store, { link: { kind: "online" }, foreground: true });
    const target = { topic: "t1", server: here };
    expect(store.showsPush(target)).toBe(true);
    store.foreground = false;
    expect(store.showsPush(target)).toBe(false);
    expect(store.showsPush(target, true)).toBe(true);
  });

  it("shows a message for another chat in the page while the tab is in front, never a notification", async () => {
    const { store, message, handed } = notifying({ foreground: true, route: { kind: "topic", topic: "t2" } });
    message("12", { text: "It means B." });
    expect(store.alertNotice).toMatchObject({ chat: "tq-i-toi", text: "It means B.", message: { topic: "t1" } });
    expect(store.alertNotice?.sound).toBeUndefined();
    // The chat list shows it already, as the server pushes nothing there.
    store.dismissAlertNotice();
    Object.assign(store, { route: { kind: "home" } });
    message("13", { text: "And C." });
    expect(store.alertNotice).toBeUndefined();
    // Behind, the next one is handed over, and is the first.
    store.foreground = false;
    message("14", { text: "And D." });
    await handed({ message: "14" });
  });

  it("sends what was read while the link was down with the next connection", () => {
    const { store, sent, receive } = connected();
    let up = false;
    Object.assign(store, { session: { send: (frame: Record<string, unknown>) => up && sent.push(frame) > 0, nudge() {} } });
    const snapshot = { type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [topic], messages: [{ id: "7", topic: "t1", from: "agent", ts: 1, kind: "text", text: "Hi", format: "plain" }], root_read: "0", queues: [] };
    receive(snapshot);
    store.markRead("t1");
    up = true;
    receive(snapshot);
    receive(snapshot);
    expect(sent.filter((frame) => frame.type === "read")).toEqual([{ type: "read", reads: [{ topic: "t1", upto: "7" }] }]);
  });

  it("reports foreground only while visible, focused, and active within 2 min, renews every 60 s, and stops auto-reading when idle", () => {
    vi.useFakeTimers();
    clearListeners();
    const { store, sent, receive } = connected();
    Object.assign(store, { route: { kind: "topic", topic: "t1" } });
    const topic = { id: "t1", title: "Alpha", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false };
    receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features, groups: [], topics: [topic], messages: [], root_read: "0", queues: [] });
    sent.length = 0;

    // Simulate active focused visible window: blur first so focus/activity transitions false -> true.
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    winEmit("blur");
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: false });
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    winEmit("pointerdown");
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: true, topic: "t1" });

    // Renews at 60s.
    vi.advanceTimersByTime(60_000);
    expect(sent.filter((f) => f.type === "presence").length).toBeGreaterThanOrEqual(2);
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: true, topic: "t1" });

    // Idle after 2 min -> foreground: false, and incoming messages are NOT auto-marked read.
    vi.advanceTimersByTime(60_000);
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: false });
    sent.length = 0;
    receive({ type: "message", seq: 2, message: { id: "10", topic: "t1", from: "agent", ts: Date.now(), kind: "text", text: "Hello", format: "markdown" } });
    expect(sent.filter((f) => f.type === "read")).toEqual([]);

    // User input wakes from idle -> foreground: true.
    winEmit("keydown");
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: true, topic: "t1" });

    // blur, visibilitychange, and pagehide report foreground: false.
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    winEmit("blur");
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: false });

    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    winEmit("focus");
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: true });
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    docEmit("visibilitychange");
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: false });
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
    docEmit("visibilitychange");
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: true });
    winEmit("pagehide");
    expect(sent.filter((f) => f.type === "presence").at(-1)).toMatchObject({ type: "presence", foreground: false });

    vi.restoreAllMocks();
    vi.useRealTimers();
  });
});

describe("plugin pages", () => {
  const page = { type: "ui_page", plugin: "dashboard", page: "overview", rev: 4, title: "Overview", root: "top", nodes: { top: { kind: "stack", children: ["a"] }, a: { kind: "text", text: "one" }, b: { kind: "text", text: "kept" } } };

  it("routes a plugin page by its address", () => {
    expect(parseRoute("#/p/dashboard/overview")).toEqual({ kind: "plugin", plugin: "dashboard", page: "overview" });
    expect(routePath({ kind: "plugin", plugin: "dashboard", page: "overview" })).toBe("p/dashboard/overview");
    expect(parseRoute("#/overview")).toEqual({ kind: "overview" });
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
});

describe("restarting an agent", () => {
  it("sends restart, reading as busy until the reply, and says Restarted with its name", async () => {
    const { store, sent, receive } = connected();
    const done = store.restartAgent("t1");
    expect(store.restarting.has("t1")).toBe(true);
    expect(sent[0]).toMatchObject({ type: "agents", action: "restart", args: { topic: "t1" } });
    expect(sent[0].args).not.toHaveProperty("force");
    receive({ type: "agents_result", request: sent[0].request, action: "restart", ok: true, value: { resending: 1 } });
    expect(await done).toEqual({ kind: "done", value: { resending: 1 } });
    expect(store.restarting.size).toBe(0);
    expect(store.toast).toMatchObject({ text: "Restarted Vendetta", error: false });
    const forced = store.restartAgent("t1", true);
    receive({ type: "agents_result", request: sent[1].request, action: "restart", ok: true, value: { resending: 0, continues: "Its turn may go on." } });
    await forced;
    expect(store.toast).toMatchObject({ text: "Restarted Vendetta. Its turn may go on.", error: false });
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

  it("sends headless: true or false when switching kind, and omits it on a plain restart", async () => {
    const { store, sent, receive } = connected();
    const toHeadless = store.restartAgent("t1", false, { headless: true });
    expect(sent[0]).toMatchObject({ type: "agents", action: "restart", args: { topic: "t1", headless: true } });
    expect(sent[0].args).not.toHaveProperty("force");
    receive({ type: "agents_result", request: sent[0].request, action: "restart", ok: true, value: { resending: 0 } });
    await toHeadless;
    expect(store.toast?.text).toBe("Vendetta goes on headless");
    const toTerminal = store.restartAgent("t1", true, { headless: false });
    expect(sent[1]).toMatchObject({ type: "agents", action: "restart", args: { topic: "t1", force: true, headless: false } });
    receive({ type: "agents_result", request: sent[1].request, action: "restart", ok: true, value: { resending: 0 } });
    await toTerminal;
  });

  it("sends the login an agent goes on with, and names it in the toast", async () => {
    const { store, sent, receive } = connected();
    const login = { provider: "claude", source: "coordinator", label: "Claude on the coordinator" } as const;
    const done = store.restartAgent("t1", false, { login });
    expect(sent[0].args).toEqual({ topic: "t1", login: { provider: "claude", source: "coordinator" } });
    receive({ type: "agents_result", request: sent[0].request, action: "restart", ok: true, value: { resending: 0 } });
    await done;
    expect(store.toast?.text).toBe("Vendetta goes on with Claude on the coordinator");
  });

  it("ignores a second restart while one is in flight, shows a forced busy refusal, and closes Terminal inspection when headless", async () => {
    const { store, sent, receive } = connected();
    const first = store.restartAgent("t1", false, { headless: true });
    const second = await store.restartAgent("t1", false, { headless: true });
    expect(second).toEqual({ kind: "failed", message: "Already restarting." });
    expect(sent).toHaveLength(1);
    receive({ type: "agents_result", request: sent[0].request, action: "restart", ok: true, value: { resending: 0 } });
    await first;
    // A forced restart that still gets busy: shows the refusal toast instead of hiding it.
    const forced = store.restartAgent("t1", true, { headless: true });
    receive({ type: "agents_result", request: sent[1].request, action: "restart", ok: false, uncertain: false, message: "busy: Still working." });
    await forced;
    expect(store.toast).toMatchObject({ text: "Still working.", error: true });
    // Switching a chat to headless closes any open Terminal inspection for it.
    store.inspectorView = "terminal";
    store.inspect("t1");
    expect(store.inspection?.topic).toBe("t1");
    receive({ type: "topic", seq: (store.state.seq ?? 1) + 1, topic: { id: "t1", title: "Vendetta", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, headless: true } });
    expect(store.inspection).toBeUndefined();
    expect(store.inspectorView).toBeUndefined();
  });
});

describe("the owner's pins", () => {
  const topic = (id: string) => ({ id, title: id, state: "idle", group: "g1", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false });
  const snapshot = (pinned: { agents: string[]; projects: string[] }) => ({ type: "snapshot", epoch: "e", seq: 1, device: "d", features: {}, groups: [{ id: "g1", name: "shop" }], topics: [topic("t1"), topic("t2")], messages: [], root_read: "0", queues: [], pinned });

  it("reads them from the snapshot and each pinned event, the same on every device", () => {
    const { store, receive } = connected();
    receive(snapshot({ agents: ["t2"], projects: ["shop"] }));
    expect(store.state.pinned).toEqual({ agents: ["t2"], projects: ["shop"] });
    receive({ type: "pinned", seq: 2, agents: [], projects: ["web", "shop"] });
    expect(store.state.pinned).toEqual({ agents: [], projects: ["web", "shop"] });
  });

  it("pins a chat at once and asks the worker; a refusal puts it back and says why", async () => {
    const { store, sent, receive } = connected();
    receive(snapshot({ agents: [], projects: [] }));
    const pinning = store.pinAgent("t1", true);
    expect(store.state.pinned.agents).toEqual(["t1"]);
    expect(sent.at(-1)).toMatchObject({ type: "agents", action: "pin", args: { topic: "t1", pinned: true } });
    receive({ type: "agents_result", request: sent.at(-1)!.request, action: "pin", ok: false, uncertain: false, message: "At most 256 agents are pinned; unpin one first" });
    expect(await pinning).toBe(false);
    expect(store.state.pinned.agents).toEqual([]);
    expect(store.toast).toMatchObject({ text: "At most 256 agents are pinned; unpin one first", error: true });
  });

  it("pins, moves, and unpins projects by name, before another or at the end", async () => {
    const { store, sent, receive } = connected();
    receive(snapshot({ agents: [], projects: ["api", "web"] }));
    const answer = () => receive({ type: "projects_result", request: sent.at(-1)!.request, action: "pin", ok: true, value: store.state.pinned });
    const pinned = store.pinProject("shop", true, "web");
    expect(store.state.pinned.projects).toEqual(["api", "shop", "web"]);
    expect(sent.at(-1)).toMatchObject({ type: "projects", action: "pin", args: { project: "shop", pinned: true, before: "web" } });
    answer();
    expect(await pinned).toBe(true);
    // Its own name moves it to the end.
    const moved = store.pinProject("api", true, "api");
    expect(store.state.pinned.projects).toEqual(["shop", "web", "api"]);
    answer();
    await moved;
    const unpinned = store.pinProject("web", false);
    expect(store.state.pinned.projects).toEqual(["shop", "api"]);
    expect(sent.at(-1)).toMatchObject({ type: "projects", action: "pin", args: { project: "web", pinned: false } });
    answer();
    await unpinned;
  });

  it("keeps the pins another device changed meanwhile when its own change is refused", async () => {
    const { store, sent, receive } = connected();
    receive(snapshot({ agents: [], projects: [] }));
    const pinning = store.pinProject("shop", true);
    receive({ type: "pinned", seq: 2, agents: ["t2"], projects: ["web"] });
    receive({ type: "projects_result", request: sent.at(-1)!.request, action: "pin", ok: false, uncertain: false, message: "Refused" });
    expect(await pinning).toBe(false);
    expect(store.state.pinned).toEqual({ agents: ["t2"], projects: ["web"] });
  });
});

describe("persistence scheduling", () => {
  it("skips saves for frames that do not change state, debounces streaming frames, and keeps local saves fast", async () => {
    vi.useFakeTimers();
    const save = vi.mocked(persistence.save);
    save.mockClear();
    try {
      const { store, receive } = connected();
      // A frame that leaves ChatState unchanged does not schedule a save.
      receive({ type: "pong" });
      await vi.advanceTimersByTimeAsync(20_000);
      expect(save).not.toHaveBeenCalled();

      // Server frames coalesce over 3 s and flush at the 15 s maxWait while streaming at 1/s.
      receive({ type: "snapshot", epoch: "e", seq: 1, device: "d", features: {}, groups: [], topics: [{ id: "t1", title: "One", state: "running", group: "g1", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false }], messages: [], root_read: "0", queues: [] });
      for (let i = 0; i < 14; i++) {
        await vi.advanceTimersByTimeAsync(1000);
        receive({ type: "message", seq: 2 + i, message: { id: String(10 + i), topic: "t1", from: "agent", ts: 1000 + i, kind: "text", format: "plain", text: `step ${i}`, blobs: [] } });
      }
      expect(save).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(1000);
      expect(save).toHaveBeenCalledTimes(1);

      // A local send flushes within 800 ms even when a server frame arrives right after.
      save.mockClear();
      store.send("hello", "t1");
      await vi.advanceTimersByTimeAsync(200);
      receive({ type: "message", seq: 100, message: { id: "200", topic: "t1", from: "agent", ts: 3000, kind: "text", format: "plain", text: "ack", blobs: [] } });
      await vi.advanceTimersByTimeAsync(600);
      expect(save).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("reading a chat's terminal", () => {
  it("skips a message frame without its message while it waits for the reply", () => {
    const { store, receive } = connected();
    store.inspect("t1");
    receive({ type: "sent", client_id: store.inspection!.clientId, id: 5 });
    expect(() => receive({ type: "message", seq: 2, topic: "t1" })).not.toThrow();
    expect(store.inspection?.reply).toBeUndefined();
  });
});

describe("moving chats", () => {
  it("clears from when destination equals from, keeps polling after failed giveUpMove, and cleans up on topic_deleted, startOver, and unpair", async () => {
    const { store, receive } = connected();
    Object.assign(store.session!, { stop: vi.fn(), resync: vi.fn() });
    receive({
      type: "snapshot",
      epoch: "e1",
      seq: 1,
      device: "d1",
      features: {},
      groups: [{ id: "g1", name: "shop" }],
      topics: [
        {
          id: "t1",
          title: "One",
          state: "exited",
          group: "g1",
          master: false,
          manager: false,
          read: "0",
          created_ms: 1,
          muted: false,
          kept: false,
          ephemeral: false,
          reload_pending: false,
        },
      ],
      messages: [],
      root_read: "0",
      queues: [],
    });

    const call = vi.spyOn(store, "call").mockResolvedValueOnce({
      kind: "done",
      value: { agent: "a", computer: "desk", state: "moving" },
    });
    await store.moveAgent("t1", { to: "desk", from: "desk" });
    expect(store.movingChats.get("t1")).toEqual({ to: "desk", from: undefined, state: "moving", waiting: undefined, trouble: undefined });
    expect(store.movePollers.has("t1")).toBe(true);

    call.mockResolvedValueOnce({
      kind: "done",
      value: { agent: "a", computer: "mini", state: "waiting", waiting: "background", trouble: "mini is away" },
    });
    await store.moveAgent("t1", { to: "mini", from: "desk" });
    expect(store.movingChats.get("t1")).toEqual({ to: "mini", from: "desk", state: "waiting", waiting: "background", trouble: "mini is away" });

    // A failed giveUpMove sends only_moving: true with 100 s timeout and reschedules the poll.
    call.mockResolvedValueOnce({ kind: "failed", message: "coordinator_unreachable" });
    await store.giveUpMove("t1");
    expect(call).toHaveBeenLastCalledWith("agents", "move", { topic: "t1", to: "desk", only_moving: true }, 100);
    expect(store.movingChats.get("t1")?.busy).toBe(false);
    expect(store.movePollers.has("t1")).toBe(true);

    // topic_deleted removes the chat from movingChats and cancels its timer.
    receive({ type: "events", events: [{ type: "topic_deleted", seq: 2, topic: "t1" }] });
    expect(store.movingChats.has("t1")).toBe(false);
    expect(store.movePollers.has("t1")).toBe(false);

    // startOver clears movingChats and timers.
    call.mockResolvedValueOnce({
      kind: "done",
      value: { agent: "a", computer: "mini", state: "moving" },
    });
    await store.moveAgent("t1", { to: "mini", from: "desk" });
    expect(store.movingChats.size).toBe(1);
    store.startOver();
    expect(store.movingChats.size).toBe(0);
    expect(store.movePollers.size).toBe(0);

    // unpair clears movingChats and timers.
    Object.assign(store.blobs, { clear: vi.fn() });
    Object.assign(store.speaker, { stop: vi.fn() });
    vi.spyOn(store.marks, "clear").mockResolvedValue();
    vi.spyOn(store.subtitles, "clear").mockResolvedValue();
    vi.spyOn(store.log, "clear").mockResolvedValue();
    call.mockResolvedValueOnce({
      kind: "done",
      value: { agent: "a", computer: "mini", state: "moving" },
    });
    await store.moveAgent("t1", { to: "mini", from: "desk" });
    expect(store.movingChats.size).toBe(1);
    await store.unpair().catch(() => {});
    expect(store.movingChats.size).toBe(0);
    expect(store.movePollers.size).toBe(0);
  });

  it("refreshes launchOptions once when an offline worker comes back online, not on repeated or offline events", () => {
    const { store } = connected();
    const refresh = vi.spyOn(store, "refreshLaunchOptions").mockResolvedValue();
    const worker = (id: string, name: string, state: "linked" | "unreachable") => ({
      id,
      name,
      os: "macos",
      state,
    });
    const link = (kind: "online" | "connecting") =>
      (store as unknown as { linkChanged: (s: { kind: string }) => void }).linkChanged({ kind });
    const workers = (list: ReturnType<typeof worker>[]) =>
      (store as unknown as { workersChanged: (w: ReturnType<typeof worker>[]) => void }).workersChanged(list);

    // Initial welcome/snapshot arrives before online: online triggers one refresh via linkChanged.
    workers([worker("w1", "desk", "linked"), worker("w2", "mac", "unreachable")]);
    expect(refresh).not.toHaveBeenCalled();
    link("online");
    expect(refresh).toHaveBeenCalledTimes(1);
    refresh.mockClear();

    // Repeated unchanged workers event does not refresh.
    workers([worker("w1", "desk", "linked"), worker("w2", "mac", "unreachable")]);
    expect(refresh).not.toHaveBeenCalled();

    // mac comes back linked: refreshes once.
    workers([worker("w1", "desk", "linked"), worker("w2", "mac", "linked")]);
    expect(refresh).toHaveBeenCalledTimes(1);

    // Another event with mac still linked does not refresh again.
    workers([worker("w1", "desk", "linked"), worker("w2", "mac", "linked")]);
    expect(refresh).toHaveBeenCalledTimes(1);

    // A worker going offline does not refresh.
    workers([worker("w1", "desk", "linked"), worker("w2", "mac", "unreachable")]);
    expect(refresh).toHaveBeenCalledTimes(1);

    // Coming back again refreshes once more.
    workers([worker("w1", "desk", "linked"), worker("w2", "mac", "linked")]);
    expect(refresh).toHaveBeenCalledTimes(2);
  });
});
