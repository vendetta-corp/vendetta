import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { blocks, speakable } from "./markdown";
import { type Message, displayed, groupingImages, isStatus, links, parseMessage, parseTopic, preview, topicTitle } from "./models";
import { choiceRole, planSummary, questionCard, submitsOnPick } from "./question";
import { describeCron, parseCron, parseRuns, parseStatus } from "./schedules";
import { Backoff, conversationHash, pairing, parseHistory, parsePairingLink } from "./support";
import { agentMention, expandMentions, insertMention, mentionMatches, taskMention, typingMention } from "./mentions";
import { type PersonalTask, agenda, changeArgs, changeDetails, changeSnooze, countIn, grouped, ordered, parseTaskList } from "./tasks";

const snapshot = {
  type: "snapshot",
  epoch: "e1",
  seq: 5,
  device: "d1",
  personal_hub: true,
  groups: [
    { id: "g1", name: "muxscope" },
    { id: "g2", name: "shop" },
  ],
  topics: [
    { id: "t1", name: "muxscope / tests", state: "running", group: "g1", master: false, read: "0" },
    { id: "t2", name: "muxscope / docs", state: "approval", group: "g1", master: false, read: "0" },
    { id: "t3", name: "shop / cart", state: "idle", group: "g2", master: false, read: "0" },
    { id: "tm", name: "Master", state: "idle", group: "g9", master: true, read: "0" },
  ],
  messages: [
    { id: "100", topic: "t1", from: "agent", ts: 1000, kind: "text", text: "**Hello** world", format: "markdown" },
    { id: "200", topic: "t3", from: "agent", ts: 3000, kind: "text", text: "cart done", format: "plain" },
  ],
  root_read: "0",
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

  it("drops delivery notes and retires a corrected history copy's twin", () => {
    let state = loaded();
    state = step(state, { type: "message", seq: 10, message: { id: "800", topic: "t1", from: "owner", ts: 800, text: "Look" } });
    state.messages.t1 = [...state.messages.t1, { ...state.messages.t1.at(-1)!, id: "900", ts: 790, text: "Look\nAlbum member 2", history: true }];
    state = step(state, { type: "message", seq: 11, message: { id: "900", topic: "t1", from: "owner", ts: 790, text: "Look", history: true } });
    expect(chat.find(state, "t1", "900")).toBeUndefined();
    state = step(state, { type: "message", seq: 12, message: { id: "950", topic: "t1", from: "owner", ts: 950, text: "Messaging photo delivered as a private local image file (not a native attachment): x", history: true } });
    expect(chat.find(state, "t1", "950")).toBeUndefined();
    const framed = { ...state.messages.t1[0], id: "960", from: "owner" as const, history: true, text: "Messaging photo delivered as a private local image file: y" };
    const restored = chat.restoreState({ ...state, messages: { t1: [...state.messages.t1, framed] } });
    expect(chat.find(restored, "t1", "960")).toBeUndefined();
  });

  it("advances the sequence and ignores replays", () => {
    let state = loaded();
    const event = { type: "message", seq: 6, message: { id: "300", topic: "t1", from: "agent", ts: 4000, text: "next" } };
    const [next, effects] = chat.apply(state, event);
    expect(effects).toHaveLength(1);
    state = next;
    expect(state.seq).toBe(6);
    expect(state.messages.t1.map((m) => m.id)).toEqual(["100", "300"]);
    expect(chat.apply(state, event)[1]).toEqual([]);
    expect(chat.apply(state, event)[0].messages.t1).toHaveLength(2);
  });

  it("reads transcript history and lets live copies win", () => {
    let state = loaded();
    state = step(state, { type: "message", seq: 6, message: { id: "500", topic: "t1", from: "agent", ts: 500, text: "cart done", format: "markdown", history: true } });
    expect(chat.unread(state, "t1")).toBe(1);
    expect(chat.find(state, "t1", "500")?.history).toBe(true);
    state = step(state, { type: "message", seq: 7, message: { id: "400", topic: "t1", from: "owner", ts: 400, text: "Fix it", history: true } });
    expect(chat.find(state, "t1", "400")?.delivery).toBeUndefined();
    state = step(state, { type: "message", seq: 8, message: { id: "600", topic: "t1", from: "agent", ts: 600, text: "cart done " } });
    expect(chat.find(state, "t1", "500")).toBeUndefined();
    state = step(state, { type: "message", seq: 9, message: { id: "700", topic: "t1", from: "agent", ts: 700, text: "cart done", history: true } });
    expect(chat.find(state, "t1", "700")).toBeUndefined();
    expect(state.messages.t1.map((m) => m.id)).toEqual(["100", "400", "600"]);
    // The transcript records each response of a live progress message on its own.
    state = step(state, { type: "message", seq: 40, message: { id: "960", topic: "t1", from: "agent", ts: 960, text: "Checking the list.\u2029Fix written.", format: "progress" } });
    state = step(state, { type: "message", seq: 41, message: { id: "961", topic: "t1", from: "agent", ts: 961, text: "Fix written.", history: true } });
    expect(chat.find(state, "t1", "961")).toBeUndefined();
    state = step(state, { type: "message", seq: 42, message: { id: "970", topic: "t1", from: "agent", ts: 970, text: "Deployed.", history: true } });
    state = step(state, { type: "message", seq: 43, message: { id: "980", topic: "t1", from: "agent", ts: 980, text: "Deployed.\u2029Checking again.", format: "progress" } });
    expect(chat.find(state, "t1", "970")).toBeUndefined();
    expect(chat.find(state, "t1", "960")).toBeDefined();
    expect(chat.find(state, "t1", "980")).toBeDefined();
  });

  it("decodes voice transcripts for preview and search", () => {
    let state = loaded();
    state = step(state, { type: "message", seq: 6, message: { id: "300", topic: "t1", from: "owner", ts: 4000, kind: "voice", text: "", blob: { id: "b1", mime: "audio/mp4", size: 3 } } });
    expect(preview(chat.find(state, "t1", "300")!)).toBe("Voice message");
    state = step(state, { type: "edit", seq: 7, message: { id: "300", topic: "t1", from: "owner", ts: 4000, kind: "voice", text: "", blob: { id: "b1", mime: "audio/mp4", size: 3 }, transcript: "Fix the cache" } });
    expect(chat.find(state, "t1", "300")?.transcript).toBe("Fix the cache");
    expect(preview(chat.find(state, "t1", "300")!)).toBe("Voice: Fix the cache");
    expect(chat.search(state, "cache").map((h) => h.message.id)).toEqual(["300"]);
    expect(chat.search(state, "cache", { topic: "t3" })).toEqual([]);
    // The agent's transcript records the voice note as its transcription: one bubble, not two.
    state = step(state, { type: "message", seq: 8, message: { id: "400", topic: "t1", from: "owner", ts: 4001, text: "Fix the cache ", history: true } });
    expect(chat.find(state, "t1", "400")).toBeUndefined();
    state = step(state, { type: "message", seq: 9, message: { id: "500", topic: "t1", from: "owner", ts: 5000, text: "Ship it", history: true } });
    state = step(state, { type: "edit", seq: 10, message: { id: "310", topic: "t1", from: "owner", ts: 4990, kind: "voice", text: "", blob: { id: "b2", mime: "audio/mp4", size: 3 }, transcript: "Ship it" } });
    expect(chat.find(state, "t1", "500")).toBeUndefined();
    expect(chat.find(state, "t1", "310")).toBeDefined();
  });

  it("drops provider terminal markers from titles", () => {
    const title = (name: string, project?: string) => topicTitle(parseTopic({ id: "t", name, state: "idle" })!, project);
    expect(title("✳ Native iOS app")).toBe("Native iOS app");
    expect(title("muxscope / ⠐ Fix tests", "muxscope")).toBe("Fix tests");
    expect(title("🚘AUDI: Search")).toBe("🚘AUDI: Search");
    expect(title("xdealer / \u{F010B} AUDI: Search", "xdealer")).toBe("AUDI: Search");
    expect(title("* ")).toBe("*");
  });

  it("drops blank messages and removes on blank edits", () => {
    let state = loaded();
    const [next, effects] = chat.apply(state, { type: "message", seq: 6, message: { id: "300", topic: "t1", from: "agent", ts: 4000, text: "", format: "markdown" } });
    expect(effects).toEqual([]);
    state = next;
    expect(state.messages.t1.map((m) => m.id)).toEqual(["100"]);
    state = step(state, { type: "edit", seq: 7, message: { id: "100", topic: "t1", from: "agent", ts: 1000, text: " ", format: "markdown" } });
    expect(state.messages.t1).toBeUndefined();
  });

  it("follows topic state, renames, and deletion", () => {
    let state = loaded();
    state = step(state, { type: "topic", seq: 6, topic: { id: "t1", name: "muxscope / tests", state: "question", group: "g1" } });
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
    state = step(state, { type: "message", seq: 6, message: { id: "400", topic: "t1", from: "owner", ts: 5000, text: "hi", client_id: "c1" } });
    state = step(state, { type: "delivered", seq: 7, id: "400" });
    expect(state.messages.t1.at(-1)?.delivery).toBe("delivered");
    state = step(state, { type: "outcome", seq: 8, topic: "t1", id: "400", outcome: "accepted" });
    expect(state.messages.t1.at(-1)?.delivery).toBe("accepted");
    state = chat.upsert(state, parseMessage({ id: "400", topic: "t1", from: "owner", ts: 5000, text: "hi", client_id: "c1" })!);
    expect(state.messages.t1.at(-1)?.delivery).toBe("accepted");
    expect(state.messages.t1.filter((m) => m.from === "owner")).toHaveLength(1);
  });

  it("replaces the placeholder when the echo arrives before sent", () => {
    let state = loaded();
    state = chat.addOutgoing(state, { clientId: "c2", topic: "t1", text: "fast", kind: "text", blobs: [] });
    state = step(state, { type: "message", seq: 6, message: { id: "500", topic: "t1", from: "owner", ts: 5000, text: "fast", client_id: "c2" } });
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
      type: "snapshot",
      epoch: "e2",
      seq: 1,
      groups: [{ id: "g1", name: "muxscope" }],
      topics: [{ id: "t1", name: "muxscope / tests", state: "idle", group: "g1" }],
      messages: [{ id: "900", topic: "t1", from: "agent", ts: 9000, text: "after restart" }],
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
    state = step(state, { type: "snapshot", epoch: "e3", seq: 1, topics: snapshot.topics, groups: snapshot.groups, messages: [] });
    expect(state.queues.t1).toBeUndefined();
    expect(state.droppedQueues.t1.map((i) => i.text)).toEqual(["later"]);
  });

  it("replaces edits and clears buttons", () => {
    let state = loaded();
    state = step(state, { type: "message", seq: 6, message: { id: "600", topic: "t1", from: "agent", ts: 1, text: "Delete?", buttons: [[{ text: "Yes", data: "x:1:yes" }, { text: "No", data: "x:1:no" }]] } });
    expect(chat.find(state, "t1", "600")!.buttons).toHaveLength(1);
    state = step(state, { type: "buttons_cleared", seq: 7, topic: "t1", id: "600" });
    expect(chat.find(state, "t1", "600")!.buttons).toHaveLength(0);
    state = step(state, { type: "edit", seq: 8, message: { id: "600", topic: "t1", from: "agent", ts: 1, text: "Deleted", edited: 2 } });
    expect(chat.find(state, "t1", "600")?.text).toBe("Deleted");
  });

  it("searches across topics", () => {
    const state = loaded();
    expect(chat.search(state, "HELLO").map((h) => h.topic)).toEqual(["t1"]);
    expect(chat.search(state, "h")).toEqual([]);
  });

  it("survives a JSON round trip", () => {
    let state = loaded();
    state = chat.addOutgoing(state, { clientId: "c9", text: "root", kind: "text", blobs: [] });
    expect(chat.restoreState(JSON.parse(JSON.stringify(state)))).toEqual(state);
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
});

function question(text: string, buttons: [string, string][][]): Message {
  return { ...parseMessage({ id: "1", topic: "t", from: "agent", ts: 0, text, format: "question" })!, buttons: buttons.map((row) => row.map(([t, d]) => ({ text: t, data: d }))) };
}

describe("parsing", () => {
  it("maps a single-choice question's numbered buttons to labels", () => {
    const card = questionCard(
      question("Question 1 of 1\nConfidential question sentinel\n\nChoose one option.\n\n1. Choice A sentinel (recommended)\nThe safe one\n\n2. Choice B sentinel\n", [
        [["1", "q:abc:0:pick-0:0"]],
        [["2", "q:abc:0:pick-0:1"]],
        [
          ["Other / custom", "q:abc:0:custom-0"],
          ["Add / edit note", "q:abc:0:note-0"],
        ],
        [["Cancel", "q:abc:0:cancel-0"]],
      ]),
    )!;
    expect(card.step).toBe(1);
    expect(card.prompt).toBe("Confidential question sentinel");
    expect(card.options.map((o) => o.label)).toEqual(["Choice A sentinel", "Choice B sentinel"]);
    expect(card.options[0].detail).toBe("The safe one");
    expect(card.options[0].recommended).toBe(true);
    expect(card.options[1].button.data).toBe("q:abc:0:pick-0:1");
    expect(card.actions.map((a) => a.text)).toEqual(["Other / custom", "Add / edit note", "Cancel"]);
    expect(submitsOnPick(card)).toBe(true);
  });

  it("reads multi-select and header lines", () => {
    const card = questionCard(
      question("Question 2 of 3\nScope\nWhich files?\n\nChoose any options, then Done (none is allowed).\n\n1. src (selected)\n\n2. docs\n\nCustom answer: tests\n", [
        [["1", "q:a:1:pick-4:0"]],
        [["2", "q:a:1:pick-4:1"]],
        [
          ["Done", "q:a:1:done-4"],
          ["Back", "q:a:1:back-4"],
        ],
        [["Cancel", "q:a:1:cancel-4"]],
      ]),
    )!;
    expect(card.multi).toBe(true);
    expect(card.prompt).toBe("Scope\nWhich files?");
    expect(card.options[0].selected).toBe(true);
    expect(card.extras).toEqual(["Custom answer: tests"]);
    expect(submitsOnPick(card)).toBe(false);
  });

  it("reads review pages and leaves other buttons alone", () => {
    const card = questionCard(question("Review answers\n1. Scope: src\n", [[["Back", "q:a:3:back-9"], ["Submit", "q:a:3:submit-9"]], [["Cancel", "q:a:3:cancel-9"]]]))!;
    expect(card.review).toBe(true);
    expect(card.prompt).toBe("1. Scope: src");
    expect(questionCard(question("Delete?", [[["Yes", "x:1:yes"]]]))).toBeUndefined();
    expect(choiceRole({ text: "Yes", data: "x:1:yes" })).toBe("destructive");
    expect(choiceRole({ text: "No", data: "x:1:no" })).toBe("cancel");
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
      parseMessage({ id, topic: "t", from, ts: Number(id), kind: "image", text: "", history: from === "owner", blobs: [{ id: `b${id}`, mime: "image/png", size: 1 }] })!;
    const text = parseMessage({ id: "4", topic: "t", from: "agent", ts: 4, text: "Here" })!;
    const grouped = groupingImages([photo("1"), photo("2"), photo("3", "owner"), text, photo("5"), photo("6")]);
    expect(grouped.map((m) => m.id)).toEqual(["1", "3", "4", "5"]);
    expect(grouped[0].blobs.map((b) => b.id)).toEqual(["b1", "b2"]);
    expect(grouped[0].kind).toBe("album");
    expect(grouped[0].ts).toBe(2);
    expect(grouped[3].blobs.map((b) => b.id)).toEqual(["b5", "b6"]);
  });

  it("shows each progress response as its own message", () => {
    const progress = parseMessage({ id: "9", topic: "t", from: "agent", ts: 0, text: " First look\n\n Then a fix\n\nwith detail", format: "progress", footer: { text: "Todo" } })!;
    const shown = displayed(progress);
    expect(shown.map((m) => m.id)).toEqual(["9~1", "9~2", "9"]);
    expect(shown.map((m) => m.text)).toEqual(["First look", "Then a fix\n\nwith detail", ""]);
    expect(shown[0].format).toBe("markdown");
    expect(shown[0].footer).toBeUndefined();
    expect(shown[2].footer?.text).toBe("Todo");
    expect(isStatus(shown[2])).toBe(true);
    expect(displayed({ ...progress, text: "No markers" })).toHaveLength(1);
  });

  it("reads only the response aloud", () => {
    const markdown =
      "## Done\n\nThe **retry** helper raced the [lease timer](https://example.com/x). See https://example.com/log\n> thinking aloud\n```rust\nfn main() {}\n```\n| a | b |\n|---|---|\n| 1 | 2 |\n- Fixed `retry_policy`\n- Added a test\n\n⏺ Bash(cargo test)";
    expect(speakable(markdown)).toBe("Done. The retry helper raced the lease timer. See link. Fixed retry_policy. Added a test.");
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

  it("finds a message's web links once, in order", () => {
    const message = parseMessage({ id: "1", topic: "t", from: "agent", ts: 0, text: "See [the page](https://ipa.example.dev/a.html) and https://ipa.example.dev/a.html, or https://x.dev/b. Not file:///tmp/c.html" })!;
    expect(links(message)).toEqual(["https://ipa.example.dev/a.html", "https://x.dev/b"]);
  });

  it("names a conversation the way notifications do", async () => {
    const [entry] = parseHistory({ entries: [{ id: "h1", title: "✳ Personal coach", provider: "claude", exited: true, topic: "t9", conversation_key: "muxscope:conversation:v1/6:claude/3:abc" }] });
    expect(entry.conversationKey).toBe("muxscope:conversation:v1/6:claude/3:abc");
    expect(entry.title).toBe("Personal coach");
    const hash = await conversationHash(entry.conversationKey);
    expect(hash).toMatch(/^[0-9a-f]{32}$/);
    expect(hash).toBe((await conversationHash("muxscope:conversation:v1/6:claude/3:abc")));
  });

  it("reads the plan footer", () => {
    const plan = planSummary("Todo — 1/3 done\n────\n✓ Read the code\n▶ Fix it\n○ Test it")!;
    expect(plan.title).toBe("Todo");
    expect(plan.items.map((i) => i.status)).toEqual(["done", "active", "pending"]);
    expect(planSummary("just words\nmore words")).toBeUndefined();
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

  it("computes cron runs in the schedule's zone", () => {
    const cron = parseCron("30 9 * * 1-5")!;
    // Sunday 25 Oct 2026, 12:00 in Athens: the next weekday run is Monday 09:30 Athens (07:30Z, after DST ends).
    expect(cron.next(now, "Europe/Athens")?.toISOString()).toBe("2026-10-26T07:30:00.000Z");
    expect(parseCron("61 * * * *")).toBeUndefined();
    expect(describeCron("0 9 * * *")).toBe("Every day at 09:00");
    expect(describeCron("15 * * * *")).toBe("Every hour at :15");
    expect(describeCron("0 8 * * 1-5")).toBe("Weekdays at 08:00");
    expect(describeCron("0 8 * * 1,3")).toBe("Every Monday, Wednesday at 08:00");
    expect(describeCron("*/5 * * * *")).toBe("Every 5 minutes");
  });

  it("parses scheduler status and newest-first runs", () => {
    const status = parseStatus({
      running: true,
      schedules: [
        { schedule: { id: "b-check", cron: "0 9 * * *", cwd: "/x", tmux_session: "x", prompt: "go", enabled: true }, recovery_needed: false },
        { schedule: { id: "hub", hub: { kind: "reminder" } } },
        { schedule: { id: "a-once", at: "2026-10-26T10:00:00Z", cwd: "/y", tmux_session: "y", prompt: "p", enabled: true }, last_claimed_at: "2026-10-26T10:00:00Z", recovery_needed: true, last_outcome: { status: "uncertain", at_ms: 1000 } },
      ],
    });
    expect(status.schedules.map((s) => s.id)).toEqual(["a-once", "b-check"]);
    expect(status.schedules[0].consumed).toBe(true);
    expect(status.schedules[0].lastOutcome?.status).toBe("uncertain");
    const runs = parseRuns({ history: [{ id: "x", status: "succeeded", started_ms: 1, occurrence: "minute:1" }, { id: "x", status: "failed", started_ms: 2, occurrence: "manual-1", topic: "t9" }] });
    expect(runs.map((r) => r.status)).toEqual(["failed", "succeeded"]);
    expect(runs[0].manual).toBe(true);
    expect(runs[0].topic).toBe("t9");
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
    const agent = agentMention("t1", "Refactor", "xdealer", "claude", "muxscope:conversation:v1/6:claude/3:abc");
    const hubTask = taskMention(task("task_1", "Check leads", ["xdealer"]));
    expect(agent.details).toEqual(["xdealer", "Claude"]);
    expect(mentionMatches(agent, "REF")).toBe(true);
    expect(mentionMatches(hubTask, "xdealer")).toBe(true);
    let text = insertMention(agent, "ask @ref");
    expect(text).toBe("ask @Refactor ");
    text = insertMention(hubTask, `${text}about @che`);
    expect(text).toBe("ask @Refactor about @Check leads ");
    expect(expandMentions(text, [agent, hubTask, agent])).toBe(
      `${text}\n\nMuxscope references:\n- @Refactor: Muxscope agent in project xdealer (claude), conversation_key muxscope:conversation:v1/6:claude/3:abc\n- @Check leads: personal hub task task_1 in project xdealer`,
    );
    expect(expandMentions("ask nobody", [agent])).toBe("ask nobody");
  });
});
