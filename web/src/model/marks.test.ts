import { beforeEach, describe, expect, it, vi } from "vitest";

// IndexedDB as a map per store, which the marks store opens as its own.
const { db } = vi.hoisted(() => ({ db: new Map<string, Map<string, unknown>>() }));
vi.mock("idb-keyval", () => {
  const of = (store: unknown) => db.get(store as string)!;
  return {
    createStore: (name: string) => (db.set(name, db.get(name) ?? new Map()), name),
    get: async (key: string, store: unknown) => structuredClone(of(store).get(key)),
    set: async (key: string, value: unknown, store: unknown) => void of(store).set(key, value),
    del: async (key: string, store: unknown) => void of(store).delete(key),
    clear: async (store: unknown) => of(store).clear(),
    update: async (key: string, change: (old: unknown) => unknown, store: unknown) => void of(store).set(key, change(of(store).get(key))),
  };
});
vi.stubGlobal("indexedDB", {});
URL.createObjectURL = () => "blob:x";
URL.revokeObjectURL = () => {};

import * as chat from "../kit/chatState";
import { addMark, newDraft } from "../kit/marks";
import { type MarkHost, MarkStore } from "./marks";

function host() {
  const frames: Record<string, unknown>[] = [];
  const toasts: string[] = [];
  const h: MarkHost & { state: chat.ChatState; frames: typeof frames; toasts: typeof toasts; online: boolean; pairedWorker?: string } = {
    state: chat.emptyState(),
    frames,
    toasts,
    online: true,
    stageMarked(clientId, message) {
      h.state = chat.addOutgoing(h.state, { clientId, kind: "text", blobs: [], ...message });
    },
    sendOwned(frame, clientId) {
      if (h.online) frames.push(frame);
      else h.state = chat.apply(h.state, { type: "send_failed", client_id: clientId, message: "Offline. Not sent." })[0];
    },
    forget(clientId) {
      const copy = chat.findLocal(h.state, clientId);
      if (copy) h.state = chat.removeWhere(h.state, copy.topic, (m) => m.id === copy.id);
    },
    showToast: (text) => void toasts.push(text),
    changed() {},
  };
  return h;
}

const photo = { id: "m-photo", mime: "image/png", size: 10, width: 4, height: 3 };

async function ready(h: ReturnType<typeof host>) {
  const marks = new MarkStore(h);
  await new Promise((r) => setTimeout(r, 0)); // sleep-ok: no delay, one turn of the event loop.
  return marks;
}

async function sendOne(marks: MarkStore, withVoice = false) {
  let draft = newDraft("g1", "t", [photo.id]);
  const voice = withVoice ? await marks.keepClip(new Blob(["abc"], { type: "audio/webm" }), 2) : undefined;
  [draft] = addMark(draft, { blob: photo.id, note: "Too dark", region: { rect: { x: 0, y: 0, w: 0.5, h: 0.5 } }, ...(voice ? { voice } : {}) });
  draft = { ...draft, text: " Fix " };
  marks.setDraft("g1", draft);
  const ok = await marks.post({ draft: "g1", topic: "t", replyTo: "402", text: draft.text, marks: draft.marks, marked: [{ ...photo }] }, [{ data: new Blob(["jpg"], { type: "image/jpeg" }), numbers: [1] }], "c1");
  return { ok, draft };
}

it("a send beside another tab's keeps both, and its old copy goes only as the new one comes", async () => {
  const [one, two] = [host(), host()];
  const [here, there] = [await ready(one), await ready(two)];
  await sendOne(here);
  const copies: (string | undefined)[] = [];
  const { stageMarked, forget } = two;
  Object.assign(two, { stageMarked: (...sent: Parameters<typeof stageMarked>) => (copies.push("staged"), stageMarked(...sent)), forget: (id: string) => (copies.push("forgot"), forget(id)) });
  const draft = addMark(newDraft("g2", "t", [photo.id]), { blob: photo.id, note: "Too light" })[0];
  const sending = there.post({ topic: "t", replyTo: "403", text: "", marks: draft.marks, marked: [{ ...photo }] }, [{ data: new Blob(["jpg"]), numbers: [1] }], "c2", () => two.forget("c2"));
  expect(copies).toEqual([]);
  await sending;
  expect(copies).toEqual(["forgot", "staged"]);
  expect(Object.keys((await ready(host())).sends).sort()).toEqual(["c1", "c2"]);
});

