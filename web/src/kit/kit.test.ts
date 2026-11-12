import { describe, expect, it } from "vitest";
import { EMOJI_SECTIONS, avatarArgs, base64Payload, lastEmoji, squareCrop } from "./avatar";
import * as chat from "./chatState";
import { blocks } from "./markdown";
import { type Message, currentTool, displayed, foldingResponses, fromWire, fromWireTopic, groupingImages, inFlight, isFinal, isInBetween, isStatus, latestLine, preview, rowMessages, spoken, toolText } from "./models";
import { questionCard } from "./question";
import { type Overview, ago, headline, parseOverview, taskDue, when } from "./overview";
import { parseRuns, parseStatus, scheduleConfig, target } from "./schedules";
import { Backoff, LAUNCH_WAIT, type Launch, RESUME_WAIT, type Resuming, claimLaunches, conversationHash, deletionTargets, enteredPairing, launchedChat, launchesSeeing, pairing, parseDeletionPlan, parseHistory, parsePairingLink, pendingLaunches, shownEntry, stillResuming, withLaunches } from "./support";
import { agentMention, insertMention, mentionMatches, mentionRefs, taskMention, typingMention } from "./mentions";
import { type PersonalTask, agenda, changeArgs, changeDetails, changeSnooze, countIn, grouped, ordered, parseTaskList } from "./tasks";
import type * as Wire from "./wire";

/** A wire message with the fields every message has. */
function wire(fields: Partial<Wire.Message> & Pick<Wire.Message, "id" | "from">): Wire.Message {
  return { ts: 0, kind: "text", text: "", format: "plain", ...fields };
}

const topic = (id: string, title: string, state: Wire.TopicState, group?: string, master = false): Wire.Topic => ({ id, title, state, group, master, manager: false, read: "0", created_ms: 0, muted: false, kept: false, reload_pending: false });

const snapshot: Wire.Snapshot & { type: string } = {
  type: "snapshot",
  epoch: "e1",
  seq: 5,
  device: "d1",
  features: { personal_hub: true, narration: false, narration_rewrite: false, voice_max_seconds: 900 },
  groups: [
    { id: "g1", name: "muxscope" },
    { id: "g2", name: "shop" },
  ],
  topics: [topic("t1", "tests", "running", "g1"), topic("t2", "docs", "approval", "g1"), topic("t3", "cart", "idle", "g2"), topic("tm", "Master", "idle", "g9", true)],
  messages: [wire({ id: "100", topic: "t1", from: "agent", ts: 1000, text: "**Hello** world", format: "markdown" }), wire({ id: "200", topic: "t3", from: "agent", ts: 3000, text: "cart done" })],
  root_read: "0",
  queues: [],
};

function loaded(): chat.ChatState {
  const [state, effects] = chat.apply(chat.emptyState(), snapshot);
  expect(effects).toEqual([{ type: "resynced" }]);
  return state;
}

function step(state: chat.ChatState, frame: unknown): chat.ChatState {
  return chat.apply(state, frame)[0];
}

