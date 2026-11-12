// A scripted app endpoint that speaks docs/app-protocol.md, for developing and
// testing the web client without touching real agents.
//   bun mock/server.ts [--port 8797]
// Pair with code MOCKMOCKMOCKMOCKMOCK, or reuse token "mock-token".
// MOCK_DEMO=1 replaces the test fixtures with the demo world in the README's
// screenshots; add MOCK_QUIET=1 so its running agents keep running.
// MOCK_SHARING=1 (or GET /sharing?on) adds people and shares (mock/sharing.ts).

const port = Number(process.argv[process.argv.indexOf("--port") + 1]) || 8797;
const TOKEN = "mock-token";
const CODE = "MOCKMOCKMOCKMOCKMOCK";

import { createHash } from "node:crypto";
import { deflateRawSync } from "node:zlib";
import { WEB_PUSH_KEY, handlePush, pushFrames, pushRoute } from "./push";
import { goneBlob, keep as keepMedia, mediaFixtures, mediaResult, resetMedia, serveMedia } from "./media";
import { hear, linkRequest, refused, resetLink, silent } from "./link";
import { createMarks } from "./marks";
import { keepIntroTracks, subtitledVideo } from "./subs";
import { createSharing } from "./sharing";
import { createProviders } from "./providers";

type J = Record<string, any>;

/** Long frames go deflated, as the server sends them. */
function out(ws: any, text: string | Uint8Array) {
  if (silent(ws)) return;
  if (typeof text === "string" && text.length >= 2048) return ws.send(deflateRawSync(text));
  return ws.send(text);
}
const now = Date.now();
const minute = 60_000;
let nextId = 1000;
const newId = () => String(++nextId);
let epoch = "mock-" + now.toString(36);
let seq = 0;
const log: { seq: number; frame: string }[] = [];

const groups = [
  { id: "g-mux", name: "muxscope" },
  { id: "g-shop", name: "acme-art.shop" },
  { id: "g-coach", name: "peak-coach" },
  // Container projects: their groups carry the machine, as the server's do.
  { id: "g-groceries", name: "groceries", machine: { name: "groceries", state: "running" } },
  { id: "g-garden", name: "garden", machine: { name: "garden", state: "stopped" } },
  { id: "g-docs", name: "docs-site" },
  { id: "g-billing", name: "billing" },
];

const topics: Record<string, J> = {
  master: { id: "master", title: "Master", state: "idle", master: true, read: "0", created_ms: now - 600 * minute },
  // Running, with a tool call in flight: live state that never shows in its messages.
  t1: { id: "t1", title: "Web client parity", state: "running", group: "g-mux", master: false, managed_by: "t2", read: "0", created_ms: now - 90 * minute, tools: [{ name: "Bash", detail: "bun run e2e --grep 'working line'" }] },
  // A manager: Web client parity and Resumed audit are its team.
  t2: { id: "t2", title: "Fix the HUD resize", state: "question", group: "g-mux", master: false, manager: true, read: "0", created_ms: now - 200 * minute },
  // Waiting on approval, its session reloads for new tools the admin shared once it is idle.
  t3: { id: "t3", title: "Release notes", state: "approval", group: "g-mux", master: false, read: "0", created_ms: now - 300 * minute, reload_pending: true },
  t4: { id: "t4", title: "Checkout copy", state: "idle", group: "g-shop", master: false, read: "0", created_ms: now - 400 * minute },
  t5: { id: "t5", title: "Product photos", state: "idle", group: "g-shop", master: false, read: "0", created_ms: now - 500 * minute },
  // A long conversation being resumed: its provider has reported nothing yet.
  // Its manager started it, so it is muted: its manager relays its news.
  t6: { id: "t6", title: "Resumed audit", state: "starting", group: "g-mux", master: false, managed_by: "t2", read: "0", created_ms: now - 1 * minute, muted: true },
  // Two pages pinned, the training log last; its fixtures follow the others'.
  t7: { id: "t7", title: "Training coach", state: "idle", group: "g-coach", master: false, read: "0", created_ms: now - 60 * minute },
  // Ended, after starting Release notes: on the canvas so that chain is whole.
  t8: { id: "t8", title: "Health check", state: "exited", group: "g-mux", master: false, read: "0", created_ms: now - 6 * 60 * minute },
  // In project machines: one running, whose screen the worker reads through it, and one stopped, its conversation exited.
  t9: { id: "t9", title: "Pantry sync", state: "idle", group: "g-groceries", master: false, read: "0", created_ms: now - 70 * minute },
  t10: { id: "t10", title: "Watering plan", state: "exited", group: "g-garden", master: false, read: "0", created_ms: now - 8 * 60 * minute },
  // A manager in docs-site whose member runs in acme-art.shop: listed beneath it, tagged with its name everywhere else.
  // Both stay off the board, whose fixtures lay out the agents above.
  t11: { id: "t11", title: "Docs lead", state: "idle", group: "g-docs", master: false, manager: true, read: "0", created_ms: now - 20 * 60 * minute, offBoard: true },
  // Muted, as agents a manager starts are: its unread messages never join a total.
  t12: { id: "t12", title: "Changelog sweep", state: "idle", group: "g-shop", master: false, managed_by: "t11", read: "0", created_ms: now - 19 * 60 * minute, offBoard: true, muted: true },
  // A sub-manager in Docs lead's team, with a team of its own: three levels, as teams nest.
  t13: { id: "t13", title: "API reference lead", state: "idle", group: "g-docs", master: false, manager: true, managed_by: "t11", read: "0", created_ms: now - 14 * 60 * minute, offBoard: true, muted: true },
  t14: { id: "t14", title: "Endpoint examples", state: "idle", group: "g-docs", master: false, managed_by: "t13", read: "0", created_ms: now - 13 * 60 * minute, offBoard: true, muted: true },
  // billing's muxscope.toml declares a team: its lead runs, one member is paused, one failed in a crash loop,
  // and a fourth, added after the folder was trusted, waits for approval with no chat yet.
  t16: { id: "t16", title: "Billing lead", state: "idle", group: "g-billing", master: false, manager: true, read: "0", created_ms: now - 30 * 60 * minute, offBoard: true, declared: { folder: "/home/demo/billing", id: "lead", paused: false } },
  t17: { id: "t17", title: "Invoice API", state: "exited", group: "g-billing", master: false, managed_by: "t16", read: "0", created_ms: now - 29 * 60 * minute, offBoard: true, muted: true, declared: { folder: "/home/demo/billing", id: "backend", paused: true } },
  t18: { id: "t18", title: "Ledger tests", state: "exited", group: "g-billing", master: false, managed_by: "t16", read: "0", created_ms: now - 28 * 60 * minute, offBoard: true, muted: true, declared: { folder: "/home/demo/billing", id: "tests", paused: false, failed: "crash_loop" } },
  t15: { id: "t15", title: "Error codes table", state: "idle", group: "g-docs", master: false, managed_by: "t13", read: "0", created_ms: now - 12 * 60 * minute, offBoard: true, muted: true },
};

/** The project machine each machine agent's chat runs in, as `machine {name, state}`; `/machine?name=&state=` changes one. */
const machines: Record<string, J> = { t9: { name: "groceries", state: "running" }, t10: { name: "garden", state: "stopped" } };
const machineOf = (topic?: string): J => (topic && machines[topic] ? { machine: { ...machines[topic] } } : {});
/** The worker's sentence for a request about a machine that takes no input, with its reason. */
function machineRefusal(topic?: string): { reason: string; message: string } | undefined {
  const machine = topic ? machines[topic] : undefined;
  if (!machine || machine.state === "running") return undefined;
  if (machine.state === "stopped") return { reason: "machine_stopped", message: `The machine ${machine.name} is stopped. Resume the conversation to start it.` };
  if (machine.state === "unreachable") return { reason: "machine_unreachable", message: `The machine ${machine.name} is out of reach; nothing was sent.` };
  return { reason: "machine_unavailable", message: "The container runtime cannot be used; nothing was sent." };
}

/** Conversations resumed into new chats, by chat. */
const resumed: Record<string, string> = {};
/** A chat's conversation key, as history lists it. */
const keyOf = (topic: string) => resumed[topic] ?? `k-${topic}`;

/** What reference links name: the first 32 hex digits of SHA-256 over a conversation key, and 16 over "agent\n" and a final reply's trimmed text. */
const sha = (text: string) => createHash("sha256").update(text).digest("hex");
const conversationHash = (key: string) => sha(key).slice(0, 32);
const replyAnchor = (text: string) => sha(`agent\n${text.trim()}`).slice(0, 16);
/** A reference link to a chat, or to one final reply in it. */
const referenceLink = (topic: string, reply?: string) => `muxscope://conversation/${conversationHash(keyOf(topic))}${reply === undefined ? "" : `/reply/${replyAnchor(reply)}`}`;

const messages: J[] = [];
const blobs: Record<string, { mime: string; data: string; file_name?: string; duration?: number }> = {};
const queues: Record<string, { items: { id: string; text: string }[]; sending?: string; paused: boolean }> = {};
/** Pages' saved state, by page name, as `<page>.state.json` beside each page. */
const pageStates: Record<string, unknown> = {};

function svg(hue: number, label: string, w = 1200, h = 800): string {
  const body = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${hue} 45% 32%)"/><stop offset="1" stop-color="hsl(${(hue + 40) % 360} 55% 18%)"/></linearGradient></defs><rect width="100%" height="100%" fill="url(#g)"/><text x="50%" y="50%" fill="white" font-family="sans-serif" font-size="${Math.round(h / 9)}" text-anchor="middle" dominant-baseline="middle">${label}</text></svg>`;
  return Buffer.from(body).toString("base64");
}

/** A short spoken-like tone as WAV, standing in for voice notes and narration. */
function tone(seconds: number, freq = 220): string {
  const rate = 16000;
  const samples = Math.floor(rate * seconds);
  const buffer = Buffer.alloc(44 + samples * 2);
  buffer.write("RIFF", 0);
  buffer.writeUInt32LE(36 + samples * 2, 4);
  buffer.write("WAVEfmt ", 8);
  buffer.writeUInt32LE(16, 16);
  buffer.writeUInt16LE(1, 20);
  buffer.writeUInt16LE(1, 22);
  buffer.writeUInt32LE(rate, 24);
  buffer.writeUInt32LE(rate * 2, 28);
  buffer.writeUInt16LE(2, 32);
  buffer.writeUInt16LE(16, 34);
  buffer.write("data", 36);
  buffer.writeUInt32LE(samples * 2, 40);
  for (let i = 0; i < samples; i++) {
    const envelope = Math.sin((Math.PI * i) / samples) * (0.6 + 0.4 * Math.sin(i / 900));
    buffer.writeInt16LE(Math.round(Math.sin((2 * Math.PI * freq * i) / rate) * 9000 * envelope), 44 + i * 2);
  }
  return buffer.toString("base64");
}

/** An image's type by its leading bytes, as the server checks a chat picture. */
function imageType(bytes: Buffer): string | undefined {
  if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) return "image/jpeg";
  if (bytes.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) return "image/png";
  if (bytes.subarray(0, 4).toString("latin1") === "RIFF" && bytes.subarray(8, 12).toString("latin1") === "WEBP") return "image/webp";
  return undefined;
}

function blob(mime: string, data: string, extra: J = {}): J {
  const blobId = "b" + newId();
  blobs[blobId] = { mime, data, file_name: extra.file_name, duration: extra.duration };
  return { id: blobId, mime, size: Math.floor((data.length * 3) / 4), ...extra };
}

/** A todo plan as the server sends it. */
function plan(items: [string, "pending" | "active" | "done"][]): J {
  return { title: "Todo", done: items.filter(([, s]) => s === "done").length, total: items.length, phases: [{ name: "Plan", items: items.map(([text, status]) => ({ text, status })) }] };
}

