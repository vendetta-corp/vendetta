import { describe, expect, it } from "vitest";
import { ALERT_SOUNDS, alertNotes, soundFor } from "./alerts";
import * as chat from "./chatState";
import { type Message, fromWire } from "./models";
import { PAGE_STATE_LIMIT, exchange, linkedPageName, linkedPinName, parseHomePins, pinHeadTags, pinHref, pinIconHref, pinLetter, pinManifestHref, newestFirst, pageDocument, pageLinkTarget, pageName, pageTitle, parseOpened, pinOf, stateProblem, withoutPageLink } from "./pages";
import type * as Wire from "./wire";
import { engineTopic } from "../test/topic";

function wire(fields: Partial<Wire.Message> & Pick<Wire.Message, "id" | "from">): Wire.Message {
  return { ts: 0, kind: "text", text: "", format: "plain", ...fields };
}

const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "coach", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

describe("pinned pages", () => {
  it("reads a chat's pins in the order they were pinned", () => {
    const pins = [
      { page: "2026-10-30-plan", title: "Weekly plan", blob: "b1" },
      { page: "2026-10-31-log", title: "Training log", blob: "b2" },
    ] as Wire.Pin[];
    expect(engineTopic(topic({ pins })).pins).toEqual(pins);
    expect(engineTopic(topic()).pins).toBeUndefined();
    expect(engineTopic(topic({ pins: [] })).pins).toBeUndefined();
  });

  it("follows a chat's pins as its topic events change them", () => {
    let state = chat.apply(chat.emptyState(), { type: "snapshot", epoch: "e", seq: 1, device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 }, groups: [], topics: [topic()], messages: [], root_read: "0", queues: [] })[0];
    expect(state.topics.t1.pins).toBeUndefined();
    state = chat.apply(state, { type: "topic", seq: 2, topic: topic({ pins: [{ page: "log", title: "Training log", blob: "b2" }] }) })[0];
    expect(state.topics.t1.pins).toEqual([{ page: "log", title: "Training log", blob: "b2" }]);
    state = chat.apply(state, { type: "topic", seq: 3, topic: topic() })[0];
    expect(state.topics.t1.pins).toBeUndefined();
  });

  it("finds a page's pin by its name across versions, or by its blob without a name", () => {
    const pins = [
      { page: "2026-10-31-log", title: "Training log", blob: "b9" },
      { page: "unnamed", title: "Unnamed", blob: "b3" },
    ];
    expect(pinOf(pins, { id: "b2", fileName: "2026-10-31-log.html" })?.blob).toBe("b9");
    expect(pinOf(pins, { id: "b3" })?.page).toBe("unnamed");
    expect(pinOf(pins, { id: "b4", fileName: "other.html" })).toBeUndefined();
    expect(pinOf(undefined, { id: "b2", fileName: "2026-10-31-log.html" })).toBeUndefined();
    expect(newestFirst(pins).map((pin) => pin.page)).toEqual(["unnamed", "2026-10-31-log"]);
    expect(pageName({ fileName: "2026-10-31-log.HTML" })).toBe("2026-10-31-log");
  });

  it("titles a page by its <title>, or else its file name made readable", () => {
    expect(pageTitle("<html><head><title> Training log </title></head></html>", "x.html")).toBe("Training log");
    expect(pageTitle("<p>no title</p>", "2026-10-31-weekly_plan.html")).toBe("Weekly plan");
    expect(pageTitle("", undefined)).toBe("Page");
  });
});