describe("chat state", () => {
  it("builds the tree with Master first and attention sorted", () => {
    const state = loaded();
    const tree = chat.tree(state);
    expect(tree.master?.id).toBe("tm");
    expect(tree.sections.map((s) => s.title)).toEqual(["shop", "muxscope"]);
    expect(tree.sections[1].topics.map((t) => t.id)).toEqual(["t2", "t1"]);
    expect(chat.displayName(state, "t1")).toBe("tests");
    expect(state.personalHub).toBe(true);
    expect(chat.tree(state, "cart").sections.map((s) => s.title)).toEqual(["shop"]);
  });

  it("can leave out exited chats", () => {
    const state = loaded();
    state.topics.t3 = { ...state.topics.t3, state: "exited" };
    state.topics.t1 = { ...state.topics.t1, state: "exited" };
    expect(chat.tree(state).sections.flatMap((s) => s.topics)).toHaveLength(3);
    const live = chat.tree(state, "", false);
    expect(live.sections.map((s) => s.title)).toEqual(["muxscope"]);
    expect(live.sections[0].topics.map((t) => t.id)).toEqual(["t2"]);
    expect(live.master?.id).toBe("tm");
  });

  it("advances the sequence and ignores replays", () => {
    let state = loaded();
    const event = { type: "message", seq: 6, message: wire({ id: "300", topic: "t1", from: "agent", ts: 4000, text: "next" }) };
    const [next, effects] = chat.apply(state, event);
    expect(effects).toHaveLength(1);
    state = next;
    expect(state.seq).toBe(6);
    expect(state.messages.t1.map((m) => m.id)).toEqual(["100", "300"]);
    expect(chat.apply(state, event)[1]).toEqual([]);
    expect(chat.apply(state, event)[0].messages.t1).toHaveLength(2);
  });

  it("matches history to live messages by the server's keys only", () => {
    let state = loaded();
    state = step(state, { type: "message", seq: 6, message: wire({ id: "500", topic: "t1", from: "agent", ts: 500, text: "cart done", format: "markdown", history: true, same: ["k1"] }) });
    expect(chat.unread(state, "t1")).toBe(1);
    expect(chat.find(state, "t1", "500")?.history).toBe(true);
    // Equal text without a shared key is a different message.
    state = step(state, { type: "message", seq: 7, message: wire({ id: "600", topic: "t1", from: "agent", ts: 600, text: "cart done" }) });
    expect(chat.find(state, "t1", "500")).toBeDefined();
    state = step(state, { type: "message", seq: 8, message: wire({ id: "700", topic: "t1", from: "agent", ts: 700, text: "cart done!", same: ["k0", "k1"] }) });
    expect(chat.find(state, "t1", "500")).toBeUndefined();
    state = step(state, { type: "message", seq: 9, message: wire({ id: "800", topic: "t1", from: "agent", ts: 800, text: "again", history: true, same: ["k0"] }) });
    expect(chat.find(state, "t1", "800")).toBeUndefined();
  });

  it("decodes voice transcripts for preview and search", () => {
    let state = loaded();
    const voice = wire({ id: "300", topic: "t1", from: "owner", ts: 4000, kind: "voice", blobs: [{ id: "b1", mime: "audio/mp4", size: 3 }] });
    state = step(state, { type: "message", seq: 6, message: voice });
    expect(preview(chat.find(state, "t1", "300")!)).toBe("Voice message");
    state = step(state, { type: "edit", seq: 7, message: { ...voice, transcript: "Fix the cache" } });
    expect(chat.find(state, "t1", "300")?.transcript).toBe("Fix the cache");
    expect(preview(chat.find(state, "t1", "300")!)).toBe("Voice: Fix the cache");
    expect(chat.search(state, "cache").map((h) => h.message.id)).toEqual(["300"]);
    expect(chat.search(state, "cache", { topic: "t3" })).toEqual([]);
  });

  it("drops blank messages and removes on blank edits", () => {
    let state = loaded();
    const [next, effects] = chat.apply(state, { type: "message", seq: 6, message: wire({ id: "300", topic: "t1", from: "agent", ts: 4000, format: "markdown" }) });
    expect(effects).toEqual([]);
    state = next;
    expect(state.messages.t1.map((m) => m.id)).toEqual(["100"]);
    state = step(state, { type: "edit", seq: 7, message: wire({ id: "100", topic: "t1", from: "agent", ts: 1000, text: " ", format: "markdown" }) });
    expect(state.messages.t1).toBeUndefined();
  });

  it("follows topic state, renames, and deletion", () => {
    let state = loaded();
    state = step(state, { type: "topic", seq: 6, topic: topic("t1", "tests", "question", "g1") });
    expect(state.topics.t1.state).toBe("question");
    state = step(state, { type: "topic_deleted", seq: 7, topic: "t1" });
    expect(state.topics.t1).toBeUndefined();
    expect(state.messages.t1).toBeUndefined();
  });

  it("tracks an outgoing message from sending to accepted", () => {
    let state = loaded();
    state = chat.addOutgoing(state, { clientId: "c1", topic: "t1", text: "hi", kind: "text", blobs: [] });
    expect(state.messages.t1.at(-1)?.delivery).toBe("sending");
    state = step(state, { type: "sent", client_id: "c1", id: "400" });
    expect(state.messages.t1.at(-1)?.id).toBe("400");
    expect(state.messages.t1.at(-1)?.delivery).toBe("queued");
    const echo = wire({ id: "400", topic: "t1", from: "owner", ts: 5000, text: "hi", client_id: "c1" });
    state = step(state, { type: "message", seq: 6, message: echo });
    state = step(state, { type: "delivered", seq: 7, id: "400" });
    expect(state.messages.t1.at(-1)?.delivery).toBe("delivered");
    state = step(state, { type: "outcome", seq: 8, topic: "t1", id: "400", outcome: "accepted" });
    expect(state.messages.t1.at(-1)?.delivery).toBe("accepted");
    state = chat.upsert(state, fromWire(echo));
    expect(state.messages.t1.at(-1)?.delivery).toBe("accepted");
    expect(state.messages.t1.filter((m) => m.from === "owner")).toHaveLength(1);
  });

  it("keeps why a message was refused, as the second outcome says, until another outcome", () => {
    let state = loaded();
    const sent = wire({ id: "410", topic: "t1", from: "owner", ts: 5000, text: "go", client_id: "c9" });
    state = step(state, { type: "message", seq: 6, message: sent });
    state = step(state, { type: "outcome", seq: 7, topic: "t1", id: "410", outcome: "rejected" });
    expect(state.messages.t1.at(-1)).toMatchObject({ delivery: "rejected" });
    expect(state.messages.t1.at(-1)?.reason).toBeUndefined();
    state = step(state, { type: "outcome", seq: 8, topic: "t1", id: "410", outcome: "rejected", reason: "The agent is busy.\nIt exited." });
    expect(state.messages.t1.at(-1)).toMatchObject({ delivery: "rejected", reason: "The agent is busy.\nIt exited." });
    // A reason-less refusal after it, or an edit, keeps it.
    state = step(state, { type: "outcome", seq: 9, topic: "t1", id: "410", outcome: "rejected" });
    state = step(state, { type: "edit", seq: 10, message: { ...sent, outcome: "rejected" } });
    expect(state.messages.t1.at(-1)?.reason).toBe("The agent is busy.\nIt exited.");
    state = step(state, { type: "outcome", seq: 11, topic: "t1", id: "410", outcome: "accepted" });
    expect(state.messages.t1.at(-1)).toMatchObject({ delivery: "accepted" });
    expect(state.messages.t1.at(-1)?.reason).toBeUndefined();
    // A snapshot carries it on the message.
    const [again] = chat.apply(chat.emptyState(), { ...snapshot, messages: [{ ...sent, outcome: "rejected", reason: "Busy." }] });
    expect(again.messages.t1.at(-1)).toMatchObject({ delivery: "rejected", reason: "Busy." });
    // Only a refusal has one.
    expect(fromWire({ ...sent, outcome: "accepted", reason: "stale" }).reason).toBeUndefined();
  });

  it("replaces the placeholder when the echo arrives before sent", () => {
    let state = loaded();
    state = chat.addOutgoing(state, { clientId: "c2", topic: "t1", text: "fast", kind: "text", blobs: [] });
    state = step(state, { type: "message", seq: 6, message: wire({ id: "500", topic: "t1", from: "owner", ts: 5000, text: "fast", client_id: "c2" }) });
    state = step(state, { type: "sent", client_id: "c2", id: "500" });
    expect(state.messages.t1.filter((m) => m.clientId === "c2").map((m) => m.id)).toEqual(["500"]);
  });

  it("keeps failures for a manual resend", () => {
    let state = loaded();
    state = chat.addOutgoing(state, { clientId: "c3", topic: "t1", text: "x", kind: "text", blobs: [] });
    const [next, effects] = chat.apply(state, { type: "send_failed", client_id: "c3", message: "Unknown topic" });
    expect(effects).toEqual([{ type: "sendFailed", clientId: "c3", message: "Unknown topic" }]);
    expect(next.messages.t1.at(-1)?.delivery).toBe("failed");
    expect(chat.discard(next, "c3").messages.t1.find((m) => m.clientId === "c3")).toBeUndefined();
  });

  it("lists sends still unconfirmed, and lets Muxscope's echo or confirmation end a failure the app assumed", () => {
    let state = loaded();
    state = chat.addOutgoing(state, { clientId: "c4", topic: "t1", text: "", kind: "voice", blobs: [{ id: "local-c4-0", mime: "audio/wav", size: 10 }] });
    state = chat.addOutgoing(state, { clientId: "c5", topic: "t3", text: "later", kind: "text", blobs: [] });
    expect(chat.unconfirmed(state).sort()).toEqual(["c4", "c5"]);
    expect(chat.findLocal(state, "c4")?.blobs[0].id).toBe("local-c4-0");
    // The connection dropped before Muxscope answered: both read as failed.
    state = step(state, { type: "send_failed", client_id: "c4", message: "Not confirmed" });
    state = step(state, { type: "send_failed", client_id: "c5", message: "Not confirmed" });
    expect(chat.unconfirmed(state)).toEqual([]);
    // Muxscope had the first after all: its echo replaces the failed copy.
    state = step(state, { type: "message", seq: 6, message: wire({ id: "600", topic: "t1", from: "owner", ts: 6000, kind: "voice", text: "", client_id: "c4" }) });
    const voice = state.messages.t1.filter((m) => m.clientId === "c4");
    expect(voice.map((m) => [m.id, m.delivery])).toEqual([["600", "queued"]]);
    // A late confirmation does too, and drops the error.
    state = step(state, { type: "sent", client_id: "c5", id: "601" });
    const text = state.messages.t3.find((m) => m.clientId === "c5");
    expect([text?.id, text?.delivery, text?.error]).toEqual(["601", "queued", undefined]);
  });

  it("counts unread and never moves markers backwards", () => {
    let state = loaded();
    expect(chat.unread(state, "t1")).toBe(1);
    expect(chat.totalUnread(state)).toBe(2);
    let marker: number | undefined;
    [state, marker] = chat.markAllRead(state, "t1");
    expect(marker).toBe(100);
    expect(chat.markAllRead(state, "t1")[1]).toBeUndefined();
    state = step(state, { type: "read", seq: 6, topic: "t3", upto: "200" });
    expect(chat.totalUnread(state)).toBe(0);
    state = step(state, snapshot);
    expect(chat.totalUnread(state)).toBe(0);
  });

  it("merges a resync and drops deleted topics", () => {
    let state = loaded();
    state = step(state, {
      ...snapshot,
      epoch: "e2",
      seq: 1,
      groups: [{ id: "g1", name: "muxscope" }],
      topics: [topic("t1", "tests", "idle", "g1")],
      messages: [wire({ id: "900", topic: "t1", from: "agent", ts: 9000, text: "after restart" })],
    });
    expect(state.epoch).toBe("e2");
    expect(state.seq).toBe(1);
    expect(state.messages.t1.map((m) => m.id)).toEqual(["100", "900"]);
    expect(state.messages.t3).toBeUndefined();
    expect(state.topics.t2).toBeUndefined();
  });

  it("keeps queued items a restart dropped", () => {
    let state = loaded();
    state = step(state, { type: "queue", seq: 6, topic: "t1", items: [{ id: "1", text: "later" }], paused: false });
    expect(state.queues.t1.items).toHaveLength(1);
    state = step(state, { ...snapshot, epoch: "e3", seq: 1, messages: [] });
    expect(state.queues.t1).toBeUndefined();
    expect(state.droppedQueues.t1.map((i) => i.text)).toEqual(["later"]);
  });

  it("replaces edits and clears buttons", () => {
    let state = loaded();
    const ask = wire({ id: "600", topic: "t1", from: "agent", ts: 1, text: "Delete?", buttons: [[{ text: "Yes", data: "x:1:yes", role: "destructive" }, { text: "No", data: "x:1:no", role: "cancel" }]] });
    state = step(state, { type: "message", seq: 6, message: ask });
    expect(chat.find(state, "t1", "600")!.buttons[0][0].role).toBe("destructive");
    state = step(state, { type: "buttons_cleared", seq: 7, topic: "t1", id: "600" });
    expect(chat.find(state, "t1", "600")!.buttons).toHaveLength(0);
    state = step(state, { type: "edit", seq: 8, message: wire({ id: "600", topic: "t1", from: "agent", ts: 1, text: "Deleted", edited: 2 }) });
    expect(chat.find(state, "t1", "600")?.text).toBe("Deleted");
  });

  it("searches across topics", () => {
    const state = loaded();
    expect(chat.search(state, "HELLO").map((h) => h.topic)).toEqual(["t1"]);
    expect(chat.search(state, "h")).toEqual([]);
  });

  it("survives a JSON round trip, and starts over from a state saved in another format", () => {
    let state = loaded();
    state = chat.addOutgoing(state, { clientId: "c9", text: "root", kind: "text", blobs: [] });
    const saved = JSON.parse(JSON.stringify({ ...state, version: chat.STATE_VERSION }));
    expect(chat.restoreState(saved)).toEqual({ ...state, version: chat.STATE_VERSION });
    expect(chat.restoreState({ ...saved, version: undefined })).toEqual(chat.emptyState());
  });

  it("reports paired, refused, and refused requests", () => {
    const empty = chat.emptyState();
    expect(chat.apply(empty, { type: "paired", device: "d", token: "tok" })[1]).toEqual([{ type: "paired", device: "d", token: "tok" }]);
    expect(chat.apply(empty, { type: "error", code: "unauthorized", message: "revoked" })[1]).toEqual([{ type: "rejected", code: "unauthorized", message: "revoked" }]);
    expect(chat.apply(empty, { type: "error", code: "request", request: "tasks", message: "no" })[1]).toEqual([{ type: "requestFailed", request: "tasks", message: "no" }]);
    expect(chat.apply(empty, { type: "agents_result", request: "r1", action: "history", ok: true, value: { entries: [] } })[1]).toEqual([
      { type: "result", result: { request: "r1", ok: true, value: { entries: [] }, message: undefined, uncertain: false } },
    ]);
  });

  it("hands on each narration piece, then the result with its count or failure", () => {
    const empty = chat.emptyState();
    const [same, effects] = chat.apply(empty, { type: "narration_part", request: "n1", index: 0, mime: "audio/mpeg", data: "AAA=" });
    expect(same).toBe(empty);
    expect(effects).toEqual([{ type: "narrationPart", request: "n1", index: 0, mime: "audio/mpeg", data: "AAA=" }]);
    expect(chat.apply(empty, { type: "narration_part", request: "n1", index: 1, data: "AAA=" })[1]).toEqual([{ type: "narrationPart", request: "n1", index: 1, mime: "audio/mpeg", data: "AAA=" }]);
    expect(chat.apply(empty, { type: "narration_part", request: "n1", data: "AAA=" })[1]).toEqual([]);
    expect(chat.apply(empty, { type: "narration_part", index: 0, data: "AAA=" })[1]).toEqual([]);
    // Each piece carries the server's estimate of the whole reading's seconds; a missing or unusable one is left out.
    expect(chat.apply(empty, { type: "narration_part", request: "n1", index: 0, mime: "audio/mpeg", data: "AAA=", length: 361.5 })[1]).toStrictEqual([
      { type: "narrationPart", request: "n1", index: 0, mime: "audio/mpeg", data: "AAA=", length: 361.5 },
    ]);
    for (const length of [0, -3, "12", null, Number.NaN]) {
      expect(chat.apply(empty, { type: "narration_part", request: "n1", index: 0, data: "AAA=", length })[1]).toStrictEqual([
        { type: "narrationPart", request: "n1", index: 0, mime: "audio/mpeg", data: "AAA=" },
      ]);
    }
    const granted = { type: "media_result", request: "m1", ok: true, url: "/media/t/a.mp3", expires_ms: 5 };
    expect(chat.apply(empty, granted)[1]).toEqual([{ type: "result", result: { request: "m1", ok: true, value: granted, message: undefined, uncertain: false } }]);
    const gone = { type: "media_result", request: "m2", ok: false, gone: true, message: "This media is no longer kept" };
    expect(chat.apply(empty, gone)[1]).toEqual([{ type: "result", result: { request: "m2", ok: true, value: gone, message: undefined, uncertain: false } }]);
    const done = { type: "narration_result", request: "n1", ok: true, parts: 2 };
    expect(chat.apply(empty, done)[1]).toEqual([{ type: "result", result: { request: "n1", ok: true, value: done, message: undefined, uncertain: false } }]);
    expect(chat.apply(empty, { type: "narration_result", request: "n1", ok: false, message: "Voice service failed" })[1]).toEqual([
      { type: "result", result: { request: "n1", ok: false, value: expect.anything(), message: "Voice service failed", uncertain: false } },
    ]);
  });
});