/** What the server derives for clients: responses, button roles, links, prose to read, and match keys. */
function derive(message: J): J {
  const out: J = { ...message };
  if (out.blob) {
    out.blobs = [out.blob, ...(out.blobs ?? [])];
    delete out.blob;
  }
  // Responses split at paragraph separators; `thinking` names those that are the agent's thinking.
  if (out.format === "progress" && (out.text.includes("\u2029") || out.thinking?.length)) {
    out.responses = out.text.split("\u2029").map((t: string) => t.trim()).filter(Boolean);
    out.text = "";
  } else delete out.responses;
  if (!out.responses) delete out.thinking;
  if (out.buttons) {
    out.buttons = out.buttons.map((row: J[]) =>
      row.map((b) => ({ ...b, role: b.data.startsWith("x:") && b.data.endsWith(":yes") ? "destructive" : /^(cancel|no)$/i.test(b.text) || b.data.endsWith(":no") ? "cancel" : undefined })),
    );
  }
  const parts: string[] = out.responses ?? [out.kind === "voice" ? out.transcript ?? "" : out.text];
  out.links = [...new Set(parts.join("\n").match(/https?:\/\/[^\s<>()[\]"']+/g) ?? [])].map((l) => l.replace(/[.,;:!?]+$/, ""));
  // A final reply's first message carries its anchor; every message lists the reference links in its text, with the chat each names.
  if (out.from === "agent" && out.format === "markdown" && !out.responses && out.text.trim()) out.anchor = replyAnchor(out.text);
  else delete out.anchor;
  const refs = [...new Set<string>(parts.join("\n").match(/muxscope:\/\/conversation\/[0-9a-f]{32}(?:\/reply\/[0-9a-f]{16})?/g) ?? [])].map((link) => {
    const [hash, anchor] = link.slice("muxscope://conversation/".length).split("/reply/");
    const topic = Object.keys(topics).find((id) => conversationHash(keyOf(id)) === hash);
    return { link, ...(topic ? { topic } : {}), ...(anchor ? { anchor } : {}) };
  });
  if (refs.length) out.refs = refs;
  else delete out.refs;
  out.same = parts.filter((p) => p.trim()).map((p) => `${out.from}:${p.trim()}`);
  return out;
}

/** Refuses an owner message as the worker does: `rejected`, then why in a second `outcome`. */
function refuse(topic: string | undefined, owner: J, reason: string, after: number) {
  later(() => {
    owner.outcome = "rejected";
    emit({ type: "outcome", topic, id: owner.id, outcome: "rejected" });
  }, after);
  later(() => {
    owner.reason = reason;
    emit({ type: "outcome", topic, id: owner.id, outcome: "rejected", reason });
  }, after + 150);
}

function add(message: J): J {
  const full = derive({ id: newId(), kind: "text", format: "markdown", ...message });
  messages.push(full);
  return full;
}

// History, as if read back from transcripts.
add({ topic: "master", from: "owner", ts: now - 180 * minute, text: "What needs my attention today?", format: "plain", history: true });
// A history copy of the agent's thinking: a progress message with that one response.
add({
  topic: "master",
  from: "agent",
  ts: now - 179.5 * minute,
  text: "Blocked agents come first: a question or an approval outranks anything that is merely running. Then today's fixed points from the calendar.",
  format: "progress",
  thinking: [0],
  history: true,
});
add({
  topic: "master",
  from: "agent",
  ts: now - 179 * minute,
  text: "Three things:\n\n1. **HUD resize** has a question waiting about the panel anchor.\n2. **Release notes** needs an approval in its terminal.\n3. Your *coach* check-in is due at 18:00.\n\nEverything else is idle.",
  history: true,
});
// Its manager's brief, sent in the owner's place: a card from its sender, never the owner's band.
add({
  topic: "t1",
  from: "owner",
  ts: now - 82 * minute,
  text: "You're on my team. Build the **web client** against `docs/app-protocol.md`; report each finished area to me, and ask me before changing the wire.",
  origin: { kind: "agent", name: "Fix the HUD resize", topic: "t2" },
  history: true,
});
add({ topic: "t1", from: "owner", ts: now - 80 * minute, text: "Build a web client with exactly the iOS app's features.", format: "plain", history: true });
const t1Plan =
  "## Plan\n\nI read the protocol and the iOS sources. The client needs:\n\n- [x] Pairing and resume\n- [x] The chat list, grouped by project\n- [ ] Voice mode and listening\n- [ ] Tasks and schedules\n\n| Area | Status |\n|---|---|\n| Protocol | done |\n| Chat | in progress |\n| Voice | next |\n\n```ts\nexport function apply(state: ChatState, frame: unknown) {\n  // merge snapshots and events by message ID\n  return [state, []];\n}\n```\n\n> Reasoning: the server keeps messages in memory only, so the client merges by ID.\n\nSee [the protocol](https://example.com/docs/app-protocol.md) for details.";
add({ topic: "t1", from: "agent", ts: now - 70 * minute, text: t1Plan });
add({ topic: "t1", from: "owner", ts: now - 12 * minute, text: "Looks good. Keep going and show me the chat first.", format: "plain", outcome: "accepted" });
add({
  topic: "t1",
  from: "agent",
  ts: now - 2 * minute,
  // A response, thinking, another response, and the latest thinking, separated as the server sends them.
  text:
    "Reading `src/ui.rs` to match the chooser's ordering.\u2029" +
    "The list has to rank exactly like the terminal chooser, or rows would jump between the two. Running agents lead, then the newest activity; ties keep the project's own order.\nThe composer depends on that: a voice note records against the selected row, so the selection must not move while it records.\nSo port the ranking first, then wire the composer, then check both against the fixtures.\u2029" +
    "Ported the ranking. Now wiring the composer.\n\n⏺ Bash(bun test)\n⏺ Edit(web/src/ui/Composer.tsx)\u2029" +
    "The recorder already keeps the selected row, so the composer only has to pass it through.",
  format: "progress",
  thinking: [1, 3],
  plan: plan([
    ["Port the protocol state", "done"],
    ["Chat list", "done"],
    ["Composer and voice notes", "active"],
    ["Tasks and schedules", "pending"],
  ]),
});
const photos = [blob("image/svg+xml", svg(260, "HUD before"), { width: 1200, height: 800 }), blob("image/svg+xml", svg(20, "HUD after"), { width: 1200, height: 800 })];
// Muxscope's update to the manager on its team, in the owner's place, with links to the replies it mentions.
add({
  topic: "t2",
  from: "owner",
  ts: now - 42 * minute,
  text: `Your team's news since your last turn:\n\n- [Web client parity finished its plan](${referenceLink("t1", t1Plan)}): pairing and the chat list are done.\n- [The audit agent](${referenceLink("t6")}) started and is loading its conversation.\n- Release notes asked for an approval in its terminal.\n- Product photos exported five photos at 1800 px.\n\nReply to the owner only with what they need to decide.`,
  origin: { kind: "worker", name: "Team update" },
});
// The manager relays its team's news with links to each agent and reply it mentions.
add({
  topic: "t2",
  from: "agent",
  ts: now - 41 * minute,
  text: `Team update:\n\n- [Web client parity planned the client](${referenceLink("t1", t1Plan)}): pairing and the chat list are done; voice, tasks, and schedules are next.\n- [Resumed audit](${referenceLink("t6")}) is still loading its conversation.`,
});
add({ topic: "t2", from: "agent", ts: now - 40 * minute, kind: "image", text: "", format: "plain", blob: photos[0] });
add({ topic: "t2", from: "agent", ts: now - 39 * minute, kind: "image", text: "", format: "plain", blob: photos[1] });
add({ topic: "t2", from: "agent", ts: now - 38 * minute, text: "Before and after the anchor change. Which corner should the panel stick to?", format: "markdown" });
add({ topic: "t3", from: "owner", ts: now - 27 * minute, kind: "image", text: "Use this screenshot", format: "plain", blob: blob("image/svg+xml", svg(200, "Notes", 600, 400), { width: 600, height: 400 }), outcome: "rejected", reason: "Nothing was submitted. It is waiting for an approval in its terminal." });
add({ topic: "t3", from: "agent", ts: now - 26 * minute, text: "Nothing was submitted. It is waiting for an approval in its terminal.", format: "plain" });
add({ topic: "t3", from: "agent", ts: now - 25 * minute, text: "I drafted the notes and need to run `git push`; it is waiting for approval in the terminal.", format: "markdown" });
add({ topic: "t8", from: "owner", ts: now - 5 * 60 * minute, text: "Check the cluster and report anything unusual.", format: "plain", history: true });
add({ topic: "t8", from: "agent", ts: now - 4.8 * 60 * minute, text: "All nodes are healthy. The release needs notes, so I started **Release notes** to draft them.", history: true });
const voice = blob("audio/wav", tone(3.2), { duration: 3 });
// An agent's audio files: kept copies, streamed through `media`, never fetched.
function keptAudio(name: string, seconds: number, freq: number): J {
  return keepMedia(Buffer.from(tone(seconds, freq), "base64"), "audio/wav", name, { duration_ms: Math.round(seconds * 1000) });
}
const chimes = [keptAudio("chime-1.wav", 20, 660), keptAudio("chime-2.wav", 0.8, 880)];
// Bytes no browser decodes, under an audio file's name.
const broken = keepMedia(Buffer.from("not audio at all, ".repeat(64)), "audio/wav", "broken.wav", { duration_ms: 1000 });
// A video with narration and on-screen text tracks (GET /subs), and the tracks /marks names.
const subtitled = subtitledVideo();
keepIntroTracks();
const spokenReply = blob("audio/wav", tone(1.5, 330), { file_name: "reply.wav" });
/**
 * A reply with videos, as live events (GET /video): its text, a video, an album
 * mixing a photo and videos, a video no browser plays, then a history copy of
 * an earlier reply with its photo, video, and a removed video under the text.
 */
/** A video kept once and removed since: listed with `size: 0`. */
const removedCut = goneBlob(keepMedia(Buffer.from("an old cut, removed since"), "video/mp4", "old-cut.mp4", { width: 320, height: 180, duration_ms: 2000 }));
function videoReply(topic: string, lone = false) {
  const { clip, hevc, broken } = mediaFixtures;
  // Just the clip, as a reply of its own.
  if (lone) return emit({ type: "message", message: add({ topic, from: "agent", ts: Date.now(), kind: "video", text: "", format: "plain", blob: clip }) });
  const photo = blob("image/svg+xml", svg(200, "Frame"), { width: 1200, height: 800 });
  const live = [
    add({ topic, from: "agent", ts: Date.now() - 2000, text: "Here are the cuts: [clip](/w/out/clip.mp4) and the album.", format: "markdown", history: true, blobs: [blob("image/svg+xml", svg(30, "Earlier"), { width: 1200, height: 800 }), clip, removedCut] }),
    add({ topic, from: "agent", ts: Date.now(), text: "Here are the cuts.", format: "markdown" }),
    add({ topic, from: "agent", ts: Date.now(), kind: "video", text: "", format: "plain", blob: clip }),
    add({ topic, from: "agent", ts: Date.now(), text: "And the album.", format: "markdown" }),
    add({ topic, from: "agent", ts: Date.now(), kind: "album", text: "", format: "plain", blobs: [photo, clip, hevc] }),
    add({ topic, from: "agent", ts: Date.now(), text: "This one is encoded oddly.", format: "markdown" }),
    add({ topic, from: "agent", ts: Date.now(), kind: "video", text: "", format: "plain", blob: broken }),
  ];
  for (const message of live) emit({ type: "message", message });
}
/** A reply linking two audio files, then the files and the reply read aloud, as live events (GET /audio). */
function audioReply(topic: string) {
  const live = [
    add({ topic, from: "agent", ts: Date.now(), text: "Two chimes for the checkout: [soft](/w/sfx/chime-1.wav) and [chime-2.wav](/w/sfx/chime-2.wav)", format: "markdown" }),
    add({ topic, from: "agent", ts: Date.now(), kind: "audio", text: "soft", format: "plain", blob: chimes[0] }),
    add({ topic, from: "agent", ts: Date.now(), kind: "audio", text: "", format: "plain", blob: chimes[1] }),
    add({ topic, from: "agent", ts: Date.now(), kind: "audio", text: "", format: "plain", blob: broken }),
    // The reply read aloud: an in-memory blob, fetched.
    add({ topic, from: "agent", ts: Date.now(), kind: "speech", text: "", format: "plain", blob: spokenReply }),
  ];
  for (const message of live) emit({ type: "message", message });
}
add({ topic: "t4", from: "owner", ts: now - 300 * minute, kind: "voice", text: "", format: "plain", blob: voice, transcript: "Make the checkout copy shorter and friendlier.", outcome: "accepted" });
add({ topic: "t4", from: "agent", ts: now - 290 * minute, text: "Done. The checkout now says **\"Almost yours\"** above the summary, and the button reads *Pay securely*.", format: "markdown" });
const pageHtml = `<!doctype html><html><head><meta charset="utf-8"><title>HUD anchor options</title><style>:root{--bg:#fff;--fg:#111}@media (prefers-color-scheme: dark){:root{--bg:#111;--fg:#eee}}body{margin:0;padding:16px;background:var(--bg);color:var(--fg);font:16px system-ui}button{min-height:44px;padding:0 16px}</style></head><body><h1>HUD anchor</h1><p>Pick where the panel sits.</p><button id="pick" onclick="reply('Use the top right anchor')">Top right</button><script>function reply(t){const b=window.webkit?.messageHandlers?.muxscope;if(b)b.postMessage({reply:t});fetch('https://example.com').then(()=>document.body.dataset.net='open').catch(()=>document.body.dataset.net='blocked')}</script></body></html>`;
add({ topic: "t2", from: "agent", ts: now - 36 * minute, text: "I drew the options as a page.\n\n[HUD anchor options](file:///home/me/.local/state/muxscope/pages/2026-10-25-hud-anchor.html)", blobs: [blob("text/html", Buffer.from(pageHtml).toString("base64"), { file_name: "2026-10-25-hud-anchor.html" })] });
// MARK: Question menus, as the router draws and answers them

/** One question of an agent's question, as its provider asks it. */
interface AskItem {
  header?: string;
  question: string;
  options: { label: string; detail?: string }[];
  recommended?: number;
  multi?: boolean;
  /** Takes a typed answer: true unless said otherwise. */
  custom?: boolean;
}

/** An open question's answers so far, as the router keeps them. */
interface Draft {
  topic: string;
  key: string;
  items: AskItem[];
  notes: boolean;
  /** What the agent says once it has the answer. */
  then: string;
  /** Bumped by every page change: older pages' buttons go stale. */
  gen: number;
  page: number;
  selections: { options: boolean[]; custom?: string; note?: string }[];
  /** Every menu shown for it; all lose their buttons once it is answered or cancelled. */
  menus: string[];
  /** The reply prompt a typed custom answer or note answers, and the menu that asked for it. */
  awaiting?: { kind: "custom" | "note"; prompt: string; menu: string };
}

/** Each chat's open question. */
const drafts: Record<string, Draft> = {};

function token(d: Draft, action: string, option?: number): string {
  return `q:${d.key}:${d.gen}:${action}-${d.page}${option === undefined ? "" : `:${option}`}`;
}

function extrasText(s: Draft["selections"][number]): string {
  let text = "";
  if (s.custom !== undefined) text += `\nCustom answer: ${s.custom}\n`;
  if (s.note !== undefined) text += `${s.custom !== undefined || s.options.some(Boolean) ? "\nNote: " : "\nNote (not sent without a choice or custom answer): "}${s.note}\n`;
  return text;
}

/** Every question with its answer so far, as the review page and the receipt list them. */
function answersText(d: Draft): string {
  return d.items
    .map((item, i) => {
      const s = d.selections[i];
      let text = `\nQuestion ${i + 1}\n${item.header ? `${item.header}\n` : ""}${item.question}\n`;
      item.options.forEach((o, j) => s.options[j] && (text += `Choice: ${o.label}\n`));
      if (!s.options.some(Boolean) && s.custom === undefined) text += "No choices selected.\n";
      return text + extrasText(s);
    })
    .join("");
}

/** The current page as the router shows it: its text, native card, and buttons. */
function menuOf(d: Draft): J {
  const cancel = { text: "Cancel", data: token(d, "cancel"), role: "cancel" };
  if (d.page === d.items.length) {
    const back = { text: "Back", data: token(d, "back") };
    const submit = { text: "Submit", data: token(d, "submit") };
    return {
      text: "Review answers\n" + answersText(d),
      question: { review: true, prompt: answersText(d).trim(), multi: false, freeform: false, options: [], actions: [back, submit, cancel], extras: [], submits_on_pick: false },
      buttons: [[back, submit], [cancel]],
    };
  }
  const item = d.items[d.page];
  const s = d.selections[d.page];
  const prompt = `${item.header ? `${item.header}\n` : ""}${item.question}`;
  let text = `Question ${d.page + 1} of ${d.items.length}\n${prompt}`;
  text += item.multi ? "\n\nChoose any options, then Done (none is allowed).\n" : item.options.length ? "\n\nChoose one option.\n" : "\n\nUse Other / custom to reply with your answer.\n";
  item.options.forEach((o, i) => (text += `\n${i + 1}. ${o.label}${item.recommended === i ? " (recommended)" : ""}${s.options[i] ? " (selected)" : ""}\n${o.detail ? `${o.detail}\n` : ""}`));
  const extras = extrasText(s);
  text += extras;
  const actions: J[] = [];
  if (item.custom !== false) actions.push({ text: "Other / custom", data: token(d, "custom") });
  if (d.notes) actions.push({ text: "Add / edit note", data: token(d, "note") });
  if (item.multi) actions.push({ text: "Done", data: token(d, "done") });
  if (d.page > 0) actions.push({ text: "Back", data: token(d, "back") });
  const options = item.options.map((o, i) => ({ number: i + 1, label: o.label, ...(o.detail ? { detail: o.detail } : {}), recommended: item.recommended === i, selected: s.options[i], data: token(d, "pick", i) }));
  return {
    text,
    question: {
      step: d.page + 1,
      steps: d.items.length,
      review: false,
      prompt: prompt.trim(),
      multi: !!item.multi,
      freeform: !item.options.length,
      options,
      actions: [...actions, cancel],
      extras: extras.split("\n").filter(Boolean),
      submits_on_pick: !item.multi && d.items.length === 1,
    },
    buttons: [...options.map((o) => [{ text: String(o.number), data: o.data }]), ...(actions.length ? [actions] : []), [cancel]],
  };
}

/** Shows the question's current page as a new menu; earlier ones keep their buttons until it is answered. */
function showMenu(d: Draft, ts = Date.now(), live = true): J {
  const menu = derive({ id: newId(), topic: d.topic, from: "agent", ts, kind: "text", format: "question", ...menuOf(d) });
  messages.push(menu);
  d.menus.push(menu.id);
  if (live) emit({ type: "message", message: menu });
  return menu;
}

/** An agent asks a question: its first page shows as a menu. */
function ask(topic: string, key: string, items: AskItem[], options: { then: string; notes?: boolean; ts?: number; live?: boolean }): J {
  const d: Draft = { topic, key, items, notes: options.notes ?? false, then: options.then, gen: 0, page: 0, selections: items.map((item) => ({ options: item.options.map(() => false) })), menus: [] };
  drafts[topic] = d;
  return showMenu(d, options.ts, options.live);
}

/** Questions a test can have an agent ask (GET /ask): two at once, a release and when it broke. */
const askable: Record<string, { items: AskItem[]; then: string; notes?: boolean }> = {
  release: {
    items: [
      { header: "Target", question: "Where should the release go first?", options: [{ label: "Staging", detail: "Soak for a day" }, { label: "Production" }, { label: "Both at once" }], recommended: 0 },
      { header: "Regression", question: "When did the checkout regression start?", options: [{ label: "Today" }, { label: "Last week" }] },
    ],
    notes: true,
    then: "Thanks. Staging first, and I'll bisect from yesterday.",
  },
};

// The question it waits on, the newest thing it showed.
ask(
  "t2",
  "hud",
  [
    {
      question: "Where should the HUD anchor?",
      options: [{ label: "Top right", detail: "Matches the current layout" }, { label: "Bottom right", detail: "Stays clear of tabs" }, { label: "Follow the focused pane" }],
      recommended: 0,
    },
  ],
  { notes: true, then: "Thanks, anchoring it top right.", ts: now - 35 * minute, live: false },
);
add({ topic: "t4", from: "agent", ts: now - 280 * minute, text: "## Copy audit\n\n" + Array.from({ length: 30 }, (_, i) => `Paragraph ${i + 1}: the checkout copy should stay short, warm, and specific about what happens next.`).join("\n\n") });
add({ topic: "t5", from: "agent", ts: now - 480 * minute, kind: "album", text: "", format: "plain", blobs: [0, 1, 2, 3, 4].map((i) => blob("image/svg+xml", svg(i * 60, `Photo ${i + 1}`, 900, 900), { width: 900, height: 900 })) });
add({ topic: "t5", from: "agent", ts: now - 470 * minute, kind: "document", text: "", format: "plain", blob: blob("text/plain", Buffer.from("SKU,Name\n1,Mug\n").toString("base64"), { file_name: "products.csv" }) });

/** A page as the server attaches it: its file's content as an HTML blob. */
const pageBlob = (html: string, file: string) => blob("text/html", Buffer.from(html).toString("base64"), { file_name: file });

// A small tracker that keeps its sets with `muxscope.state` and sends the session with `muxscope.send`.
const trainingLog = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Training log</title><style>
:root{color-scheme:light dark;--bg:#fbfaf7;--fg:#1d1b22;--muted:#6c6877;--line:#e2dfe8;--chip:#f1eff5;--accent:#4b3fd1;--on-accent:#fff}
@media (prefers-color-scheme: dark){:root{--bg:#15131a;--fg:#ece9f2;--muted:#9c98a8;--line:#2d2937;--chip:#1e1b25;--accent:#f0a24a;--on-accent:#15131a}}
*{box-sizing:border-box}body{margin:0;padding:20px;background:var(--bg);color:var(--fg);font:15px/1.45 system-ui,sans-serif}
h1{font-size:20px;margin:0 0 4px}p{margin:0 0 14px;color:var(--muted)}
ol{list-style:none;padding:0;margin:0 0 16px;display:grid;gap:6px}
li{display:flex;justify-content:space-between;gap:12px;padding:10px 12px;border:1px solid var(--line);border-radius:10px;background:var(--chip)}
li .figures{color:var(--muted);font-variant-numeric:tabular-nums}li.empty{color:var(--muted);border-style:dashed;background:none}
.fields{display:grid;grid-template-columns:minmax(0,2fr) minmax(4.5em,1fr) minmax(4.5em,1fr);gap:8px;margin-bottom:12px}
label{display:grid;gap:4px;font-size:12px;color:var(--muted)}
input{font:inherit;width:100%;padding:8px 10px;border:1px solid var(--line);border-radius:8px;background:var(--bg);color:var(--fg)}
.actions{display:flex;gap:8px;flex-wrap:wrap}
button{font:inherit;min-height:40px;padding:0 16px;border-radius:999px;border:1px solid var(--line);background:var(--chip);color:var(--fg);cursor:pointer}
button.primary{background:var(--accent);border-color:var(--accent);color:var(--on-accent);font-weight:600}
#status{margin:12px 0 0;min-height:1.4em;font-size:13px}
</style></head><body>
<h1>Today’s sets</h1><p>Log each set as you finish it, then send the session to your coach.</p>
<ol id="sets" aria-label="Sets"></ol>
<div class="fields"><label>Exercise<input id="exercise" value="Squat"></label><label>Reps<input id="reps" type="number" inputmode="numeric" value="8"></label><label>kg<input id="weight" type="number" inputmode="decimal" value="80"></label></div>
<div class="actions"><button id="log" class="primary">Log set</button><button id="send">Send to coach</button></div>
<p id="status" role="status"></p>
<script>
const state = { sets: [] };
const $ = (id) => document.getElementById(id);
const say = (text) => ($("status").textContent = text);
function render() {
  const items = state.sets.map((set, i) => {
    const li = document.createElement("li");
    const name = document.createElement("span");
    name.textContent = (i + 1) + ". " + set.exercise;
    const figures = document.createElement("span");
    figures.className = "figures";
    figures.textContent = set.reps + " × " + set.weight + " kg";
    li.append(name, figures);
    return li;
  });
  if (!items.length) {
    const li = document.createElement("li");
    li.className = "empty";
    li.textContent = "No sets yet";
    items.push(li);
  }
  $("sets").replaceChildren(...items);
}
$("log").addEventListener("click", async () => {
  state.sets.push({ exercise: $("exercise").value || "Set", reps: Number($("reps").value) || 0, weight: Number($("weight").value) || 0 });
  render();
  try {
    await muxscope.state.save(state);
    say("Saved");
  } catch (error) {
    say("Not saved: " + error.message);
  }
});
$("send").addEventListener("click", async () => {
  const lines = state.sets.map((set, i) => (i + 1) + ". " + set.exercise + " " + set.reps + " × " + set.weight + " kg");
  try {
    await muxscope.send("Today's sets:\\n" + (lines.join("\\n") || "none yet"));
    say("Sent to your coach");
  } catch (error) {
    say("Not sent: " + error.message);
  }
});
render();
muxscope.state.load().then((saved) => {
  if (saved && Array.isArray(saved.sets)) state.sets = saved.sets;
  render();
}, (error) => say("Couldn't load: " + error.message));
</script></body></html>`;

const weeklyPlan = `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Weekly plan</title><style>
:root{color-scheme:light dark;--bg:#fbfaf7;--fg:#1d1b22;--muted:#6c6877;--line:#e2dfe8}
@media (prefers-color-scheme: dark){:root{--bg:#15131a;--fg:#ece9f2;--muted:#9c98a8;--line:#2d2937}}
body{margin:0;padding:20px;background:var(--bg);color:var(--fg);font:15px/1.45 system-ui,sans-serif}h1{font-size:20px;margin:0 0 12px}
table{border-collapse:collapse;width:100%}td,th{text-align:left;padding:8px 6px;border-bottom:1px solid var(--line)}th{color:var(--muted);font-weight:500}
</style></head><body><h1>This week</h1><table><tr><th>Day</th><th>Session</th></tr><tr><td>Mon</td><td>Squat, bench, row</td></tr><tr><td>Wed</td><td>Deadlift, press, pull-ups</td></tr><tr><td>Fri</td><td>Squat, bench, lunges</td></tr></table></body></html>`;

add({ topic: "t7", from: "owner", ts: now - 50 * minute, text: "Make me a page to log today's sets.", format: "plain", outcome: "accepted" });
add({
  topic: "t7",
  from: "agent",
  ts: now - 48 * minute,
  text: "Here is this week's plan, and a log for today. Tap **Log set** after each set; send it when you're done.\n\n[Weekly plan](https://arch.example.ts.net:8743/?page=2026-10-31-weekly-plan) · [Training log](https://arch.example.ts.net:8743/?page=2026-10-31-training-log)",
  blobs: [pageBlob(weeklyPlan, "2026-10-31-weekly-plan.html"), pageBlob(trainingLog, "2026-10-31-training-log.html")],
});
// An alert from earlier: it shows, and never sounds again.
add({ topic: "t7", from: "agent", ts: now - 20 * minute, text: "Rest is over: start set 3 of squats.", format: "plain", alert: "chime" });
// docs-site: its manager has one unread reply; its muted member has three that count only on its own row.
add({ topic: "t12", from: "agent", ts: now - 18 * 60 * minute, text: "Read the last 40 merged changes.", format: "plain" });
add({ topic: "t12", from: "agent", ts: now - 17 * 60 * minute, text: "Grouped them by area.", format: "plain" });
add({ topic: "t12", from: "agent", ts: now - 16 * 60 * minute, text: "The changelog draft is ready for Docs lead.", format: "plain" });
add({ topic: "t11", from: "agent", ts: now - 15 * 60 * minute, text: "The changelog is drafted; it needs your review.", format: "plain" });
add({ topic: "t13", from: "agent", ts: now - 11 * 60 * minute, text: "Split the reference into endpoints and error codes.", format: "plain" });
add({ topic: "t15", from: "agent", ts: now - 10 * 60 * minute, text: "The error codes table covers every 4xx the API returns.", format: "plain" });
add({ topic: "t14", from: "agent", ts: now - 9 * 60 * minute, text: "Writing a curl example for each endpoint.", format: "plain" });
topics.t7.pins = [
  { page: "2026-10-31-weekly-plan", title: "Weekly plan", blob: pageBlobId("2026-10-31-weekly-plan") },
  { page: "2026-10-31-training-log", title: "Training log", blob: pageBlobId("2026-10-31-training-log") },
];

// A page in the pages folder that no chat carries: a link opens it without one.
pageBlob(`<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Stretches</title><style>
:root{color-scheme:light dark}body{margin:0;padding:20px;font:15px/1.45 system-ui,sans-serif}h1{font-size:20px;margin:0 0 12px}
label{display:flex;gap:8px;align-items:center;min-height:36px}button{font:inherit;min-height:40px;padding:0 16px;margin-top:8px}
</style></head><body><h1>Cool-down stretches</h1>
<label><input type="checkbox" id="hips"> Hips, 60 seconds a side</label>
<button id="done">Done</button><p id="status" role="status"></p>
<script>
const box = document.getElementById("hips");
const say = (text) => (document.getElementById("status").textContent = text);
muxscope.state.load().then((saved) => (box.checked = !!saved?.hips));
box.addEventListener("change", () => muxscope.state.save({ hips: box.checked }).then(() => say("Saved"), (e) => say("Not saved: " + e.message)));
document.getElementById("done").addEventListener("click", () => muxscope.send("Stretches done").then(() => say("Sent"), (e) => say("Not sent: " + e.message)));
</script></body></html>`, "2026-10-31-stretches.html");

/** A page's name: its file name without `.html`. */
function pageNameOf(blobId: string): string | undefined {
  const b = blobs[blobId];
  return b?.mime === "text/html" ? b.file_name?.replace(/\.html?$/i, "") : undefined;
}

/** The newest blob of a page, as `fetch` returns its current content. */
function pageBlobId(name: string): string | undefined {
  return Object.keys(blobs).filter((id) => pageNameOf(id) === name).at(-1);
}

/** A page's `<title>`, or its file name made readable. */
function pageTitleOf(blobId: string): string | undefined {
  const name = pageNameOf(blobId);
  if (!name) return undefined;
  const html = Buffer.from(blobs[blobId].data, "base64").toString();
  return /<title[^>]*>([^<]*)<\/title>/i.exec(html)?.[1]?.trim() || name.replace(/^\d{4}-\d{2}-\d{2}-/, "").replace(/-/g, " ");
}

const tasksZone = process.env.MOCK_DEMO ? "Europe/Berlin" : "Europe/Athens";
const day = (offset: number) => new Date(now + offset * 86_400_000).toLocaleDateString("en-CA", { timeZone: tasksZone });
let tasks: J[] = [
  { id: "task-1", hash: "h1", title: "Renew the domain", status: "open", priority: "high", project_ids: ["acme-art.shop"], deadline: { date: day(-1), zone: tasksZone } },
  { id: "task-2", hash: "h2", title: "Coach check-in", status: "open", priority: "normal", scheduled: { instant: new Date(Math.ceil(now / 3_600_000) * 3_600_000 + 2 * 3_600_000).toISOString(), zone: tasksZone } },
  { id: "task-3", hash: "h3", title: "Review the iOS build", status: "in_progress", priority: "normal", project_ids: ["muxscope"], scheduled: { date: day(-2), zone: tasksZone } },
  { id: "task-4", hash: "h4", title: "Call the accountant", status: "open", priority: "urgent", deadline: { instant: new Date(now + 2 * 86_400_000).toISOString(), zone: tasksZone } },
  { id: "task-5", hash: "h5", title: "Read the Bun 2 changelog", status: "open", priority: "low" },
  { id: "task-6", hash: "h6", title: "Plan the trip", details: "- Flights for 13–17 Mar\n- Hotel near the venue\n- Book the museum tour", status: "open", priority: "normal", snoozed_until: new Date(now + 3 * 86_400_000).toISOString() },
];

let schedules: J[] = [
  { schedule: { id: "daily-health-check", cron: "0 9 * * *", timezone: tasksZone, new: true, provider: "claude", cwd: "/home/me/projects/muxscope", tmux_session: "muxscope", prompt: "Check the cluster and report anything unusual.", enabled: true }, recovery_needed: false, last_outcome: { status: "succeeded", at_ms: now - 5 * 3_600_000, occurrence: "minute:1" } },
  { schedule: { id: "tesla-news", cron: "30 7 * * 1-5", timezone: tasksZone, new: true, cwd: "/home/me/projects/xdealer", tmux_session: "xdealer", prompt: "Research Tesla news.", enabled: true }, recovery_needed: true, last_outcome: { status: "uncertain", at_ms: now - 26 * 3_600_000, occurrence: "minute:2" } },
  // From billing's muxscope.toml: read-only here but for pause and run now.
  { schedule: { id: "file-5b1e0c9a7d21-nightly-review", cron: "0 3 * * *", timezone: tasksZone, new: true, provider: "claude", cwd: "/home/demo/billing", tmux_session: "billing", prompt: "Review yesterday's merges.", enabled: true, source: { kind: "file", folder: "/home/demo/billing", id: "nightly-review", agent: "lead" } }, recovery_needed: false },
  { schedule: { id: "weekly-review", at: new Date(now - 86_400_000).toISOString(), new: false, provider: "omp", session_id: "omp-123", cwd: "/home/me/projects/muxscope", tmux_session: "muxscope", prompt: "Weekly review.", enabled: true }, last_claimed_at: new Date(now - 86_400_000).toISOString(), recovery_needed: false },
];
let schedulerRunning = true;

/** Test hooks: how long a request waits before it is handled, by "<type>.<action>" or "<type>"; "launch", how long a started or resumed agent takes to appear; "brief", how long a new manager takes its brief; and "narration", how far apart narration pieces come. */
/** The projects `agents projects` lists, most recently used first. */
const PROJECTS = [
  { name: "muxscope", cwd: "/home/me/projects/muxscope" },
  { name: "peak-coach", cwd: "/home/me/projects/peak-coach" },
  { name: "homelab", cwd: "/home/me/infra/homelab" },
  { name: "dot", cwd: "/home/me/projects/dot" },
  { name: "acme-art.shop", cwd: "/home/me/projects/acme-art.shop" },
  { name: "kernel-notes", cwd: "/home/me/notes/kernel-notes" },
  { name: "coffee-roaster", cwd: "/home/me/projects/coffee-roaster" },
  { name: "photos", cwd: "/home/me/media/photos" },
  { name: "tax-2026", cwd: "/home/me/paperwork/tax-2026" },
  { name: "garden-planner", cwd: "/home/me/projects/garden-planner" },
  { name: "router-firmware", cwd: "/home/me/infra/router-firmware" },
  { name: "recipes", cwd: "/home/me/notes/recipes" },
  { name: "bike-telemetry", cwd: "/home/me/projects/bike-telemetry" },
  { name: "docs-site", cwd: "/home/me/projects/docs-site" },
];

/** `agents options`, as the worker's defaults list them, with a team model and effort configured for Claude. */
const LAUNCH_OPTIONS = {
  default_provider: "claude",
  providers: [
    { provider: "claude", models: ["opus", "sonnet", "haiku"], efforts: ["low", "medium", "high", "xhigh", "max"], team: { model: "sonnet", effort: "high" } },
    { provider: "codex", models: [], efforts: ["minimal", "low", "medium", "high", "xhigh"], team: {} },
    { provider: "omp", models: [], efforts: ["off", "minimal", "low", "medium", "high", "xhigh", "max"], team: {} },
    { provider: "opencode", models: [], efforts: [], team: {} },
  ],
};

/** What each manager's agents run on, by chat and provider; Fix the HUD resize runs Codex agents at xhigh. */
const INITIAL_TEAM_CHOICES: Record<string, Record<string, J>> = { t2: { codex: { effort: "xhigh" } } };
const teamChoices: Record<string, Record<string, J>> = structuredClone(INITIAL_TEAM_CHOICES);
/** The `set_team_choice` requests the mock took, in order, as `/team-choices` lists them. */
const teamChoiceSets: J[] = [];

/** Why the worker would refuse a provider's model and effort, as it checks a launch's; nothing when it takes them. */
function choiceRefusal(provider: string | undefined, choice: J): string | undefined {
  const launching = LAUNCH_OPTIONS.providers.find((p) => p.provider === (provider ?? LAUNCH_OPTIONS.default_provider));
  if (!launching) return `Unknown provider ${provider}`;
  if (choice.model !== undefined && (typeof choice.model !== "string" || !/^[^\s-]\S{0,255}$/.test(choice.model))) return "model must be one word of at most 256 bytes, not starting with -";
  if (choice.effort !== undefined && !launching.efforts.includes(choice.effort)) {
    return launching.efforts.length ? `${launching.provider}'s effort is one of ${launching.efforts.join(", ")}` : `${launching.provider} takes no effort at launch`;
  }
  return undefined;
}

/** The `create` requests the mock took, in order, as `/launches` lists them. */
const launches: J[] = [];

const delays: Record<string, number> = {};
/** Test hook: requests refused with this message, by "<type>.<action>"; "narrate" fails after `after` pieces; "brief" and "notice" leave a new manager without its brief, or a manager untold of its team's change, for this reason. */
const failures: Record<string, { message: string; after: number; reason?: string }> = {};
/** Voice notes sent to the mock, in order: their format and a hash of their audio, for tests. */
const voices: { mime: string; size: number; head: string; hash: string; duration?: number }[] = [];
/** Photos sent in owner messages, as the server would take them. */
const sentPhotos: { topic: string | null; mime: string; size: number; type?: string; file_name?: string; text: string }[] = [];
/** Test hook: frames of these types close their connection instead of arriving, once each, as a connection that drops mid-upload. */
const drops = new Set<string>();
/** Conversations deleted from history, by conversation key. */
const deletedHistory = new Set<string>();
/** Whether history lists the Master's conversation too, as a worker may. */
let masterInHistory = false;
/** Auto-delete as the server is configured here: on, after 72 hours, skipping acme-art.shop. */
const AUTO_DELETE_AFTER = 72 * 3_600_000;
const AUTO_DELETE_SKIPS = /^acme-art\.shop$/;
/** Conversations the owner keeps from auto-delete, by conversation key: the coach is never deleted. */
const INITIAL_KEPT = ["k-coach"];
const kept = new Set<string>(INITIAL_KEPT);
/** When each stopped chat stopped, by chat. */
const INITIAL_STOPPED: Record<string, number> = { t8: now - 4.8 * 60 * minute };
const stoppedMs: Record<string, number> = { ...INITIAL_STOPPED };
/** When auto-delete removes a conversation, as `deletes_ms`: only one stopped, not kept, and in a project it covers. */
function deletesAt(key: string, state: string, project: string, stopped: number | undefined): J {
  if (state !== "exited" || kept.has(key) || key === "k-master" || stopped === undefined || AUTO_DELETE_SKIPS.test(project)) return {};
  return { deletes_ms: stopped + AUTO_DELETE_AFTER };
}
/** Bumped by every reset, so timers of an earlier test do nothing. */
let generation = 0;
function later(fn: () => void, ms: number) {
  const started = generation;
  setTimeout(() => started === generation && fn(), ms);
}

/** The scheduler's next run and cron in words, as its status reports them. */
function timing(record: J): J {
  const s = record.schedule;
  const words: Record<string, string> = { "0 9 * * *": "Every day at 09:00", "30 7 * * 1-5": "Weekdays at 07:30", "0 3 * * *": "Every day at 03:00", "0 9 * * 1": "Mondays at 09:00" };
  const next = s.enabled && !record.recovery_needed ? (s.cron ? new Date(now + 3 * 3_600_000).toISOString() : record.last_claimed_at === s.at ? null : s.at) : null;
  return { ...record, next_run: next, description: s.cron ? words[s.cron] ?? null : null };
}

/** A schedule's config as `create` and `update` take it, stored as the scheduler stores it; or why the scheduler refuses it. */
function scheduleFrom(args: J, previous?: J): J | string {
  if ([args.cron, args.at, args.on_demand === true].filter(Boolean).length !== 1) return "Choose exactly one of --cron, --at, and --on-demand";
  if ([args.new === true, args.reuse === true, !!args.session_id].filter(Boolean).length !== 1) return "Choose exactly one of --new, --reuse, and --session-id";
  const provider = args.provider ?? (args.session_id ? undefined : "claude");
  if (!provider) return "Provider is required for an existing conversation";
  if (args.reuse && !["omp", "codex", "claude"].includes(provider)) return "Only omp, Codex, and Claude Code schedules can reuse their agent";
  const { new: _new, on_demand: _demand, reuse, ...rest } = args;
  const schedule: J = { ...rest, provider, session_id: args.session_id ?? null, enabled: previous?.schedule.enabled ?? true };
  if (reuse) schedule.reuse = true;
  const record: J = { ...(previous ?? { recovery_needed: false }), schedule };
  // Another provider, folder, or target forgets the agent a reusing schedule remembered.
  const kept = previous?.conversation && reuse && previous.schedule.reuse && previous.schedule.provider === provider && previous.schedule.cwd === args.cwd;
  if (!kept) delete record.conversation;
  return record;
}

/** GET /empty: a fresh instance of a person who is not the admin, with no projects, chats, history, tasks, or schedules. */
let empty = false;
function emptyWorld() {
  reset();
  empty = true;
  groups.length = 0;
  for (const k of Object.keys(topics)) delete topics[k];
  messages.length = 0;
  tasks = [];
  schedules = [];
  projectFiles.length = 0;
  delete features.admin;
  delete (features as J).personal_hub;
  sharing.installEmpty();
  for (const ws of sockets) ws.close();
}

// Tests start each case from the same fixtures: GET /reset restores them and drops connections.
const initial = structuredClone({ groups, topics, messages, blobs, tasks, schedules, drafts, machines });
function reset() {
  empty = false;
  marks.reset();
  launches.length = 0;
  resetMedia();
  teamChoiceSets.length = 0;
  for (const k of Object.keys(teamChoices)) delete teamChoices[k];
  Object.assign(teamChoices, structuredClone(INITIAL_TEAM_CHOICES));
  groups.splice(0, groups.length, ...structuredClone(initial.groups));
  for (const k of Object.keys(topics)) delete topics[k];
  Object.assign(topics, structuredClone(initial.topics));
  for (const k of Object.keys(machines)) delete machines[k];
  Object.assign(machines, structuredClone(initial.machines));
  messages.splice(0, messages.length, ...structuredClone(initial.messages));
  for (const k of Object.keys(drafts)) delete drafts[k];
  Object.assign(drafts, structuredClone(initial.drafts));
  for (const k of Object.keys(blobs)) delete blobs[k];
  Object.assign(blobs, structuredClone(initial.blobs));
  for (const k of Object.keys(queues)) delete queues[k];
  for (const k of Object.keys(pageStates)) delete pageStates[k];
  tasks = structuredClone(initial.tasks);
  schedules = structuredClone(initial.schedules);
  projectFiles.splice(0, projectFiles.length, ...structuredClone(INITIAL_PROJECT_FILES));
  schedulerRunning = true;
  for (const k of Object.keys(delays)) delete delays[k];
  for (const k of Object.keys(failures)) delete failures[k];
  voices.length = 0;
  sentPhotos.length = 0;
  pushFrames.length = 0;
  for (const k of Object.keys(features)) delete features[k];
  Object.assign(features, INITIAL_FEATURES);
  sharing.install();
  connections.reset();
  drops.clear();
  for (const k of Object.keys(resumed)) delete resumed[k];
  deletedHistory.clear();
  masterInHistory = false;
  kept.clear();
  for (const key of INITIAL_KEPT) kept.add(key);
  for (const k of Object.keys(stoppedMs)) delete stoppedMs[k];
  Object.assign(stoppedMs, INITIAL_STOPPED);
  tidy();
  colors = {};
  for (const k of Object.keys(screenExtra)) delete screenExtra[k];
  generation += 1;
  epoch = "mock-" + Date.now().toString(36);
  log.length = 0;
  seq = 0;
  for (const ws of sockets) ws.close();
}

/** The fixture chats' providers; others take turns. */
const providers: Record<string, string> = { master: "claude", t1: "claude", t2: "codex", t3: "omp", t4: "claude", t5: "opencode", t6: "omp", t9: "claude", t10: "claude" };

/** Exited conversations in the demo world. */
const demoEnded: J[] = [
  { id: "history-seed", provider: "claude", project: "atlas-api", title: "Seed staging data", state: "exited", updated_ms: now - 5 * 3_600_000, conversation_key: "k-seed" },
  { id: "history-a11y", provider: "codex", project: "atlas-web", title: "Accessibility pass", state: "exited", updated_ms: now - 26 * 3_600_000, conversation_key: "k-a11y" },
];

/** A history entry's or overview agent's `shared` and `machine`, for a received chat. */
const sharedEntry = (t: J): J => {
  const { shared, machine } = sharing.topicFields(t);
  return shared ? { shared, machine } : {};
};

/** History as the server lists it: live first, running leading, then by activity; one entry per conversation. */
const historyEntries = (): J[] => {
  const live = Object.values(topics)
    .filter((t) => !t.master || masterInHistory)
    .map((t, i) => ({ id: `history-live-${t.id}`, provider: providers[t.id] ?? ["claude", "codex", "omp"][i % 3], project: groups.find((g) => g.id === t.group)?.name ?? "", title: t.title, state: t.state === "exited" ? "exited" : t.state, updated_ms: stoppedMs[t.id] ?? now - i * 7 * minute, conversation_key: resumed[t.id] ?? `k-${t.id}`, topic: t.id, ...sharedEntry(t) }))
    .sort((a, b) => Number(b.state === "running") - Number(a.state === "running"));
  const ended = empty ? [] : process.env.MOCK_DEMO ? demoEnded : [
    // An agent still starting: no activity yet.
    { id: "history-starting", provider: "claude", project: "muxscope", title: "Claude", state: "starting", updated_ms: 0, conversation_key: "k-starting" },
    { id: "history-coach", provider: "claude", project: "peak-coach", title: "Personal coach", state: "exited", updated_ms: now - 26 * 3_600_000, conversation_key: "k-coach" },
    // Auto-delete removes it within the day.
    { id: "history-triage", provider: "codex", project: "muxscope", title: "Flaky test triage", state: "exited", updated_ms: now - 61.5 * 3_600_000, conversation_key: "k-triage" },
    // Auto-delete skips its project.
    { id: "history-old", provider: "codex", project: "acme-art.shop", title: "Old pricing experiment", state: "exited", updated_ms: now - 5 * 86_400_000, conversation_key: "k-old" },
    // A project only history knows: none of its conversations has a chat.
    { id: "history-recipes", provider: "claude", project: "recipes", title: "Scale the bread recipe", state: "exited", updated_ms: now - 7 * 86_400_000, conversation_key: "k-recipes" },
  ];
  return [...live, ...ended.filter((e) => !live.some((l) => l.conversation_key === e.conversation_key))]
    .filter((e) => !deletedHistory.has(e.conversation_key))
    .map((e) => ({ ...e, kept: kept.has(e.conversation_key), ...deletesAt(e.conversation_key, e.state, e.project, e.topic ? stoppedMs[e.topic] : e.updated_ms), ...machineOf(e.topic) }));
};

/** What `agent_info` reads from each fixture agent's own records, as of `at`. */
function agentInfo(topic: string, at: number): J {
  const provider = providers[topic] ?? "claude";
  const nothing = { provider, supported: true, as_of_ms: null, model: null, context: null, session: null, limits: [], plan: null, credits: null };
  switch (topic) {
    case "master":
    case "t1":
      // Claude: the model and effort from its settings, plan limits from its status line.
      return {
        provider,
        supported: true,
        as_of_ms: at - 2 * minute,
        model: { id: "claude-opus-5-5", name: "Opus 5.5", provider: null, effort: "xhigh", detail: "thinking summarized" },
        context: { used: 713_695, window: 1_000_000 },
        session: { input: 12_000, output: 340_000, cache_read: 51_000_000, cache_write: 900_000, reasoning: 120_000, cost_usd: null, responses: 3848 },
        limits: [
          { name: "5-hour", scope: null, used_percent: 5, window_minutes: 300, resets_at_ms: at + (2 * 60 + 14) * minute + 30_000, as_of_ms: at - 5 * minute },
          { name: "Weekly", scope: "Opus", used_percent: 61, window_minutes: 10_080, resets_at_ms: at + (3 * 24 + 4) * 60 * minute + 30_000, as_of_ms: at - 5 * minute },
        ],
        plan: "max 20x",
        credits: null,
      };
    case "t2":
      // Codex: its own rate-limit records, plan, and credits.
      return {
        provider,
        supported: true,
        as_of_ms: at - 1 * minute,
        model: { id: "gpt-5.5-codex", name: "GPT-5.5 Codex", provider: null, effort: "high", detail: "summaries auto" },
        context: { used: 182_340, window: 272_000 },
        session: { input: 2_140_000, output: 84_200, cache_read: 9_800_000, cache_write: 0, reasoning: 41_000, cost_usd: null, responses: 212 },
        limits: [
          { name: "5-hour", scope: null, used_percent: 37, window_minutes: 300, resets_at_ms: at + (1 * 60 + 5) * minute + 30_000, as_of_ms: at - 1 * minute },
          { name: "Weekly", scope: null, used_percent: 88, window_minutes: 10_080, resets_at_ms: at + 2 * 24 * 60 * minute + 30_000, as_of_ms: at - 1 * minute },
        ],
        plan: "pro",
        credits: { balance: "12.40", unlimited: false },
      };
    case "t3":
      // OMP: the model it routes to and the session's cost; no window recorded.
      return {
        provider,
        supported: true,
        as_of_ms: at - 12 * minute,
        model: { id: "claude-sonnet-5", name: "Sonnet 5", provider: "anthropic", effort: "medium", detail: null },
        context: { used: 48_210, window: null },
        session: { input: 310_500, output: 22_800, cache_read: 1_200_000, cache_write: 64_000, reasoning: null, cost_usd: 1.23, responses: 57 },
        limits: [],
        plan: null,
        credits: null,
      };
  }
  return providers[topic] === "opencode" ? { provider, supported: false } : nothing;
}

/** A command as `agent_commands` lists it. */
const cmd = (name: string, description: string, source = "builtin", hint: string | null = null): J => ({ name, description, hint, source });

/** Messaging's own commands that work from the app, which replace the provider's of the same name. */
const muxscopeCommands = [
  cmd("mute", "Stop this chat notifying you, but for its alerts", "muxscope"),
  cmd("unmute", "Let this chat notify you again", "muxscope"),
  cmd("keep", "Never auto-delete this conversation", "muxscope"),
  cmd("unkeep", "Let auto-delete remove this conversation once stopped", "muxscope"),
  cmd("photo", "Send an image file from the agent's machine to this chat", "muxscope", "<path>"),
  cmd("queue", "Queue a prompt for after the agent's turn", "muxscope", "<prompt>"),
  cmd("transcribe", "Read the agent's latest reply aloud", "muxscope"),
];

/** What `agents commands` answers for each fixture chat: the provider's commands that run from a chat message, then Muxscope's, by name. */
function agentCommands(topic: string): J {
  const provider = providers[topic] ?? "claude";
  const lists: Record<string, { live: boolean; commands: J[] }> = {
    // Claude: its Mod lists built-ins, skills, plugin commands, and MCP prompts itself.
    claude: {
      live: true,
      commands: [
        cmd("add-dir", "Add a new working directory", "builtin", "<path>"),
        cmd("compact", "Clear conversation history but keep a summary in context", "builtin", "<optional custom summarization instructions>"),
        cmd("context", "Visualize current context usage as a colored grid"),
        cmd("init", "Initialize a new CLAUDE.md file with codebase documentation"),
        cmd("pr-comments", "Get comments from a GitHub pull request", "builtin", "<pr number>"),
        cmd("release-notes", "View release notes"),
        cmd("rename", "Rename the current conversation", "builtin", "<name>"),
        cmd("review", "Review a pull request", "builtin", "<pr number>"),
        cmd("security-review", "Complete a security review of the pending changes on the current branch"),
        cmd("todos", "List current todo items"),
        cmd("systematic-debugging", "Use when encountering any bug, test failure, or unexpected behavior, before proposing fixes", "skill"),
        cmd("writing-plans", "Use when you have a spec or requirements for a multi-step task, before touching code", "skill"),
        cmd("marketing-skills:copywriting", "Write, rewrite, or improve marketing copy for any page", "plugin", "<page or brief>"),
        cmd("mcp__github__summarize_pr", "Summarize a pull request's changes and discussion", "mcp", "<repo> <number>"),
      ],
    },
    // Codex: Muxscope's table of its commands, pasted into its pane.
    codex: {
      live: false,
      commands: [
        cmd("compact", "Summarize the conversation to prevent hitting the context limit"),
        cmd("diff", "Show git diff (including untracked files)"),
        cmd("init", "Create an AGENTS.md file with instructions for Codex"),
        cmd("mention", "Mention a file", "builtin", "<path>"),
        cmd("review", "Review my current changes and find issues", "builtin", "<instructions>"),
      ],
    },
    // OMP: its extension lists commands, skills, and prompt templates.
    omp: {
      live: true,
      commands: [
        cmd("compact", "Summarize the session so far", "builtin", "<focus>"),
        cmd("plan", "Plan before editing, then ask to proceed", "extension", "<goal>"),
        cmd("fix-tests", "Run the tests and fix what fails", "prompt"),
        cmd("skill:writing-plans", "Use when you have a spec or requirements for a multi-step task", "skill"),
      ],
    },
    opencode: {
      live: false,
      commands: [
        cmd("init", "Create or update AGENTS.md"),
        cmd("compact", "Compact the session"),
        cmd("changelog", "Write a changelog entry for the last commits", "project"),
      ],
    },
  };
  const list = lists[provider] ?? { live: false, commands: [] };
  return { live: list.live, commands: [...list.commands, ...muxscopeCommands].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0)) };
}

/** What the server says an agent is doing, by state. */
const details: Record<string, string> = { question: "Which breakpoint should the HUD use?", approval: "Run git push origin main", running: "Editing src/ui/Overview.tsx" };

/** A live agent's newest prompts and replies, as one plain paragraph each. */
function peekOf(e: J): J[] {
  const said = messages
    .filter((m) => m.topic === e.topic && m.kind === "text" && (m.from === "owner" || m.from === "agent"))
    .slice(-3)
    // Never the agent's thinking.
    .map((m) => ({ ...m, text: m.responses ? (m.responses.filter((_: string, i: number) => !m.thinking?.includes(i)).at(-1) ?? "") : m.text }))
    .filter((m) => m.text)
    .map((m) => ({ owner: m.from === "owner", response: false, text: String(m.text).replace(/[*`#]/g, "").replace(/\s+/g, " ").trim().slice(0, 400), ts_ms: m.ts }));
  if (e.state === "running") said.push({ owner: false, response: true, text: "Wiring the ranking into the overview next.", ts_ms: Date.now() });
  return said.slice(-3);
}

/** The overview as the server derives it from the same agents, schedules, and tasks. */
function overview(): J {
  const entries = historyEntries();
  const agent = (e: J) => ({ id: e.id, title: e.title, provider: e.provider, project: e.project, state: e.state, detail: details[e.state] ?? "", updated_ms: e.updated_ms, topic: e.topic, conversation_key: e.conversation_key, ...machineOf(e.topic), ...(e.shared ? { shared: e.shared, machine: e.machine } : {}) });
  const peek = peekOf;
  const live = entries.filter((e) => e.state !== "exited");
  const pick = (states: string[]) => live.filter((e) => states.includes(e.state)).map((e) => ({ ...agent(e), peek: peek(e) }));
  const count = (name: string, states: string[]) => live.filter((e) => e.project === name && states.includes(e.state)).length;
  const today = day(0);
  const items = tasks
    .filter((t) => t.status !== "done" && t.status !== "canceled" && !(t.snoozed_until && Date.parse(t.snoozed_until) > Date.now()))
    .map((t) => {
      const time = t.deadline ?? t.scheduled;
      const date = time?.date ?? (time?.instant ? new Date(time.instant).toLocaleDateString("en-CA", { timeZone: tasksZone }) : undefined);
      return { t, time, date };
    })
    .filter(({ date }) => date && date <= today)
    .map(({ t, time, date }) => ({ id: t.id, title: t.title, project: t.project_ids?.[0], due_ms: time.instant ? Date.parse(time.instant) : Date.parse(`${date}T23:59:00Z`), all_day: !!time.date, deadline: !!t.deadline, overdue: !!t.deadline && date! < today }))
    .sort((a, b) => Number(b.overdue) - Number(a.overdue) || a.due_ms - b.due_ms);
  const schedule = (r: J) => ({ id: r.schedule.id, provider: r.schedule.provider ?? "codex", project: r.schedule.tmux_session, prompt: r.schedule.prompt, reminder: false, ...(r.schedule.source ? { file: true } : {}) });
  return {
    as_of_ms: Date.now(),
    attention: pick(["question", "approval"]).sort((a, b) => a.updated_ms - b.updated_ms),
    running: pick(["running", "starting"]),
    ready: pick(["idle", "unknown"]),
    ended: entries.filter((e) => e.id === "history-coach" || e.id === "history-seed" || e.topic === "t10").map((e) => ({ ...agent(e), updated_ms: now - 3 * 3_600_000 })),
    projects: [...new Set(live.map((e) => e.project))].map((name) => ({ name, attention: count(name, ["question", "approval"]), running: count(name, ["running", "starting"]), ready: count(name, ["idle", "unknown"]) })),
    schedules: {
      available: true,
      worker_running: schedulerRunning,
      paused: schedules.filter((r) => !r.schedule.enabled).length,
      next: schedules.filter((r) => timing(r).next_run).map((r) => ({ ...schedule(r), next_ms: Date.parse(timing(r).next_run) })),
      problems: schedules
        .filter((r) => r.recovery_needed || ["failed", "uncertain"].includes(r.last_outcome?.status))
        .map((r) => ({ ...schedule(r), problem: r.recovery_needed ? "recovery" : r.last_outcome.status, at_ms: r.last_outcome?.at_ms })),
    },
    tasks: { available: true, timezone: tasksZone, pending: 0, items },
    project_files: fileOverview(),
  };
}

// MARK: The canvas

/** The Master's project: its frame is the top of the board's tree. */
const MASTER_PROJECT = "hub";
/** A live agent without an app chat yet: a process before its provider names a conversation. */
const chatless: J[] = [{ key: "proc-b1-48211-7731", title: "aider", provider: "aider", project: "dot", state: "running", detail: "", updated_ms: now - 4 * minute, conversation_key: "", terminal: true }];
/** Which window launched which, by key. */
const parents: Record<string, string> = { "k-t1": "k-master", "k-t4": "k-master", "k-t7": "k-master", "k-t6": "k-t1", "proc-b1-48211-7731": "k-t1", "k-t3": "k-t8", "k-t8": "note:daily-health-check:muxscope" };
/** Notes are 80 columns by 6 rows. */
const NOTE_H = 6;

/** A note for each schedule that started a window on the board, in that window's project; its windows' parent is its key. */
function scheduleNotes(windows: J[]): J[] {
  const keys = new Set<string>(windows.map((w) => w.parent).filter((key) => typeof key === "string" && key.startsWith("note:")));
  return [...keys].map((key) => {
    const [, id, project] = key.split(":");
    const record = schedules.find((r) => r.schedule.id === id);
    return { key, kind: "schedule", id, title: id, detail: record ? String(record.schedule.prompt).split("\n")[0] : "This schedule was removed.", project, state: "note", note: true, rows: NOTE_H };
  });
}
/** What ended conversations without a chat last said, as their windows show it. */
const endedPeeks: Record<string, J[]> = {
  "k-coach": [
    { owner: true, response: false, text: "Plan this week's sessions.", ts_ms: now - 27 * 3_600_000 },
    { owner: false, response: false, text: "Three sessions: Monday, Wednesday, and Friday. The plan is pinned to the coach's chat.", ts_ms: now - 26 * 3_600_000 },
  ],
  "k-old": [{ owner: false, response: false, text: "The cheaper bundle sold 12% more; the experiment is over.", ts_ms: now - 5 * 86_400_000 }],
};
/** Agents running outside tmux: no screen, so their windows show what they last said. */
const outsideTmux = new Set(["t5"]);
/** Windows are 80 columns wide and 24 rows tall unless the reading client draws them otherwise; a frame keeps 2 columns each side of its windows, 3 rows above for its header, and 1 below. */
const WIN_W = 80;
const WIN_H = 24;
const PAD = { left: 2, right: 2, top: 3, bottom: 1 };
/** Windows in a frame are 4 columns and 3 rows apart, up to three windows wide to a row. */
const GAP_X = 4;
const GAP_Y = 3;
const ROW_WINDOWS = 3;
/** A frame's children are 16 columns apart, 10 rows below it. */
const FRAME_GAP_X = 16;
const FRAME_GAP_Y = 10;
/** The order projects take colors in: the first that no other live project has, or else the least used. */
const COLOR_ORDER = [0, 6, 3, 9, 1, 7, 4, 10, 2, 8, 5, 11];
/** Each project's color, kept once given, as the worker keeps them. */
let colors: Record<string, number> = {};
/** The owner's drags, as offsets from the layout: a project's, which all its windows share, and each window's own. */
let projectOffsets: Record<string, { x: number; y: number }> = {};
let windowOffsets: Record<string, { x: number; y: number }> = {};
/** When each window and project was last dragged: those dragged last move last to clear the others. */
let dragged: Record<string, number> = {};
let drags = 0;
/** Frames keep 4 columns and 2 rows apart. */
const FRAME_CLEAR_X = 4;
const FRAME_CLEAR_Y = 2;

/** The rows the reading client draws windows at: 8 to 400 each, at most 500; the rest are 24. */
function heightsOf(sizes: unknown): Map<string, number> {
  const heights = new Map<string, number>();
  if (!Array.isArray(sizes)) return heights;
  for (const size of sizes.slice(0, 500)) if (typeof size?.key === "string" && Number.isInteger(size.h)) heights.set(size.key, Math.min(400, Math.max(8, size.h)));
  return heights;
}

/**
 * Ended conversations on the board: every one that started a live window, and
 * those that started them, so each chain is whole; with `all`, every one in
 * history too.
 */
function endedWindows(live: J[], all: boolean): J[] {
  const entries = historyEntries().filter((e) => e.state === "exited");
  const shown = new Set(live.map((w) => w.key));
  const wanted = new Set<string>();
  let up = live.map((w) => w.parent).filter(Boolean);
  while (up.length) {
    const next: string[] = [];
    for (const key of up) {
      if (shown.has(key) || wanted.has(key) || !entries.some((e) => e.conversation_key === key)) continue;
      wanted.add(key);
      if (parents[key]) next.push(parents[key]);
    }
    up = next;
  }
  if (all) for (const e of entries) wanted.add(e.conversation_key);
  return entries
    .filter((e) => wanted.has(e.conversation_key))
    .map((e) => ({
      key: e.conversation_key,
      title: e.title,
      provider: e.provider,
      project: e.project,
      state: "exited",
      detail: "",
      updated_ms: e.updated_ms,
      ...(e.topic && { topic: e.topic }),
      conversation_key: e.conversation_key,
      terminal: false,
      exited: true,
      ...(endedPeeks[e.conversation_key] && { peek: endedPeeks[e.conversation_key] }),
      ...(parents[e.conversation_key] && { parent: parents[e.conversation_key] }),
    }));
}

function canvasWindows(exited = false): J[] {
  const entries = historyEntries();
  const live = Object.values(topics).filter((t) => t.state !== "exited" && !t.offBoard);
  const windows = live.map((t) => {
    const entry = entries.find((e) => e.topic === t.id);
    const key = t.master ? "k-master" : (entry?.conversation_key ?? `k-${t.id}`);
    const peek = peekOf({ topic: t.id, state: t.state });
    const window: J = {
      key,
      title: t.master ? "Master" : t.title,
      provider: providers[t.id] ?? entry?.provider ?? "claude",
      project: t.master ? MASTER_PROJECT : (groups.find((g) => g.id === t.group)?.name ?? ""),
      state: t.state,
      detail: details[t.state] ?? "",
      updated_ms: entry?.updated_ms ?? now,
      topic: t.id,
      conversation_key: key,
      // A machine agent has no host pane: its screen shows while its machine runs.
      terminal: machines[t.id] ? machines[t.id].state === "running" : !outsideTmux.has(t.id),
      ...machineOf(t.id),
      peek: peek.length
        ? peek
        : [
            { owner: true, response: false, text: "Export the product photos at 2x for the shop.", ts_ms: now - 490 * minute },
            { owner: false, response: false, text: "Exported five photos at 1800 px and a products.csv with their SKUs.", ts_ms: now - 470 * minute },
          ],
    };
    if (parents[key]) window.parent = parents[key];
    return window;
  });
  const shown = [...windows, ...chatless.map((w) => ({ ...w, parent: parents[w.key] }))];
  return [...shown, ...endedWindows(shown, exited)];
}

function frameOf(project: string, windows: J[]): J {
  const urgency = (s: string) => (s === "question" || s === "approval" ? 0 : s === "running" || s === "starting" ? 1 : s === "idle" ? 2 : 3);
  const best = Math.min(3, ...windows.filter((w) => !w.note).map((w) => urgency(w.state)));
  const left = Math.min(...windows.map((w) => w.x));
  const top = Math.min(...windows.map((w) => w.y));
  const right = Math.max(...windows.map((w) => w.x + w.w));
  const bottom = Math.max(...windows.map((w) => w.y + w.h));
  return { project, state: ["attention", "running", "ready", "unknown"][best], x: left - PAD.left, y: top - PAD.top, w: right - left + PAD.left + PAD.right, h: bottom - top + PAD.top + PAD.bottom };
}

const byName = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
/** Windows by title, the Master first. */
const windowOrder = (a: J, b: J) => Number(b.key === "k-master") - Number(a.key === "k-master") || byName(a.title, b.title);

/** Where windows sit, relative to the top left of what holds them, and how much room they take, in cells. */
type Block = { w: number; h: number; at: Record<string, { x: number; y: number }> };

/** A window over the windows its agent launched in its project, centered over them, and theirs under them in turn. */
function branch(window: J, children: Map<string, J[]>, heights: Map<string, number>): Block {
  const tall = window.rows ?? heights.get(window.key) ?? WIN_H;
  const kids = (children.get(window.key) ?? []).map((child) => branch(child, children, heights));
  if (!kids.length) return { w: WIN_W, h: tall, at: { [window.key]: { x: 0, y: 0 } } };
  const width = kids.reduce((n, k) => n + k.w, 0) + GAP_X * (kids.length - 1);
  const at: Block["at"] = { [window.key]: { x: (width - WIN_W) / 2, y: 0 } };
  let x = 0;
  for (const kid of kids) {
    for (const [key, p] of Object.entries(kid.at)) at[key] = { x: x + p.x, y: tall + GAP_Y + p.y };
    x += kid.w + GAP_X;
  }
  return { w: width, h: tall + GAP_Y + Math.max(...kids.map((k) => k.h)), at };
}

/** A project's windows: its agents' branches side by side, by title with the Master first, up to three windows wide to a row. */
function frameBlock(members: J[], heights: Map<string, number>): Block {
  const keys = new Set(members.map((w) => w.key));
  const children = new Map<string, J[]>();
  const roots: J[] = [];
  for (const w of [...members].sort(windowOrder)) {
    if (w.parent && w.parent !== w.key && keys.has(w.parent)) children.set(w.parent, [...(children.get(w.parent) ?? []), w]);
    else roots.push(w);
  }
  const at: Block["at"] = {};
  let [x, y, row, used, width] = [0, 0, 0, 0, 0];
  for (const root of roots) {
    const b = branch(root, children, heights);
    const wide = (b.w + GAP_X) / (WIN_W + GAP_X);
    if (used && used + wide > ROW_WINDOWS) {
      [x, y, row, used] = [0, y + row + GAP_Y, 0, 0];
    }
    for (const [key, p] of Object.entries(b.at)) at[key] = { x: x + p.x, y: y + p.y };
    x += b.w + GAP_X;
    used += wide;
    row = Math.max(row, b.h);
    width = Math.max(width, x - GAP_X);
  }
  return { w: width, h: y + row, at };
}

/**
 * The board as a tree: the Master's project on top, every other project in
 * one row under it by name, 16 columns apart and 10 rows down, the row
 * centered under it. Where windows are before the owner's drags.
 */
function layout(windows: J[], heights: Map<string, number>): Record<string, { x: number; y: number }> {
  const projects = [...new Set(windows.map((w) => w.project))];
  const blocks = new Map(projects.map((p) => [p, frameBlock(windows.filter((w) => w.project === p), heights)]));
  const size = (p: string) => ({ w: blocks.get(p)!.w + PAD.left + PAD.right, h: blocks.get(p)!.h + PAD.top + PAD.bottom });
  const top = blocks.has(MASTER_PROJECT) ? size(MASTER_PROJECT) : { w: 0, h: -FRAME_GAP_Y };
  const row = projects.filter((p) => p !== MASTER_PROJECT).sort(byName);
  const rowWidth = row.reduce((n, p) => n + size(p).w, 0) + FRAME_GAP_X * Math.max(0, row.length - 1);
  const middle = Math.max(top.w, rowWidth) / 2;
  const frames: Record<string, { x: number; y: number }> = {};
  if (blocks.has(MASTER_PROJECT)) frames[MASTER_PROJECT] = { x: middle - top.w / 2, y: 0 };
  let x = middle - rowWidth / 2;
  for (const p of row) {
    frames[p] = { x, y: top.h + FRAME_GAP_Y };
    x += size(p).w + FRAME_GAP_X;
  }
  const placed: Record<string, { x: number; y: number }> = {};
  for (const [p, block] of blocks) for (const [key, at] of Object.entries(block.at)) placed[key] = { x: frames[p].x + PAD.left + at.x, y: frames[p].y + PAD.top + at.y };
  return placed;
}

type Box = { x: number; y: number; w: number; h: number };

/** The least move that keeps `box` this far clear of `other`, or none when it already is. */
function clearOf(box: Box, other: Box, gapX: number, gapY: number): { x: number; y: number } | undefined {
  if (box.x >= other.x + other.w + gapX || other.x >= box.x + box.w + gapX || box.y >= other.y + other.h + gapY || other.y >= box.y + box.h + gapY) return undefined;
  const options = [
    { x: other.x + other.w + gapX - box.x, y: 0 },
    { x: other.x - gapX - box.w - box.x, y: 0 },
    { x: 0, y: other.y + other.h + gapY - box.y },
    { x: 0, y: other.y - gapY - box.h - box.y },
  ];
  return options.reduce((a, b) => (Math.abs(b.x) + Math.abs(b.y) < Math.abs(a.x) + Math.abs(a.y) ? b : a));
}

/** Each box in turn moves the least it can to clear those before it; how far each moved. */
function settle(boxes: Box[], gapX: number, gapY: number): { x: number; y: number }[] {
  const placed: Box[] = [];
  return boxes.map((box) => {
    let at = { ...box };
    for (let tries = 0; tries < 100; tries++) {
      const away = placed.map((other) => clearOf(at, other, gapX, gapY)).find(Boolean);
      if (!away) break;
      at = { ...at, x: at.x + away.x, y: at.y + away.y };
    }
    // Still among others: below them all.
    if (placed.some((other) => clearOf(at, other, gapX, gapY))) at = { ...at, y: Math.max(...placed.map((other) => other.y + other.h)) + gapY };
    placed.push(at);
    return { x: at.x - box.x, y: at.y - box.y };
  });
}

/** Never dragged first, in place; then by when they were last dragged. */
const byDrag = (a: string, b: string) => (dragged[a] ?? 0) - (dragged[b] ?? 0);

/**
 * Every window where it shows: its place in the layout at the client's
 * heights, moved by the owner's drags, and moved the least it can so no two
 * windows of a project and no two frames ever overlap.
 */
function board(windows: J[], heights: Map<string, number>): J[] {
  const base = layout(windows, heights);
  const shown = windows.map((w) => ({ ...w, ...placedAt(w, base), h: w.rows ?? heights.get(w.key) ?? WIN_H }));
  const projects = [...new Set(shown.map((w) => w.project))].sort((a, b) => Number(b === MASTER_PROJECT) - Number(a === MASTER_PROJECT) || byName(a, b));
  for (const project of projects) {
    const members = shown.filter((w) => w.project === project).sort((a, b) => byDrag(a.key, b.key));
    settle(members, GAP_X, GAP_Y).forEach((d, i) => {
      members[i].x += d.x;
      members[i].y += d.y;
    });
  }
  const order = [...projects].sort((a, b) => byDrag(`project:${a}`, `project:${b}`));
  settle(
    order.map((p) => frameOf(p, shown.filter((w) => w.project === p))),
    FRAME_CLEAR_X,
    FRAME_CLEAR_Y,
  ).forEach((d, i) => {
    for (const w of shown) if (w.project === order[i]) Object.assign(w, { x: w.x + d.x, y: w.y + d.y });
  });
  return shown;
}

/** Gives each new project the first color in the order that no other live project has, or else the least used. */
function colorProjects(projects: string[]) {
  for (const p of projects) {
    if (colors[p] !== undefined) continue;
    const used = projects.filter((o) => o !== p && colors[o] !== undefined).map((o) => colors[o]);
    const count = (c: number) => used.filter((u) => u === c).length;
    colors[p] = COLOR_ORDER.find((c) => !count(c)) ?? COLOR_ORDER.reduce((a, b) => (count(b) < count(a) ? b : a));
  }
}

/** Where a window is: its place in the layout, moved by its project's and its own drags. */
function placedAt(w: J, base: Record<string, { x: number; y: number }>) {
  const project = projectOffsets[w.project] ?? { x: 0, y: 0 };
  const own = windowOffsets[w.key] ?? { x: 0, y: 0 };
  return { x: base[w.key].x + project.x + own.x, y: base[w.key].y + project.y + own.y, w: WIN_W };
}

/**
 * As the worker, on the board the client saw with these sizes: a move of every
 * window of a project by the same amount is the project's; others are each
 * window's own.
 */
function move(moves: { key: string; x: number; y: number }[], args: J) {
  const onBoard = canvasWindows(args?.exited === true);
  const windows = [...onBoard, ...scheduleNotes(onBoard)];
  const shown = new Map(board(windows, heightsOf(args?.sizes)).map((w) => [w.key, w]));
  const live = moves.filter((m) => shown.has(m.key));
  const projects = new Set(live.map((m) => shown.get(m.key)!.project));
  for (const project of projects) {
    const members = windows.filter((w) => w.project === project);
    const mine = live.filter((m) => shown.get(m.key)!.project === project);
    const deltas = mine.map((m) => ({ x: m.x - shown.get(m.key)!.x, y: m.y - shown.get(m.key)!.y }));
    if (mine.length === members.length && new Set(mine.map((m) => m.key)).size === members.length && deltas.every((d) => d.x === deltas[0].x && d.y === deltas[0].y)) {
      const was = projectOffsets[project] ?? { x: 0, y: 0 };
      projectOffsets[project] = { x: was.x + deltas[0].x, y: was.y + deltas[0].y };
      dragged[`project:${project}`] = ++drags;
      continue;
    }
    mine.forEach((m, i) => {
      const own = windowOffsets[m.key] ?? { x: 0, y: 0 };
      windowOffsets[m.key] = { x: own.x + deltas[i].x, y: own.y + deltas[i].y };
      dragged[m.key] = ++drags;
    });
  }
}

/** As the worker's tidy: the board is its tree again. */
function tidy() {
  projectOffsets = {};
  windowOffsets = {};
  dragged = {};
}

function canvas(args?: J): J {
  const live = canvasWindows(args?.exited === true);
  const items = board([...live, ...scheduleNotes(live)], heightsOf(args?.sizes));
  const shown = items.filter((w) => !w.note);
  const projects = [...new Set(shown.map((w) => w.project))].sort((a, b) => Number(b === MASTER_PROJECT) - Number(a === MASTER_PROJECT) || byName(a, b));
  colorProjects(projects);
  return {
    as_of_ms: Date.now(),
    windows: shown,
    // A frame holds its notes too.
    frames: projects.map((p) => ({ ...frameOf(p, items.filter((w) => w.project === p)), color: colors[p], ...(p !== MASTER_PROJECT && { parent: MASTER_PROJECT }) })),
    notes: items.filter((w) => w.note).map(({ key, kind, id, title, detail, project, x, y, w, h }) => ({ key, kind, id, title, detail, project, x, y, w, h })),
  };
}

// MARK: Terminal screens

/** A run: text with its style. */
type Run = { t: string; fg?: string; bg?: string; b?: boolean; d?: boolean; i?: boolean; u?: boolean; v?: boolean };
const run = (t: string, style: Omit<Run, "t"> = {}): Run => ({ t, ...style });
/** Lines a test added to a chat's screen, newest last. */
const screenExtra: Record<string, string[]> = {};
const screenSince = Date.now();
const CLAUDE = "#d77757";
const SPINNER = ["·", "✢", "✳", "✶", "✻", "✽"];
const STEPS = [
  ["Read", "web/src/kit/canvas.ts"],
  ["Edit", "web/src/ui/Canvas.tsx"],
  ["Bash", "bun run test"],
  ["Grep", "useChatActions in web/src"],
  ["Read", "docs/app-protocol.md"],
  ["Edit", "web/src/styles/app.css"],
];

function wrap(text: string, width: number): string[] {
  const out: string[] = [];
  for (const paragraph of text.split("\n")) {
    let line = "";
    for (const word of paragraph.split(/\s+/)) {
      if (line && line.length + 1 + word.length > width) {
        out.push(line);
        line = word;
      } else line = line ? `${line} ${word}` : word;
    }
    out.push(line);
  }
  return out;
}

/** The chat's last prompt and reply as plain lines. */
function lastExchange(topic: string): { prompt: string; reply: string } {
  const said = messages.filter((m) => m.topic === topic && m.kind !== "status");
  const prompt = [...said].reverse().find((m) => m.from === "owner");
  const reply = [...said].reverse().find((m) => m.from === "agent" && (m.text || m.responses));
  const plain = (m?: J) => (m ? String(m.responses?.at(-1) ?? m.transcript ?? m.text ?? "").replace(/[*`#>|]/g, "").replace(/\n+/g, " ").trim() : "");
  return { prompt: plain(prompt).slice(0, 140) || "Have a look at the open issues.", reply: plain(reply).slice(0, 220) || "Ready when you are." };
}

function claudeScreen(t: J, cols: number, rows: number, tick: number): Run[][] {
  const { prompt, reply } = lastExchange(t.id);
  const lines: Run[][] = [];
  lines.push([run("> ", { fg: "8", b: true }), run(prompt.slice(0, cols - 4), { fg: "8" })], []);
  wrap(reply, cols - 4).slice(0, 4).forEach((text, i) => lines.push([run(i ? "  " : "⏺ "), run(text)]));
  lines.push([]);
  lines.push([run("⏺ ", { fg: "2" }), run("Bash", { b: true }), run("(bun run test)")], [run("  ⎿  ", { d: true }), run("170 passed", { fg: "2" }), run(", 0 failed", { d: true })], []);
  lines.push([run("⏺ ", { fg: "2" }), run("Update", { b: true }), run("(web/src/ui/Canvas.tsx)")]);
  lines.push([run("  ⎿  Updated web/src/ui/Canvas.tsx with 2 additions and 1 removal", { d: true })]);
  lines.push([run("      41 ", { d: true }), run("-  const zoom = 1;".padEnd(cols - 12), { bg: "#5a1f27" })]);
  lines.push([run("      41 ", { d: true }), run("+  const zoom = fit(bounds, viewport).zoom;".padEnd(cols - 12), { bg: "#1d4a2c" })]);
  lines.push([run("      42 ", { d: true }), run("+  const view = useView(zoom);".padEnd(cols - 12), { bg: "#1d4a2c" })]);
  if (t.state === "running") {
    const steps = Math.floor(tick / 4);
    for (let i = Math.max(0, steps - 3); i < steps; i++) {
      const [name, arg] = STEPS[i % STEPS.length];
      lines.push([], [run("⏺ ", { fg: "2" }), run(name, { b: true }), run(`(${arg})`)]);
    }
  }
  for (const extra of screenExtra[t.id] ?? []) lines.push([], [run("⏺ "), run(extra)]);
  lines.push([]);
  if (t.state === "running" || t.state === "starting") {
    lines.push([run(`${SPINNER[tick % SPINNER.length]} `, { fg: CLAUDE }), run(t.state === "starting" ? "Starting… " : "Pondering… ", { fg: CLAUDE, b: true }), run(`(${tick}s · ↑ ${(1.2 + tick / 10).toFixed(1)}k tokens · esc to interrupt)`, { d: true })], []);
  }
  const inner = cols - 2;
  lines.push([run(`╭${"─".repeat(inner)}╮`, { fg: "8" })]);
  lines.push([run("│ ", { fg: "8" }), run(">", { b: true }), run(" ".repeat(inner - 2)), run("│", { fg: "8" })]);
  lines.push([run(`╰${"─".repeat(inner)}╯`, { fg: "8" })]);
  lines.push([run("  ⏵⏵ accept edits on", { fg: "13" }), run(" (shift+tab to cycle)", { d: true })]);
  return lines;
}

function codexScreen(t: J, cols: number, _rows: number, tick: number): Run[][] {
  const { prompt, reply } = lastExchange(t.id);
  const lines: Run[][] = [];
  lines.push([run("› ", { fg: "6", b: true }), run(prompt.slice(0, cols - 4), { b: true })], []);
  wrap(reply, cols - 4).slice(0, 3).forEach((text, i) => lines.push([run(i ? "  " : "• ", { d: true }), run(text)]));
  lines.push([], [run("• ", { fg: "2" }), run("Ran", { b: true }), run(" git diff --stat")]);
  lines.push([run("  └ ", { d: true }), run("3 files changed, "), run("41 insertions(+)", { fg: "2" }), run(", "), run("12 deletions(-)", { fg: "1" })]);
  for (const extra of screenExtra[t.id] ?? []) lines.push([], [run("• "), run(extra)]);
  lines.push([]);
  if (t.state === "question") {
    lines.push([run("  Question 1 of 1", { fg: "6", b: true })]);
    lines.push([run("  Where should the HUD anchor?", { b: true })]);
    lines.push([run("  › 1. Top right ", { fg: "6", b: true }), run("(recommended)", { fg: "6", i: true })]);
    lines.push([run("    2. Bottom right")], [run("    3. Follow the focused pane")]);
    lines.push([run("  Press enter to confirm or esc to cancel", { d: true })], []);
  } else if (t.state === "running") {
    lines.push([run(`${["◦", "•"][tick % 2]} `), run("Working", { b: true }), run(` (${tick}s • esc to interrupt)`, { d: true })], []);
  }
  lines.push([run("› ", { b: true }), run("Ask Codex to do anything", { d: true })], []);
  lines.push([run("  gpt-5.5-codex high · 68% context left · ~/projects/muxscope", { d: true })]);
  return lines;
}

function ompScreen(t: J, cols: number, _rows: number, tick: number): Run[][] {
  const { prompt, reply } = lastExchange(t.id);
  const lines: Run[][] = [];
  lines.push([run(" omp ", { fg: "5", v: true, b: true }), run(` ${t.title} · Sonnet 5`, { fg: "5" })], []);
  lines.push([run("you ", { fg: "4", b: true }), run(prompt.slice(0, cols - 6))], []);
  wrap(reply, cols - 2).slice(0, 4).forEach((text) => lines.push([run(text)]));
  for (const extra of screenExtra[t.id] ?? []) lines.push([], [run(extra)]);
  lines.push([]);
  if (t.state === "approval") {
    lines.push([run(" ⚠ Approval required ", { fg: "3", b: true })]);
    lines.push([run("   bash: ", { d: true }), run("git push origin main", { fg: "#e8a87c" })], []);
    lines.push([run("   "), run(" Allow once ", { v: true }), run("  Always  ", { d: true }), run("  Deny  ", { fg: "1" })]);
  } else if (t.state === "starting") {
    lines.push([run(`${SPINNER[tick % SPINNER.length]} Restoring the conversation…`, { fg: "5", i: true })]);
  }
  lines.push([], [run("─".repeat(cols), { d: true })], [run("❯ ", { fg: "5", b: true })]);
  lines.push([run(` ${t.state} `, { v: true, fg: t.state === "approval" ? "3" : "8" }), run(" ctx 18% · $1.23 ".padStart(cols - t.state.length - 2), { d: true })]);
  return lines;
}

/** The screen a fixture agent's terminal shows now: running agents tick each second and add a step every few. */
function screenOf(t: J): { cols: number; rows: number; lines: Run[][] } {
  const provider = providers[t.id] ?? "claude";
  const cols = t.master ? 100 : t.id === "t1" ? 132 : 80;
  const rows = t.id === "t1" ? 40 : t.master ? 30 : 24;
  const tick = Math.floor((Date.now() - screenSince) / 1000);
  const draw = provider === "codex" ? codexScreen : provider === "omp" ? ompScreen : claudeScreen;
  const lines = draw(t, cols, rows, tick).slice(-rows);
  while (lines.length < rows) lines.unshift([]);
  return { cols, rows, lines };
}

/** `screens`: each chat's screen, without lines while its hash is unchanged. */
function screens(list: J[]): J {
  return {
    screens: list.slice(0, 24).map(({ topic, hash }) => {
      const t = topics[topic];
      if (!t || t.state === "exited") return { topic, unavailable: "not_live" };
      if (outsideTmux.has(topic)) return { topic, unavailable: "no_terminal" };
      const screen = screenOf(t);
      const now = createHash("sha256").update(JSON.stringify(screen)).digest("hex").slice(0, 16);
      return now === hash ? { topic, hash: now } : { topic, hash: now, ...screen };
    }),
  };
}

const sockets = new Set<any>();

/** A chat as the server sends it: `manager`, `muted`, `kept`, and `reload_pending` always, `managed_by` only while that manager has a chat, `deletes_ms` while auto-delete would remove it. */
function wireTopic(t: J): J {
  const { managed_by, offBoard: _offBoard, peerMachine: _peerMachine, ...rest } = t;
  const key = t.master ? "k-master" : keyOf(t.id);
  const project = groups.find((g) => g.id === t.group)?.name ?? "";
  return {
    ...rest,
    manager: t.manager === true,
    muted: t.muted === true,
    kept: kept.has(key),
    reload_pending: t.reload_pending === true,
    ...deletesAt(key, t.state, project, stoppedMs[t.id]),
    ...(managed_by && topics[managed_by] ? { managed_by } : {}),
    ...machineOf(t.id),
    ...sharing.topicFields(t),
  };
}

/**
 * Stores a message's new content at its next revision and announces it, as the
 * server does: a running turn whose earlier responses stay as a `progress`
 * event with what changed at its end, anything else as an `edit`.
 */
function change(next: J): J {
  const index = messages.findIndex((m) => m.id === next.id && (m.topic ?? null) === (next.topic ?? null));
  const before = index >= 0 ? messages[index] : undefined;
  const after = { ...next, rev: (before?.rev ?? 0) + 1 };
  if (index >= 0) messages[index] = after;
  const old: string[] = before?.responses ?? [];
  const now: string[] = after.responses ?? [];
  let from = 0;
  while (from < old.length && from < now.length && old[from] === now[from]) from++;
  const progress = before?.format === "progress" && after.format === "progress" && now.length > 0 && (from > 0 || old.length === 0);
  if (!progress) {
    emit({ type: "edit", message: after });
    return after;
  }
  const unchanged = JSON.stringify([before.plan, before.footer]) === JSON.stringify([after.plan, after.footer]);
  emit({
    type: "progress",
    ...(after.topic ? { topic: after.topic } : {}),
    id: after.id,
    base: before.rev ?? 0,
    rev: after.rev,
    from,
    responses: now.slice(from),
    same: (after.same ?? []).slice(from),
    ...(after.thinking?.length ? { thinking: after.thinking } : {}),
    ...(unchanged ? { plan_unchanged: true } : { plan: after.plan, footer: after.footer }),
    ...(after.links?.length ? { links: after.links } : {}),
    ...(after.refs?.length ? { refs: after.refs } : {}),
    edited: after.edited ?? Date.now(),
  });
  return after;
}

/**
 * Project files, as `project_files` lists them: shop's and peak-coach's wait for trust, api's and
 * billing's are trusted with an agent (and billing's a schedule) added since, billing's with a declared
 * team, and recipes' does not check.
 */
const BILLING_DOCS = { id: "docs", name: "API docs", state: "awaiting_approval", manager: "lead", provider: "omp", effort: "low", manages: false };
const BILLING_DEPS = { id: "weekly-deps", cron: "0 9 * * 1", timezone: "Europe/Athens", provider: "codex", reuse: true, cwd: "/home/demo/billing/backend" };
const INITIAL_PROJECT_FILES: J[] = [
  {
    folder: "/home/demo/shop", project: "shop", hash: "shop-1", state: "untrusted", trusted: false,
    agents: [
      { id: "lead", name: "Lead", state: "untrusted", provider: "claude", model: "opus", effort: "medium", manages: true },
      { id: "backend", name: "Backend", state: "untrusted", manager: "lead", provider: "codex", manages: false },
    ],
    schedules: [{ id: "nightly-review", cron: "0 3 * * *", timezone: "Europe/Athens", agent: "lead", provider: "claude", reuse: false }],
  },
  {
    folder: "/home/demo/api", project: "api", hash: "api-1", state: "trusted", trusted: true,
    agents: [
      { id: "lead", name: "Lead", state: "running", provider: "claude", manages: true },
      { id: "docs", name: "Docs", state: "awaiting_approval", manager: "lead", provider: "omp", manages: false },
    ],
    schedules: [{ id: "weekly-deps", cron: "0 9 * * 1", provider: "codex", reuse: true, cwd: "/home/demo/api" }],
    pending: [
      { kind: "agent", id: "docs", agent: { id: "docs", name: "Docs", state: "awaiting_approval", manager: "lead", provider: "omp", manages: false } },
      { kind: "schedule", id: "weekly-deps", schedule: { id: "weekly-deps", cron: "0 9 * * 1", provider: "codex", reuse: true, cwd: "/home/demo/api" } },
    ],
  },
  {
    folder: "/home/demo/peak-coach", project: "peak-coach", hash: "coach-1", state: "untrusted", trusted: false,
    agents: [
      { id: "coach", name: "Coach", state: "untrusted", provider: "claude", model: "opus", effort: "medium", manages: true },
      { id: "meals", name: "Meal planner", state: "untrusted", manager: "coach", provider: "codex", manages: false },
    ],
    schedules: [{ id: "morning-plan", cron: "30 7 * * *", timezone: "Europe/Athens", agent: "coach", provider: "claude", reuse: false }],
  },
  {
    folder: "/home/demo/billing", project: "billing", hash: "billing-1", state: "trusted", trusted: true,
    agents: [
      { id: "lead", name: "Billing lead", state: "running", conversation_key: "claude:billing-lead", provider: "claude", model: "opus", effort: "high", manages: true },
      { id: "backend", name: "Invoice API", state: "paused", manager: "lead", provider: "codex", manages: false },
      { id: "tests", name: "Ledger tests", state: "failed", reason: "crash_loop", manager: "lead", provider: "claude", model: "sonnet", manages: false },
      BILLING_DOCS,
    ],
    schedules: [{ id: "nightly-review", cron: "0 3 * * *", timezone: "Europe/Athens", agent: "lead", provider: "claude", reuse: false }, BILLING_DEPS],
    pending: [{ kind: "agent", id: "docs", agent: BILLING_DOCS }, { kind: "schedule", id: "weekly-deps", schedule: BILLING_DEPS }],
  },
  // An untrusted folder whose file does not check: nobody trusts it until it does.
  { folder: "/home/demo/garden", project: "garden", hash: "garden-1", state: "untrusted", trusted: false, error: "schedules.water: cron needs five fields", agents: [], schedules: [] },
  { folder: "/home/demo/recipes", project: "recipes", hash: "recipes-1", state: "invalid", trusted: true, error: "agents.cook: unknown key `nmae`", agents: [], schedules: [] },
];
const projectFiles: J[] = structuredClone(INITIAL_PROJECT_FILES);

/** The overview's project files: those waiting for trust, invalid, missing, or with items awaiting approval. */
const fileOverview = () => projectFiles.filter((f) => f.state !== "trusted" || f.pending?.length).map(({ folder, project, state, error, pending }) => ({ folder, project, state, error, pending: pending ?? [] }));

/** A declared agent's chat changes with its file's state: paused, failed, or started again. */
function declaredTopic(folder: string, id: string): J | undefined {
  return Object.values(topics).find((t) => t.declared?.folder === folder && t.declared.id === id);
}

function emit(frame: J) {
  seq += 1;
  const text = JSON.stringify({ ...(frame.type === "topic" ? { ...frame, topic: wireTopic(frame.topic) } : frame), seq });
  log.push({ seq, frame: text });
  if (log.length > 500) log.shift();
  for (const ws of sockets) if (ws.data.authed) out(ws, text);
}

const INITIAL_FEATURES = { personal_hub: true, narration: true, narration_rewrite: true, voice_max_seconds: 900, web_push_key: WEB_PUSH_KEY, transcription: true, providers: 1 };
/** What the server offers; `/features` changes it for the next snapshot or welcome. */
const features: J = { ...INITIAL_FEATURES };
/** Marked sends and replies to mark (mock/marks.ts). */
const marks = createMarks({ add, emit, out, later, blobs, messages, features, failures, svg, keep: keepMedia, tone });
/** People, shares, container projects, jobs, and the Claude login (mock/sharing.ts). */
const sharing = createSharing({ add, emit, out, later, blob, svg, groups, topics, messages, features, sockets, machines });
/** Made-up providers for Settings → Connections and New project (mock/providers.ts). */
const connections = createProviders({ emit, out });
sharing.install();

/** The full state, without transcript history the client already holds by content key. */
function snapshot(known: Set<string> = new Set()): J {
  return {
    type: "snapshot",
    epoch,
    seq,
    groups,
    topics: Object.values(topics).map(wireTopic),
    messages: messages.filter((m) => !(m.history && m.same?.length && m.same.every((key: string) => known.has(key)))),
    root_read: "0",
    queues: Object.entries(queues).map(([topic, q]) => ({ topic, ...q })),
    device: "mock-web",
    features,
  };
}

function setState(topic: string, state: string) {
  if (state === "exited") stoppedMs[topic] ??= Date.now();
  else delete stoppedMs[topic];
  // Tool calls are in flight only while the agent runs.
  const { tools, ...rest } = topics[topic];
  topics[topic] = state === "running" && tools?.length ? { ...rest, state, tools } : { ...rest, state };
  emit({ type: "topic", topic: topics[topic] });
}

/** The running agent's tool calls in flight, oldest first, or with none open its newest, done; a topic event follows each change. */
function setTools(topic: string, tools: J[]) {
  if (topics[topic]?.state !== "running") return;
  const { tools: _, ...rest } = topics[topic];
  topics[topic] = tools.length ? { ...rest, tools } : rest;
  emit({ type: "topic", topic: topics[topic] });
}

function reply(topic: string | null, text: string, delay = 600, extra: J = {}) {
  later(() => emit({ type: "message", message: add({ topic, from: "agent", ts: Date.now(), text, ...extra }) }), delay);
}

/** Each chat's latest turn; an interrupted turn says nothing more. */
const turns: Record<string, number> = {};

/** Runs a turn: running, a growing progress message with separate responses, then a final reply. */
function turn(topic: string, prompt: string) {
  const run = (turns[topic] = (turns[topic] ?? 0) + 1);
  const current = (fn: () => void) => () => turns[topic] === run && fn();
  setState(topic, "running");
  const progress = add({ topic, from: "agent", ts: Date.now(), text: "", format: "progress", plan: plan([["Look at it", "active"], ["Answer", "pending"]]) });
  const steps = [
    { text: " Looking at that now.", plan: plan([["Look at it", "active"], ["Answer", "pending"]]) },
    { text: " Looking at that now. Found what I need.\n\n⏺ Read(src/ui.rs)", plan: plan([["Look at it", "done"], ["Answer", "active"]]) },
  ];
  let last = progress;
  steps.forEach((s, i) =>
    later(
      current(() => {
        // A step that keeps the responses before it reaches clients as a `progress` event.
        last = change(derive({ ...progress, text: s.text, plan: s.plan, edited: Date.now() }));
        // The read starts with the first step and finishes with the second, then stays, done, until the turn ends.
        setTools(topic, [{ name: "Read", detail: "src/ui.rs", ...(i === 0 ? {} : { done: true }) }]);
      }),
      700 + i * 900,
    ),
  );
  later(
    current(() => {
      change({ ...last, plan: plan([["Look at it", "done"], ["Answer", "done"]]), edited: Date.now() });
      emit({ type: "message", message: add({ topic, from: "agent", ts: Date.now(), text: `Here is my answer to **${prompt.split("\n")[0].slice(0, 60) || "your note"}**.\n\nIt is short, with a list:\n\n- first point\n- second point` }) });
      setState(topic, "idle");
      drainQueue(topic);
    }),
    700 + steps.length * 900 + 600,
  );
}

function drainQueue(topic: string) {
  const q = queues[topic];
  if (!q) return;
  if (q.sending) q.sending = undefined;
  const item = q.items.shift();
  if (item) {
    q.sending = item.id;
    later(() => {
      emit({ type: "message", message: add({ topic, from: "owner", ts: Date.now(), text: item.text, format: "plain" }) });
      turn(topic, item.text);
    }, 1200);
  }
  if (!q.items.length && !q.sending) delete queues[topic];
  emit({ type: "queue", topic, items: q.items, sending: q.sending ?? null, paused: q.paused });
}

/** What became of an accepted owner prompt, as the worker reports it: each change an `edit` with the whole message. */
function receipt(owner: J, value: "waiting" | "read" | "dropped" | undefined) {
  owner.outcome = "accepted";
  if (value) owner.receipt = value;
  else delete owner.receipt;
  emit({ type: "edit", message: owner });
}

/** Mutes or unmutes a chat's agent; every device gets its topic event. */
function mute(topic: string, muted: boolean) {
  topics[topic].muted = muted;
  emit({ type: "topic", topic: topics[topic] });
}

/** Keeps a conversation from auto-delete, or no longer; its chat's devices get its topic event. */
function keep(key: string, value: boolean) {
  if (value) kept.add(key);
  else kept.delete(key);
  const topic = Object.keys(topics).find((id) => !topics[id].master && keyOf(id) === key);
  if (topic) emit({ type: "topic", topic: topics[topic] });
}

function command(ws: any, topic: string | null, text: string) {
  if (text === "/status") return reply(topic, `Working on the web client.\nState: ${topic ? topics[topic].state : "idle"}\nLast activity: 2 minutes ago`, 400, { format: "plain" });
  if (text === "/read") return reply(topic, "Terminal snapshot\n$ bun test\n bun test v1.4.2\n\n src/kit/kit.test.ts:\n ✓ chat state (16)\n ✓ parsing (11)\n\n 33 pass\n 0 fail\n❯ ", 500, { format: "plain" });
  if (text === "/stop" && topic) {
    setState(topic, "exited");
    return reply(topic, "Stopped the agent. Its conversation is saved and resumes with your next prompt.", 400, { format: "plain" });
  }
  if ((text === "/mute" || text === "/unmute") && topic) {
    mute(topic, text === "/mute");
    return reply(topic, text === "/mute" ? "Muted. This chat no longer notifies you, but for its alerts." : "Unmuted. This chat notifies you again.", 300, { format: "plain" });
  }
  if ((text === "/keep" || text === "/unkeep") && topic) {
    keep(keyOf(topic), text === "/keep");
    return reply(topic, text === "/keep" ? "Kept. Auto-delete never removes this conversation." : "No longer kept. Auto-delete removes this conversation once it has been stopped long enough.", 300, { format: "plain" });
  }
  if (text === "/delete" && topic) {
    return reply(topic, "Delete this agent and its chat, including all messages?", 400, {
      format: "plain",
      buttons: [[{ text: "Yes, delete", data: `x:${topic}:yes` }, { text: "No", data: `x:${topic}:no` }]],
    });
  }
  return undefined;
}

/** The server's references block for the mentions the text still names. */
function withReferences(text: string, mentions: J[]): string {
  const lines = mentions.flatMap((m) => {
    const name = m.kind === "agent" ? topics[m.id]?.title : tasks.find((t) => t.id === m.id)?.title;
    if (!name || !text.includes(`@${name}`)) return [];
    if (m.kind === "task") {
      const projects: string[] = tasks.find((t) => t.id === m.id)?.project_ids ?? [];
      return [`- @${name}: personal hub task ${m.id}${projects.length ? ` in project ${projects.join(", ")}` : ""}`];
    }
    const entry = historyEntries().find((e) => e.topic === m.id);
    const project = groups.find((g) => g.id === topics[m.id].group)?.name;
    return [`- @${name}: Muxscope agent${project ? ` in project ${project}` : ""}${entry ? ` (${entry.provider}), conversation_key ${entry.conversation_key}` : ""}`];
  });
  return lines.length ? `${text}\n\nMuxscope references:\n${lines.join("\n")}` : text;
}

// MARK: Teams, as the worker keeps them: on each chat, `manager` and `managed_by`.

/** Why the worker refuses this team change, nothing changed; none when it goes ahead. */
function teamRefusal(manager: J | undefined, members: J[]): string | undefined {
  if (manager?.master) return "The Master never manages a team";
  // The manager's own managers, at any depth: none of them may join its team.
  const above = new Set<string>();
  for (let at = manager?.managed_by; at && topics[at] && !above.has(at); at = topics[at].managed_by) above.add(at);
  for (const member of members) {
    if (member.master) return "The Master is never in a team";
    if (manager && member.id === manager.id) return "An agent cannot manage itself";
    if (above.has(member.id)) return "An agent cannot join the team of a manager in its own team, at any depth";
  }
  return undefined;
}

/** The chats these topic IDs name, or none when one names no chat. */
function chatsOf(ids: unknown): J[] | undefined {
  if (!Array.isArray(ids)) return undefined;
  const found = ids.map((id) => topics[id]);
  return found.every(Boolean) ? found : undefined;
}

/** Makes `manager` one and moves `members` into its team; each chat that changed is sent again. */
function join(manager: J, members: J[]): J[] {
  if (!manager.manager) {
    manager.manager = true;
    emit({ type: "topic", topic: manager });
  }
  const joined = members.filter((m) => m.managed_by !== manager.id);
  for (const member of joined) {
    member.managed_by = manager.id;
    emit({ type: "topic", topic: member });
  }
  return joined;
}

/** What the worker tells a manager whose team changed, unless a notice is set to fail. */
function notice(manager: J, text: string): J {
  if (failures.notice) return { notified: false, notice_error: failures.notice.message };
  emit({ type: "message", message: add({ topic: manager.id, from: "owner", ts: Date.now(), text, format: "plain", outcome: "accepted" }) });
  return { notified: true };
}

const conversationKey = (t: J) => resumed[t.id] ?? `k-${t.id}`;

/** A press on a question menu, as the router takes it: only the current page's buttons count. */
function pressQuestion(ws: any, message: J, data: string) {
  const toast = (text: string) => out(ws, JSON.stringify({ type: "toast", text }));
  const d = drafts[message.topic];
  if (!d || !d.menus.includes(message.id)) return toast("That choice is no longer available");
  const move = (page: number) => {
    d.page = page;
    d.gen += 1;
    d.awaiting = undefined;
    toast("Question updated.");
    showMenu(d);
  };
  const advance = () => (d.items.length === 1 ? finishQuestion(d, false, toast) : move(d.page + 1));
  if (data === token(d, "cancel")) return finishQuestion(d, true, toast);
  if (d.page > 0 && data === token(d, "back")) return move(d.page - 1);
  const stale = () => {
    toast("Question view changed. Use the latest question buttons.");
    showMenu(d);
  };
  if (d.page === d.items.length) return data === token(d, "submit") ? finishQuestion(d, false, toast) : stale();
  const item = d.items[d.page];
  const s = d.selections[d.page];
  const picked = item.options.findIndex((_, i) => data === token(d, "pick", i));
  if (picked >= 0) {
    d.awaiting = undefined;
    if (item.multi) {
      s.options[picked] = !s.options[picked];
      return toast(`Option ${picked + 1} ${s.options[picked] ? "selected" : "removed"}`);
    }
    s.options.fill(false);
    s.options[picked] = true;
    s.custom = undefined;
    return advance();
  }
  if (item.multi && data === token(d, "done")) return advance();
  const typed = item.custom !== false && data === token(d, "custom") ? "custom" : d.notes && data === token(d, "note") ? "note" : undefined;
  if (!typed) return stale();
  const prompt = add({
    topic: d.topic,
    from: "agent",
    ts: Date.now(),
    format: "plain",
    reply_prompt: true,
    text: typed === "custom" ? "Reply to this message with your custom answer (up to 16 KiB)." : "Reply to this message with a note (up to 16 KiB). The note accompanies your answer; it does not select an option.",
  });
  d.awaiting = { kind: typed, prompt: prompt.id, menu: message.id };
  toast("Reply to the new question prompt.");
  emit({ type: "message", message: prompt });
}

/** A typed custom answer or note: a custom answer to a single choice moves on, a note shows the page again. */
function typedAnswer(d: Draft, text: string) {
  const s = d.selections[d.page];
  const item = d.items[d.page];
  const kind = d.awaiting!.kind;
  d.awaiting = undefined;
  later(() => {
    if (drafts[d.topic] !== d) return;
    if (kind === "custom") {
      s.custom = text;
      if (!item.multi) {
        s.options.fill(false);
        if (d.items.length === 1) return finishQuestion(d, false);
        d.page += 1;
      }
    } else s.note = text;
    d.gen += 1;
    showMenu(d);
  }, 500);
}

/**
 * Answers or cancels the question: every menu it showed loses its buttons and
 * stays a resolved card, and a receipt says what the agent took.
 */
function finishQuestion(d: Draft, cancelled: boolean, toast?: (text: string) => void) {
  delete drafts[d.topic];
  for (const id of d.menus) {
    const menu = messages.find((m) => m.id === id);
    if (!menu?.buttons?.length) continue;
    delete menu.buttons;
    menu.question = { ...menu.question, resolved: true };
    emit({ type: "buttons_cleared", topic: d.topic, id });
  }
  toast?.(cancelled ? "Question cancelled." : "Answer submitted.");
  const answered = {
    cancelled,
    items: d.items.map((item, i) => {
      const s = d.selections[i];
      const choices = cancelled ? [] : item.options.filter((_, j) => s.options[j]).map((o) => o.label);
      return {
        ...(item.header ? { header: item.header } : {}),
        question: item.question,
        ...(choices.length ? { choices } : {}),
        ...(!cancelled && s.custom !== undefined ? { custom: s.custom } : {}),
        ...(!cancelled && s.note !== undefined ? { note: s.note } : {}),
      };
    }),
  };
  const text = cancelled ? "Question cancelled." : "Question answered.\n" + answersText(d);
  emit({ type: "message", message: add({ topic: d.topic, from: "agent", ts: Date.now(), format: "plain", text, answered }) });
  setState(d.topic, "running");
  later(() => {
    emit({ type: "message", message: add({ topic: d.topic, from: "agent", ts: Date.now(), text: cancelled ? "Understood, I'll leave it as it is." : d.then }) });
    setState(d.topic, "idle");
  }, 1500);
}

function handle(ws: any, frame: J) {
  if (handlePush(frame, (text) => out(ws, text))) return;
  if (sharing.handle(ws, frame)) return;
  if (connections.handle(ws, frame)) return;
  switch (frame.type) {
    case "ping":
      return out(ws, JSON.stringify({ type: "pong" }));
    case "get_message": {
      // The message as it is now, for a client a `progress` event did not apply to.
      const message = messages.find((m) => m.id === frame.id && (m.topic ?? null) === (frame.topic ?? null));
      return out(ws, JSON.stringify({ type: "message_copy", ...(frame.topic ? { topic: frame.topic } : {}), id: frame.id, ...(message ? { message } : {}) }));
    }
    case "send": {
      const topic = frame.topic ?? null;
      if (topic && !topics[topic]) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: "Unknown topic" }));
      if (frame.page !== undefined && !pageNameOf(frame.page)) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: "That page is no longer available" }));
      // `/fail?request=send` refuses sends, as the server does an attachment it cannot take.
      if (failures.send) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: failures.send.message, ...(failures.send.reason && { reason: failures.send.reason }) }));
      // The worker refuses a prompt for a machine that takes no input, before anything reaches it.
      // A conversation that exited in a stopped machine resumes, which starts the machine, as the worker does.
      const resumesMachine = !!topic && topics[topic]?.state === "exited" && machines[topic]?.state === "stopped";
      const refused = sharing.refusal(topic, "shared") ?? (resumesMachine ? undefined : machineRefusal(topic ?? undefined));
      if (refused) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, ...refused }));
      if (marks.send(ws, frame)) return;
      const atts = frame.attachments ?? [];
      const kind = atts.length === 0 ? "text" : atts.length > 1 ? "album" : atts[0].kind === "photo" ? "image" : atts[0].kind;
      const owner = add({
        topic,
        from: "owner",
        ts: Date.now(),
        kind,
        text: withReferences(frame.text ?? "", frame.mentions ?? []),
        format: "plain",
        client_id: frame.client_id,
        reply_to: frame.reply_to,
        blobs: atts.map((a: J) => blob(a.mime, a.data, { file_name: a.file_name, duration: a.duration })),
        // The chat shows the page's title; the agent gets a line naming the page first.
        ...(frame.page ? { page: pageTitleOf(frame.page) } : {}),
      });
      for (const a of atts) {
        if (a.kind !== "photo") continue;
        const bytes = Buffer.from(a.data, "base64");
        sentPhotos.push({ topic, mime: a.mime, size: bytes.length, type: imageType(bytes), file_name: a.file_name, text: frame.text ?? "" });
      }
      out(ws, JSON.stringify({ type: "sent", client_id: frame.client_id, id: owner.id }));
      emit({ type: "message", message: owner });
      later(() => emit({ type: "delivered", id: owner.id }), 300);
      if (kind === "voice") {
        const audio: string = atts[0].data;
        voices.push({ mime: atts[0].mime, size: Math.floor((audio.length * 3) / 4), head: Buffer.from(audio.slice(0, 8), "base64").toString("hex").slice(0, 8), hash: sha(audio), duration: atts[0].duration });
        // `/fail?request=voice` fails its transcription: Muxscope rejects it, as the server does, and nothing reaches the agent.
        if (failures.voice) {
          refuse(topic, owner, `Transcription failed: ${failures.voice.message}.`, 900);
          return;
        }
        later(() => {
          Object.assign(owner, derive({ ...owner, transcript: "This is what the voice note said, transcribed." }));
          emit({ type: "edit", message: owner });
        }, 900);
      }
      // `/fail?request=prompt` refuses a text prompt as the worker does, with `message` as why.
      if (failures.prompt && kind === "text" && !frame.text?.startsWith("/")) return refuse(topic, owner, failures.prompt.message, 400);
      if (typeof frame.text === "string" && frame.text.startsWith("/")) return command(ws, topic, frame.text.trim());
      const draft = topic ? drafts[topic] : undefined;
      if (draft?.awaiting && kind === "text" && frame.text?.trim() && (frame.reply_to === draft.awaiting.prompt || frame.reply_to === draft.awaiting.menu)) {
        later(() => emit({ type: "outcome", topic, id: owner.id, outcome: "accepted" }), 400);
        return typedAnswer(draft, frame.text);
      }
      // A prompt to an agent whose provider reports reading it: accepted waiting, then read; a voice note once transcribed.
      if (topic && (kind === "text" || kind === "voice") && ["claude", "codex", "omp"].includes(providers[topic] ?? "claude")) {
        const after = kind === "voice" ? 1000 : 400;
        later(() => receipt(owner, "waiting"), after);
        later(() => owner.receipt === "waiting" && receipt(owner, "read"), after + 900);
      }
      // A prompt to a conversation that is not running resumes it first, as messaging does: starting, then the turn.
      if (topic && topics[topic].state === "exited") {
        if (resumesMachine) {
          const name = machines[topic].name;
          for (const other of Object.keys(machines).filter((t) => machines[t].name === name)) {
            machines[other] = { name, state: "running" };
            emit({ type: "topic", topic: topics[other] });
          }
        }
        later(() => setState(topic, "starting"), 1200);
        later(() => turn(topic, frame.text ?? ""), 2400);
        return;
      }
      if (topic) turn(topic, frame.text ?? "");
      else reply(null, "The root chat takes Muxscope commands.", 500, { format: "plain" });
      return;
    }
    case "press": {
      const message = messages.find((m) => m.id === frame.message);
      if (!message?.buttons?.flat().some((b: J) => b.data === frame.data)) {
        return out(ws, JSON.stringify({ type: "toast", text: "That choice is no longer available" }));
      }
      if (frame.data.startsWith("x:")) {
        message.buttons = [];
        emit({ type: "buttons_cleared", topic: message.topic, id: message.id });
        if (frame.data.endsWith(":yes")) {
          later(() => {
            delete topics[message.topic];
            emit({ type: "topic_deleted", topic: message.topic });
          }, 800);
        } else reply(message.topic, "Kept the agent.", 300, { format: "plain" });
        return;
      }
      if (frame.data.startsWith("q:")) return pressQuestion(ws, message, frame.data);
      return out(ws, JSON.stringify({ type: "toast", text: "Reply with your answer" }));
    }
    case "read": {
      if (frame.topic && topics[frame.topic]) {
        topics[frame.topic].read = frame.upto;
      }
      emit({ type: "read", topic: frame.topic ?? null, upto: frame.upto });
      return;
    }
    case "fetch": {
      const b = blobs[frame.blob];
      if (!b) return out(ws, JSON.stringify({ type: "error", code: "request", request: "fetch", message: "The attachment is no longer available" }));
      return setTimeout(() => out(ws, JSON.stringify({ type: "blob", blob: frame.blob, ...b })), 250);
    }
    case "media":
      return out(ws, JSON.stringify(mediaResult(frame)));
    case "presence":
      return;
    case "tasks":
      return setTimeout(() => out(ws, JSON.stringify({ type: "tasks", available: true, tasks: tasks.filter((t) => t.status !== "done" && t.status !== "canceled"), timezone: tasksZone, as_of: new Date().toISOString(), pending: 1 })), 300);
    case "task": {
      const { id: taskId, expected_hash, patch } = frame.args ?? {};
      let task = tasks.find((t) => t.id === taskId);
      if (taskId && task && expected_hash !== task.hash) {
        return out(ws, JSON.stringify({ type: "task_result", request: frame.request, action: "mutate", ok: false, uncertain: false, message: "conflict: expected_hash does not match" }));
      }
      if (!task) {
        task = { id: "task-" + newId(), status: "open", priority: "normal" };
        tasks.push(task);
      }
      Object.assign(task, patch);
      for (const k of Object.keys(patch)) if (patch[k] === null) delete task[k];
      task.hash = "h" + newId();
      return setTimeout(() => out(ws, JSON.stringify({ type: "task_result", request: frame.request, action: "mutate", ok: true, value: { id: task!.id, hash: task!.hash } })), 300);
    }
    case "schedule": {
      const args = frame.args ?? {};
      const ok = (value: J = {}) => setTimeout(() => out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: frame.action, ok: true, value })), 300);
      const find = () => schedules.find((s) => s.schedule.id === args.id);
      switch (frame.action) {
        case "list":
          return ok({ running: schedulerRunning, schedules: schedules.map(timing) });
        case "preview": {
          if (!args.cron && !args.at) return out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: "preview", ok: false, uncertain: false, message: "Nothing to preview: give cron or at" }));
          if (args.cron && args.cron.trim().split(/\s+/).length !== 5) {
            return out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: "preview", ok: false, uncertain: false, message: "Use five numeric fields: minute hour day month weekday" }));
          }
          return ok({ next_run: new Date(now + 3_600_000).toISOString(), description: args.cron === "0 9 * * *" ? "Every day at 09:00" : null });
        }
        case "history":
          return ok({
            history: [
              // A reusing schedule's runs: one a webhook ran, and one that found its agent deleted and started another.
              ...(find()?.schedule.reuse
                ? [
                    { id: args.id, occurrence: "minute:7", status: "submitted", started_ms: now - 50 * 3_600_000, finished_ms: now - 50 * 3_600_000 + 3000, receipt: { action: "new", tmux_session: find()!.schedule.tmux_session, replaced: { session_id: "sess-old", reason: "deleted" } } },
                    { id: args.id, occurrence: "webhook:deploy:run-7", status: "submitted", started_ms: now - 40 * 3_600_000, finished_ms: now - 40 * 3_600_000 + 2000, receipt: { action: "prompted", tmux_session: find()!.schedule.tmux_session } },
                  ]
                : []),
              { id: args.id, occurrence: "minute:1", status: "succeeded", started_ms: now - 30 * 3_600_000, finished_ms: now - 30 * 3_600_000 + 4000, receipt: { tmux_session: schedules.find((r) => r.schedule.id === args.id)?.schedule.tmux_session ?? "muxscope" }, topic: "t4" },
              { id: args.id, occurrence: "manual-1", status: "failed", started_ms: now - 6 * 3_600_000, finished_ms: now - 6 * 3_600_000 + 2000, error: "The project session is gone" },
            ],
          });
        case "create":
        case "update": {
          const refuse = (message: string) => out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: frame.action, ok: false, uncertain: false, message }));
          const previous = find();
          if (frame.action === "create" && previous) return refuse("Schedule ID already exists");
          if (frame.action === "update" && !previous) return refuse("Schedule ID not found");
          if (previous?.schedule.source) return refuse("read_only: its project's muxscope.toml declares it; edit the file");
          if (String(args.id ?? "").startsWith("file-")) return refuse("Schedule IDs starting with file- are the project files'");
          const record = scheduleFrom(args, previous);
          if (typeof record === "string") return refuse(record);
          schedules = previous ? schedules.map((r) => (r === previous ? record : r)) : [...schedules, record];
          return ok();
        }
        case "enable":
          find()!.schedule.enabled = true;
          if (args.acknowledge_uncertain) find()!.recovery_needed = false;
          return ok();
        case "disable":
          find()!.schedule.enabled = false;
          return ok();
        case "run": {
          // A reusing schedule's first run starts its agent, which it remembers; here Product photos' conversation stands in for it.
          const record = find();
          if (record?.schedule.reuse && !record.conversation) {
            later(() => (record.conversation = { provider: record.schedule.provider, session_id: `sess-${record.schedule.id}`, conversation_key: keyOf("t5"), since_ms: Date.now() }), 1000);
          }
          return setTimeout(() => ok({ status: "submitted" }), 1500);
        }
        case "delete":
          if (find()?.schedule.source) return out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: frame.action, ok: false, uncertain: false, message: "read_only: its project's muxscope.toml declares it; edit the file" }));
          schedules = schedules.filter((s) => s.schedule.id !== args.id);
          return ok();
        case "start":
          schedulerRunning = true;
          return ok();
      }
      return;
    }
    case "queue": {
      const topic = frame.topic;
      const q = (queues[topic] ??= { items: [], paused: false });
      let added: string | null = null;
      switch (frame.action) {
        case "add":
          added = newId();
          q.items.push({ id: added, text: withReferences(frame.text, frame.mentions ?? []) });
          break;
        case "edit":
          q.items = q.items.map((i) => (i.id === frame.id ? { ...i, text: frame.text } : i));
          break;
        case "remove":
          q.items = q.items.filter((i) => i.id !== frame.id);
          break;
        case "move": {
          const item = q.items.find((i) => i.id === frame.id)!;
          q.items = q.items.filter((i) => i.id !== frame.id);
          q.items.splice(frame.index, 0, item);
          break;
        }
        case "resume":
          q.paused = false;
          break;
        case "clear":
          q.items = [];
          break;
      }
      out(ws, JSON.stringify({ type: "queue_result", request: frame.request, ok: true, id: added }));
      emit({ type: "queue", topic, items: q.items, sending: q.sending ?? null, paused: q.paused });
      if (!q.items.length && !q.sending && !q.paused) delete queues[topic];
      if (topics[topic]?.state !== "running" && !q.sending) later(() => drainQueue(topic), 2500);
      return;
    }
    case "page": {
      const args = frame.args ?? {};
      const result = (fields: J) => later(() => out(ws, JSON.stringify({ type: "page_result", request: frame.request, ...fields })), 150);
      switch (frame.action) {
        case "pin": {
          const topic = topics[args.topic];
          const name = pageNameOf(args.blob);
          if (!topic || !name) return result({ ok: false, message: !topic ? "Only agent chats keep pins" : "That page is no longer available" });
          const pins: J[] = topic.pins ?? [];
          if (!pins.some((p) => p.page === name)) {
            if (pins.length >= 10) return result({ ok: false, message: "A chat keeps at most ten pinned pages" });
            topic.pins = [...pins, { page: name, title: pageTitleOf(args.blob), blob: pageBlobId(name) }];
          }
          emit({ type: "topic", topic });
          return result({ ok: true });
        }
        case "unpin": {
          const topic = topics[args.topic];
          if (!topic) return result({ ok: false, message: "Only agent chats keep pins" });
          const pins = (topic.pins ?? []).filter((p: J) => p.page !== args.page);
          if (pins.length) topic.pins = pins;
          else delete topic.pins;
          emit({ type: "topic", topic });
          return result({ ok: true });
        }
        case "open": {
          // A page by name, as `?page=` links name it: its current blob, title, and the chat it was sent in.
          const blobId = typeof args.page === "string" ? pageBlobId(args.page) : undefined;
          if (!blobId) return result({ ok: false, message: "No page has that name" });
          const carrier = messages.findLast((m) => m.topic && topics[m.topic] && m.blobs?.some((b: J) => pageNameOf(b.id) === args.page));
          return result({ ok: true, data: { blob: blobId, title: pageTitleOf(blobId), topic: carrier?.topic ?? null } });
        }
        case "load": {
          const name = pageNameOf(args.blob);
          if (!name) return result({ ok: false, message: "That page is no longer available" });
          return result({ ok: true, data: pageStates[name] ?? null });
        }
        case "save": {
          const name = pageNameOf(args.blob);
          if (!name) return result({ ok: false, message: "That page is no longer available" });
          if (Buffer.byteLength(JSON.stringify(args.data ?? null)) > 256 * 1024) return result({ ok: false, message: "A page's state is at most 256 KiB" });
          pageStates[name] = args.data ?? null;
          return result({ ok: true });
        }
      }
      return result({ ok: false, message: "Unknown page action" });
    }
    case "timer": {
      // The owner cancels a running timer; an edit then shows it cancelled and nothing sounds.
      const message = messages.find((m) => m.timer?.id === frame.id);
      if (frame.action !== "cancel" || !message) return out(ws, JSON.stringify({ type: "timer_result", request: frame.request, ok: false, message: "No such timer" }));
      if (message.timer.state !== "running") return out(ws, JSON.stringify({ type: "timer_result", request: frame.request, ok: false, message: message.timer.state === "done" ? "That timer already rang" : "That timer was cancelled" }));
      message.timer = { ...message.timer, state: "cancelled" };
      message.edited = Date.now();
      out(ws, JSON.stringify({ type: "timer_result", request: frame.request, ok: true }));
      emit({ type: "edit", message });
      return;
    }
    case "narrate": {
      // Pieces as the server streams them: a short one first, longer ones while it plays. Each
      // carries the server's estimate of the whole reading's seconds, rough at first and exact with
      // the last (the pieces last 6 seconds).
      const gap = delays.narration ?? 800;
      const pieces = [
        { at: 400, seconds: 1.5, freq: 180, length: 9 },
        { at: 400 + gap, seconds: 2, freq: 200, length: 7.5 },
        { at: 400 + 2 * gap, seconds: 2.5, freq: 220, length: 6 },
      ];
      const failure = failures.narrate;
      const sent = pieces.slice(0, failure ? failure.after : pieces.length);
      sent.forEach(({ at, seconds, freq, length }, index) =>
        later(() => out(ws, JSON.stringify({ type: "narration_part", request: frame.request, index, mime: "audio/wav", data: tone(seconds, freq), length })), at),
      );
      const result = failure ? { ok: false, message: failure.message } : { ok: true, parts: pieces.length };
      return later(() => out(ws, JSON.stringify({ type: "narration_result", request: frame.request, ...result })), (sent.at(-1)?.at ?? 300) + 100);
    }
    case "agents": {
      const ok = (value: J) => setTimeout(() => out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: true, value })), 400);
      const fail = (message: string) => setTimeout(() => out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: false, uncertain: false, message })), 400);
      // A received chat takes only what its share's role allows.
      const shareRefused = sharing.agentsRefusal(frame);
      if (shareRefused) return void setTimeout(() => out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: false, uncertain: false, ...shareRefused })), 400);
      switch (frame.action) {
        case "delete_plan": {
          const entry = historyEntries().find((e) => e.id === frame.args?.id);
          if (!entry) return fail("Unknown history handle; call list_history first");
          if (entry.state !== "exited") return fail("This agent is still running; stop it, or delete it from its chat");
          // A chat in the app has a Telegram topic too, as on a server with both.
          const places = entry.topic ? [{ platform: "telegram", name: entry.title }, { platform: "app", name: entry.title }] : [];
          return ok({ plan: JSON.stringify({ key: entry.conversation_key, topic: entry.topic ?? null }), title: entry.title, topics: places });
        }
        case "delete": {
          let plan: J = {};
          try {
            plan = JSON.parse(frame.args?.plan);
          } catch {
            return fail("Invalid deletion plan");
          }
          const entry = historyEntries().find((e) => e.conversation_key === plan.key);
          if (!entry) return fail("This conversation is no longer in the history");
          if (entry.state !== "exited") return fail("This agent is still running; stop it, or delete it from its chat");
          if ((entry.topic ?? null) !== plan.topic) return fail("This conversation or its chats changed; review the deletion again");
          deletedHistory.add(entry.conversation_key);
          // A conversation deleted by hand loses its keep.
          kept.delete(entry.conversation_key);
          if (entry.topic) {
            delete topics[entry.topic];
            emit({ type: "topic_deleted", topic: entry.topic });
          }
          return ok({});
        }
        case "projects":
          // Most recently used first, as the chooser ranks them: never alphabetical.
          return ok({ sessions: empty ? [] : process.env.MOCK_DEMO ? groups.map((g) => ({ name: g.name, cwd: `/home/me/projects/${g.name}` })) : PROJECTS });
        case "options":
          return ok(LAUNCH_OPTIONS);
        case "history":
          return ok({ entries: historyEntries() });
        case "rename": {
          const topic = topics[frame.args?.topic];
          if (!topic) return out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: false, message: "That chat has no conversation to name" }));
          if (topic.declared) return fail("named_in_file: its project's muxscope.toml names it; rename it there");
          const name = String(frame.args?.name ?? "").trim();
          topic.original ??= topic.title;
          topic.title = name || topic.original;
          emit({ type: "topic", topic });
          return ok({ conversation_key: `conv-${topic.id}`, name });
        }
        case "stop": {
          // The guarded shutdown: the agent exits and its chat says so; nothing is added to it.
          const topic = topics[frame.args?.topic];
          if (!topic) return fail("That chat has no agent to stop");
          if (topic.state === "exited") return fail("No live agent has this conversation. Nothing was stopped.");
          if (topic.state === "question" || topic.state === "approval") return fail("The agent is waiting for a question or an approval in its terminal; resolve it there first. Nothing was stopped.");
          return later(() => {
            if (!topics[topic.id]) return;
            // The owner's stop of a declared agent pauses it: its file's state says so too.
            if (topic.declared) {
              topics[topic.id].declared = { ...topic.declared, paused: true };
              const agent = projectFiles.find((f) => f.folder === topic.declared.folder)?.agents.find((a: J) => a.id === topic.declared.id);
              if (agent) agent.state = "paused";
              emit({ type: "project_files", files: projectFiles });
            }
            setState(topic.id, "exited");
            ok({});
          }, 300);
        }
        case "interrupt": {
          // Escape in the agent's terminal: the turn ends and the agent waits for the next prompt, then the chat says so; nothing is added to it, its newest message is marked.
          const topic = topics[frame.args?.topic];
          if (!topic) return fail("That chat has no agent to interrupt");
          if (topic.state === "question") return fail("A question is waiting; answer or cancel it first. Nothing was interrupted.");
          if (topic.state === "approval") return fail("An approval is waiting in the agent's terminal; resolve it there first. Nothing was interrupted.");
          if (topic.state !== "running") return fail("The agent isn't working on a turn. Nothing was interrupted.");
          turns[topic.id] = (turns[topic.id] ?? 0) + 1;
          // As the plugin: the chat's newest message keeps where the turn was cut short.
          const newest = messages.filter((m) => m.topic === topic.id).at(-1);
          if (newest && !newest.interrupted) {
            newest.interrupted = true;
            emit({ type: "edit", message: newest });
          }
          ok({});
          return later(() => {
            if (topics[topic.id]?.state !== "running") return;
            setState(topic.id, "idle");
            // Its queue goes on as after any turn.
            drainQueue(topic.id);
          }, 500);
        }
        case "avatar": {
          // As the server: an emoji, a JPEG, PNG, or WebP in strict base64, or nothing to remove it.
          const args = frame.args ?? {};
          const topic = topics[args.topic];
          if (!topic) return fail("Only agent chats have a picture");
          if (typeof args.emoji === "string" && args.image === undefined) {
            const emoji = args.emoji.trim();
            if (!emoji || Buffer.byteLength(emoji) > 32 || /[\s\p{Cc}]/u.test(emoji)) return fail("A chat picture's emoji must be 1 to 32 bytes without spaces");
            topic.avatar = { emoji };
          } else if (typeof args.image === "string" && args.emoji === undefined) {
            const bytes = Buffer.from(args.image, "base64");
            if (bytes.toString("base64") !== args.image) return fail("Invalid picture encoding");
            if (bytes.length > 512 * 1024) return fail("A chat picture must be at most 512 KiB");
            const mime = imageType(bytes);
            if (!mime) return fail("A chat picture must be a JPEG, PNG, or WebP image");
            if (mime !== args.mime) return fail("The picture's type does not match its contents");
            const id = "avatar-" + createHash("sha256").update(bytes).digest("hex");
            blobs[id] = { mime, data: args.image };
            topic.avatar = { image: id };
          } else if (args.emoji === undefined && args.image === undefined) {
            delete topic.avatar;
          } else return fail("A chat picture is an emoji or an image");
          emit({ type: "topic", topic });
          return ok({});
        }
        case "info": {
          // As the server: a chat with no conversation behind it is refused before anything runs.
          const topic = frame.args?.topic;
          if (typeof topic !== "string" || !topics[topic]) {
            return out(ws, JSON.stringify({ type: "error", code: "request", request: "agents", id: frame.request ?? null, message: "That chat has no conversation" }));
          }
          return ok({ id: null, conversation_key: resumed[topic] ?? `k-${topic}`, ...agentInfo(topic, Date.now()) });
        }
        case "keep": {
          // As the server: by a chat, or a history entry without one by its conversation key.
          const topic = frame.args?.topic;
          const byKey = frame.args?.conversation_key;
          if (typeof frame.args?.kept !== "boolean") return fail("Missing kept");
          if (typeof topic === "string") {
            if (!topics[topic]) return fail("Unknown chat");
            if (topics[topic].master) return fail("The Master is never auto-deleted");
            keep(keyOf(topic), frame.args.kept);
            return ok({ conversation_key: keyOf(topic), kept: frame.args.kept });
          }
          if (typeof byKey !== "string" || !historyEntries().some((e) => e.conversation_key === byKey)) return fail("Unknown conversation");
          keep(byKey, frame.args.kept);
          return ok({ conversation_key: byKey, kept: frame.args.kept });
        }
        case "project_files":
          return ok({ files: projectFiles });
        case "trust_project": {
          // As the server: the owner trusts a folder once; its agents start.
          const file = projectFiles.find((f) => f.folder === frame.args?.folder);
          if (!file || typeof frame.args?.trusted !== "boolean") return fail("Unknown project folder");
          if (frame.args.trusted && file.error) return fail(`${file.folder}'s muxscope.toml does not check, so nothing in it can be trusted or approved: ${file.error}`);
          if (frame.args.trusted && frame.args?.hash !== file.hash) return fail("changed: the file changed since it was shown");
          file.state = frame.args.trusted ? "trusted" : "untrusted";
          file.trusted = Boolean(frame.args.trusted);
          file.pending = [];
          for (const agent of file.agents) agent.state = frame.args.trusted ? "running" : "untrusted";
          // Untrusted, its agents run on as ordinary agents and its schedules are removed.
          if (!frame.args.trusted) {
            for (const t of Object.values(topics)) {
              if (t.declared?.folder !== file.folder) continue;
              delete t.declared;
              emit({ type: "topic", topic: t });
            }
            schedules = schedules.filter((r) => r.schedule.source?.folder !== file.folder);
          }
          emit({ type: "project_files", files: projectFiles });
          return ok({ folder: file.folder, trusted: frame.args.trusted });
        }
        case "approve_project_item": {
          // As the server: an id a trusted file added runs once approved.
          const file = projectFiles.find((f) => f.folder === frame.args?.folder);
          if (file?.state === "invalid") return fail(`${file.folder}'s muxscope.toml does not check, so nothing in it can be trusted or approved: ${file.error}`);
          if (!file || file.state !== "trusted") return fail("That folder is not trusted");
          if (frame.args?.hash !== file.hash) return fail("changed: the file changed since it was shown");
          file.pending = (file.pending ?? []).filter((p: J) => !(p.kind === frame.args?.kind && p.id === frame.args?.id));
          for (const agent of file.agents) if (frame.args?.kind === "agent" && agent.id === frame.args?.id) agent.state = "running";
          emit({ type: "project_files", files: projectFiles });
          return ok({ folder: file.folder, kind: frame.args.kind, id: frame.args.id, approved: true });
        }
        case "start_declared": {
          const file = projectFiles.find((f) => f.folder === frame.args?.folder);
          const agent = file?.agents.find((a) => a.id === frame.args?.id);
          if (!file || !agent) return fail("No such declared agent");
          if (agent.state !== "paused" && agent.state !== "failed") return fail("It is neither paused nor failed");
          agent.state = "running";
          delete agent.reason;
          const chat = declaredTopic(file.folder, agent.id);
          if (chat) {
            chat.declared = { folder: file.folder, id: agent.id, paused: false };
            later(() => setState(chat.id, "idle"), 400);
          }
          emit({ type: "project_files", files: projectFiles });
          return ok({ folder: file.folder, id: agent.id, started: true });
        }
        case "mute": {
          const topic = frame.args?.topic;
          if (typeof topic !== "string" || !topics[topic]) return fail("Unknown chat");
          if (typeof frame.args?.muted !== "boolean") return fail("Missing muted");
          mute(topic, frame.args.muted);
          return ok({ conversation_key: keyOf(topic), muted: frame.args.muted });
        }
        case "commands": {
          // As the server: a chat with no conversation is refused; a list takes a moment to gather.
          const topic = frame.args?.topic;
          if (typeof topic !== "string" || !topics[topic]) {
            return out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: false, uncertain: false, message: "That chat has no conversation" }));
          }
          return later(() => ok(agentCommands(topic)), 500);
        }
        case "overview":
          return ok(overview());
        case "canvas":
          return ok(canvas(frame.args));
        case "canvas_move": {
          // As the worker: saves where live windows were dropped, in whole cells, as offsets from the layout.
          const moves = frame.args?.moves;
          if (!Array.isArray(moves) || !moves.length) return fail("canvas_move needs moves");
          if (moves.some((m: J) => typeof m?.key !== "string" || !Number.isInteger(m.x) || !Number.isInteger(m.y))) return fail("Each move needs a key and whole-cell x and y");
          move(moves, frame.args);
          return ok({});
        }
        case "canvas_color": {
          // As the worker: a live project's color, kept from then on.
          const { project, color } = frame.args ?? {};
          if (typeof project !== "string" || !Number.isInteger(color) || color < 0 || color > 11) return fail("canvas_color needs a project and a color from 0 to 11");
          if (canvasWindows().some((w) => w.project === project)) colors[project] = color;
          return ok({});
        }
        case "canvas_tidy":
          tidy();
          return ok({});
        case "screens": {
          const list = frame.args?.topics;
          if (!Array.isArray(list) || list.length > 24) return fail("screens takes at most 24 topics");
          return ok(screens(list));
        }
        case "create": {
          const args = frame.args ?? {};
          const managing = args.manager === true;
          if (!managing && (args.members !== undefined || args.task !== undefined || args.team !== undefined)) return fail("Only a manager takes members, a request, and its team's model and effort");
          // As the worker: a first message, sent once the agent takes input; a manager's is its task.
          const prompt = typeof args.prompt === "string" ? args.prompt : undefined;
          if (managing && prompt !== undefined) return fail("A manager's first message is its request (task)");
          if (prompt !== undefined && !prompt.trim()) return fail("A first message is 1 to 32768 bytes of text");
          // As the worker checks a launch's model and effort, and its team's.
          const refusedChoice = choiceRefusal(args.provider, { model: args.model, effort: args.effort });
          if (refusedChoice) return fail(refusedChoice);
          for (const [name, choice] of Object.entries((args.team ?? {}) as Record<string, J>)) {
            const refusedTeam = choiceRefusal(name, choice);
            if (refusedTeam) return fail(refusedTeam);
          }
          const team = managing ? chatsOf(args.members ?? []) : [];
          if (!team) return fail("A chosen chat has no agent conversation");
          const refused = teamRefusal(undefined, team);
          if (refused) return fail(refused);
          launches.push(structuredClone(args));
          // `group` names a received shared project's group: the agent starts there, at its sharer's.
          const sharedGroup = typeof args.group === "string" ? groups.find((x) => x.id === args.group && x.shared_by) : undefined;
          const project = sharedGroup?.name ?? args.project ?? "project";
          const g = sharedGroup ?? groups.find((x) => x.name === project && !x.shared_by) ?? { id: "g-" + newId(), name: project };
          if (!groups.includes(g)) {
            groups.push(g);
            emit({ type: "group", group: g });
          }
          const topicId = "t" + newId();
          const receipt = { target: "%99", server_key: "srv", launch_token: "tok", conversation_key: `k-${topicId}` };
          const title = managing ? `New ${args.provider ? `${args.provider} ` : ""}manager` : `New ${args.provider ?? "agent"}`;
          later(() => {
            topics[topicId] = { id: topicId, title, state: "starting", group: g.id, master: false, read: "0", created_ms: Date.now() };
            if (sharedGroup) sharing.adopt(topicId, sharedGroup.id);
            if (managing && args.team) teamChoices[topicId] = structuredClone(args.team);
            emit({ type: "topic", topic: topics[topicId] });
            if (!managing && prompt !== undefined)
              return later(() => {
                if (!topics[topicId]) return;
                setState(topicId, "idle");
                emit({ type: "message", message: add({ topic: topicId, from: "owner", ts: Date.now(), text: prompt, format: "plain", outcome: "accepted" }) });
                ok({ ...receipt, prompted: true });
                later(() => topics[topicId] && emit({ type: "message", message: add({ topic: topicId, from: "agent", ts: Date.now(), text: "On it." }) }), 600);
              }, 1500);
            if (!managing) return later(() => topics[topicId] && setState(topicId, "idle"), 1500);
            // A manager's team is recorded at launch; Muxscope answers once it has taken its brief.
            join(topics[topicId], team.filter((m) => topics[m.id]));
            later(() => {
              if (!topics[topicId]) return;
              setState(topicId, "idle");
              if (failures.brief) return ok({ ...receipt, briefed: false, brief_error: failures.brief.message });
              const names = team.map((m) => m.title).join(", ") || "none yet";
              const brief = `You manage agents in ${project}. Your team: ${names}.${typeof args.task === "string" && args.task.trim() ? `\n\nThe owner asks:\n${args.task.trim()}` : ""}`;
              emit({ type: "message", message: add({ topic: topicId, from: "owner", ts: Date.now(), text: brief, format: "plain", outcome: "accepted" }) });
              ok({ ...receipt, briefed: true });
            }, delays.brief ?? 800);
          }, delays.launch ?? 1200);
          return managing || prompt !== undefined ? undefined : ok(receipt);
        }
        case "assign": {
          const manager = topics[frame.args?.manager];
          const members = chatsOf(frame.args?.members);
          if (!manager || !members?.length) return fail("A chosen chat has no agent conversation");
          const refused = teamRefusal(manager, members);
          if (refused) return fail(refused);
          const joined = join(manager, members);
          const told = joined.length ? notice(manager, `These agents joined your team: ${joined.map((m) => m.title).join(", ")}.`) : { notified: true };
          return ok({ manager: conversationKey(manager), members: joined.map(conversationKey), ...told });
        }
        case "team_choices": {
          const manager = topics[frame.args?.topic];
          if (!manager) return fail("That chat has no agent conversation");
          if (!manager.manager) return fail("That agent manages no team");
          return ok({ choices: teamChoices[manager.id] ?? {} });
        }
        case "set_team_choice": {
          const args = frame.args ?? {};
          const manager = topics[args.topic];
          if (!manager) return fail("That chat has no agent conversation");
          if (typeof args.provider !== "string") return fail("Missing provider");
          const choice: J = { ...(args.model !== undefined ? { model: args.model } : {}), ...(args.effort !== undefined ? { effort: args.effort } : {}) };
          const refused = choiceRefusal(args.provider, choice);
          if (refused) return fail(refused);
          if (!manager.manager) return fail("That agent manages no team");
          teamChoiceSets.push(structuredClone(args));
          const choices = (teamChoices[manager.id] ??= {});
          if (Object.keys(choice).length) choices[args.provider] = choice;
          else delete choices[args.provider];
          return ok({ choices });
        }
        case "release": {
          const chosen = chatsOf(frame.args?.topics);
          if (!chosen?.length) return fail("A chosen chat has no agent conversation");
          const released: string[] = [];
          const dismissed: string[] = [];
          const told = new Map<string, string[]>();
          for (const t of chosen) {
            // A sub-manager leaves its team and keeps its own; a manager in no team stops managing.
            if (t.manager && !(t.managed_by && topics[t.managed_by])) {
              for (const member of Object.values(topics).filter((m) => m.managed_by === t.id)) {
                delete member.managed_by;
                emit({ type: "topic", topic: member });
                released.push(conversationKey(member));
              }
              t.manager = false;
              delete teamChoices[t.id];
              emit({ type: "topic", topic: t });
              dismissed.push(conversationKey(t));
              told.set(t.id, []);
            } else if (t.managed_by && topics[t.managed_by]) {
              const manager = t.managed_by;
              delete t.managed_by;
              emit({ type: "topic", topic: t });
              released.push(conversationKey(t));
              told.set(manager, [...(told.get(manager) ?? []), t.title]);
            }
          }
          let result: J = { notified: true };
          for (const [manager, left] of told) {
            const one = notice(topics[manager], left.length ? `These agents left your team: ${left.join(", ")}.` : "You no longer manage a team.");
            if (!one.notified) result = one;
          }
          return ok({ released, dismissed, ...result });
        }
        case "resume": {
          const entry = historyEntries().find((e) => e.id === frame.args?.id);
          if (!entry || entry.state !== "exited") {
            return out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: "resume", ok: false, uncertain: false, message: "Conversation is already running" }));
          }
          const g = groups.find((x) => x.name === entry.project)!;
          // A conversation with a chat resumes in it; one without gets a new chat.
          const existing = entry.topic && topics[entry.topic] ? entry.topic : undefined;
          const topicId = existing ?? "t" + newId();
          // Resuming a stopped machine's conversation starts the machine; one out of reach refuses.
          const refused = machineRefusal(existing);
          if (refused && refused.reason !== "machine_stopped") return out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: "resume", ok: false, uncertain: false, ...refused }));
          if (existing && machines[existing]) machines[existing] = { ...machines[existing], state: "running" };
          later(() => {
            if (existing && !topics[existing]) return;
            topics[topicId] = existing ? { ...topics[existing], state: "starting" } : { id: topicId, title: entry.title, state: "starting", group: g.id, master: false, read: "0", created_ms: Date.now() };
            resumed[topicId] = entry.conversation_key;
            emit({ type: "topic", topic: topics[topicId] });
            if (!existing) {
              const day = Date.now() - 86_400_000;
              emit({
                type: "messages",
                messages: [
                  add({ topic: topicId, from: "owner", ts: day - 60_000, text: "Plan my week", format: "plain", history: true }),
                  add({ topic: topicId, from: "agent", ts: day, text: "Last time we planned three training sessions this week.", history: true }),
                ],
              });
            }
            later(() => topics[topicId] && setState(topicId, "idle"), 1500);
          }, delays.launch ?? 1200);
          return ok({ target: "%100", next: "Call list_agents after startup" });
        }
      }
      return;
    }
    default:
      return out(ws, JSON.stringify({ type: "error", code: "request", request: frame.type, id: frame.request ?? null, message: "Unsupported request" }));
  }
}