describe("messages from pages and alerts", () => {
  it("keeps an owner message's page and an agent's alert, and nothing else", () => {
    expect(fromWire(wire({ id: "1", from: "owner", text: "3 sets", page: "Training log" })).page).toBe("Training log");
    expect(fromWire(wire({ id: "2", from: "agent", text: "x", page: "Training log" })).page).toBeUndefined();
    expect(fromWire(wire({ id: "3", from: "agent", text: "Next set", alert: "alarm" })).alert).toBe("alarm");
    expect(fromWire(wire({ id: "4", from: "agent", text: "Next set", alert: "siren" as Wire.AlertSound })).alert).toBeUndefined();
    expect(fromWire(wire({ id: "5", from: "owner", text: "x", alert: "ping" })).alert).toBeUndefined();
  });

  it("shows a page's message as sending, from that page, until the server echoes it", () => {
    let state = chat.addOutgoing(chat.emptyState(), { clientId: "c1", topic: "t1", text: "3 sets", kind: "text", blobs: [], page: "Training log" });
    expect(state.messages.t1[0]).toMatchObject({ id: "local-c1", page: "Training log", delivery: "sending" });
    state = chat.apply(state, { type: "sent", client_id: "c1", id: "40" })[0];
    state = chat.apply(state, { type: "message", seq: 1, message: wire({ id: "40", topic: "t1", from: "owner", text: "3 sets", client_id: "c1", page: "Training log" }) })[0];
    expect(state.messages.t1).toHaveLength(1);
    expect(state.messages.t1[0]).toMatchObject({ id: "40", page: "Training log", delivery: "queued" });
  });

  it("answers a page request with its data, or why it was refused", () => {
    const [, saved] = chat.apply(chat.emptyState(), { type: "page_result", request: "r1", ok: true, data: { sets: [1, 2] } });
    expect(saved).toEqual([{ type: "result", result: { request: "r1", ok: true, value: { sets: [1, 2] }, message: undefined, uncertain: false } }]);
    const [, empty] = chat.apply(chat.emptyState(), { type: "page_result", request: "r2", ok: true });
    expect(empty).toMatchObject([{ result: { ok: true, value: null } }]);
    const [, refused] = chat.apply(chat.emptyState(), { type: "page_result", request: "r3", ok: false, message: "A chat keeps at most ten pins" });
    expect(refused).toMatchObject([{ result: { ok: false, message: "A chat keeps at most ten pins", uncertain: false } }]);
  });

  it("sounds an agent's alert only when it is at most a minute old", () => {
    const now = 1_000_000;
    const alert = fromWire(wire({ id: "9", from: "agent", ts: now - 5_000, text: "Next set", alert: "chime" }));
    expect(soundFor(alert, now)).toBe("chime");
    expect(soundFor({ ...alert, ts: now - 60_000 }, now)).toBe("chime");
    expect(soundFor({ ...alert, ts: now - 60_001 }, now)).toBeUndefined();
    // A clock behind the server's still sounds it.
    expect(soundFor({ ...alert, ts: now + 3_000 }, now)).toBe("chime");
    expect(soundFor({ ...alert, history: true }, now)).toBeUndefined();
    expect(soundFor({ ...alert, alert: undefined }, now)).toBeUndefined();
  });

  it("sounds an alert only for a live message event, never a snapshot or history", () => {
    const fresh = wire({ id: "9", topic: "t1", from: "agent", ts: Date.now(), text: "Next set", alert: "bell" });
    const snapshot = { type: "snapshot", epoch: "e", seq: 1, device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 }, groups: [], topics: [topic()], messages: [fresh], root_read: "0", queues: [] };
    const [state, snapshotEffects] = chat.apply(chat.emptyState(), snapshot);
    expect(snapshotEffects).toEqual([{ type: "resynced" }]);
    const [, historyEffects] = chat.apply(state, { type: "messages", seq: 2, messages: [{ ...fresh, id: "10", history: true }] });
    expect(historyEffects).toEqual([]);
    const [, live] = chat.apply(chat.apply(chat.emptyState(), snapshot)[0], { type: "message", seq: 3, message: { ...fresh, id: "11" } });
    expect(live).toMatchObject([
      { type: "incoming", message: { id: "11", alert: "bell" } },
      { type: "alerted", message: { id: "11", alert: "bell" } },
    ]);
  });

  it("has four distinct sounds, the alarm the most insistent", () => {
    const notes = ALERT_SOUNDS.map((sound) => alertNotes(sound));
    const signatures = notes.map((list) => JSON.stringify(list.map((n) => [n.at, n.freq, n.wave, n.shape])));
    expect(new Set(signatures).size).toBe(4);
    const count = (sound: (typeof ALERT_SOUNDS)[number]) => alertNotes(sound).length;
    expect(count("alarm")).toBeGreaterThan(Math.max(count("ping"), count("chime"), count("bell")));
    expect(Math.max(...alertNotes("alarm").map((n) => n.gain))).toBeGreaterThanOrEqual(Math.max(...alertNotes("chime").map((n) => n.gain)));
    for (const sound of ALERT_SOUNDS) expect(Math.max(...alertNotes(sound).map((n) => n.at + n.length))).toBeLessThan(4);
  });
});