describe("messages", () => {
  it("shows the server's question card with its buttons", () => {
    const card: Wire.Question = {
      step: 1,
      steps: 1,
      review: false,
      prompt: "Pick one",
      multi: false,
      freeform: false,
      options: [{ number: 1, label: "A", recommended: true, selected: false, data: "q:a:0:pick-0:0" }],
      actions: [{ text: "Cancel", data: "q:a:0:cancel-0", role: "cancel" }],
      extras: [],
      submits_on_pick: true,
    };
    const message = fromWire(wire({ id: "1", from: "agent", format: "question", text: "Question 1 of 1", question: card, buttons: [[{ text: "1", data: "q:a:0:pick-0:0" }]] }));
    const shown = questionCard(message)!;
    expect(shown.options[0].button).toEqual({ text: "1", data: "q:a:0:pick-0:0" });
    expect(shown.submitsOnPick).toBe(true);
    expect(questionCard({ ...message, buttons: [] })).toBeUndefined();
  });

  it("splits Markdown into blocks", () => {
    expect(blocks("# Title\nSome **bold** text\ncontinues here.\n\n```swift\nlet x = 1\n```\n> reasoning line\n> more\n- one\n  wrapped\n- [x] done\n1. first\n\n| a | b |\n|---|:-:|\n| 1 | 2 |\n---")).toEqual([
      { type: "heading", level: 1, text: "Title" },
      { type: "paragraph", text: "Some **bold** text\ncontinues here." },
      { type: "code", language: "swift", text: "let x = 1" },
      { type: "quote", text: "reasoning line\nmore" },
      {
        type: "list",
        items: [
          { marker: "•", depth: 0, text: "one\nwrapped", checked: undefined },
          { marker: "", depth: 0, text: "done", checked: true },
          { marker: "1.", depth: 0, text: "first", checked: undefined },
        ],
      },
      { type: "table", header: ["a", "b"], rows: [["1", "2"]] },
      { type: "rule" },
    ]);
    expect(blocks("```\ncode")).toEqual([{ type: "code", language: undefined, text: "code" }]);
  });

  it("turns tool call lines into tool blocks", () => {
    expect(blocks("Checking\n\n⏺ Bash(cargo test (all))\n\n⏺ TodoWrite\n⏺ not a tool line")).toEqual([
      { type: "paragraph", text: "Checking" },
      { type: "tool", name: "Bash", detail: "cargo test (all)" },
      { type: "tool", name: "TodoWrite" },
      { type: "paragraph", text: "⏺ not a tool line" },
    ]);
  });

  it("groups images sent in a row into one album", () => {
    const photo = (id: string, from: "agent" | "owner" = "agent") =>
      fromWire(wire({ id, topic: "t", from, ts: Number(id), kind: "image", history: from === "owner", blobs: [{ id: `b${id}`, mime: "image/png", size: 1 }] }));
    const text = fromWire(wire({ id: "4", topic: "t", from: "agent", ts: 4, text: "Here" }));
    const grouped = groupingImages([photo("1"), photo("2"), photo("3", "owner"), text, photo("5"), photo("6")]);
    expect(grouped.map((m) => m.id)).toEqual(["1", "3", "4", "5"]);
    expect(grouped[0].blobs.map((b) => b.id)).toEqual(["b1", "b2"]);
    expect(grouped[0].kind).toBe("album");
    expect(grouped[0].ts).toBe(2);
    expect(grouped[3].blobs.map((b) => b.id)).toEqual(["b5", "b6"]);
  });

  it("groups photos and videos sent in a row into one album, as iOS does", () => {
    const video = fromWire(wire({ id: "2", topic: "t", from: "agent", ts: 2, kind: "video", blobs: [{ id: "m-v", mime: "video/mp4", size: 9, duration_ms: 4000 }] }));
    const photo = fromWire(wire({ id: "1", topic: "t", from: "agent", ts: 1, kind: "image", blobs: [{ id: "b1", mime: "image/png", size: 1 }] }));
    const grouped = groupingImages([photo, video]);
    expect(grouped).toHaveLength(1);
    expect(grouped[0].kind).toBe("album");
    expect(grouped[0].blobs.map((b) => b.id)).toEqual(["b1", "m-v"]);
  });

  it("shows each progress response as its own message, reading its prose", () => {
    const progress: Message = fromWire(
      wire({ id: "9", topic: "t", from: "agent", format: "progress", responses: ["First look", "Then a fix\n\nwith detail"], footer: { text: "Todo" } }),
    );
    const shown = displayed(progress);
    expect(shown.map((m) => m.id)).toEqual(["9~0", "9~1", "9"]);
    expect(shown.map((m) => m.text)).toEqual(["First look", "Then a fix\n\nwith detail", ""]);
    expect(shown[0].format).toBe("markdown");
    expect(shown[0].footer).toBeUndefined();
    expect(spoken(shown[1])).toBe("Then a fix. with detail.");
    expect(shown[2].footer?.text).toBe("Todo");
    expect(isStatus(shown[2])).toBe(true);
    expect(preview(progress)).toBe("Then a fix");
    expect(displayed({ ...progress, responses: undefined, text: "No responses" })).toHaveLength(1);
  });

  it("folds in-between responses around final replies", () => {
    const progress = fromWire(wire({ id: "2", topic: "t", from: "agent", format: "progress", responses: ["First look", "Then a fix"] }));
    const live = fromWire(wire({ id: "5", topic: "t", from: "agent", format: "progress", text: "Reading" }));
    const messages = [
      fromWire(wire({ id: "1", topic: "t", from: "owner", text: "Fix it" })),
      ...displayed(progress).filter((m) => !isStatus(m)),
      fromWire(wire({ id: "3", topic: "t", from: "agent", format: "markdown", text: "Fixed" })),
      fromWire(wire({ id: "4", topic: "t", from: "agent", format: "styled", text: "Exited" })),
      live,
    ];
    expect(messages.map(isFinal)).toEqual([false, false, false, true, false, false]);
    expect(messages.map(isInBetween)).toEqual([false, true, true, false, false, true]);
    const rows = foldingResponses(messages);
    expect(rows.map((row) => row.id)).toEqual(["1", "responses-2~0", "3", "4", "responses-5"]);
    expect(rowMessages(rows[1]).map((m) => m.text)).toEqual(["First look", "Then a fix"]);
    expect(latestLine({ ...live, text: "Reading the **logs**\n\n> Checking `cache` keys\n>\n" })).toBe("Checking cache keys");
  });

  it("takes a pairing link or a code in one field, as iOS does", () => {
    const link = "muxscope://pair?url=wss://a.example.ts.net/v1&code=ABCDE-FGHJK-LMNPQ-RSTUV";
    expect(enteredPairing(link, "", undefined)).toEqual({ url: "wss://a.example.ts.net/v1", code: "ABCDEFGHJKLMNPQRSTUV" });
    expect(enteredPairing(link, "b.example.ts.net", "wss://c.example.ts.net/v1")?.url).toBe("wss://a.example.ts.net/v1");
    expect(enteredPairing("abcde fghjk lmnpq rstuv", "b.example.ts.net", "wss://c.example.ts.net/v1")?.url).toBe("wss://b.example.ts.net/v1");
    expect(enteredPairing("abcde fghjk lmnpq rstuv", "", "wss://c.example.ts.net/v1")?.url).toBe("wss://c.example.ts.net/v1");
    expect(enteredPairing("abcde fghjk lmnpq rstuv", "", undefined)).toBeUndefined();
    expect(enteredPairing("short", "", "wss://c.example.ts.net/v1")).toBeUndefined();
  });

  it("parses pairing links", () => {
    expect(parsePairingLink("muxscope://pair?url=wss%3A%2F%2Farch.example.ts.net%3A8743%2Fv1&code=ABCDEFGHJKLMNPQRSTUV")).toEqual({
      url: "wss://arch.example.ts.net:8743/v1",
      code: "ABCDEFGHJKLMNPQRSTUV",
    });
    expect(parsePairingLink("muxscope://pair?url=ws%3A%2F%2Fplain&code=ABCDEFGHJKLMNPQRSTUV")).toBeUndefined();
    expect(parsePairingLink("https://example.com")).toBeUndefined();
    expect(pairing("arch.example.ts.net:8743", "abcde-fghjk-lmnpq-rstuv")).toEqual({ url: "wss://arch.example.ts.net:8743/v1", code: "ABCDEFGHJKLMNPQRSTUV" });
  });

  it("grows, caps, and resets the backoff", () => {
    const backoff = new Backoff();
    expect(Array.from({ length: 9 }, () => backoff.next(1))).toEqual([0.5, 1, 2, 4, 8, 15, 30, 30, 30]);
    backoff.reset();
    expect(backoff.next(1)).toBe(0.5);
  });

  it("names a conversation the way notifications do", async () => {
    const [entry] = parseHistory({ entries: [{ id: "h1", title: "Personal coach", provider: "claude", project: "", state: "exited", updated_ms: 0, topic: "t9", conversation_key: "muxscope:conversation:v1/6:claude/3:abc" }] });
    expect(entry.conversationKey).toBe("muxscope:conversation:v1/6:claude/3:abc");
    expect(entry.exited).toBe(true);
    const hash = await conversationHash(entry.conversationKey);
    expect(hash).toMatch(/^[0-9a-f]{32}$/);
    expect(hash).toBe(await conversationHash("muxscope:conversation:v1/6:claude/3:abc"));
  });
});