// MARK: The demo world

if (process.env.MOCK_DEMO) {
  Object.assign(details, { question: "Which limiter backend?", approval: "Run git push origin checkout-v2", running: "Running the tests" });
  groups.splice(0, groups.length, { id: "g-api", name: "atlas-api" }, { id: "g-web", name: "atlas-web" }, { id: "g-infra", name: "infra" });
  for (const k of Object.keys(topics)) delete topics[k];
  const agent = (id: string, title: string, state: string, group: string, tools?: J[]) => {
    topics[id] = { id, title, state, group, master: false, read: "0", created_ms: now - 120 * minute, ...(tools && { tools }) };
  };
  topics.master = { id: "master", title: "Master", state: "idle", master: true, read: "0", created_ms: now - 600 * minute };
  agent("t1", "Fix flaky auth tests", "running", "g-api", [{ name: "Bash", detail: "cargo test auth:: -- --test-threads=1" }]);
  agent("t2", "Add rate limiting", "question", "g-api");
  agent("t4", "Review open PRs", "idle", "g-api");
  agent("t3", "Checkout redesign", "approval", "g-web");
  agent("t5", "Upgrade to React 19", "running", "g-web", [{ name: "Edit", detail: "src/routes/checkout.tsx" }]);
  agent("t6", "Postgres 17 upgrade", "running", "g-infra", [{ name: "Bash", detail: "pg_upgrade --check" }]);
  agent("t7", "Nightly dependency audit", "idle", "g-infra");
  // A manager with its team: rate limiting and the PR review answer to it.
  agent("t8", "API release lead", "running", "g-api", [{ name: "Bash", detail: "muxscope agent team" }]);
  topics.t8.manager = true;
  topics.t2.managed_by = "t8";
  topics.t4.managed_by = "t8";
  Object.assign(providers, { master: "claude", t1: "claude", t2: "omp", t4: "codex", t3: "claude", t5: "codex", t6: "omp", t7: "claude", t8: "claude" });
  for (const k of Object.keys(parents)) delete parents[k];
  Object.assign(parents, { "k-t1": "k-master", "k-t3": "k-master", "k-t6": "k-master", "k-t8": "k-master", "k-t2": "k-t1", "k-t4": "k-t1", "k-t5": "k-t3", "k-t7": "note:nightly-audit:infra" });
  chatless.length = 0;
  outsideTmux.clear();
  for (const k of Object.keys(endedPeeks)) delete endedPeeks[k];

  messages.length = 0;
  for (const k of Object.keys(drafts)) delete drafts[k];
  const said = (topic: string, ago: number, from: "owner" | "agent", text: string, extra: J = {}) => add({ topic, from, ts: now - ago * minute, text, format: from === "owner" ? "plain" : "markdown", ...(from === "owner" && { outcome: "accepted" }), ...extra });

  said("master", 34, "owner", "What needs me this morning?");
  said("master", 33, "agent", "Two things:\n\n1. **Add rate limiting** is waiting on a question about the limiter backend.\n2. **Checkout redesign** needs your approval to push.\n\nThe others are moving. The nightly audit found one advisory; the details are in its chat.");

  said("t1", 48, "owner", "The auth suite fails about one run in five on CI. Find out why and fix it.");
  add({
    topic: "t1",
    from: "agent",
    ts: now - 2 * minute,
    format: "progress",
    text:
      "I'll reproduce it first by running the auth tests in a loop. " +
      "A failure this rare with no code change points at timing, not logic. The session expiry test is the only one that sleeps, so that's where to look first. " +
      "It fails about one run in five: `session_expires` races the lease timer. The test sleeps for the lease's exact length, so whichever wakes first wins.\n\n⏺ Bash(cargo test auth:: --no-fail-fast)\n⏺ Read(src/auth/lease.rs)\n⏺ Edit(tests/auth/session.rs)",
    thinking: [1],
    plan: plan([
      ["Reproduce the failure", "done"],
      ["Find the race", "done"],
      ["Fix the race", "active"],
      ["Run the suite 50 times", "pending"],
    ]),
  });

  said("t2", 21, "owner", "Rate limit the public API. Per key, with sensible defaults.");
  said("t2", 20, "agent", "The router is ready for a limiter layer in `src/http/middleware.rs`. The backend decides how it behaves with several instances, so I'd like your call before I write it.");
  ask(
    "t2",
    "rate",
    [
      {
        question: "Which limiter backend?",
        options: [
          { label: "Redis", detail: "Shared across instances" },
          { label: "In-memory", detail: "Simplest, per process" },
          { label: "Token bucket in Postgres", detail: "No new infrastructure" },
        ],
        recommended: 0,
      },
    ],
    { then: "Redis it is. Writing the limiter layer now.", ts: now - 19 * minute, live: false },
  );

  said("t4", 95, "owner", "Review the open PRs and tell me which are safe to merge.");
  said("t4", 90, "agent", "I reviewed the four open PRs:\n\n| PR | Verdict | Why |\n| --- | --- | --- |\n| #412 Retry budget | Merge | Tests cover the new limit |\n| #415 Tracing spans | Merge | No behavior change |\n| #418 Token refresh | Changes | Refresh races on expiry |\n| #421 Bulk import | Hold | Needs the new index first |\n\nI left comments on #418 and #421.");

  said("t3", 16, "owner", "Ship the new checkout behind the flag.");
  said("t3", 12, "agent", "The redesign is ready behind `checkout_v2`, and the suite passes. I need to run `git push origin checkout-v2`; it's waiting for your approval in the terminal.");

  said("t5", 30, "owner", "Upgrade to React 19 and fix whatever breaks.");
  add({
    topic: "t5",
    from: "agent",
    ts: now - 4 * minute,
    format: "progress",
    text: "The upgrade itself was clean. Two components still pass `ref` through `forwardRef` in a way 19 warns about, so I'm moving them to plain props.\n\n⏺ Bash(pnpm test)\n⏺ Edit(src/ui/Field.tsx)",
    plan: plan([
      ["Bump React and types", "done"],
      ["Fix ref warnings", "active"],
      ["Run the browser tests", "pending"],
    ]),
  });

  said("t6", 40, "owner", "Plan the Postgres 17 upgrade and rehearse it on staging.");
  add({
    topic: "t6",
    from: "agent",
    ts: now - 6 * minute,
    format: "progress",
    text: "Staging is restored from last night's backup. Running the compatibility check before the rehearsal.\n\n⏺ Bash(pg_upgrade --check)",
    plan: plan([
      ["Restore staging", "done"],
      ["Compatibility check", "active"],
      ["Rehearse the upgrade", "pending"],
      ["Write the runbook", "pending"],
    ]),
  });

  said("t8", 26, "owner", "You manage agents in atlas-api. Your team: Add rate limiting, Review open PRs.\n\nThe owner asks:\nGet 2.4 ready to ship by Friday.");
  add({
    topic: "t8",
    from: "agent",
    ts: now - 3 * minute,
    format: "progress",
    text: "Rate limiting is waiting on your call about the backend; the PR review is done. Checking which reviewed PRs block the release.\n\n⏺ Bash(muxscope agent team)",
    plan: plan([
      ["Read the team's progress", "done"],
      ["Sort out what blocks 2.4", "active"],
      ["Report to the owner", "pending"],
    ]),
  });

  said("t7", 300, "owner", "Run the dependency audit and report anything new.", { history: true });
  said("t7", 295, "agent", "One new advisory since yesterday: `tar` 7.4 has a path traversal fix in 7.4.3. It only runs at build time, so the risk is low. I opened #427 with the bump.");

  // The owner's own to-dos, and how they sit on a calendar.
  const task = (id: string, title: string, fields: J) => ({ id, hash: `h-${id}`, title, status: "open", priority: "normal", ...fields });
  const hourFromNow = (hours: number) => new Date(Math.ceil(now / 3_600_000) * 3_600_000 + hours * 3_600_000).toISOString();
  tasks = [
    task("task-1", "Renew the TLS certificate", { priority: "high", project_ids: ["infra"], deadline: { date: day(-1), zone: tasksZone } }),
    task("task-2", "Review the Q4 roadmap", { scheduled: { instant: hourFromNow(2), zone: tasksZone } }),
    task("task-3", "Approve the checkout copy", { status: "in_progress", project_ids: ["atlas-web"], scheduled: { date: day(0), zone: tasksZone } }),
    task("task-4", "Rotate the staging API keys", { priority: "urgent", project_ids: ["atlas-api"], deadline: { instant: new Date(now + 2 * 86_400_000).toISOString(), zone: tasksZone } }),
    task("task-5", "Read the Postgres 17 release notes", { priority: "low", project_ids: ["infra"] }),
    task("task-6", "Plan the team offsite", { details: "- Pick dates in March\n- Shortlist two venues", snoozed_until: new Date(now + 3 * 86_400_000).toISOString() }),
  ];
  const job = (id: string, project: string, prompt: string, fields: J) => ({ id, new: true, provider: "claude", cwd: `/home/me/projects/${project}`, tmux_session: project, prompt, enabled: true, timezone: tasksZone, ...fields });
  schedules = [
    { schedule: job("nightly-audit", "infra", "Run the dependency audit and report anything new.", { cron: "0 3 * * *" }), last_outcome: { status: "submitted", at_ms: now - 5 * 60 * minute, occurrence: "minute:1" } },
    { schedule: job("weekly-pr-sweep", "atlas-api", "Review the open PRs and tell me which are safe to merge.", { cron: "0 9 * * 1", provider: "codex" }), last_outcome: { status: "submitted", at_ms: now - 26 * 60 * minute, occurrence: "minute:2" } },
    { schedule: job("staging-smoke", "atlas-web", "Run the smoke tests against staging.", { cron: "30 7 * * 1-5" }), recovery_needed: true, last_outcome: { status: "uncertain", at_ms: now - 26 * 60 * minute, occurrence: "minute:3" } },
  ];
}