describe("a page's exchange with its agent", () => {
  const message = (fields: Partial<Message> & Pick<Message, "id" | "from">): Message => ({ ts: 0, kind: "text", text: "", format: "plain", bold: [], buttons: [], replyPrompt: false, blobs: [], ...fields });
  const sent = message({ id: "50", from: "owner", text: "3 sets of squats", clientId: "c1", page: "Training log", delivery: "delivered" });

  it("shows the agent working, then its reply, and nothing from before, as iOS reads it", () => {
    const before = message({ id: "40", from: "agent", text: "Earlier reply", format: "markdown" });
    const progress = message({ id: "51", from: "agent", text: "", format: "progress", responses: ["Reading the log.", "Comparing with last week."] });
    expect(exchange([before, sent], "c1")).toEqual({ sent, reply: { kind: "waiting" } });
    expect(exchange([before, sent, progress], "c1")).toEqual({ sent, reply: { kind: "working", line: "Comparing with last week." } });
    const reply = message({ id: "52", from: "agent", text: "Great session. **Rest** two days.", format: "markdown" });
    expect(exchange([before, sent, progress, reply], "c1")).toEqual({ sent, reply: { kind: "reply", message: reply } });
    // Alerts and timers are their own thing; the reply stays.
    const alert = message({ id: "53", from: "agent", text: "Stretch", alert: "chime" });
    expect(exchange([before, sent, progress, reply, alert], "c1").reply).toEqual({ kind: "reply", message: reply });
    // A question waits for the owner.
    const question = message({ id: "54", from: "agent", text: "Which day?", format: "question", question: { review: false, prompt: "Which day?", multi: false, freeform: false, options: [], actions: [], extras: [], submits_on_pick: true }, buttons: [[{ text: "Mon", data: "m" }]] });
    expect(exchange([sent, question], "c1").reply).toEqual({ kind: "question", message: question });
    expect(exchange([before], "c1")).toEqual({ reply: { kind: "waiting" } });
  });

  it("finds the message while it is still the local copy", () => {
    const local = { ...sent, id: "local-c1", delivery: "sending" as const };
    expect(exchange([local], "c1").sent).toBe(local);
  });
});

describe("a page's document", () => {
  it("runs Vendetta's script first, offline, and never inside a <header>", () => {
    const doc = pageDocument("<!doctype html><html><head><title>Log</title></head><body><header>Top</header><script>page()</script></body></html>", "tok-1");
    expect(doc.indexOf("Content-Security-Policy")).toBeLessThan(doc.indexOf("<title>"));
    expect(doc).toContain("default-src 'none'");
    expect(doc).toContain('"tok-1"');
    expect(doc.indexOf("vendettaPage")).toBeLessThan(doc.indexOf("page()"));
    expect(doc).toContain("<header>Top</header>");
    const bare = pageDocument("<body><header>Top</header></body>", "tok-2");
    expect(bare.indexOf("vendettaPage")).toBeGreaterThan(-1);
    expect(bare.indexOf("vendettaPage")).toBeLessThan(bare.indexOf("<header>"));
    expect(pageDocument("<p>Hi</p>", "tok-3")).toMatch(/^<!doctype html><html><head><meta http-equiv="Content-Security-Policy"[^]*<body><p>Hi<\/p><\/body><\/html>$/);
  });

  it("accepts saved state that is JSON up to 256 KiB", () => {
    expect(stateProblem({ sets: [{ reps: 8 }] })).toBeUndefined();
    expect(stateProblem(null)).toBeUndefined();
    expect(stateProblem(undefined)).toBeDefined();
    const cyclic: Record<string, unknown> = {};
    cyclic.self = cyclic;
    expect(stateProblem(cyclic)).toBeDefined();
    expect(stateProblem("x".repeat(PAGE_STATE_LIMIT))).toBeDefined();
    expect(stateProblem("x".repeat(PAGE_STATE_LIMIT - 2))).toBeUndefined();
  });
});