describe("tasks and schedules", () => {
  const list = parseTaskList({
    type: "tasks",
    available: true,
    timezone: "Europe/Athens",
    pending: 1,
    tasks: [
      { id: "a", hash: "h1", title: "Old start", status: "open", priority: "normal", scheduled: { date: "2026-10-20", zone: "Europe/Athens" } },
      { id: "b", hash: "h2", title: "Due today", status: "open", priority: "high", deadline: { instant: "2026-10-25T15:00:00Z", zone: "Europe/Athens" } },
      { id: "c", hash: "h3", title: "Late", status: "open", priority: "low", deadline: { date: "2026-10-22", zone: "Europe/Athens" } },
      { id: "d", hash: "h4", title: "Anytime", status: "open", priority: "urgent" },
    ],
  });
  const now = new Date("2026-10-25T09:00:00Z");

  it("orders overdue first, then dated, then undated", () => {
    expect(ordered(list, now).map((t) => t.id)).toEqual(["c", "a", "b", "d"]);
    expect(list.pending).toBe(1);
  });

  it("carries passed starts to today without moving them elsewhere", () => {
    const today = agenda(list, now, now);
    expect(today.map((e) => e.id)).toEqual(["a-start", "b-deadline"]);
    expect(today[0].carriedFrom).toEqual({ kind: "day", date: "2026-10-20", zone: "Europe/Athens" });
    expect(agenda(list, new Date("2026-10-20T09:00:00Z"), now)).toEqual([]);
    expect(agenda(list, new Date("2026-10-22T09:00:00Z"), now).map((e) => e.id)).toEqual(["c-deadline"]);
  });

  it("snoozes without touching dates and names the version", () => {
    const args = changeArgs(changeSnooze(list.tasks[1], new Date("2026-10-26T06:00:00.500Z")));
    expect(args.patch).toEqual({ snoozed_until: "2026-10-26T06:00:00Z" });
    expect(args.expected_hash).toBe("h2");
    expect(String(args.mutation_id)).toMatch(/^app-/);
  });

  it("parses scheduler status and newest-first runs", () => {
    const status = parseStatus({
      running: true,
      schedules: [
        { schedule: { id: "b-check", cron: "0 9 * * *", cwd: "/x", tmux_session: "x", prompt: "go", enabled: true }, recovery_needed: false, next_run: "2026-10-26T07:00:00Z", description: "Every day at 09:00" },
        { schedule: { id: "hub", hub: { kind: "reminder" } } },
        { schedule: { id: "a-once", at: "2026-10-26T10:00:00Z", cwd: "/y", tmux_session: "y", prompt: "p", enabled: true }, last_claimed_at: "2026-10-26T10:00:00Z", recovery_needed: true, last_outcome: { status: "uncertain", at_ms: 1000 } },
      ],
    });
    expect(status.schedules.map((s) => s.id)).toEqual(["a-once", "b-check"]);
    expect(status.schedules[0].consumed).toBe(true);
    expect(status.schedules[0].lastOutcome?.status).toBe("uncertain");
    expect(status.schedules[1].nextRun?.toISOString()).toBe("2026-10-26T07:00:00.000Z");
    expect(status.schedules[1].description).toBe("Every day at 09:00");
    const runs = parseRuns({ history: [{ id: "x", status: "succeeded", started_ms: 1, occurrence: "minute:1" }, { id: "x", status: "failed", started_ms: 2, occurrence: "manual-1", topic: "t9" }] });
    expect(runs.map((r) => r.status)).toEqual(["failed", "succeeded"]);
    expect(runs[0].manual).toBe(true);
    expect(runs[0].topic).toBe("t9");
  });
});