Bun.serve({
  port,
  hostname: "127.0.0.1",
  fetch(request, server) {
    if (new URL(request.url).pathname === "/reset") {
      // A test that wants the sharing world turns it on after this, so one never leaks into the next.
      sharing.off();
      reset();
      resetLink();
      return new Response("reset");
    }
    const url = new URL(request.url);
    if (url.pathname === "/empty") {
      emptyWorld();
      resetLink();
      return new Response("empty");
    }
    if (url.pathname === "/master-history") {
      masterInHistory = true;
      return new Response("listed");
    }
    const provided = connections.route(url);
    if (provided) return provided;
    const marked = marks.route(url);
    if (marked) return marked;
    const shared = sharing.route(url, () => {
      reset();
      resetLink();
    });
    if (shared) return shared;
    // A file edited since the owner was shown it: trusting or approving with the old hash is refused.
    if (url.pathname === "/project-file") {
      const file = projectFiles.find((f) => f.folder === url.searchParams.get("folder"));
      if (file) file.hash = url.searchParams.get("hash") ?? `${file.hash}+`;
      return new Response(file ? "ok" : "unknown folder", { status: file ? 200 : 404 });
    }
    if (url.pathname === "/topics") {
      // More agents in one project, as if started elsewhere.
      const group = url.searchParams.get("group") ?? "g-shop";
      const name = groups.find((g) => g.id === group)?.name ?? "project";
      for (let i = 0; i < Number(url.searchParams.get("n") ?? 1); i++) {
        const id = "t" + newId();
        topics[id] = { id, title: `Extra agent ${i + 1}`, state: "idle", group, master: false, read: "0", created_ms: Date.now() - i * 1000 };
        emit({ type: "topic", topic: topics[id] });
      }
      return new Response("added");
    }
    if (url.pathname === "/launches") {
      // The arguments of every agent the mock started, in order.
      return Response.json(launches);
    }
    if (url.pathname === "/team-choices") {
      // The `set_team_choice` arguments the mock took, in order.
      return Response.json(teamChoiceSets);
    }
    if (url.pathname === "/missed") {
      // A reply the client never received, as if its event were lost.
      add({ topic: url.searchParams.get("topic"), from: "agent", ts: Date.now(), text: url.searchParams.get("text") ?? "Missed reply" });
      return new Response("added");
    }
    if (url.pathname === "/alert") {
      // An agent's alert falls due: `age` ms after it was raised, as a live event, or with `quiet` only in the next snapshot.
      const topic = url.searchParams.get("topic") ?? "t4";
      const message = add({
        topic,
        from: "agent",
        ts: Date.now() - Number(url.searchParams.get("age") ?? 0),
        text: url.searchParams.get("text") ?? "Time for the next set",
        format: "plain",
        alert: url.searchParams.get("sound") ?? "ping",
      });
      if (!url.searchParams.has("quiet")) emit({ type: "message", message });
      return new Response(message.id);
    }
    if (url.pathname === "/timer") {
      // An agent's timer: it counts down `seconds` and rings with `sound`, unless cancelled; `done` and `quiet` add one
      // that already rang, only in the next snapshot.
      const topic = url.searchParams.get("topic") ?? "t4";
      const seconds = Number(url.searchParams.get("seconds") ?? 5);
      const sound = url.searchParams.get("sound") ?? "chime";
      const id = "alert-" + newId();
      const endsMs = Date.now() + seconds * 1000;
      if (url.searchParams.has("done")) {
        add({ topic, from: "agent", ts: Date.now() - 120_000, text: url.searchParams.get("text") ?? "Rest is over", format: "plain", alert: sound, timer: { id, ends_ms: Date.now() - 1000, state: "done" } });
        return new Response(id);
      }
      const message = add({ topic, from: "agent", ts: Date.now(), text: url.searchParams.get("text") ?? "Rest", format: "plain", timer: { id, ends_ms: endsMs, state: "running" } });
      emit({ type: "message", message });
      later(() => {
        if (message.timer.state !== "running") return;
        message.timer = { ...message.timer, state: "done" };
        message.alert = sound;
        message.edited = Date.now();
        emit({ type: "edit", message });
      }, seconds * 1000);
      return new Response(id);
    }
    if (url.pathname === "/page" && request.method === "POST") {
      // An agent's reply carrying a page: the request's body is its HTML, `name` its file.
      return request.text().then((html) => {
        const page = pageBlob(html, url.searchParams.get("name") ?? "2026-10-31-test-page.html");
        emit({ type: "message", message: add({ topic: url.searchParams.get("topic") ?? "t4", from: "agent", ts: Date.now(), text: url.searchParams.get("text") ?? "Here is a page.", blobs: [page] }) });
        return new Response(page.id);
      });
    }
    if (url.pathname === "/subs") {
      // An agent's video with its narration and on-screen text, as a live event.
      const message = add({ topic: url.searchParams.get("topic") ?? "t4", from: "agent", ts: Date.now(), kind: "video", text: "New cut", format: "plain", blob: subtitled });
      emit({ type: "message", message });
      // The video's ID.
      return new Response(subtitled.id);
    }
    if (url.pathname === "/marks") {
      // A video with its narration and on-screen tracks, then the owner's suggestions on their cues.
      const topic = url.searchParams.get("topic") ?? "t4";
      const tracks = [
        { id: "m-" + "4".repeat(32), file_name: "intro.narration.srt", role: "narration", label: "Narration", cues: 3 },
        { id: "m-" + "5".repeat(32), file_name: "intro.onscreen.vtt", role: "onscreen", label: "On-screen text", language: "en", cues: 2 },
      ];
      const video = { id: "m-" + "2".repeat(32), mime: "video/mp4", size: 5972, width: 160, height: 90, duration_ms: 12480, file_name: "intro.mp4", subtitles: tracks };
      const shown = add({ topic, from: "agent", ts: Date.now(), kind: "video", text: "", format: "plain", blob: video });
      const marks = [
        { number: 1, blob: video.id, note: "", track: tracks[0].id, cue: 3, cue_edit: "change", start_ms: 8200, end_ms: 10900, suggest: "Most never drove one." },
        { number: 2, blob: video.id, note: "too much", track: tracks[0].id, cue: 1, cue_edit: "remove", start_ms: 0, end_ms: 2500 },
        { number: 3, blob: video.id, note: "", track: tracks[0].id, cue: 3, cue_edit: "add", at_ms: 11500, suggest: "Link in bio." },
        { number: 4, blob: video.id, note: "", track: tracks[1].id, cue: 1, cue_edit: "change", start_ms: 0, end_ms: 2500, suggest: "40% OFF" },
        { number: 5, blob: video.id, note: "", track: tracks[0].id, cue: 2, start_ms: 3000, end_ms: 5400 },
      ];
      const owner = add({ topic, from: "owner", ts: Date.now(), text: "", format: "plain", reply_to: shown.id, marks, marked: [video], spoken: [{ mark: 5, transcript: "different footage under this line" }], outcome: "accepted" });
      emit({ type: "message", message: shown });
      emit({ type: "message", message: owner });
      return new Response("sent");
    }
    if (url.pathname === "/video") {
      videoReply(url.searchParams.get("topic") ?? "t5", url.searchParams.has("lone"));
      return new Response("sent");
    }
    if (url.pathname === "/audio") {
      audioReply(url.searchParams.get("topic") ?? "t4");
      return new Response("sent");
    }
    if (url.pathname === "/say") {
      // An agent's Markdown reply, as a live event.
      const message = add({ topic: url.searchParams.get("topic") ?? "t4", from: "agent", ts: Date.now(), text: url.searchParams.get("text") ?? "" });
      emit({ type: "message", message });
      return new Response(message.id);
    }
    if (url.pathname === "/reload-pending") {
      // A chat's session waits to reload for new tools, or (with `off`) has reloaded.
      const topic = url.searchParams.get("topic") ?? "";
      if (!topics[topic]) return new Response("no such topic", { status: 404 });
      topics[topic].reload_pending = !url.searchParams.has("off");
      emit({ type: "topic", topic: topics[topic] });
      return new Response("set");
    }
    if (url.pathname === "/tools") {
      // A running agent's tool calls in flight change: `tools` is their JSON list, none when left out.
      const topic = url.searchParams.get("topic") ?? "";
      if (topics[topic]?.state !== "running") return new Response("not running", { status: 409 });
      setTools(topic, JSON.parse(url.searchParams.get("tools") ?? "[]"));
      return new Response("set");
    }
    if (url.pathname === "/screen") {
      // A line shows on a chat's terminal screen, as if the agent printed it.
      const topic = url.searchParams.get("topic") ?? "";
      if (!topics[topic]) return new Response("no such topic", { status: 404 });
      (screenExtra[topic] ??= []).push(url.searchParams.get("line") ?? "");
      return new Response("printed");
    }
    if (url.pathname === "/exit") {
      // An agent exits on its own.
      const topic = topics[url.searchParams.get("topic") ?? ""];
      if (!topic) return new Response("no such topic", { status: 404 });
      topic.state = "exited";
      delete topic.tools;
      emit({ type: "topic", topic });
      return new Response("exited");
    }
    if (url.pathname === "/retitle") {
      // A chat's title changes, as an owner's rename elsewhere does.
      const topic = topics[url.searchParams.get("topic") ?? ""];
      if (!topic) return new Response("no such topic", { status: 404 });
      topic.title = url.searchParams.get("title") ?? topic.title;
      emit({ type: "topic", topic });
      return new Response("retitled");
    }
    if (url.pathname === "/forget") {
      // A chat is deleted elsewhere: its members keep naming it until the server says otherwise.
      const id = url.searchParams.get("topic") ?? "";
      if (!topics[id]) return new Response("no such topic", { status: 404 });
      delete topics[id];
      emit({ type: "topic_deleted", topic: id });
      return new Response("forgotten");
    }
    if (url.pathname === "/ask") {
      // The agent asks one of the `askable` questions now, its chat waiting on it.
      const topic = url.searchParams.get("topic") ?? "";
      const asked = askable[url.searchParams.get("question") ?? "release"];
      if (!topics[topic] || !asked) return new Response("no such topic or question", { status: 404 });
      setState(topic, "question");
      ask(topic, `${topic}-${newId()}`, structuredClone(asked.items), { then: asked.then, notes: asked.notes });
      return new Response("asked");
    }
    if (url.pathname === "/delay") {
      // Holds requests so tests see what waits for them: `request` is "<type>.<action>", "<type>", or "launch".
      const key = url.searchParams.get("request") ?? "";
      const ms = Number(url.searchParams.get("ms") ?? 0);
      if (ms > 0) delays[key] = ms;
      else delete delays[key];
      return new Response("delayed");
    }
    if (url.pathname === "/receipt") {
      // The newest owner prompt in a chat gets this receipt ("dropped", "waiting", "read", or none), as the worker learns it.
      const topic = url.searchParams.get("topic") ?? "t4";
      const owner = messages.findLast((m) => m.topic === topic && m.from === "owner" && !m.history);
      if (!owner) return new Response("no owner message", { status: 404 });
      receipt(owner, (url.searchParams.get("receipt") || undefined) as "dropped" | undefined);
      return new Response(owner.id);
    }
    if (url.pathname === "/drop") {
      // The next frame of this type ("send") closes its connection unread.
      drops.add(url.searchParams.get("request") ?? "send");
      return new Response("dropping");
    }
    if (url.pathname === "/machine") {
      // A project machine changes state: each of its chats' topic events follows.
      const name = url.searchParams.get("name") ?? "";
      const state = url.searchParams.get("state") ?? "running";
      const changed = Object.keys(machines).filter((topic) => machines[topic].name === name);
      for (const topic of changed) {
        machines[topic] = { name, state };
        emit({ type: "topic", topic: topics[topic] });
      }
      return new Response(changed.length ? "changed" : "no such machine");
    }
    const media = serveMedia(request, url);
    if (media) return media;
    const pushed = pushRoute(url);
    if (pushed) return pushed;
    if (url.pathname === "/features") {
      // `voice_max_seconds` and `transcription`, as a server configured so says; clients see them once they reconnect.
      const seconds = url.searchParams.get("voice_max_seconds");
      if (seconds) features.voice_max_seconds = Number(seconds);
      const transcription = url.searchParams.get("transcription");
      if (transcription) features.transcription = transcription === "true";
      // `web_push=off`: a server with Web Push turned off.
      if (url.searchParams.get("web_push") === "off") delete features.web_push_key;
      // `admin=false`: a device of a person who is not the admin, with the sharing world on.
      const admin = url.searchParams.get("admin");
      if (url.searchParams.get("providers") === "off") delete features.providers;
      if (admin === "false") delete features.admin;
      else if (admin) features.admin = true;
      return Response.json(features);
    }
    if (url.pathname === "/photos") {
      // The photos sent so far: their declared type, the type their bytes are, and their size.
      return Response.json(sentPhotos);
    }
    if (url.pathname === "/voices") {
      // The voice notes sent so far, as `voices` records them.
      return Response.json(voices);
    }
    if (url.pathname === "/fail") {
      // Refuses a request, as "<type>.<action>", with the given message; a narration ("narrate") first sends `after` pieces.
      const key = url.searchParams.get("request") ?? "";
      // `clear` lets it through again.
      if (url.searchParams.has("clear")) {
        delete failures[key];
        return new Response("cleared");
      }
      // `reason` refuses it as the worker does for a project machine (`machine_stopped`, …).
      failures[key] = { message: url.searchParams.get("message") ?? "Refused", after: Number(url.searchParams.get("after") ?? 0), ...(url.searchParams.get("reason") && { reason: url.searchParams.get("reason")! }) };
      return new Response("failing");
    }
    if (new URL(request.url).pathname === "/hub-task") {
      // A task added elsewhere (Telegram, Master): the server's hub watch sends the changed list.
      tasks.push({ id: `task-${tasks.length + 1}`, hash: "hx", title: "Answer the supplier", status: "open", priority: "normal", project_ids: ["acme-art.shop"] });
      emit({ type: "tasks", available: true, tasks: tasks.filter((t) => t.status !== "done" && t.status !== "canceled"), timezone: tasksZone, as_of: new Date().toISOString(), pending: 0 });
      return new Response("added");
    }
    const link = linkRequest(url, sockets);
    if (link) return link;
    if (url.pathname === "/v1" && refused()) return new Response("Unavailable", { status: 503 });
    if (new URL(request.url).pathname === "/v1" && server.upgrade(request, { data: { authed: false } })) return undefined;
    return new Response("Not found", { status: 404 });
  },
  websocket: {
    maxPayloadLength: 48 * 1024 * 1024,
    open(ws) {
      sockets.add(ws);
    },
    close(ws) {
      sockets.delete(ws);
    },
    message(ws: any, raw) {
      if (silent(ws)) return;
      let frame: J;
      try {
        frame = JSON.parse(String(raw));
      } catch {
        return out(ws, JSON.stringify({ type: "error", code: "invalid", message: "Invalid message" }));
      }
      hear(frame);
      if (!ws.data.authed) {
        if (frame.type === "pair") {
          if (String(frame.code).toUpperCase() !== CODE) {
            out(ws, JSON.stringify({ type: "error", code: "pairing", message: "That pairing code is not valid" }));
            return ws.close();
          }
          ws.data.authed = true;
          out(ws, JSON.stringify({ type: "paired", device: "mock-web", token: TOKEN }));
          return out(ws, JSON.stringify(snapshot()));
        }
        if (frame.type === "hello" && frame.token === TOKEN) {
          ws.data.authed = true;
          const cursor = Number(frame.cursor ?? 0);
          if (frame.epoch === epoch && log.length && cursor >= log[0].seq - 1) {
            out(ws, JSON.stringify({ type: "welcome", epoch, seq, device: "mock-web", features }));
            // Missed events come as one batch, like the server's.
            const missed = log.filter((entry) => entry.seq > cursor).map((entry) => entry.frame);
            if (missed.length === 1) out(ws, missed[0]);
            else if (missed.length) out(ws, `{"type":"events","seq":${seq},"events":[${missed.join(",")}]}`);
            return;
          }
          return out(ws, JSON.stringify(snapshot(new Set(Array.isArray(frame.known) ? frame.known : []))));
        }
        out(ws, JSON.stringify({ type: "error", code: "unauthorized", message: "This device is not paired" }));
        return ws.close();
      }
      if (drops.delete(frame.type)) return ws.close();
      const key = `${frame.type}.${frame.action}`;
      const respond = () =>
        key in failures ? out(ws, JSON.stringify({ type: `${frame.type}_result`, request: frame.request, action: frame.action, ok: false, uncertain: false, message: failures[key].message, ...(failures[key].reason && { reason: failures[key].reason }) })) : handle(ws, frame);
      const lag = delays[key] ?? delays[frame.type] ?? 0;
      if (lag) return void later(respond, lag);
      respond();
    },
  },
});