describe("marked sends", () => {
  beforeEach(() => db.forEach((store) => store.clear()));

  it("go as one frame with their pictures and recordings, and show at once", async () => {
    const h = host();
    const marks = await ready(h);
    const { ok } = await sendOne(marks, true);
    expect(ok).toBe(true);
    const frame = h.frames[0] as { marks: unknown[]; attachments: { kind: string; marks?: number[]; mime: string }[]; text: string; reply_to: string };
    expect(frame.text).toBe("Fix");
    expect(frame.reply_to).toBe("402");
    expect(frame.marks).toEqual([{ number: 1, blob: "m-photo", note: "Too dark", rect: { x: 0, y: 0, w: 0.5, h: 0.5 } }]);
    expect(frame.attachments.map((a) => [a.kind, a.mime, a.marks])).toEqual([
      ["photo", "image/jpeg", [1]],
      ["voice", "audio/webm", [1]],
    ]);
    const local = chat.findLocal(h.state, "c1")!;
    expect(local.marks).toHaveLength(1);
    expect(local.spoken?.[0].mark).toBe(1);
  });

  it("are kept until accepted, then their draft, pictures, and recordings go", async () => {
    const h = host();
    const marks = await ready(h);
    await sendOne(marks, true);
    const files = db.get("vendetta-mark-files.new")!;
    expect(files.size).toBe(2);
    h.state = chat.apply(h.state, { type: "sent", client_id: "c1", id: "500" })[0];
    h.state = chat.apply(h.state, { type: "message", seq: 1, message: { id: "500", topic: "t", from: "owner", ts: 1, kind: "text", text: "Fix", format: "plain", client_id: "c1" } })[0];
    marks.settle();
    expect(marks.sends.c1).toBeDefined();
    h.state = chat.apply(h.state, { type: "outcome", seq: 2, topic: "t", id: "500", outcome: "accepted" })[0];
    marks.settle();
    expect(marks.sends).toEqual({});
    expect(marks.drafts).toEqual({});
    expect(files.size).toBe(0);
    expect(db.get("vendetta-marks.new")!.get("sends") ?? {}).toEqual({});
  });

  it("go again whole when one failed, under its own ID, replacing it", async () => {
    const h = host();
    h.online = false;
    const marks = await ready(h);
    await sendOne(marks, true);
    expect(chat.findLocal(h.state, "c1")?.delivery).toBe("failed");
    h.online = true;
    const failed = chat.findLocal(h.state, "c1")!;
    expect(await marks.resend(failed)).toBe(true);
    expect(chat.findLocal(h.state, "c1")?.delivery).toBe("sending");
    expect(h.state.messages.t.filter((m) => m.clientId === "c1")).toHaveLength(1);
    const again = h.frames[0] as { client_id: string; attachments: { kind: string; marks?: number[] }[] };
    expect(again.client_id).toBe("c1");
    expect(again.attachments.map((a) => [a.kind, a.marks])).toEqual([
      ["photo", [1]],
      ["voice", [1]],
    ]);
    expect(Object.keys(marks.sends)).toEqual(["c1"]);
    // The draft and its recording stay until the new send is accepted.
    expect(marks.drafts.g1).toBeDefined();
    expect(db.get("vendetta-mark-files.new")!.size).toBe(2);
  });

  it("survive a reload", async () => {
    const h = host();
    const marks = await ready(h);
    await sendOne(marks);
    const again = await ready(h);
    expect(Object.keys(again.sends)).toEqual(["c1"]);
    expect(again.drafts.g1?.marks).toHaveLength(1);
  });

  it("discarded, lose their pictures but keep the draft and recordings", async () => {
    const h = host();
    h.online = false;
    const marks = await ready(h);
    await sendOne(marks, true);
    marks.discarded("c1");
    expect(marks.sends).toEqual({});
    expect(marks.drafts.g1).toBeDefined();
    expect([...db.get("vendetta-mark-files.new")!.keys()].every((k) => k.startsWith("local-voice-"))).toBe(true);
  });

  it("lose a draft with its chat, but on one computer's own app only once the chat is deleted", async () => {
    const h = host();
    const marks = await ready(h);
    await sendOne(marks);
    h.state = { ...h.state, epoch: "e", topics: {} };
    // desk lists its own chats alone: this one may be another computer's.
    h.pairedWorker = "00112233aabbccdd";
    marks.prune();
    expect(marks.drafts.g1).toBeDefined();
    marks.prune(new Set(["other"]));
    expect(marks.drafts.g1).toBeDefined();
    marks.prune(new Set(["t"]));
    expect(marks.drafts.g1).toBeUndefined();
    marks.setDraft("g1", { ...newDraft("g1", "t", [photo.id]), text: "Fix" });
    h.pairedWorker = undefined;
    marks.prune();
    expect(marks.drafts.g1).toBeUndefined();
  });

  it("say so when a recording is gone", async () => {
    const h = host();
    const marks = await ready(h);
    const { draft } = await sendOne(marks, true);
    db.get("vendetta-mark-files.new")!.clear();
    expect(await marks.post({ topic: "t", replyTo: "402", text: "", marks: draft.marks, marked: [] }, [])).toBe(false);
  });
});