describe("reusing and on-demand schedules", () => {
  const listed = parseStatus({
    schedules: [
      // As the scheduler lists them: `reuse` only when true, the remembered agent on the record, no time for on demand.
      {
        schedule: { id: "standup", reuse: true, provider: "claude", session_id: null, cron: "0 9 * * 1-5", cwd: "/p", tmux_session: "p", prompt: "go", enabled: true },
        conversation: { provider: "claude", session_id: "s-1", conversation_key: "k-1", since_ms: 5000 },
      },
      { schedule: { id: "deploy", provider: "omp", session_id: null, cwd: "/p", tmux_session: "p", prompt: "check", enabled: true } },
      { schedule: { id: "exact", provider: "omp", session_id: "omp-1", cron: "0 3 * * *", cwd: "/p", tmux_session: "p", prompt: "x", enabled: true } },
    ],
  }).schedules;
  const [deploy, exact, standup] = listed;

  it("reads each target, the remembered agent, and a schedule with no time of its own", () => {
    expect(listed.map(target)).toEqual(["new", "resume", "reuse"]);
    expect(standup.conversation).toEqual({ provider: "claude", sessionId: "s-1", conversationKey: "k-1", sessionFile: undefined, since: new Date(5000) });
    expect(deploy.conversation).toBeUndefined();
    expect([deploy.onDemand, exact.onDemand, standup.onDemand]).toEqual([true, false, false]);
  });

  it("sends exactly one timing and one target", () => {
    expect(scheduleConfig(standup)).toEqual({ id: "standup", cwd: "/p", tmux_session: "p", prompt: "go", cron: "0 9 * * 1-5", reuse: true, provider: "claude" });
    expect(scheduleConfig(deploy)).toEqual({ id: "deploy", cwd: "/p", tmux_session: "p", prompt: "check", on_demand: true, new: true, provider: "omp" });
    expect(scheduleConfig(exact)).toMatchObject({ cron: "0 3 * * *", provider: "omp", session_id: "omp-1" });
    expect(scheduleConfig(exact)).not.toHaveProperty("on_demand");
  });

  it("names the webhook a run came from and the agent a reuse run replaced", () => {
    const runs = parseRuns({
      history: [
        { id: "standup", status: "submitted", started_ms: 1, occurrence: "webhook:deploy:run-7" },
        { id: "standup", status: "submitted", started_ms: 2, occurrence: "minute:9", receipt: { replaced: { session_id: "s-0", reason: "deleted" } } },
      ],
    });
    expect(runs.map((r) => [r.webhook, r.manual, r.replaced])).toEqual([
      [undefined, false, { sessionId: "s-0", reason: "deleted" }],
      ["deploy", false, undefined],
    ]);
  });
});