// Keep the list alive: the running agent's tool calls start and finish, one at a time or two at once.
const toolCycle: J[][] = [
  [{ name: "Bash", detail: "bun run e2e --grep 'working line'" }],
  [{ name: "Bash", detail: "bun run e2e --grep 'working line'", done: true }],
  [{ name: "Edit", detail: "web/src/ui/Bars.tsx" }],
  [{ name: "Edit", detail: "web/src/ui/Bars.tsx" }, { name: "Read", detail: "web/src/styles/app.css" }],
  [{ name: "Read", detail: "web/src/styles/app.css" }],
  [{ name: "Grep", detail: "working__tool in web/src" }],
];
if (!process.env.MOCK_QUIET) {
  let next = 1;
  const cycle = setInterval(() => {
    if (topics.t1?.state !== "running") return clearInterval(cycle);
    setTools("t1", toolCycle[next++ % toolCycle.length]);
  }, 3000);
}
// And finishes its turn a little later.
if (!process.env.MOCK_QUIET) setTimeout(() => {
  emit({ type: "message", message: add({ topic: "t1", from: "agent", ts: Date.now(), text: "The composer is wired. Voice notes record as WAV and send in one tap." }) });
  setState("t1", "idle");
}, 45_000);

console.log(`mock app endpoint on ws://127.0.0.1:${port}/v1 (pair code ${CODE})`);