describe("page links", () => {
  it("reads the page a link names, as agents link pages", () => {
    expect(linkedPageName("?page=2026-10-29-arms-delts-core")).toBe("2026-10-29-arms-delts-core");
    expect(linkedPageName("?pair=x&page=caf%C3%A9")).toBe("café");
    expect(linkedPageName("?page=")).toBeUndefined();
    expect(linkedPageName("")).toBeUndefined();
    expect(withoutPageLink("https://a.ts.net:8743/?page=log&pair=x#/topic/t1")).toBe("/?pair=x#/topic/t1");
    expect(withoutPageLink("https://a.ts.net:8743/?page=log#/")).toBe("/#/");
    expect(pageLinkTarget("https://arch.ts.net:8743/?page=2026-10-31-log")).toEqual({ name: "2026-10-31-log", web: true, origin: "https://arch.ts.net:8743" });
    expect(pageLinkTarget("file:///home/me/.local/state/vendetta/pages/2026-10-31-log.html")).toEqual({ name: "2026-10-31-log", web: false });
    expect(pageLinkTarget("file:///home/me/notes.txt")).toBeUndefined();
    expect(pageLinkTarget("https://example.com/docs")).toBeUndefined();
    expect(pageLinkTarget("mailto:me@example.com")).toBeUndefined();
  });

  it("opens a page by name with its chat, or none", () => {
    expect(parseOpened("2026-10-31-log", { blob: "b9", title: "Training log", topic: "t7" })).toEqual({ name: "2026-10-31-log", blob: "b9", title: "Training log", topic: "t7" });
    expect(parseOpened("2026-10-31-stretches", { blob: "b2", title: "", topic: null })).toEqual({ name: "2026-10-31-stretches", blob: "b2", title: "Stretches", topic: null });
    expect(parseOpened("x", { title: "No blob" })).toBeUndefined();
    expect(parseOpened("x", null)).toBeUndefined();
  });
});

describe("Home Screen pins", () => {
  it("reads the list a snapshot or home event carries, leaving out what it cannot read", () => {
    const pins = parseHomePins([
      { page: "gym-log-1a2b3c", title: "Gym log", blob: "b1", app: "vendetta/gym-log", icon: "columns", glance: "Today: 12 sets", topic: "t7" },
      { page: "2026-10-31-plan", title: "", blob: "b2" },
      { page: "no-blob", title: "Lost" },
      "junk",
    ]);
    expect(pins).toEqual([
      { page: "gym-log-1a2b3c", title: "Gym log", blob: "b1", app: "vendetta/gym-log", icon: "columns", glance: "Today: 12 sets", topic: "t7" },
      { page: "2026-10-31-plan", title: "Plan", blob: "b2" },
    ]);
    expect(parseHomePins(undefined)).toEqual([]);
  });

  it("opens from its own address and names its web app's manifest and icon from the link alone", () => {
    expect(linkedPinName("?pin=gym-log-1a2b3c")).toBe("gym-log-1a2b3c");
    expect(linkedPinName("?page=x")).toBeUndefined();
    expect(pinHref("a b&c")).toBe("/?pin=a%20b%26c");
    expect(pinManifestHref("gym-log-1a2b3c", "Gym log \"A\"")).toBe("/pin.webmanifest?page=gym-log-1a2b3c&title=Gym%20log%20%22A%22");
    expect(pinIconHref("Gym log")).toBe("/pin-icon.svg?title=Gym%20log");
    // As the server draws it: the first letter or digit, else V.
    expect(pinLetter("gym")).toBe("G");
    expect(pinLetter("  3×8")).toBe("3");
    expect(pinLetter("<>&")).toBe("V");
  });

  it("gives the document its manifest, Home Screen metas, and a touch icon when drawn", () => {
    const tags = pinHeadTags("gym-log-1a2b3c", "Gym log", "data:image/png;base64,AAAA");
    expect(tags.find((t) => t.attrs.rel === "manifest")?.attrs.href).toBe("/pin.webmanifest?page=gym-log-1a2b3c&title=Gym%20log");
    expect(tags.filter((t) => t.tag === "meta").map((t) => [t.attrs.name, t.attrs.content])).toEqual([
      ["apple-mobile-web-app-capable", "yes"],
      ["mobile-web-app-capable", "yes"],
      ["apple-mobile-web-app-title", "Gym log"],
      ["apple-mobile-web-app-status-bar-style", "black-translucent"],
    ]);
    expect(tags.find((t) => t.attrs.rel === "apple-touch-icon")?.attrs.href).toBe("data:image/png;base64,AAAA");
    expect(pinHeadTags("p", "P").some((t) => t.attrs.rel === "apple-touch-icon")).toBe(false);
  });
});