describe("projects and mentions", () => {
  it("applies the server's task change events once, and replies always", () => {
    const state = { ...chat.emptyState(), seq: 5 };
    const frame = { type: "tasks", available: true, timezone: "UTC", tasks: [{ id: "x", hash: "h", title: "Call" }] };
    const [next, effects] = chat.apply(state, { ...frame, seq: 6 });
    expect(next.seq).toBe(6);
    expect(effects).toHaveLength(1);
    expect(chat.apply(next, { ...frame, seq: 6 })[1]).toEqual([]);
    const [replied, replyEffects] = chat.apply(next, frame);
    expect(replied.seq).toBe(6);
    expect(replyEffects).toHaveLength(1);
  });

  const task = (id: string, title: string, projectIds: string[] = [], status: PersonalTask["status"] = "open"): PersonalTask => ({ id, hash: "h", title, details: "", status, priority: "normal", projectIds });

  it("reads task notes and sends them trimmed only when they change", () => {
    const parsed = parseTaskList({ available: true, timezone: "UTC", tasks: [{ id: "b", hash: "hb", title: "Taxes", details: "- receipts\n- forms" }] });
    expect(parsed.tasks[0].details).toBe("- receipts\n- forms");
    const taxes = task("b", "Taxes");
    expect(changeDetails(taxes, { title: "Taxes", notes: "" }).patch.details).toBeUndefined();
    expect(changeDetails(taxes, { title: "Taxes", notes: "- receipts\n- forms\n" }).patch.details).toBe("- receipts\n- forms");
    expect(changeDetails({ ...taxes, details: "- receipts" }, { title: "Taxes", notes: " " }).patch.details).toBe("");
    expect(changeDetails(undefined, { title: "New", notes: "" }).patch.details).toBeUndefined();
  });

  it("groups tasks by project with personal first, and counts open ones", () => {
    const list = { available: true, timezone: "UTC", pending: 0, tasks: [task("a", "Leads", ["xdealer"]), task("b", "Milk"), task("c", "Ship", ["muxscope"]), task("d", "Done", ["xdealer"], "done"), task("e", "Ads", ["xdealer"])] };
    expect(grouped(list).map((g) => g.project)).toEqual([undefined, "muxscope", "xdealer"]);
    expect(countIn(list, "xdealer")).toBe(2);
    expect(countIn(list, "dot")).toBe(0);
    const parsed = parseTaskList({ available: true, timezone: "UTC", tasks: [{ id: "x", hash: "h", title: "Call", project_ids: ["xdealer"] }] });
    expect(parsed.tasks[0].projectIds).toEqual(["xdealer"]);
  });

  it("sends project_ids only when they change", () => {
    const filed = task("t", "Taxes", ["xdealer"]);
    expect(changeDetails(filed, { title: "Taxes", projects: ["xdealer"] }).patch.project_ids).toBeUndefined();
    expect(changeDetails(filed, { title: "Taxes", projects: [] }).patch.project_ids).toEqual([]);
    expect(changeDetails(undefined, { title: "New", projects: ["muxscope"] }).patch.project_ids).toEqual(["muxscope"]);
  });

  it("finds only the @ word at the end", () => {
    expect(typingMention("@")).toBe("");
    expect(typingMention("ask @ref")).toBe("ref");
    expect(typingMention("mail me@host")).toBeUndefined();
    expect(typingMention("ask @ref now")).toBeUndefined();
    expect(typingMention("no mention")).toBeUndefined();
  });

  it("inserts mentions and lists the ones still named", () => {
    const agent = agentMention("t1", "Refactor", "xdealer", "claude");
    const hubTask = taskMention(task("task_1", "Check leads", ["xdealer"]));
    expect(agent.details).toEqual(["xdealer", "Claude"]);
    expect(mentionMatches(agent, "REF")).toBe(true);
    expect(mentionMatches(hubTask, "xdealer")).toBe(true);
    let text = insertMention(agent, "ask @ref");
    expect(text).toBe("ask @Refactor ");
    text = insertMention(hubTask, `${text}about @che`);
    expect(text).toBe("ask @Refactor about @Check leads ");
    expect(mentionRefs(text, [agent, hubTask, agent])).toEqual([
      { kind: "agent", id: "t1" },
      { kind: "task", id: "task_1" },
    ]);
    expect(mentionRefs("ask nobody", [agent])).toEqual([]);
  });
});

describe("overview", () => {
  const agent = (state: Wire.TopicState): Wire.OverviewAgent => ({ id: "a", title: "A", provider: "codex", project: "p", state, detail: "", updated_ms: 1, conversation_key: "k", kept: false });
  const overview = (attention: Wire.OverviewAgent[], running: Wire.OverviewAgent[]): Overview => ({
    as_of_ms: 0,
    attention,
    running,
    ready: [],
    ended: [],
    projects: [],
    schedules: { available: true, worker_running: true, paused: 0, next: [], problems: [] },
    tasks: { available: false, timezone: "UTC", pending: 0, items: [] },
  });

  it("parses only a complete overview and sums it up", () => {
    expect(parseOverview({ attention: [] })).toBeUndefined();
    const full = overview([agent("question"), agent("approval")], [agent("running")]);
    expect(parseOverview(full)).toEqual(full);
    expect(headline(full)).toBe("2 agents need you");
    expect(headline(overview([], [agent("running")]))).toBe("agents at work");
    expect(headline(overview([], []))).toBe("all quiet");
  });

  it("reads times briefly in the given zone", () => {
    const now = Date.parse("2026-10-27T08:00:00Z");
    expect(ago(0, now)).toBe("");
    expect(ago(now - 5 * 60_000, now)).toBe("5m");
    expect(ago(now - 3 * 3_600_000, now)).toBe("3h");
    expect(when(Date.parse("2026-10-27T09:30:00Z"), now, "UTC")).toBe("09:30 · in 1h");
    expect(when(Date.parse("2026-10-28T09:30:00Z"), now, "UTC")).toBe("tomorrow 09:30");
    expect(when(Date.parse("2026-10-30T09:30:00Z"), now, "UTC")).toBe("Fri 09:30");
    expect(when(Date.parse("2099-01-04T09:30:00Z"), now, "UTC")).toBe("4 Jan 2099 09:30");
    const task: Wire.OverviewTask = { id: "t", title: "T", all_day: false, deadline: true, overdue: false, due_ms: Date.parse("2026-10-27T14:00:00Z") };
    expect(taskDue(task, "UTC")).toBe("14:00");
    expect(taskDue({ ...task, overdue: true }, "UTC")).toBe("overdue");
    expect(taskDue({ ...task, all_day: true }, "UTC")).toBe("today");
    const started = { ...task, deadline: false, all_day: true, due_ms: Date.parse("2026-10-22T00:00:00Z") };
    expect(taskDue(started, "UTC", now)).toBe("since 22 Oct");
  });
});

describe("starting agents", () => {
  const resuming = (key: string, topic?: string, since = 1000): ReadonlyMap<string, Resuming> => new Map([[key, { key, topic, since }]]);

  it("reads chats as starting and sorts them with running ones", () => {
    let state = loaded();
    expect(chat.starting(state, [])).toBe(state);
    expect(chat.starting(state, ["gone"])).toBe(state);
    const shown = chat.starting(state, ["t3"]);
    expect(shown.topics.t3.state).toBe("starting");
    expect(state.topics.t3.state).toBe("idle");
    expect(chat.starting(shown, ["t3"])).toBe(shown);
    state = step(state, { type: "topic", seq: 6, topic: topic("t4", "migration", "starting", "g1") });
    state = step(state, { type: "topic", seq: 7, topic: topic("t5", "lint", "idle", "g1") });
    expect(chat.tree(state).sections.find((s) => s.title === "muxscope")?.topics.map((t) => t.id)).toEqual(["t2", "t1", "t4", "t5"]);
  });

  it("stops reading a resume as starting once the server shows it live, or after a minute", () => {
    const topics = loaded().topics;
    const exited = { ...topics, t3: { ...topics.t3, state: "exited" as const } };
    const waiting = resuming("k3", "t3");
    expect(stillResuming(waiting, exited, [], 2000)).toBe(waiting);
    expect(stillResuming(waiting, exited, [{ key: "k3", state: "exited" }], 2000)).toBe(waiting);
    expect(stillResuming(waiting, topics, [], 2000).size).toBe(0);
    expect(stillResuming(resuming("k9"), exited, [{ key: "k9", state: "starting" }], 2000).size).toBe(0);
    expect(stillResuming(waiting, exited, [], 1000 + RESUME_WAIT).size).toBe(0);
  });

  it("shows history entries being resumed, or whose chats came back, as live", () => {
    const [entry] = parseHistory({ entries: [{ id: "h1", title: "cart", provider: "codex", project: "shop", state: "exited", updated_ms: 5, topic: "t3", conversation_key: "k3" }] });
    const topics = loaded().topics;
    const exited = { ...topics, t3: { ...topics.t3, state: "exited" as const } };
    expect(shownEntry(entry, new Map(), exited)).toBe(entry);
    expect(shownEntry(entry, resuming("k3"), exited)).toMatchObject({ state: "starting", exited: false });
    expect(shownEntry(entry, new Map(), topics)).toMatchObject({ state: "idle", exited: false });
  });

  it("lists what deleting a conversation removes, and reads no plan from an unreadable one", () => {
    const plan = parseDeletionPlan({
      plan: '{"entries":[]}',
      title: "Product photos",
      topics: [
        { platform: "telegram", name: "Product photos" },
        { platform: "discord", name: "product-photos" },
        { platform: "app", name: "Product photos" },
      ],
    });
    expect(plan?.plan).toBe('{"entries":[]}');
    expect(deletionTargets(plan!)).toEqual(["Telegram topic “Product photos”", "Discord channel “product-photos”", "App chat “Product photos”"]);
    expect(deletionTargets(parseDeletionPlan({ plan: "{}", title: "Old", topics: [] })!)).toEqual(["No chats or topics"]);
    expect(parseDeletionPlan({ title: "Old", topics: [] })).toBeUndefined();
    expect(parseDeletionPlan({ plan: "{}", title: "Old" })).toBeUndefined();
    expect(parseDeletionPlan({ plan: "{}", title: "Old", topics: [{ platform: "app" }] })).toBeUndefined();
  });

  it("keeps a started agent's row until a new chat appears in its project", () => {
    let state = loaded();
    const known = Object.keys(state.topics);
    const launches: Launch[] = [
      { id: "a", project: "shop", provider: "codex", since: 1000, known },
      { id: "b", project: "shop", since: 2000, known },
      { id: "c", project: "dot", since: 3000, known },
    ];
    expect(pendingLaunches(launches, state, 4000)).toBe(launches);
    state = step(state, { type: "topic", seq: 6, topic: topic("t7", "elsewhere", "idle", "g1") });
    expect(pendingLaunches(launches, state, 4000)).toBe(launches);
    state = step(state, { type: "topic", seq: 7, topic: topic("t8", "New codex", "starting", "g2") });
    const left = pendingLaunches(launches, state, 4000);
    expect(left.map((l) => l.id)).toEqual(["b", "c"]);
    // The chat that ended one launch never ends another.
    expect(pendingLaunches(left, state, 4000)).toBe(left);
    expect(pendingLaunches(left, state, 2000 + LAUNCH_WAIT).map((l) => l.id)).toEqual(["c"]);
  });

  it("opens a started agent's chat once it appears, unless the owner opened another chat since", () => {
    let state = loaded();
    const known = Object.keys(state.topics);
    // Started from the chat of t1; the other from the list, with no chat open.
    const fromChat: Launch = { id: "a", project: "shop", since: 1000, known, from: "t1" };
    const fromList: Launch = { id: "b", project: "dot", since: 2000, known };
    let launches = [fromChat, fromList];
    expect(claimLaunches(launches, state, 3000)).toEqual({ pending: launches, claims: [] });
    // Opening the chat it started from changes nothing, nor does a screen that is no chat.
    const alone = [fromChat];
    expect(launchesSeeing(alone, "t1")).toBe(alone);
    expect(launchesSeeing(launches, undefined)).toBe(launches);
    // Its chat appears: it opens.
    state = step(state, { type: "topic", seq: 6, topic: topic("t7", "New codex", "starting", "g2") });
    const { pending, claims } = claimLaunches(launches, state, 3000);
    expect(pending.map((l) => l.id)).toEqual(["b"]);
    expect(claims.map((c) => [c.launch.id, c.topic])).toEqual([["a", "t7"]]);
    expect(launchedChat(claims)).toBe("t7");
    // The owner opened another chat, the root chat counts too: it no longer opens.
    launches = launchesSeeing([fromChat, fromList], "");
    expect(launches.map((l) => l.moved)).toEqual([true, true]);
    expect(launchesSeeing(launches, "t3")).toBe(launches);
    expect(launchedChat(claimLaunches(launches, state, 3000).claims)).toBeUndefined();
    // Of several that appear at once, the newest opens.
    const later: Launch = { id: "c", project: "shop", since: 2500, known };
    const both = claimLaunches([fromChat, later], step(state, { type: "topic", seq: 7, topic: topic("t9", "New claude", "starting", "g2") }), 3000);
    expect(both.claims.map((c) => c.launch.id)).toEqual(["a", "c"]);
    expect(launchedChat(both.claims)).toBe("t9");
    // One that timed out never opens.
    expect(claimLaunches([fromChat], state, 1000 + LAUNCH_WAIT).claims).toEqual([]);
  });

  it("places started agents in their projects' sections, a new project first", () => {
    const tree = chat.tree(loaded());
    expect(withLaunches(tree, [])).toBe(tree);
    const launches: Launch[] = [
      { id: "a", project: "shop", since: 1, known: [] },
      { id: "b", project: "dot", since: 2, known: [] },
    ];
    const placed = withLaunches(tree, launches);
    expect(placed.sections.map((s) => [s.title, s.topics.length, s.launches?.map((l) => l.id) ?? []])).toEqual([
      ["dot", 0, ["b"]],
      ["shop", 1, ["a"]],
      ["muxscope", 2, []],
    ]);
    expect(placed.master).toBe(tree.master);
  });
});

describe("tools in flight", () => {
  const bash = { name: "Bash", detail: "cargo test" };
  const read = { name: "Read", detail: "src/ui.rs" };

  it("reads each call's name and detail, and leaves out calls without a name", () => {
    const base = topic("t1", "tests", "running", "g1");
    expect(fromWireTopic({ ...base, tools: [bash, { name: "Glob" }] }).tools).toEqual([bash, { name: "Glob" }]);
    expect(fromWireTopic({ ...base, tools: [{ name: " " }, { name: "Grep", detail: "" }] as Wire.ToolCall[] }).tools).toEqual([{ name: "Grep" }]);
    expect("tools" in fromWireTopic(base)).toBe(false);
    expect("tools" in fromWireTopic({ ...base, tools: [] })).toBe(false);
  });

  it("keeps a finished call's done only when the server says true", () => {
    const base = topic("t1", "tests", "running", "g1");
    expect(fromWireTopic({ ...base, tools: [{ ...read, done: true }] }).tools).toEqual([{ ...read, done: true }]);
    expect(fromWireTopic({ ...base, tools: [{ ...read, done: false }] }).tools).toEqual([read]);
    expect(fromWireTopic({ ...base, tools: [{ ...read, done: "yes" }] as unknown as Wire.ToolCall[] }).tools).toEqual([read]);
  });

  it("follows a running chat's calls through snapshots and topic events", () => {
    let state = step(chat.emptyState(), { ...snapshot, topics: [{ ...topic("t1", "tests", "running", "g1"), tools: [bash] }, topic("t3", "cart", "idle", "g2")] });
    const messages = state.messages.t1;
    expect(inFlight(state.topics.t1)).toEqual([bash]);
    state = step(state, { type: "topic", seq: 6, topic: { ...topic("t1", "tests", "running", "g1"), tools: [bash, read] } });
    expect(inFlight(state.topics.t1)).toEqual([bash, read]);
    // Each finished, the next topic event has none.
    state = step(state, { type: "topic", seq: 7, topic: topic("t1", "tests", "running", "g1") });
    expect(inFlight(state.topics.t1)).toEqual([]);
    expect(state.topics.t1.tools).toBeUndefined();
    // Never messages: calls leave the chat's history as it was.
    expect(state.messages.t1).toBe(messages);
  });

  it("are none unless the chat is running", () => {
    const state = step(chat.emptyState(), { ...snapshot, topics: [{ ...topic("t1", "tests", "running", "g1"), tools: [bash] }] });
    expect(inFlight({ ...state.topics.t1, state: "idle" })).toEqual([]);
    // A chat read as starting while it resumes shows none.
    expect(inFlight(chat.starting(state, ["t1"]).topics.t1)).toEqual([]);
    expect(inFlight(undefined)).toEqual([]);
  });

  it("shows the newest call and how many more are in flight", () => {
    expect(currentTool([])).toBeUndefined();
    expect(currentTool([bash])).toEqual({ call: bash, more: 0 });
    expect(currentTool([bash, read])).toEqual({ call: read, more: 1 });
    expect(toolText(bash)).toBe("Bash(cargo test)");
    expect(toolText({ name: "Glob" })).toBe("Glob");
  });

  it("shows the turn's last call, done, alone, and counts only calls in flight", () => {
    const done = { ...read, done: true as const };
    expect(currentTool([done])).toEqual({ call: done, more: 0 });
    // A call in flight always comes first, and a done one is never counted.
    expect(currentTool([bash, done])).toEqual({ call: bash, more: 0 });
    expect(currentTool([done, bash, read])).toEqual({ call: read, more: 1 });
  });
});

describe("chat pictures", () => {
  it("reads exactly one of an emoji or an image, and nothing else", () => {
    const base = topic("t1", "tests", "idle", "g1");
    expect(fromWireTopic({ ...base, avatar: { emoji: "🦊" } }).avatar).toEqual({ emoji: "🦊" });
    expect(fromWireTopic({ ...base, avatar: { image: "avatar-ab12" } }).avatar).toEqual({ image: "avatar-ab12" });
    expect(fromWireTopic({ ...base, avatar: { emoji: "🦊", image: "avatar-ab12" } }).avatar).toBeUndefined();
    expect(fromWireTopic({ ...base, avatar: {} }).avatar).toBeUndefined();
    expect("avatar" in fromWireTopic(base)).toBe(false);
  });

  it("follows a chat's picture through snapshots and topic events", () => {
    let state = step(chat.emptyState(), { ...snapshot, topics: [{ ...topic("t1", "tests", "running", "g1"), avatar: { emoji: "🚀" } }, topic("t3", "cart", "idle", "g2")] });
    expect(state.topics.t1.avatar).toEqual({ emoji: "🚀" });
    state = step(state, { type: "topic", seq: 6, topic: { ...topic("t3", "cart", "idle", "g2"), avatar: { image: "avatar-01" } } });
    expect(state.topics.t3.avatar).toEqual({ image: "avatar-01" });
    // Removed, the next topic event has none.
    state = step(state, { type: "topic", seq: 7, topic: topic("t1", "tests", "exited", "g1") });
    expect(state.topics.t1.avatar).toBeUndefined();
    // Reading as starting keeps it.
    expect(chat.starting(state, ["t3"]).topics.t3.avatar).toEqual({ image: "avatar-01" });
  });

  it("keeps only the last emoji typed or pasted, whole", () => {
    expect(lastEmoji("hi 🦊 there 🚀")).toBe("🚀");
    expect(lastEmoji("👍🏽")).toBe("👍🏽");
    expect(lastEmoji("🇧🇬")).toBe("🇧🇬");
    expect(lastEmoji("👨‍👩‍👧‍👦 ok")).toBe("👨‍👩‍👧‍👦");
    expect(lastEmoji("#️⃣")).toBe("#️⃣");
    expect(lastEmoji("❤️")).toBe("❤️");
    expect(lastEmoji("abc 123")).toBeUndefined();
    expect(lastEmoji("")).toBeUndefined();
  });

  it("offers emoji by kind, each once and whole", () => {
    expect(EMOJI_SECTIONS.map((section) => section.title)).toEqual(["Smileys & people", "Animals & nature", "Food", "Activities & travel", "Objects & tools", "Symbols"]);
    const offered = EMOJI_SECTIONS.flatMap((section) => section.emoji);
    expect(offered.length).toBeGreaterThanOrEqual(150);
    expect(new Set(offered).size).toBe(offered.length);
    expect(offered.filter((emoji) => lastEmoji(emoji) !== emoji || new TextEncoder().encode(emoji).length > 32)).toEqual([]);
  });

  it("sends an emoji, an image in base64 without a data URL's prefix, or nothing to remove it", () => {
    expect(avatarArgs("t1", { emoji: "🦊" })).toEqual({ topic: "t1", emoji: "🦊" });
    expect(avatarArgs("t1", { image: "data:image/jpeg;base64,/9j/4AAQ" })).toEqual({ topic: "t1", image: "/9j/4AAQ", mime: "image/jpeg" });
    expect(avatarArgs("t1", { image: "data:image/png;base64,iVBORw0K", mime: "image/jpeg" })).toEqual({ topic: "t1", image: "iVBORw0K", mime: "image/png" });
    expect(avatarArgs("t1", { image: "/9j/4AAQ" })).toEqual({ topic: "t1", image: "/9j/4AAQ", mime: "image/jpeg" });
    expect(avatarArgs("t1", { image: "UklGRg==", mime: "image/webp" })).toEqual({ topic: "t1", image: "UklGRg==", mime: "image/webp" });
    expect(avatarArgs("t1", null)).toEqual({ topic: "t1" });
    expect(base64Payload("data:image/jpeg;charset=x;base64,AAAA")).toEqual({ data: "AAAA", mime: "image/jpeg" });
  });

  it("crops the centered square and draws it at most 512 a side", () => {
    expect(squareCrop(900, 600)).toEqual({ sx: 150, sy: 0, side: 600, size: 512 });
    expect(squareCrop(300, 401)).toEqual({ sx: 0, sy: 50, side: 300, size: 300 });
    expect(squareCrop(4000, 4000)).toEqual({ sx: 0, sy: 0, side: 4000, size: 512 });
  });
});

describe("marks as plain lines", () => {
  const video = { id: "m-v", mime: "video/mp4", size: 1, file_name: "intro.mp4", subtitles: [{ id: "m-n", file_name: "intro.narration.srt", role: "narration" as const, label: "Narration", cues: 3 }] };
  const base = { blob: "m-v", note: "" };
  it("words each kind of mark, cue marks included", async () => {
    const { markLine } = await import("./models");
    expect(markLine({ ...base, number: 1, note: "Logo early", at_ms: 3200 }, [video])).toBe("1. intro.mp4 · At 0:03.2 — Logo early");
    expect(markLine({ ...base, number: 2, start_ms: 5000, end_ms: 7500 }, [video])).toBe("2. intro.mp4 · 0:05.0–0:07.5");
    const cues = { "m-n": [1, 2, 3].map((n) => ({ number: n, startMs: n * 1000, endMs: n * 1000 + 500, text: `Line ${n}` })) };
    expect(markLine({ ...base, number: 3, track: "m-n", cue: 3, cue_edit: "change", start_ms: 3000, end_ms: 3500, suggest: "Most never drove one." }, [video], undefined, cues)).toBe("3. Change narration cue 3 · Narration — “Line 3” → “Most never drove one.”");
    // Before the track loads, only the suggestion.
    expect(markLine({ ...base, number: 3, track: "m-n", cue: 3, cue_edit: "change", suggest: "Most never drove one." }, [video])).toBe("3. Change narration cue 3 · Narration — “Most never drove one.”");
    expect(markLine({ ...base, number: 4, track: "m-n", cue: 1, cue_edit: "remove", note: "too much" }, [video], undefined, cues)).toBe("4. Remove narration cue 1 · Narration — “Line 1” — too much");
    expect(markLine({ ...base, number: 5, track: "m-n", cue: 3, cue_edit: "add", at_ms: 11500, suggest: "Link in bio." }, [video], undefined, cues)).toBe("5. New narration cue after 3, at 0:11.5 · Narration — “Link in bio.”");
    expect(markLine({ ...base, number: 6, track: "m-n", cue: 2 }, [video], [{ mark: 6, transcript: "the red car" }], cues)).toBe("6. Note on narration cue 2 · Narration — “Line 2” — 🎤 the red car");
    // A track the message no longer lists still reads.
    expect(markLine({ ...base, number: 7, track: "m-x", cue: 1, cue_edit: "remove" }, [])).toBe("7. Remove subtitle cue 1");
  });
});
